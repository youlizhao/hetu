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
    referenced: AtomicBool,
}

struct Shard<K, V> {
    /// Slot indices keyed by the slot's key hash, so each key is stored once (in its slot).
    index: HashTable<u32>,
    slots: Vec<Slot<K, V>>,
    hand: usize,
    /// 0 = unbounded.
    capacity: usize,
}

impl<K, V> Shard<K, V> {
    fn new(capacity: usize) -> Self {
        Shard {
            index: HashTable::new(),
            slots: Vec::new(),
            hand: 0,
            capacity,
        }
    }
}

/// Thread-safe bounded cache with CLOCK (second-chance) eviction. A hit only takes the
/// shard's read lock and sets the slot's reference bit (no write at all if already set),
/// so threads reading the same hot keys do not serialize the way LRU promotion does.
pub struct ShardedClock<K, V> {
    shards: Vec<RwLock<Shard<K, V>>>,
    router: RandomState,
}

impl<K: Hash + Eq, V: Clone> Default for ShardedClock<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Hash + Eq, V: Clone> ShardedClock<K, V> {
    pub fn new() -> Self {
        ShardedClock {
            shards: (0..SHARDS).map(|_| RwLock::new(Shard::new(0))).collect(),
            router: RandomState::with_seeds(0x9e37, 0x79b9, 0x7f4a, 0x7c15),
        }
    }

    /// Drops all entries and sets the total capacity (0 = unbounded).
    pub fn reset(&self, capacity: usize) {
        let per_shard = if capacity == 0 {
            0
        } else {
            capacity.div_ceil(SHARDS)
        };
        for shard in &self.shards {
            *shard.write().unwrap() = Shard::new(per_shard);
        }
    }

    /// Drops all entries but keeps each shard's capacity.
    pub fn clear(&self) {
        for shard in &self.shards {
            let mut shard = shard.write().unwrap();
            *shard = Shard::new(shard.capacity);
        }
    }

    fn hash(&self, key: &K) -> u64 {
        self.router.hash_one(key)
    }

    /// The hash this cache routes `key` by; cache gates pick probe keys from it.
    pub fn hash_key(&self, key: &K) -> u64 {
        self.hash(key)
    }

    fn shard(&self, hash: u64) -> &RwLock<Shard<K, V>> {
        // The table indexes with the low hash bits, so route shards with high ones.
        &self.shards[(hash >> 40) as usize % SHARDS]
    }

    pub fn get(&self, key: &K) -> Option<V> {
        self.get_with(key, V::clone)
    }

    /// Applies `f` to the cached value under the read lock, sparing callers a clone (for
    /// `Arc` values a clone is a refcount write on a line every reader of a hot key shares).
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

    /// Inserts the entry; returns the entry evicted to make room, if any.
    pub fn put(&self, key: K, value: V) -> Option<(K, V)> {
        let hash = self.hash(&key);
        let mut guard = self.shard(hash).write().unwrap();
        let Shard {
            index,
            slots,
            hand,
            capacity,
        } = &mut *guard;
        let rehash = |slots: &Vec<Slot<K, V>>, i: u32| self.hash(&slots[i as usize].key);

        if let Some(&i) = index.find(hash, |&i| slots[i as usize].key == key) {
            let slot = &mut slots[i as usize];
            slot.value = value;
            *slot.referenced.get_mut() = true;
            return None;
        }

        let new_slot = Slot {
            key,
            value,
            referenced: AtomicBool::new(false),
        };
        if *capacity == 0 || slots.len() < *capacity {
            let i = slots.len() as u32;
            slots.push(new_slot);
            index.insert_unique(hash, i, |&j| rehash(slots, j));
            return None;
        }

        // Second chance: clear set bits until an unreferenced victim comes up.
        while std::mem::replace(slots[*hand].referenced.get_mut(), false) {
            *hand = (*hand + 1) % slots.len();
        }
        let victim = *hand as u32;
        let victim_hash = rehash(slots, victim);
        if let Ok(entry) = index.find_entry(victim_hash, |&j| j == victim) {
            entry.remove();
        }
        let evicted = std::mem::replace(&mut slots[victim as usize], new_slot);
        index.insert_unique(hash, victim, |&j| rehash(slots, j));
        *hand = (*hand + 1) % slots.len();
        Some((evicted.key, evicted.value))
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
