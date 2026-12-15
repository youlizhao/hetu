use std::ptr;
use std::sync::atomic::{AtomicPtr, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

const SEGMENT_BITS: u32 = 16;
const SEGMENT_LEN: usize = 1 << SEGMENT_BITS;
const SEGMENTS: usize = 1 << (32 - SEGMENT_BITS);

type Segment<T> = [AtomicPtr<T>; SEGMENT_LEN];

/// Insert-only map from dense u32 ids to `Arc<T>`, indexed directly by id. A read is two
/// atomic loads: no lock word or refcount is written, so entries read by every thread (the
/// false BDD, all-space, hot prefixes) stay shared in all caches instead of bouncing.
///
/// Entries live until `clear`, which needs exclusive use (no concurrent readers).
pub struct PinnedSlots<T> {
    segments: Box<[AtomicPtr<Segment<T>>]>,
    len: AtomicUsize,
}

unsafe impl<T: Send + Sync> Send for PinnedSlots<T> {}
unsafe impl<T: Send + Sync> Sync for PinnedSlots<T> {}

impl<T> Default for PinnedSlots<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> PinnedSlots<T> {
    pub fn new() -> Self {
        PinnedSlots {
            segments: (0..SEGMENTS)
                .map(|_| AtomicPtr::new(ptr::null_mut()))
                .collect(),
            len: AtomicUsize::new(0),
        }
    }

    fn slot(&self, id: u32) -> Option<&AtomicPtr<T>> {
        let segment = self.segments[(id >> SEGMENT_BITS) as usize].load(Ordering::Acquire);
        let segment = unsafe { segment.as_ref()? };
        Some(&segment[id as usize & (SEGMENT_LEN - 1)])
    }

    fn slot_or_alloc(&self, id: u32) -> &AtomicPtr<T> {
        let top = &self.segments[(id >> SEGMENT_BITS) as usize];
        if top.load(Ordering::Acquire).is_null() {
            let fresh: Box<Segment<T>> = (0..SEGMENT_LEN)
                .map(|_| AtomicPtr::new(ptr::null_mut()))
                .collect::<Vec<_>>()
                .into_boxed_slice()
                .try_into()
                .unwrap_or_else(|_| unreachable!());
            let fresh = Box::into_raw(fresh);
            if top
                .compare_exchange(ptr::null_mut(), fresh, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                drop(unsafe { Box::from_raw(fresh) });
            }
        }
        self.slot(id).unwrap()
    }

    /// Each id is inserted at most once.
    pub fn insert(&self, id: u32, value: Arc<T>) {
        let old = self
            .slot_or_alloc(id)
            .swap(Arc::into_raw(value) as *mut T, Ordering::Release);
        debug_assert!(old.is_null(), "pinned id {id} inserted twice");
        self.len.fetch_add(1, Ordering::Relaxed);
    }

    pub fn get_with<R>(&self, id: u32, f: impl FnOnce(&Arc<T>) -> R) -> Option<R> {
        let raw = self.slot(id)?.load(Ordering::Acquire);
        if raw.is_null() {
            return None;
        }
        // Borrow the stored strong reference without touching its count.
        let arc = std::mem::ManuallyDrop::new(unsafe { Arc::from_raw(raw) });
        Some(f(&arc))
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn len(&self) -> usize {
        self.len.load(Ordering::Relaxed)
    }

    pub fn for_each(&self, mut f: impl FnMut(&Arc<T>)) {
        for top in self.segments.iter() {
            let Some(segment) = (unsafe { top.load(Ordering::Acquire).as_ref() }) else {
                continue;
            };
            for slot in segment.iter() {
                let raw = slot.load(Ordering::Acquire);
                if !raw.is_null() {
                    f(&std::mem::ManuallyDrop::new(unsafe { Arc::from_raw(raw) }));
                }
            }
        }
    }

    /// Bytes of the allocated segments (the top-level index is fixed overhead).
    pub fn slot_bytes(&self) -> usize {
        let allocated = self
            .segments
            .iter()
            .filter(|top| !top.load(Ordering::Relaxed).is_null())
            .count();
        allocated * std::mem::size_of::<Segment<T>>()
    }

    pub fn clear(&self) {
        for top in self.segments.iter() {
            let segment = top.swap(ptr::null_mut(), Ordering::AcqRel);
            if segment.is_null() {
                continue;
            }
            let segment = unsafe { Box::from_raw(segment) };
            for slot in segment.iter() {
                let raw = slot.load(Ordering::Relaxed);
                if !raw.is_null() {
                    drop(unsafe { Arc::from_raw(raw) });
                }
            }
        }
        self.len.store(0, Ordering::Relaxed);
    }
}

impl<T> Drop for PinnedSlots<T> {
    fn drop(&mut self) {
        self.clear();
    }
}

type WordSegment = [AtomicU64; SEGMENT_LEN];

/// Insert-only map from dense u32 ids to non-zero u64 words, same layout as `PinnedSlots`.
pub struct WordSlots {
    segments: Box<[AtomicPtr<WordSegment>]>,
    len: AtomicUsize,
}

impl Default for WordSlots {
    fn default() -> Self {
        Self::new()
    }
}

impl WordSlots {
    pub fn new() -> Self {
        WordSlots {
            segments: (0..SEGMENTS)
                .map(|_| AtomicPtr::new(ptr::null_mut()))
                .collect(),
            len: AtomicUsize::new(0),
        }
    }

    fn slot(&self, id: u32) -> Option<&AtomicU64> {
        let segment = self.segments[(id >> SEGMENT_BITS) as usize].load(Ordering::Acquire);
        let segment = unsafe { segment.as_ref()? };
        Some(&segment[id as usize & (SEGMENT_LEN - 1)])
    }

    pub fn insert(&self, id: u32, word: u64) {
        debug_assert_ne!(word, 0);
        let top = &self.segments[(id >> SEGMENT_BITS) as usize];
        if top.load(Ordering::Acquire).is_null() {
            let fresh: Box<WordSegment> = (0..SEGMENT_LEN)
                .map(|_| AtomicU64::new(0))
                .collect::<Vec<_>>()
                .into_boxed_slice()
                .try_into()
                .unwrap_or_else(|_| unreachable!());
            let fresh = Box::into_raw(fresh);
            if top
                .compare_exchange(ptr::null_mut(), fresh, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                drop(unsafe { Box::from_raw(fresh) });
            }
        }
        self.slot(id).unwrap().store(word, Ordering::Release);
        self.len.fetch_add(1, Ordering::Relaxed);
    }

    pub fn get(&self, id: u32) -> Option<u64> {
        let word = self.slot(id)?.load(Ordering::Acquire);
        (word != 0).then_some(word)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn len(&self) -> usize {
        self.len.load(Ordering::Relaxed)
    }

    pub fn slot_bytes(&self) -> usize {
        let allocated = self
            .segments
            .iter()
            .filter(|top| !top.load(Ordering::Relaxed).is_null())
            .count();
        allocated * std::mem::size_of::<WordSegment>()
    }

    pub fn clear(&self) {
        for top in self.segments.iter() {
            let segment = top.swap(ptr::null_mut(), Ordering::AcqRel);
            if !segment.is_null() {
                drop(unsafe { Box::from_raw(segment) });
            }
        }
        self.len.store(0, Ordering::Relaxed);
    }
}

impl Drop for WordSlots {
    fn drop(&mut self) {
        self.clear();
    }
}
