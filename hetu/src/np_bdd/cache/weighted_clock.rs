use ahash::RandomState;
use hashbrown::HashTable;
use std::hash::Hash;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::RwLock;

const SHARDS: usize = 256;

struct Slot<K, V> {
    key: K,
    value: V,
    weight: usize,
    referenced: AtomicBool,
}

struct Shard<K, V> {
    /// Slot indices keyed by the slot's key hash, so each key is stored once (in its slot).
    index: HashTable<u32>,
    slots: Vec<Slot<K, V>>,
    hand: usize,
    /// 0 = unbounded.
    max_entries: usize,
    /// 0 = unbounded.
    max_bytes: usize,
    bytes: usize,
}

impl<K, V> Shard<K, V> {
    fn new(max_entries: usize, max_bytes: usize) -> Self {
        Shard {
            index: HashTable::new(),
            slots: Vec::new(),
            hand: 0,
            max_entries,
            max_bytes,
            bytes: 0,
        }
    }

    fn full(&self, incoming: usize) -> bool {
        (self.max_entries != 0 && self.slots.len() >= self.max_entries)
            || (self.max_bytes != 0 && self.bytes + incoming > self.max_bytes)
    }
}

/// `ShardedClock` whose entries carry a weight (bytes), bounded by entry count and/or total
/// weight. One insert may evict several entries; an entry heavier than a whole shard's budget
/// is still admitted, after the shard has been emptied.
pub struct WeightedClock<K, V> {
    shards: Vec<RwLock<Shard<K, V>>>,
    router: RandomState,
}

/// Removes slot `victim` by swapping the last slot into its place, keeping `index` in step.
fn remove_slot<K: Hash, V>(
    index: &mut HashTable<u32>,
    slots: &mut Vec<Slot<K, V>>,
    bytes: &mut usize,
    victim: usize,
    router: &RandomState,
) -> (K, V) {
    let victim_hash = router.hash_one(&slots[victim].key);
    if let Ok(entry) = index.find_entry(victim_hash, |&j| j as usize == victim) {
        entry.remove();
    }
    let last = slots.len() - 1;
    if victim != last {
        let last_hash = router.hash_one(&slots[last].key);
        if let Some(j) = index.find_mut(last_hash, |&j| j as usize == last) {
            *j = victim as u32;
        }
    }
    let slot = slots.swap_remove(victim);
    *bytes -= slot.weight;
    (slot.key, slot.value)
}

impl<K: Hash + Eq, V: Clone> Default for WeightedClock<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Hash + Eq, V: Clone> WeightedClock<K, V> {
    pub fn new() -> Self {
        WeightedClock {
            shards: (0..SHARDS).map(|_| RwLock::new(Shard::new(0, 0))).collect(),
            router: RandomState::with_seeds(0x9e37, 0x79b9, 0x7f4a, 0x7c15),
        }
    }

    /// Drops all entries and sets the total bounds (0 = unbounded).
    pub fn reset(&self, max_entries: usize, max_bytes: usize) {
        let per_shard = |total: usize| {
            if total == 0 {
                0
            } else {
                total.div_ceil(SHARDS)
            }
        };
        for shard in &self.shards {
            *shard.write().unwrap() = Shard::new(per_shard(max_entries), per_shard(max_bytes));
        }
    }

    fn hash(&self, key: &K) -> u64 {
        self.router.hash_one(key)
    }

    fn shard(&self, hash: u64) -> &RwLock<Shard<K, V>> {
        // The table indexes with the low hash bits, so route shards with high ones.
        &self.shards[(hash >> 40) as usize % SHARDS]
    }

    pub fn get(&self, key: &K) -> Option<V> {
        self.get_with(key, V::clone)
    }

    /// Applies `f` to the cached value under the read lock and sets its reference bit.
    pub fn get_with<R>(&self, key: &K, f: impl FnOnce(&V) -> R) -> Option<R> {
        let hash = self.hash(key);
        let shard = self.shard(hash).read().unwrap();
        let &i = shard
            .index
            .find(hash, |&i| shard.slots[i as usize].key == *key)?;
        let slot = &shard.slots[i as usize];
        if !slot.referenced.load(Ordering::Relaxed) {
            slot.referenced.store(true, Ordering::Relaxed);
        }
        Some(f(&slot.value))
    }

    /// Inserts the entry; returns the entries evicted to make room.
    pub fn put(&self, key: K, value: V, weight: usize) -> Vec<(K, V)> {
        let hash = self.hash(&key);
        let mut guard = self.shard(hash).write().unwrap();
        let shard = &mut *guard;

        if let Some(&i) = shard
            .index
            .find(hash, |&i| shard.slots[i as usize].key == key)
        {
            let slot = &mut shard.slots[i as usize];
            shard.bytes = shard.bytes - slot.weight + weight;
            slot.value = value;
            slot.weight = weight;
            *slot.referenced.get_mut() = true;
            return Vec::new();
        }

        let mut evicted = Vec::new();
        while !shard.slots.is_empty() && shard.full(weight) {
            if shard.hand >= shard.slots.len() {
                shard.hand = 0;
            }
            // Second chance: clear set bits until an unreferenced victim comes up.
            while std::mem::replace(shard.slots[shard.hand].referenced.get_mut(), false) {
                shard.hand = (shard.hand + 1) % shard.slots.len();
            }
            let Shard {
                index,
                slots,
                bytes,
                hand,
                ..
            } = &mut *shard;
            // The hand stays put: the slot swapped into the victim's place is unexamined.
            evicted.push(remove_slot(index, slots, bytes, *hand, &self.router));
        }

        let Shard {
            index,
            slots,
            bytes,
            ..
        } = &mut *shard;
        let i = slots.len() as u32;
        *bytes += weight;
        slots.push(Slot {
            key,
            value,
            weight,
            referenced: AtomicBool::new(false),
        });
        let router = &self.router;
        index.insert_unique(hash, i, |&j| router.hash_one(&slots[j as usize].key));
        evicted
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn len(&self) -> usize {
        self.shards
            .iter()
            .map(|s| s.read().unwrap().slots.len())
            .sum()
    }

    /// Sum of the weights of the resident entries.
    pub fn weight(&self) -> usize {
        self.shards.iter().map(|s| s.read().unwrap().bytes).sum()
    }

    pub fn for_each(&self, mut f: impl FnMut(&K, &V)) {
        for s in &self.shards {
            let shard = s.read().unwrap();
            for slot in &shard.slots {
                f(&slot.key, &slot.value);
            }
        }
    }

    /// Approximate resident bytes: slot plus index bucket per entry, plus `heap` bytes owned by
    /// each entry.
    pub fn bytes(&self, heap: impl Fn(&K, &V) -> usize) -> usize {
        self.shards
            .iter()
            .map(|s| {
                let shard = s.read().unwrap();
                shard.slots.capacity() * size_of::<Slot<K, V>>()
                    + shard.index.capacity() * (size_of::<u32>() + 1)
                    + shard
                        .slots
                        .iter()
                        .map(|slot| heap(&slot.key, &slot.value))
                        .sum::<usize>()
            })
            .sum()
    }
}
