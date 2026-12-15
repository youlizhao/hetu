//! The three cache layers of NP-BDD, all keyed by table ids:
//! - L1: a whole rule (rule, used space, port predicates) -> (new used space, new predicates);
//! - L2: one rule step (prefix encoding, hit computation, port-predicate merge);
//! - L3: single BDD operations (AND, OR, NOT).
//!
//! Every call site goes through its adaptive gate (`gate`), which bypasses the cache while
//! its hit rate stays below break-even.

use crate::np_bdd::cache::clock::ShardedClock;
use crate::np_bdd::gate::{self, Cost, Gate, Use};
use crate::np_bdd::table::{ephemeral, memcap_on, revive, BddTable, CachedIds, Kind, Recipe, REVIVE};
use crate::model::metrics::purge_allocator;
use crate::model::rule::Rule;
use crate::model::space;
use lazy_static::lazy_static;
use std::hash::Hash;
use std::time::Instant;

fn elapsed_ns(start: Instant) -> u64 {
    start.elapsed().as_nanos() as u64
}

/// L1 key: (rule `ip/len`, used space, port predicates); value: (new used space, new port
/// predicates).
type L1Key = (String, u32, Vec<u32>);
type L1Value = (u32, Vec<u32>);

lazy_static! {
    static ref L1_COMPLETE_RULE_CACHE: ShardedClock<L1Key, L1Value> = ShardedClock::new();
    static ref L2_ENCODE_RULE_CACHE: ShardedClock<(String, usize), u32> = ShardedClock::new();
    static ref L2_CAL_HIT_CACHE: ShardedClock<(u32, u32), (u32, u32)> = ShardedClock::new();
    static ref L2_MERGE_PORT_SPACE_CACHE: ShardedClock<(u32, Vec<u32>), Vec<u32>> =
        ShardedClock::new();
    static ref L3_AND_CACHE: ShardedClock<(u32, u32), u32> = ShardedClock::new();
    static ref L3_OR_CACHE: ShardedClock<(u32, u32), u32> = ShardedClock::new();
    static ref L3_NOT_CACHE: ShardedClock<u32, u32> = ShardedClock::new();
}

const L2_ENCODE: usize = 1;
const L2_HIT: usize = 2;
const L2_MERGE: usize = 3;
const L3_AND_RELEVANCE: usize = 4;
const L3_AND: usize = 5;
const L3_OR: usize = 6;
const L3_NOT: usize = 7;

/// Cache call sites, in gate order. L3_AND_RELEVANCE shares L3_AND_CACHE but only serves the
/// all_space ∧ prefix relevance checks.
pub const CACHE_NAMES: [&str; 8] = [
    "L1_COMPLETE_RULE",
    "L2_ENCODE_RULE",
    "L2_CAL_HIT",
    "L2_MERGE_PORT_SPACE",
    "L3_AND_RELEVANCE",
    "L3_AND",
    "L3_OR",
    "L3_NOT",
];

/// Capacity of each bounded structure, as a fraction of R = total number of forwarding rules.
#[derive(Clone, Copy, Debug)]
pub struct CacheBounds {
    pub global: f64,
    pub l1: f64,
    pub l2_encode: f64,
    pub l2_cal_hit: f64,
    pub l2_merge: f64,
    pub l3_and: f64,
    pub l3_or: f64,
    pub l3_not: f64,
}

pub const DEFAULT_BOUNDS: CacheBounds = CacheBounds {
    global: 0.10,
    l1: 0.02,
    l2_encode: 0.005,
    l2_cal_hit: 0.01,
    l2_merge: 0.005,
    l3_and: 0.02,
    l3_or: 0.03,
    l3_not: 0.005,
};

/// Sizes the global table and every cache for `total_rules` (None = unbounded) and resets
/// them and the gates. Returns (name, capacity in entries).
pub fn configure_bounds(
    total_rules: usize,
    bounds: Option<&CacheBounds>,
) -> Vec<(&'static str, Option<usize>)> {
    let cap =
        |fraction: f64| bounds.map(|_| ((fraction * total_rules as f64).ceil() as usize).max(1));
    let b = *bounds.unwrap_or(&DEFAULT_BOUNDS);
    let caps = vec![
        ("GLOBAL_TABLE", cap(b.global)),
        ("L1_COMPLETE_RULE", cap(b.l1)),
        ("L2_ENCODE_RULE", cap(b.l2_encode)),
        ("L2_CAL_HIT", cap(b.l2_cal_hit)),
        ("L2_MERGE_PORT_SPACE", cap(b.l2_merge)),
        ("L3_AND", cap(b.l3_and)),
        ("L3_OR", cap(b.l3_or)),
        ("L3_NOT", cap(b.l3_not)),
    ];
    let entries = |i: usize| caps[i].1.unwrap_or(0);
    BddTable::configure(caps[0].1);
    L1_COMPLETE_RULE_CACHE.reset(entries(1));
    L2_ENCODE_RULE_CACHE.reset(entries(2));
    L2_CAL_HIT_CACHE.reset(entries(3));
    L2_MERGE_PORT_SPACE_CACHE.reset(entries(4));
    L3_AND_CACHE.reset(entries(5));
    L3_OR_CACHE.reset(entries(6));
    L3_NOT_CACHE.reset(entries(7));
    gate::reset(LayerCache::clear_gated_cache);
    caps
}

