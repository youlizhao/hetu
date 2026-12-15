//! The global predicate table: every BDD of the encoding gets a u32 id, equal BDDs get the
//! same id, and the caches in `layer_cache` work on ids only.
//!
//! Leaf BDDs (prefixes, the all-space and the empty set) are pinned for the whole encoding.
//! Derived BDDs (results of AND / OR / NOT) are resident under a capacity bound and evicted
//! with CLOCK. What happens to an evicted id depends on [`TableConfig`]:
//! - ephemeral (default): the id is dropped for good. Each encoding thread holds the bodies
//!   of its device's current state (used space, port predicates) and of the current rule's
//!   results, so whatever it needs is either in the table or in its own hands. A cache hit
//!   whose result id is gone counts as a miss and is recomputed (one step).
//! - otherwise: the id keeps a recipe (operation + operand ids) and is rebuilt on demand.

use crate::np_bdd::cache::pinned_slots::{PinnedSlots, WordSlots};
use crate::np_bdd::cache::weighted_clock::WeightedClock;
use biodivine_lib_bdd::{Bdd, BddNode};
use dashmap::DashMap;
use fxhash::FxHashMap;
use crate::model::metrics::purge_allocator;
use lazy_static::lazy_static;
use once_cell::sync::Lazy;
use std::cell::RefCell;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

/// Memory policy of the global table.
#[derive(Debug, Clone, Copy)]
pub struct TableConfig {
    /// Byte budget of the resident derived BDDs (0 = bounded by entry count instead).
    pub table_bytes: usize,
    /// Evicted ids are dropped instead of being kept for rebuilding.
    pub ephemeral: bool,
    /// With `ephemeral`: when a cache hit is rejected because its result id was evicted, the
    /// recomputed result takes that id back (it is the same function: same operands, same
    /// operation), so cache keys built on the old id stay useful. Only for caches whose value
    /// maps one-to-one onto the inserts of their computation: L3_OR / L3_AND / L3_NOT (one
    /// insert) and L2_CAL_HIT (one hit, one used space).
    pub revive: bool,
}

impl Default for TableConfig {
    fn default() -> Self {
        TableConfig {
            table_bytes: 0,
            ephemeral: true,
            revive: true,
        }
    }
}

static TABLE_BYTES: AtomicUsize = AtomicUsize::new(0);
static EPHEMERAL: AtomicBool = AtomicBool::new(true);
static REVIVE_ON: AtomicBool = AtomicBool::new(true);

/// Sets the table policy for the next encoding (call before [`BddTable::configure`]).
pub fn set_table_config(config: TableConfig) {
    TABLE_BYTES.store(config.table_bytes, Ordering::SeqCst);
    EPHEMERAL.store(config.ephemeral, Ordering::SeqCst);
    REVIVE_ON.store(config.revive, Ordering::SeqCst);
}

#[inline]
fn table_bytes() -> usize {
    TABLE_BYTES.load(Ordering::Relaxed)
}

#[inline]
pub(crate) fn ephemeral() -> bool {
    EPHEMERAL.load(Ordering::Relaxed)
}

#[inline]
pub(crate) fn revive() -> bool {
    REVIVE_ON.load(Ordering::Relaxed)
}

/// A memory policy other than "entry-bounded, rebuild on demand" is active.
#[inline]
pub(crate) fn memcap_on() -> bool {
    table_bytes() != 0 || ephemeral()
}

/// What a derived BDD is in the encoding.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// all_space ∧ prefix, only ever tested for emptiness.
    Relevance,
    /// prefix ∧ ¬used.
    Hit,
    /// ¬used (NOT mode on).
    Not,
    /// used ∨ hit, the space covered by a device's rules so far.
    Used,
    /// A port predicate (port ∨ hit).
    Port,
}

fn bdd_heap_bytes(bdd: &Bdd) -> usize {
    bdd.size() * size_of::<BddNode>()
}

