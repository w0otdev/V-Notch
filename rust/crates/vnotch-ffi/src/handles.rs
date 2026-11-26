//! Generational 64-bit handle registry with `Arc` leases and loader-lock-safe immortal variant.

use std::mem::ManuallyDrop;
use std::sync::{Arc, OnceLock};

use parking_lot::RwLock;
use vnotch_core::VnCoreError;

const GENERATION_MASK: u32 = 0x7FFF_FFFF;
const MAX_SLOTS: usize = 0xFFFF_FFFE;

struct Slot<T> {
    object: Option<Arc<T>>,
    generation: u32,
    next_free: Option<u32>,
}

struct SlotTable<T> {
    slots: Vec<Slot<T>>,
    free_head: Option<u32>,
}

impl<T> SlotTable<T> {
    const fn new() -> Self {
        Self {
            slots: Vec::new(),
            free_head: None,
        }
    }
}

const fn next_generation(generation: u32) -> u32 {
    let next = (generation.wrapping_add(1)) & GENERATION_MASK;
    if next == 0 { 1 } else { next }
}

const fn pack_handle(generation: u32, index: usize) -> i64 {
    let low = (index as u64).wrapping_add(1) & 0xFFFF_FFFF;
    let packed = ((generation as u64) << 32) | low;
    packed.cast_signed()
}

fn decompose_handle(handle: i64) -> Option<(u32, usize)> {
    if handle <= 0 {
        return None;
    }
    let raw = handle.cast_unsigned();
    let low = (raw & 0xFFFF_FFFF) as u32;
    let generation = (raw >> 32) as u32;
    if low == 0 || generation == 0 {
        return None;
    }
    Some((generation, (low - 1) as usize))
}

/// Thread-safe generational handle table storing `Arc<T>` values keyed by opaque `i64` handles.
pub struct HandleRegistry<T> {
    table: RwLock<SlotTable<T>>,
}

impl<T> HandleRegistry<T> {
    /// Creates an empty handle registry.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            table: RwLock::new(SlotTable::new()),
        }
    }

    /// Inserts `value` and returns a non-zero positive generational 64-bit handle.
    ///
    /// # Errors
    /// Returns `VnCoreError::LimitExceeded` if all `u32` handle slots are exhausted.
    pub fn insert(&self, value: T) -> Result<i64, VnCoreError> {
        let arc = Arc::new(value);
        let mut guard = self.table.write();
        if let Some(idx) = guard.free_head {
            let slot_idx = idx as usize;
            let next_free = guard.slots[slot_idx].next_free.take();
            let generation = guard.slots[slot_idx].generation;
            guard.slots[slot_idx].object = Some(arc);
            guard.free_head = next_free;
            return Ok(pack_handle(generation, slot_idx));
        }
        let idx = guard.slots.len();
        if idx >= MAX_SLOTS {
            return Err(VnCoreError::LimitExceeded(
                "handle registry slot capacity reached",
            ));
        }
        guard.slots.push(Slot {
            object: Some(arc),
            generation: 1,
            next_free: None,
        });
        Ok(pack_handle(1, idx))
    }

    /// Clones an `Arc<T>` lease under a brief shared lock and drops the lock immediately.
    #[must_use]
    pub fn acquire(&self, handle: i64) -> Option<Arc<T>> {
        let (generation, idx) = decompose_handle(handle)?;
        let guard = self.table.read();
        let slot = guard.slots.get(idx)?;
        if slot.generation == generation {
            slot.object.as_ref().map(Arc::clone)
        } else {
            None
        }
    }

    /// Unpublishes `handle`, bumps the slot generation, and drops the registry's `Arc<T>` outside the lock.
    pub fn remove(&self, handle: i64) -> bool {
        let Some((generation, idx)) = decompose_handle(handle) else {
            return false;
        };
        let removed = {
            let mut guard = self.table.write();
            let free_head = guard.free_head;
            let Some(slot) = guard.slots.get_mut(idx) else {
                return false;
            };
            if slot.generation != generation || slot.object.is_none() {
                return false;
            }
            let obj = slot.object.take();
            slot.generation = next_generation(slot.generation);
            slot.next_free = free_head;
            guard.free_head = u32::try_from(idx).ok();
            obj
        };
        // Drop outside `guard` so re-entrant `Drop` implementations cannot deadlock the table.
        drop(removed);
        true
    }
}

impl<T> Default for HandleRegistry<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// Process-lifetime registry that intentionally skips `Drop` at `DLL_PROCESS_DETACH`.
///
/// Prevents Windows Loader Lock hazards when engines own OS threads, COM apartments, or DirectML.
pub struct ImmortalRegistry<T> {
    inner: OnceLock<ManuallyDrop<HandleRegistry<T>>>,
}

impl<T> ImmortalRegistry<T> {
    /// Creates an uninitialized immortal registry in `const` context for `static` items.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            inner: OnceLock::new(),
        }
    }

    fn registry(&self) -> &HandleRegistry<T> {
        self.inner
            .get_or_init(|| ManuallyDrop::new(HandleRegistry::new()))
    }

    /// Inserts `value` into the immortal registry.
    ///
    /// # Errors
    /// Returns `VnCoreError::LimitExceeded` if all handle slots are exhausted.
    pub fn insert(&self, value: T) -> Result<i64, VnCoreError> {
        self.registry().insert(value)
    }

    /// Acquires an `Arc<T>` lease for `handle` if live.
    #[must_use]
    pub fn acquire(&self, handle: i64) -> Option<Arc<T>> {
        self.registry().acquire(handle)
    }

    /// Explicitly removes `handle` during normal shutdown while leaving the registry alive.
    pub fn remove(&self, handle: i64) -> bool {
        self.registry().remove(handle)
    }
}

impl<T> Default for ImmortalRegistry<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    struct DropFlag(Arc<AtomicBool>);

    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn generational_handles_reject_stale_aba_reuse() {
        let reg = HandleRegistry::new();
        let h1 = reg.insert(10u32).unwrap();
        assert!(h1 > 0);
        assert_eq!(*reg.acquire(h1).unwrap(), 10);
        assert!(reg.remove(h1));
        assert!(reg.acquire(h1).is_none());
        assert!(!reg.remove(h1));

        // Slot 0 is reused with generation 2; stale `h1` must still fail to resolve.
        let h2 = reg.insert(20u32).unwrap();
        assert_ne!(h1, h2);
        assert!(reg.acquire(h1).is_none());
        assert_eq!(*reg.acquire(h2).unwrap(), 20);
        assert!(reg.acquire(0).is_none());
        assert!(reg.acquire(-1).is_none());
    }

    #[test]
    fn arc_lease_survives_remove_until_last_reader_drops() {
        let dropped = Arc::new(AtomicBool::new(false));
        let reg = HandleRegistry::new();
        let handle = reg.insert(DropFlag(Arc::clone(&dropped))).unwrap();

        let lease = reg.acquire(handle).unwrap();
        assert!(reg.remove(handle));
        assert!(!dropped.load(Ordering::SeqCst));
        assert!(reg.acquire(handle).is_none());

        drop(lease);
        assert!(dropped.load(Ordering::SeqCst));
    }

    #[test]
    fn immortal_registry_insert_acquire_remove() {
        static REG: ImmortalRegistry<String> = ImmortalRegistry::new();
        let handle = REG.insert("engine".to_owned()).unwrap();
        assert_eq!(
            REG.acquire(handle).as_deref().map(String::as_str),
            Some("engine")
        );
        assert!(REG.remove(handle));
        assert!(REG.acquire(handle).is_none());
    }
}