thread_local! {
    /// Start of this thread's last L1 miss, when that miss is timed for the L1 gate.
    static L1_MISS_START: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

pub struct LayerCache;

impl LayerCache {
    pub fn l3_and(a_id: u32, b_id: u32) -> u32 {
        Self::l3_and_lookup(a_id, b_id, L3_AND).0
    }

    /// One cache access under its call site's gate: look up unless the gate bypasses the
    /// cache, `compute` on a miss (or bypass), then put. `on_hit` turns a cached value into the
    /// caller's extra result; `compute` is told whether this call is timed for the gate.
    fn gated<K: Hash + Eq, V: Clone + CachedIds, X>(
        cache: &ShardedClock<K, V>,
        counter: usize,
        key: K,
        on_hit: impl FnOnce(&V) -> X,
        compute: impl FnOnce(bool) -> (V, X),
    ) -> (V, X) {
        let gate = gate::ALL[counter];
        let mode = gate::decide(gate, || cache.hash_key(&key));
        let timed = gate::sample();
        let mut stale: Option<V> = None;
        if mode.cached() {
            let t = timed.then(Instant::now);
            let mut cached = cache.get(&key);
            // Ephemeral table: a hit whose result id was evicted is a miss (the relevance AND
            // only needs emptiness, which the id still tells).
            if ephemeral()
                && counter != L3_AND_RELEVANCE
                && cached.as_ref().is_some_and(|v| !v.acquire_all())
            {
                stale = cached.take();
            }
            gate::record(gate, mode, cached.is_some());
            if let Some(t) = t {
                gate::add_cost(gate, Cost::Lookup, elapsed_ns(t));
            }
            if let Some(value) = cached {
                let t = timed.then(Instant::now);
                let extra = on_hit(&value);
                if let Some(t) = t {
                    gate::add_cost(gate, Cost::Hit, elapsed_ns(t));
                }
                return (value, extra);
            }
        } else {
            gate::record(gate, mode, false);
        }
        let t = timed.then(Instant::now);
        // Revive: the recomputation may take back the rejected value's ids; inner caches set
        // their own and restore these afterwards.
        let outer = (revive() && stale.is_some()).then(|| {
            let ids = stale.as_ref().unwrap().revive_ids();
            REVIVE.with(|r| std::mem::replace(&mut *r.borrow_mut(), ids))
        });
        let (value, extra) = compute(timed);
        if let Some(outer) = outer {
            REVIVE.with(|r| *r.borrow_mut() = outer);
        }
        if let Some(t) = t {
            gate::add_cost(gate, Cost::Compute, elapsed_ns(t));
        }
        if mode.cached() {
            let t = timed.then(Instant::now);
            cache.put(key, value.clone());
            if let Some(t) = t {
                gate::add_cost(gate, Cost::Put, elapsed_ns(t));
            }
        }
        (value, extra)
    }

    /// Returns (result id, result is false).
    fn l3_and_lookup(a_id: u32, b_id: u32, counter: usize) -> (u32, bool) {
        Self::gated(
            &L3_AND_CACHE,
            counter,
            (a_id, b_id),
            |&id| {
                if memcap_on() {
                    BddTable::touch(id);
                    BddTable::is_false_id(id)
                } else {
                    BddTable::with_bdd(id, |bdd| bdd.is_false()).unwrap()
                }
            },
            |_| {
                let a = BddTable::bdd(a_id).unwrap();
                let b = BddTable::bdd(b_id).unwrap();
                let result = a.and(&b);
                let is_false = result.is_false();
                let kind = if counter == L3_AND_RELEVANCE {
                    Kind::Relevance
                } else {
                    Kind::Hit
                };
                (
                    BddTable::insert_derived(result, Recipe::And(a_id, b_id), kind),
                    is_false,
                )
            },
        )
    }

    pub fn l3_or(a_id: u32, b_id: u32, kind: Kind) -> u32 {
        Self::gated(
            &L3_OR_CACHE,
            L3_OR,
            (a_id, b_id),
            |&id| BddTable::touch(id),
            |_| {
                let a = BddTable::bdd(a_id).unwrap();
                let b = BddTable::bdd(b_id).unwrap();
                (
                    BddTable::insert_derived(a.or(&b), Recipe::Or(a_id, b_id), kind),
                    (),
                )
            },
        )
        .0
    }

    /// NOT with the NOT mode on: the result gets an id in the global table and is cached.
    pub fn l3_not(id: u32) -> u32 {
        Self::gated(
            &L3_NOT_CACHE,
            L3_NOT,
            id,
            |&not_id| BddTable::touch(not_id),
            |timed| {
                // The NOT alone is what this call would cost with the NOT mode off.
                let t = timed.then(Instant::now);
                let not = BddTable::with_bdd(id, |bdd| bdd.not()).unwrap();
                if let Some(t) = t {
                    gate::add_cost(Gate::NotMode, Cost::Off, elapsed_ns(t));
                }
                (
                    BddTable::insert_derived(not, Recipe::Not(id), Kind::Not),
                    (),
                )
            },
        )
        .0
    }

    /// Prefix BDDs are pinned in the global table, which also dedups them by content.
    pub fn l2_encode_rule(ip: &str, prefix_len: usize) -> u32 {
        Self::gated(
            &L2_ENCODE_RULE_CACHE,
            L2_ENCODE,
            (ip.to_string(), prefix_len),
            |&id| BddTable::touch(id),
            |_| (BddTable::insert_pinned(space::prefix(ip, prefix_len)), ()),
        )
        .0
    }

    /// (hit, new used space) of a rule with prefix `prefix_bdd_id` on top of `used_space_id`.
    pub fn l2_cal_hit(prefix_bdd_id: u32, used_space_id: u32) -> (u32, u32) {
        Self::gated(
            &L2_CAL_HIT_CACHE,
            L2_HIT,
            (prefix_bdd_id, used_space_id),
            |&(hit_id, new_used_space_id)| {
                BddTable::touch(hit_id);
                BddTable::touch(new_used_space_id);
            },
            |_| {
                let hit_id = Self::hit_space(prefix_bdd_id, used_space_id);
                let new_used_space_id = Self::l3_or(used_space_id, hit_id, Kind::Used);
                ((hit_id, new_used_space_id), ())
            },
        )
        .0
    }

    /// hit = prefix ∧ ¬used. With the NOT mode on, ¬used gets an id (cached in L3_NOT) and the
    /// AND is cached under it; with it off, see `and_not_bypass`.
    fn hit_space(prefix_bdd_id: u32, used_space_id: u32) -> u32 {
        let not_mode = gate::decide(Gate::NotMode, || L3_NOT_CACHE.hash_key(&used_space_id));
        if not_mode == Use::Bypass {
            gate::record(Gate::NotMode, Use::Bypass, false);
            return Self::and_not_bypass(prefix_bdd_id, used_space_id);
        }
        let not_used_space_id = Self::l3_not(used_space_id);
        Self::l3_and(prefix_bdd_id, not_used_space_id)
    }

    /// Marks L3_AND keys whose second id is a used space rather than a NOT result. Ids stay
    /// below 2^31 (`Recipe::pack` asserts it), so the top bit is free.
    const ANDNOT_TAG: u32 = 1 << 31;

    /// NOT mode off: ¬used is a temporary BDD that never gets an id or a table entry. The AND
    /// is cached in L3_AND under (prefix, used | ANDNOT_TAG), so a hit skips the NOT as well.
    fn and_not_bypass(prefix_bdd_id: u32, used_space_id: u32) -> u32 {
        debug_assert_eq!(
            used_space_id & Self::ANDNOT_TAG,
            0,
            "BDD id uses the tag bit"
        );
        Self::gated(
            &L3_AND_CACHE,
            L3_AND,
            (prefix_bdd_id, used_space_id | Self::ANDNOT_TAG),
            |&hit_id| BddTable::touch(hit_id),
            |timed| {
                let t = timed.then(Instant::now);
                let not_used = BddTable::with_bdd(used_space_id, |bdd| bdd.not()).unwrap();
                if let Some(t) = t {
                    gate::add_cost(Gate::NotMode, Cost::Off, elapsed_ns(t));
                }
                let hit =
                    BddTable::with_bdd(prefix_bdd_id, |prefix| prefix.and(&not_used)).unwrap();
                drop(not_used);
                let hit_id = BddTable::insert_derived(
                    hit,
                    Recipe::AndNot(prefix_bdd_id, used_space_id),
                    Kind::Hit,
                );
                (hit_id, ())
            },
        )
        .0
    }

    /// New port predicates: each old predicate ∨ hit.
    pub fn l2_merge_port_space(hit_id: u32, old_port_space_ids: &[u32]) -> Vec<u32> {
        Self::gated(
            &L2_MERGE_PORT_SPACE_CACHE,
            L2_MERGE,
            (hit_id, old_port_space_ids.to_vec()),
            |ids: &Vec<u32>| {
                for &id in ids {
                    BddTable::touch(id);
                }
            },
            |_| {
                let ids = old_port_space_ids
                    .iter()
                    .map(|&old_port_id| Self::l3_or(old_port_id, hit_id, Kind::Port))
                    .collect();
                (ids, ())
            },
        )
        .0
    }

    fn l1_key(rule: &Rule, used_space_id: u32, port_space_ids: &[u32]) -> L1Key {
        (rule.name(), used_space_id, port_space_ids.to_vec())
    }

    /// Looks up a whole rule step. On a miss the caller computes it and then calls
    /// [`LayerCache::l1_cache_result`].
    pub fn l1_complete_rule(
        rule: &Rule,
        used_space_id: u32,
        port_space_ids: &[u32],
    ) -> Option<(u32, Vec<u32>)> {
        let key = Self::l1_key(rule, used_space_id, port_space_ids);
        let mode = gate::decide(Gate::L1, || L1_COMPLETE_RULE_CACHE.hash_key(&key));
        let timed = gate::sample();
        let cached = if mode.cached() {
            let t = timed.then(Instant::now);
            let mut cached = L1_COMPLETE_RULE_CACHE.get(&key);
            if ephemeral() && cached.as_ref().is_some_and(|v| !v.acquire_all()) {
                cached = None;
            }
            gate::record(Gate::L1, mode, cached.is_some());
            if let Some(t) = t {
                gate::add_cost(Gate::L1, Cost::Lookup, elapsed_ns(t));
            }
            cached
        } else {
            gate::record(Gate::L1, mode, false);
            None
        };
        if let Some((new_used_space_id, new_port_space_ids)) = &cached {
            let t = timed.then(Instant::now);
            BddTable::touch(*new_used_space_id);
            for &id in new_port_space_ids {
                BddTable::touch(id);
            }
            if let Some(t) = t {
                gate::add_cost(Gate::L1, Cost::Hit, elapsed_ns(t));
            }
        }
        // A timed miss is measured until `l1_cache_result`; rules that stop earlier (irrelevant
        // or empty hit space) never get there and their sample is dropped.
        L1_MISS_START.with(|s| s.set((timed && cached.is_none()).then(Instant::now)));
        cached
    }

    pub fn l1_cache_result(
        rule: &Rule,
        used_space_id: u32,
        port_space_ids: &[u32],
        new_used_space_id: u32,
        new_port_space_ids: &[u32],
    ) {
        let miss_start = L1_MISS_START.with(|s| s.take());
        if let Some(t) = miss_start {
            gate::add_cost(Gate::L1, Cost::Compute, elapsed_ns(t));
        }
        let key = Self::l1_key(rule, used_space_id, port_space_ids);
        if gate::decide(Gate::L1, || L1_COMPLETE_RULE_CACHE.hash_key(&key)).cached() {
            let t = miss_start.map(|_| Instant::now());
            let value = (new_used_space_id, new_port_space_ids.to_vec());
            L1_COMPLETE_RULE_CACHE.put(key, value);
            if let Some(t) = t {
                gate::add_cost(Gate::L1, Cost::Put, elapsed_ns(t));
            }
        }
    }

    /// Called when a gate switches off: its entries are no longer read, so free them.
    /// L3_AND_CACHE is shared by two gates and is left alone.
    pub fn clear_gated_cache(g: Gate) {
        match g {
            Gate::L1 => L1_COMPLETE_RULE_CACHE.clear(),
            Gate::L2Encode => L2_ENCODE_RULE_CACHE.clear(),
            Gate::L2CalHit => L2_CAL_HIT_CACHE.clear(),
            Gate::L2Merge => L2_MERGE_PORT_SPACE_CACHE.clear(),
            Gate::L3Or => L3_OR_CACHE.clear(),
            Gate::NotMode => L3_NOT_CACHE.clear(),
            Gate::L3AndRelevance | Gate::L3And => {}
        }
    }

    /// Whether a prefix overlaps the destination space at all.
    pub fn cached_relevance(all_space_id: u32, bdd_match_id: u32) -> bool {
        let (_, is_false) = Self::l3_and_lookup(all_space_id, bdd_match_id, L3_AND_RELEVANCE);
        !is_false
    }

    /// Frees every cache once encoding is done.
    pub fn release_post_encode() {
        L1_COMPLETE_RULE_CACHE.reset(0);
        L2_ENCODE_RULE_CACHE.reset(0);
        L2_CAL_HIT_CACHE.reset(0);
        L2_MERGE_PORT_SPACE_CACHE.reset(0);
        L3_AND_CACHE.reset(0);
        L3_OR_CACHE.reset(0);
        L3_NOT_CACHE.reset(0);
        purge_allocator();
    }
}