/// Bytes a resident derived BDD costs: its nodes, the Arc block, and roughly one slot in each
/// of RESIDENT and the dedup index.
fn entry_weight(bdd: &Bdd) -> usize {
    bdd_heap_bytes(bdd) + 2 * size_of::<usize>() + size_of::<Bdd>() + 64
}

static FP_HASHERS: Lazy<(ahash::RandomState, ahash::RandomState)> = Lazy::new(|| {
    (
        ahash::RandomState::with_seeds(0x243f, 0x6a88, 0x85a3, 0x08d3),
        ahash::RandomState::with_seeds(0x1319, 0x8a2e, 0x0370, 0x7344),
    )
});

/// 128-bit content fingerprint, so an evicted id can still be found by content.
fn fingerprint(bdd: &Bdd) -> u128 {
    let (a, b) = &*FP_HASHERS;
    ((a.hash_one(bdd) as u128) << 64) | b.hash_one(bdd) as u128
}

thread_local! {
    /// Ephemeral mode: bodies of the current rule's results (computed, or taken from the
    /// table on a cache hit), dropped when the next rule starts.
    static STEP: RefCell<Vec<(u32, Arc<Bdd>)>> = const { RefCell::new(Vec::new()) };
    /// Ephemeral mode: bodies of the device's current state (used space and port
    /// predicates), with the number of state slots pointing at each.
    static HELD: RefCell<FxHashMap<u32, (Arc<Bdd>, u32)>> = RefCell::new(FxHashMap::default());
    /// Revive: ids of the rejected cache value being recomputed, each with the kind of insert
    /// that may take it (None = the computation's only insert).
    pub(crate) static REVIVE: RefCell<Vec<(Option<Kind>, u32)>> = const { RefCell::new(Vec::new()) };
}

fn local_get(id: u32) -> Option<Arc<Bdd>> {
    if let Some(bdd) = STEP.with(|s| {
        s.borrow()
            .iter()
            .rev()
            .find(|(i, _)| *i == id)
            .map(|(_, bdd)| Arc::clone(bdd))
    }) {
        return Some(bdd);
    }
    HELD.with(|h| h.borrow().get(&id).map(|(bdd, _)| Arc::clone(bdd)))
}

/// Takes the revive id for an insert of `kind`, if the current recomputation has one.
fn take_revive(kind: Kind) -> Option<u32> {
    REVIVE.with(|r| {
        let mut r = r.borrow_mut();
        let i = r
            .iter()
            .position(|&(k, _)| k.is_none() || k == Some(kind))?;
        Some(r.remove(i).1)
    })
}

fn step_push(id: u32, bdd: Arc<Bdd>) {
    STEP.with(|s| s.borrow_mut().push((id, bdd)));
}

/// Ids in a cached value whose bodies a cache hit must be able to reach.
pub trait CachedIds {
    /// Ephemeral mode: takes the body of every id into this thread's STEP list; false if any
    /// of them has been evicted (the hit is then treated as a miss).
    fn acquire_all(&self) -> bool;
    /// Revive: which inserts of the recomputation may take back which old id.
    fn revive_ids(&self) -> Vec<(Option<Kind>, u32)> {
        Vec::new()
    }
}

impl CachedIds for u32 {
    fn acquire_all(&self) -> bool {
        BddTable::acquire(*self)
    }
    fn revive_ids(&self) -> Vec<(Option<Kind>, u32)> {
        vec![(None, *self)]
    }
}

/// Only L2_CAL_HIT caches a pair: (hit, new used space).
impl CachedIds for (u32, u32) {
    fn acquire_all(&self) -> bool {
        BddTable::acquire(self.0) && BddTable::acquire(self.1)
    }
    fn revive_ids(&self) -> Vec<(Option<Kind>, u32)> {
        vec![(Some(Kind::Hit), self.0), (Some(Kind::Used), self.1)]
    }
}

impl CachedIds for Vec<u32> {
    fn acquire_all(&self) -> bool {
        self.iter().all(|&id| BddTable::acquire(id))
    }
}

impl CachedIds for (u32, Vec<u32>) {
    fn acquire_all(&self) -> bool {
        BddTable::acquire(self.0) && self.1.acquire_all()
    }
}

