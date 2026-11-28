//! Win32, COM, WASAPI, MMCSS, `WinMM` `waveOut`, and `MediaFoundation` seams for M07 Audio DSP.

pub mod loopback;
pub mod mixer;
pub mod mixer_sessions;
pub mod noise;
pub mod seqlock;
pub mod sfx;

use windows_sys::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

/// RAII scope joining the current thread to the COM MTA (`COINIT_MULTITHREADED`).
pub(crate) struct ComMtaGuard {
    should_uninit: bool,
}

impl ComMtaGuard {
    pub(crate) fn enter() -> Self {
        // SAFETY: `CoInitializeEx` with `COINIT_MULTITHREADED` safely initializes COM on the
        // calling thread; `RPC_E_CHANGED_MODE` returns a negative HRESULT without incrementing
        // COM initialization count, so `should_uninit` stays false.
        let hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED.cast_unsigned()) };
        Self {
            should_uninit: hr >= 0,
        }
    }
}

impl Drop for ComMtaGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: Balances the matching successful `CoInitializeEx` call on this thread.
            unsafe {
                CoUninitialize();
            }
        }
    }
}
