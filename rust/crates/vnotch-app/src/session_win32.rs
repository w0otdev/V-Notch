use super::{Preview, WPARAM, inspector};
use std::ptr::null_mut;
use vnotch_core::platform::NotchView;

use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE, HWND};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::core::w;

pub(super) const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
pub(super) const WTS_SESSION_LOCK: usize = 7;
pub(super) const WTS_SESSION_UNLOCK: usize = 8;

const NOTIFY_FOR_THIS_SESSION: u32 = 0;
type WtsRegisterFn = unsafe extern "system" fn(HWND, u32) -> i32;
type WtsUnregisterFn = unsafe extern "system" fn(HWND) -> i32;

pub(super) struct Registration {
    hwnd: HWND,
    module: HMODULE,
    unregister: WtsUnregisterFn,
}

impl Registration {
    pub(super) fn register(hwnd: HWND) -> Option<Self> {
        let module =
            // SAFETY: The DLL name is a static terminated wide string and lookup is restricted to System32.
            unsafe { LoadLibraryExW(w!("wtsapi32.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if module.is_null() {
            return None;
        }
        let Some((register_fn, unregister)) = resolve_wts_procs(module) else {
            // SAFETY: `module` was loaded above and is freed on lookup failure.
            let _ = unsafe { FreeLibrary(module) };
            return None;
        };

        // SAFETY: `hwnd` is the live UI-thread main window and `register_fn` is from `wtsapi32.dll`.
        if unsafe { register_fn(hwnd, NOTIFY_FOR_THIS_SESSION) } == 0 {
            // SAFETY: `module` was loaded above and registration failed.
            let _ = unsafe { FreeLibrary(module) };
            return None;
        }
        Some(Self {
            hwnd,
            module,
            unregister,
        })
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        // SAFETY: Paired with `WTSRegisterSessionNotification` on the same UI thread;
        // `module` stays loaded until after `unregister` returns.
        unsafe {
            let _ = (self.unregister)(self.hwnd);
            let _ = FreeLibrary(self.module);
        }
    }
}

fn resolve_wts_procs(module: HMODULE) -> Option<(WtsRegisterFn, WtsUnregisterFn)> {
    // SAFETY: `module` is a live `wtsapi32.dll` handle; symbol names are NUL-terminated ASCII.
    let reg_sym = unsafe {
        GetProcAddress(
            module,
            c"WTSRegisterSessionNotification".as_ptr().cast::<u8>(),
        )
    }?;

    // SAFETY: `module` is a live `wtsapi32.dll` handle; symbol names are NUL-terminated ASCII.
    let unreg_sym = unsafe {
        GetProcAddress(
            module,
            c"WTSUnRegisterSessionNotification".as_ptr().cast::<u8>(),
        )
    }?;

    // SAFETY: Both exports match the documented Win32 `wtsapi32.dll` stdcall signatures.
    let register_fn = unsafe {
        std::mem::transmute::<unsafe extern "system" fn() -> isize, WtsRegisterFn>(reg_sym)
    };

    // SAFETY: Both exports match the documented Win32 `wtsapi32.dll` stdcall signatures.
    let unregister_fn = unsafe {
        std::mem::transmute::<unsafe extern "system" fn() -> isize, WtsUnregisterFn>(unreg_sym)
    };
    Some((register_fn, unregister_fn))
}

pub(super) fn handle_change(window: &mut Preview, reason: WPARAM, now: f64, ms: i64) -> bool {
    match reason {
        WTS_SESSION_LOCK => lock(window, now),
        WTS_SESSION_UNLOCK => unlock(window, now, ms),
        _ => false,
    }
}

fn lock(window: &mut Preview, now: f64) -> bool {
    window.view.notes.leave(now);
    window.notifications.locked = true;
    window.workers.session_unlock.on_lock();
    window.banner_session().clear_banner();
    window.view.camera.reset();
    window.gesture_input().cancel_gesture();
    window.placement.cancel_drag(window.hwnd);
    window.close_system_menu();
    window.status_menus().close_status_menus();
    window.hover.cancel();
    window.thumb_hover.cancel(&mut window.view, now);
    window.page_input.keyboard_focus = None;
    window.panels.tooltip.hide_now();
    if let Some(host) = &mut window.panels.translation
        && let Err(error) = host.dismiss()
    {
        crate::media::report(format_args!("Dismiss translation on lock: {error}"));
    }
    window.view.tray.dismiss();
    window.surface.renderer.tray = None;
    vnotch_rust::sys::memory::trim_working_set_debounced();
    if !window.panels.inspector_locked() && window.view.target() != NotchView::Compact {
        window.view.timer.cancel();
        window.view.navigate(NotchView::Compact, now);
    }
    inspector::log_service(
        vnotch_core::perf::PerfHealthLevel::Nominal,
        "SESSION",
        "Windows session locked",
    );
    true
}

fn unlock(window: &mut Preview, now: f64, ms: i64) -> bool {
    window.notifications.locked = false;
    if !window
        .workers
        .session_unlock
        .on_unlock(now, window.reduced_motion)
    {
        return false;
    }
    window.wake_from_idle(ms);
    super::scheduler::schedule(window, now);
    inspector::log_service(
        vnotch_core::perf::PerfHealthLevel::Nominal,
        "SESSION",
        "Windows session unlocked",
    );
    true
}