/// How to recompute a derived BDD from the ids of its operands.
#[derive(Clone, Copy)]
pub(crate) enum Recipe {
    And(u32, u32),
    Or(u32, u32),
    Not(u32),
    /// `a ∧ ¬b`, for hit spaces whose NOT result never got an id (NOT mode off).
    AndNot(u32, u32),
}

const RECIPE_ID_BITS: u32 = 31;
const RECIPE_ID_MASK: u64 = (1 << RECIPE_ID_BITS) - 1;

impl Recipe {
    /// Packs into one word for `WordSlots`: tag (1..=3) in the top bits, then two 31-bit ids.
    /// The tag space is full, so AndNot shares tag 3 with Not, whose second id is always 0
    /// (ids start at 1).
    fn pack(self) -> u64 {
        let (tag, a, b) = match self {
            Recipe::And(a, b) => (1, a, b),
            Recipe::Or(a, b) => (2, a, b),
            Recipe::Not(a) => (3, a, 0),
            Recipe::AndNot(a, b) => {
                debug_assert_ne!(b, 0, "AndNot needs a nonzero second id");
                (3, a, b)
            }
        };
        assert!(
            u64::from(a.max(b)) <= RECIPE_ID_MASK,
            "BDD id exceeds recipe packing"
        );
        (tag << (2 * RECIPE_ID_BITS)) | (u64::from(a) << RECIPE_ID_BITS) | u64::from(b)
    }

    fn unpack(word: u64) -> Self {
        let a = ((word >> RECIPE_ID_BITS) & RECIPE_ID_MASK) as u32;
        let b = (word & RECIPE_ID_MASK) as u32;
        match word >> (2 * RECIPE_ID_BITS) {
            1 => Recipe::And(a, b),
            2 => Recipe::Or(a, b),
            _ if b != 0 => Recipe::AndNot(a, b),
            _ => Recipe::Not(a),
        }
    }

    fn operands(&self) -> [Option<u32>; 2] {
        match *self {
            Recipe::And(a, b) | Recipe::Or(a, b) | Recipe::AndNot(a, b) => [Some(a), Some(b)],
            Recipe::Not(a) => [Some(a), None],
        }
    }
}

lazy_static! {
    /// Leaf BDDs (prefixes, all-space, false): no recipe, never evicted.
    static ref PINNED: PinnedSlots<Bdd> = PinnedSlots::new();
    /// Derived BDDs under the global bound.
    static ref RESIDENT: WeightedClock<u32, Arc<Bdd>> = WeightedClock::new();
    static ref RECIPES: WordSlots = WordSlots::new();
    /// Fingerprint -> id of evicted derived BDDs (rebuild mode with a memory cap only).
    static ref FP_TO_ID: DashMap<u128, u32, ahash::RandomState> =
        DashMap::with_capacity_and_hasher_and_shard_amount(0, ahash::RandomState::new(), 4096);
    /// Dedup index (shards well beyond the thread count so concurrent inserts rarely meet on
    /// one lock; ahash because SipHash over every node dominated insert cost). Keys share the
    /// Arc held by PINNED/RESIDENT; evicted BDDs are removed.
    static ref BDD_TO_NUM_MAP: DashMap<Arc<Bdd>, u32, ahash::RandomState> =
        DashMap::with_capacity_and_hasher_and_shard_amount(0, ahash::RandomState::new(), 4096);
    static ref BDD_TABLE_NEXT_ID: AtomicUsize = AtomicUsize::new(1);
}

static TABLE_BOUNDED: AtomicBool = AtomicBool::new(false);

pub struct BddTable;

impl BddTable {
    /// `capacity` bounds the number of resident derived BDDs (None = unbounded). A byte
    /// budget in [`TableConfig`] replaces it.
    pub fn configure(capacity: Option<usize>) {
        TABLE_BOUNDED.store(capacity.is_some() || memcap_on(), Ordering::SeqCst);
        let max_bytes = table_bytes();
        let max_entries = if max_bytes != 0 {
            0
        } else {
            capacity.unwrap_or(0)
        };
        RESIDENT.reset(max_entries, max_bytes);
        FP_TO_ID.clear();
    }

