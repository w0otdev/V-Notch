//! Reference-counted in-flight hook slot ensuring safe synchronous drain on hook swap or host drop.

use std::sync::{Arc, Condvar, Mutex as StdMutex};

use parking_lot::Mutex;

pub(crate) struct HookBinding<H: Copy> {
    hook: H,
    in_flight: StdMutex<usize>,
    done: Condvar,
}

pub(crate) struct HookGuard<H: Copy> {
    binding: Arc<HookBinding<H>>,
}

impl<H: Copy> HookGuard<H> {
    pub(crate) fn hook(&self) -> H {
        self.binding.hook
    }
}

impl<H: Copy> Drop for HookGuard<H> {
    fn drop(&mut self) {
        let Ok(mut count) = self.binding.in_flight.lock() else {
            return;
        };
        *count = count.saturating_sub(1);
        if *count == 0 {
            self.binding.done.notify_all();
        }
    }
}

pub(crate) struct HookSlot<H: Copy> {
    active: Mutex<Option<Arc<HookBinding<H>>>>,
}

impl<H: Copy> HookSlot<H> {
    pub(crate) fn new(initial: Option<H>) -> Self {
        Self {
            active: Mutex::new(initial.map(Self::make_binding)),
        }
    }

    pub(crate) fn empty() -> Self {
        Self::new(None)
    }

    fn make_binding(hook: H) -> Arc<HookBinding<H>> {
        Arc::new(HookBinding {
            hook,
            in_flight: StdMutex::new(0),
            done: Condvar::new(),
        })
    }

    pub(crate) fn acquire(&self) -> Option<HookGuard<H>> {
        let guard = self.active.lock();
        let binding = guard.as_ref()?;
        if let Ok(mut count) = binding.in_flight.lock() {
            *count = count.saturating_add(1);
            return Some(HookGuard {
                binding: Arc::clone(binding),
            });
        }
        None
    }

    pub(crate) fn swap_and_drain(&self, next: Option<H>) {
        let prev = {
            let mut guard = self.active.lock();
            std::mem::replace(&mut *guard, next.map(Self::make_binding))
        };
        if let Some(old) = prev
            && let Ok(mut count) = old.in_flight.lock()
        {
            while *count > 0 {
                count = match old.done.wait(count) {
                    Ok(g) => g,
                    Err(poison) => poison.into_inner(),
                };
            }
        }
    }
}
