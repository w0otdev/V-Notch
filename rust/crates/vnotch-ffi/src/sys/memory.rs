//! Win32 working-set trimming seam for post-blur/post-inference memory reclamation.

#[cfg(windows)]
use windows_sys::Win32::System::Memory::SetProcessWorkingSetSizeEx;
#[cfg(windows)]
use windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet;
#[cfg(windows)]
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// Advises Windows to trim the current process working set after large imaging buffers drop.
pub fn trim_working_set() {
    #[cfg(windows)]
    // SAFETY: `GetCurrentProcess()` returns a pseudo-handle that requires no closing and is
    // valid for `SetProcessWorkingSetSizeEx(proc, usize::MAX, usize::MAX, 0)` and
    // `K32EmptyWorkingSet(proc)` for process working-set trimming.
    unsafe {
        let proc_handle = GetCurrentProcess();
        let _ = SetProcessWorkingSetSizeEx(proc_handle, usize::MAX, usize::MAX, 0);
        let _ = K32EmptyWorkingSet(proc_handle);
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