    /// Ids are handed to each thread in blocks so allocation does not hammer one shared counter.
    fn next_id() -> u32 {
        const BLOCK: usize = 256;
        thread_local! {
            static NEXT: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
        }
        NEXT.with(|next| {
            let (mut id, mut end) = next.get();
            if id == end {
                id = BDD_TABLE_NEXT_ID.fetch_add(BLOCK, Ordering::Relaxed);
                end = id + BLOCK;
            }
            next.set((id + 1, end));
            id.try_into().unwrap()
        })
    }

    /// Inserts a leaf BDD that stays resident for the whole encoding.
    pub fn insert_pinned(bdd: Bdd) -> u32 {
        if let Some(existing_id) = BDD_TO_NUM_MAP.get(&bdd) {
            return *existing_id;
        }
        let id = Self::next_id();
        let bdd = Arc::new(bdd);
        PINNED.insert(id, Arc::clone(&bdd));
        BDD_TO_NUM_MAP.insert(bdd, id);
        id
    }

    /// Whether `id` is the empty set. Every empty result dedups to the pinned false BDD (each
    /// device pins it before encoding, and pinned entries are never evicted), so this needs no
    /// body for derived ids.
    pub fn is_false_id(id: u32) -> bool {
        PINNED.get_with(id, |bdd| bdd.is_false()).unwrap_or(false)
    }

    /// Emptiness of a derived result: from the id under a memory cap (no rebuild), else read.
    pub fn is_empty(id: u32) -> bool {
        if memcap_on() {
            Self::is_false_id(id)
        } else {
            Self::with_bdd(id, |bdd| bdd.is_false()).unwrap()
        }
    }

    pub(crate) fn insert_derived(bdd: Bdd, recipe: Recipe, kind: Kind) -> u32 {
        if ephemeral() {
            return Self::insert_derived_ephemeral(bdd, kind);
        }
        if let Some(existing_id) = BDD_TO_NUM_MAP.get(&bdd) {
            return *existing_id;
        }
        if memcap_on() {
            return Self::insert_derived_capped(bdd, recipe);
        }
        let id = Self::next_id();
        if TABLE_BOUNDED.load(Ordering::Relaxed) {
            RECIPES.insert(id, recipe.pack());
        }
        Self::make_resident(id, Arc::new(bdd));
        id
    }

    /// Memory cap in rebuild mode: a BDD equal to an evicted one gets that id back (so cache
    /// keys stay valid), found through its fingerprint.
    fn insert_derived_capped(bdd: Bdd, recipe: Recipe) -> u32 {
        let fp = fingerprint(&bdd);
        let id = match FP_TO_ID.get(&fp).map(|id| *id) {
            Some(id) => id,
            None => {
                let id = Self::next_id();
                RECIPES.insert(id, recipe.pack());
                id
            }
        };
        Self::make_resident(id, Arc::new(bdd));
        id
    }

    /// Ephemeral mode: no recipe, no fingerprint; the computed body also goes into this
    /// thread's STEP list, so it stays reachable even if the table evicts it right away (or if
    /// the dedup index hands back an id that is evicted next).
    fn insert_derived_ephemeral(bdd: Bdd, kind: Kind) -> u32 {
        let existing = BDD_TO_NUM_MAP.get(&bdd).map(|id| *id);
        let bdd = Arc::new(bdd);
        let id = match existing {
            Some(id) => id,
            None => {
                let revived = if revive() { take_revive(kind) } else { None };
                let id = revived.unwrap_or_else(Self::next_id);
                Self::make_resident(id, Arc::clone(&bdd));
                id
            }
        };
        step_push(id, bdd);
        id
    }

