//! Win32 heap compaction and gentle working-set trimming seam.

#[cfg(windows)]
use std::sync::OnceLock;
#[cfg(windows)]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(windows)]
use std::time::Instant;

#[cfg(windows)]
use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapCompact, SetProcessWorkingSetSizeEx};
#[cfg(windows)]
use windows_sys::Win32::System::Threading::GetCurrentProcess;

#[cfg(windows)]
const DEBOUNCE_MS: u64 = 5_000;

#[cfg(windows)]
static TRIM_EPOCH: OnceLock<Instant> = OnceLock::new();
#[cfg(windows)]
static LAST_TRIM_MS: AtomicU64 = AtomicU64::new(0);

/// Compacts the default Win32 process heap and gently trims idle working-set pages.
///
/// Deliberately avoids `K32EmptyWorkingSet` so active WPF UI, JIT, and driver pages
/// are not forcibly paged out into hard/soft fault stutter spikes.
pub fn trim_working_set() {
    #[cfg(windows)]
    // SAFETY: `GetProcessHeap()` and `GetCurrentProcess()` return valid process handles
    // requiring no close; `HeapCompact(..., 0)` coalesces/decommits free blocks thread-safely
    // and `SetProcessWorkingSetSizeEx(..., usize::MAX, usize::MAX, 0)` ages idle pages.
    unsafe {
        let heap = GetProcessHeap();
        if !heap.is_null() {
            let _ = HeapCompact(heap, 0);
        }
        let proc_handle = GetCurrentProcess();
        let _ = SetProcessWorkingSetSizeEx(proc_handle, usize::MAX, usize::MAX, 0);
    }
}

/// Coalesces background post-unload trims to at most once every 5 seconds.
pub fn trim_working_set_debounced() {
    #[cfg(windows)]
    {
        let epoch = TRIM_EPOCH.get_or_init(Instant::now);
        let now_ms = u64::try_from(epoch.elapsed().as_millis())
            .unwrap_or(u64::MAX)
            .saturating_add(DEBOUNCE_MS);
        let prev = LAST_TRIM_MS.load(Ordering::Relaxed);
        if now_ms.saturating_sub(prev) < DEBOUNCE_MS {
            return;
        }
        if LAST_TRIM_MS
            .compare_exchange(prev, now_ms, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
        {
            trim_working_set();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::trim_working_set;

    #[test]
    fn trim_working_set_executes_safely() {
        trim_working_set();
    }
}