    /// Ephemeral mode: makes the body of `id` reachable from this thread for the rest of the
    /// current rule. Always true when the mode is off.
    pub fn acquire(id: u32) -> bool {
        if !ephemeral() || PINNED.get_with(id, |_| ()).is_some() {
            return true;
        }
        if local_get(id).is_some() {
            return true;
        }
        match RESIDENT.get(&id) {
            Some(bdd) => {
                step_push(id, bdd);
                true
            }
            None => false,
        }
    }

    /// Ephemeral mode: the device state now points at `id` once more (pinned ids are never
    /// evicted and are not tracked).
    pub fn hold(id: u32) {
        if !ephemeral() || PINNED.get_with(id, |_| ()).is_some() {
            return;
        }
        HELD.with(|h| {
            let mut h = h.borrow_mut();
            if let Some(entry) = h.get_mut(&id) {
                entry.1 += 1;
                return;
            }
            let bdd = STEP
                .with(|s| {
                    s.borrow()
                        .iter()
                        .rev()
                        .find(|(i, _)| *i == id)
                        .map(|(_, b)| Arc::clone(b))
                })
                .or_else(|| RESIDENT.get(&id))
                .unwrap_or_else(|| {
                    panic!("ephemeral table: id {id} enters the device state without a body")
                });
            h.insert(id, (bdd, 1));
        });
    }

    /// Ephemeral mode: one state slot no longer points at `id`.
    pub fn release(id: u32) {
        if !ephemeral() {
            return;
        }
        HELD.with(|h| {
            let mut h = h.borrow_mut();
            if let Some(entry) = h.get_mut(&id) {
                entry.1 -= 1;
                if entry.1 == 0 {
                    h.remove(&id);
                }
            }
        });
    }

    /// Ephemeral mode: the current rule is done; its results not in the state go.
    pub fn end_step() {
        if ephemeral() {
            STEP.with(|s| s.borrow_mut().clear());
        }
    }

    fn make_resident(id: u32, bdd: Arc<Bdd>) {
        // Publish to the dedup index only after the BDD is resident: another thread may
        // resolve the id from the index and look it up immediately.
        for (evicted_id, evicted) in RESIDENT.put(id, Arc::clone(&bdd), entry_weight(&bdd)) {
            BDD_TO_NUM_MAP.remove_if(&*evicted, |_, owner| *owner == evicted_id);
            if memcap_on() && !ephemeral() {
                FP_TO_ID.insert(fingerprint(&evicted), evicted_id);
            }
        }
        BDD_TO_NUM_MAP.entry(bdd).or_insert(id);
    }

    /// The body of `id` if it is available without recomputing it.
    fn available(id: u32) -> Option<Arc<Bdd>> {
        if let Some(bdd) = PINNED.get_with(id, Arc::clone) {
            return Some(bdd);
        }
        RESIDENT.get(&id)
    }

    pub fn bdd(id: u32) -> Option<Arc<Bdd>> {
        Self::with_bdd(id, Arc::clone)
    }

    /// Marks `id` as recently used. With a memory cap on this never rebuilds an evicted BDD:
    /// a cache hit only needs the id, and the body is rebuilt if and when it is read.
    pub fn touch(id: u32) {
        if memcap_on() {
            let _ = PINNED
                .get_with(id, |_| ())
                .or_else(|| RESIDENT.get_with(&id, |_| ()));
            return;
        }
        Self::with_bdd(id, |_| ()).unwrap();
    }

    /// Reads the BDD of `id` in place, rebuilding it first if it was evicted.
    pub fn with_bdd<R>(id: u32, f: impl FnOnce(&Arc<Bdd>) -> R) -> Option<R> {
        let mut f = Some(f);
        let mut apply = |bdd: &Arc<Bdd>| f.take().unwrap()(bdd);
        let resident = match PINNED.get_with(id, &mut apply) {
            Some(r) => Some(r),
            None => RESIDENT.get_with(&id, &mut apply),
        };
        if resident.is_some() {
            return resident;
        }
        if ephemeral() {
            let bdd = local_get(id).unwrap_or_else(|| {
                panic!("ephemeral table: id {id} has no body (evicted, not held)")
            });
            return Some(apply(&bdd));
        }
        Self::rebuild(id).map(|bdd| apply(&bdd))
    }

    /// Recomputes an evicted BDD from its recipe, first rebuilding any evicted operands.
    /// Iterative because a device's used-space chain can be thousands of operations deep; an
    /// operand is dropped as soon as its last reader in this rebuild is computed, so a long
    /// chain holds only a couple of BDDs at a time.
    fn rebuild(target: u32) -> Option<Arc<Bdd>> {
        let mut built: FxHashMap<u32, Arc<Bdd>> = FxHashMap::default();
        let mut recipes: FxHashMap<u32, Recipe> = FxHashMap::default();
        let mut readers: FxHashMap<u32, u32> = FxHashMap::default();
        // Ids to compute, every operand before its readers.
        let mut order: Vec<u32> = Vec::new();
        let mut stack = vec![(target, false)];
        while let Some((id, expanded)) = stack.pop() {
            if expanded {
                order.push(id);
                continue;
            }
            if built.contains_key(&id) || recipes.contains_key(&id) {
                continue;
            }
            if let Some(bdd) = Self::available(id) {
                built.insert(id, bdd);
                continue;
            }
            let recipe = Recipe::unpack(RECIPES.get(id)?);
            recipes.insert(id, recipe);
            stack.push((id, true));
            for op in recipe.operands().into_iter().flatten() {
                *readers.entry(op).or_default() += 1;
                stack.push((op, false));
            }
        }

        for id in order {
            let recipe = recipes[&id];
            let bdd = Arc::new(match recipe {
                Recipe::And(a, b) => built[&a].and(&built[&b]),
                Recipe::Or(a, b) => built[&a].or(&built[&b]),
                Recipe::Not(a) => built[&a].not(),
                // Same computation as `LayerCache::and_not_bypass`, so the rebuilt BDD is
                // identical node for node and dedups to the same table entry.
                Recipe::AndNot(a, b) => built[&a].and(&built[&b].not()),
            });
            for op in recipe.operands().into_iter().flatten() {
                let left = readers.get_mut(&op).unwrap();
                *left -= 1;
                if *left == 0 {
                    built.remove(&op);
                }
            }
            Self::make_resident(id, Arc::clone(&bdd));
            built.insert(id, bdd);
        }
        built.remove(&target)
    }

    /// Start or end of one device's encoding: drops this thread's per-device bodies.
    pub fn clear_scratch() {
        if ephemeral() {
            STEP.with(|s| s.borrow_mut().clear());
            HELD.with(|h| h.borrow_mut().clear());
        }
    }

    /// One progress line: ids handed out, resident entries and their weight.
    pub fn progress() -> String {
        format!(
            "ids={} resident={}",
            BDD_TABLE_NEXT_ID.load(Ordering::Relaxed),
            RESIDENT.len()
        )
    }

    /// Frees the whole table once encoding is done (devices keep their own Arcs).
    pub fn release_post_encode() {
        // clear() keeps the hash-table buckets allocated; shrink to actually return them.
        BDD_TO_NUM_MAP.clear();
        BDD_TO_NUM_MAP.shrink_to_fit();
        FP_TO_ID.clear();
        FP_TO_ID.shrink_to_fit();
        RESIDENT.reset(0, 0);
        PINNED.clear();
        RECIPES.clear();
        purge_allocator();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn andnot_recipe_packs_apart_from_not() {
        assert!(matches!(
            Recipe::unpack(Recipe::Not(7).pack()),
            Recipe::Not(7)
        ));
        assert!(matches!(
            Recipe::unpack(Recipe::AndNot(7, 9).pack()),
            Recipe::AndNot(7, 9)
        ));
        assert!(matches!(
            Recipe::unpack(Recipe::And(7, 9).pack()),
            Recipe::And(7, 9)
        ));
        assert!(matches!(
            Recipe::unpack(Recipe::Or(7, 9).pack()),
            Recipe::Or(7, 9)
        ));
    }
}
