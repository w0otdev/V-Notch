//! Everything search IPC client using a dedicated `HWND_MESSAGE` receiver thread and CSPRNG query nonces.

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard, oneshot};
use vnotch_core::VnCoreError;
use vnotch_core::spotlight::{
    EverythingIpcQueryHeader, EverythingReplyRow, pack_everything_ipc_query_vec,
    parse_everything_reply_bytes,
};
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW,
    GWLP_USERDATA, GetMessageW, GetWindowLongPtrW, HWND_MESSAGE, MSG, PostMessageW,
    PostQuitMessage, RegisterClassExW, SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW,
    SetWindowLongPtrW, TranslateMessage, UnregisterClassW, WM_APP, WM_COPYDATA, WM_DESTROY,
    WM_NCCREATE, WNDCLASSEXW,
};

use crate::sys::m03::to_wide_null;

const MAX_COPYDATA_BYTES: u32 = 16 * 1024 * 1024;
const EVERYTHING_IPC_CLASS: &str = "EVERYTHING_TASKBAR_NOTIFICATION";
const EVERYTHING_SEND_TIMEOUT_MS: u64 = 1000;
const EVERYTHING_REPLY_TIMEOUT_MS: u64 = 900;
const EVERYTHING_COOLDOWN_MS: u64 = 15_000;
const WM_STOP_RECEIVER: u32 = WM_APP + 0x42;
static NEXT_BRIDGE_ID: AtomicU64 = AtomicU64::new(1);

type PendingReply = Option<(u32, isize, oneshot::Sender<Vec<u8>>)>;

struct PendingClearGuard<'a> {
    state: &'a ReceiverState,
    nonce: u32,
}

impl Drop for PendingClearGuard<'_> {
    fn drop(&mut self) {
        self.state.clear_pending(self.nonce);
    }
}

struct ReceiverState {
    pending: Mutex<PendingReply>,
    reclaimed: AtomicBool,
}

impl ReceiverState {
    fn new() -> Self {
        Self {
            pending: Mutex::new(None),
            reclaimed: AtomicBool::new(false),
        }
    }

    fn set_pending(&self, nonce: u32, target_hwnd: isize, tx: oneshot::Sender<Vec<u8>>) {
        *self.pending.lock() = Some((nonce, target_hwnd, tx));
    }

    fn clear_pending(&self, nonce: u32) {
        let mut guard = self.pending.lock();
        if guard.as_ref().is_some_and(|(id, _, _)| *id == nonce) {
            *guard = None;
        }
    }

    fn complete_if_matching(&self, nonce: u32, sender_hwnd: usize, payload: Vec<u8>) -> bool {
        let mut guard = self.pending.lock();
        if guard.as_ref().is_some_and(|(id, target_hwnd, _)| {
            *id == nonce && *target_hwnd != 0 && sender_hwnd == target_hwnd.cast_unsigned()
        }) && let Some((_, _, tx)) = guard.take()
        {
            let _ = tx.send(payload);
            return true;
        }
        false
    }
}

/// Request parameters for querying an Everything IPC notification window.
#[derive(Debug, Clone, Copy)]
pub struct EverythingQueryReq<'a> {
    /// Target window class name (`EVERYTHING_IPC_CLASS` in production).
    pub window_class: &'a str,
    /// Query text (already expanded with exclusions).
    pub query: &'a str,
    /// Everything IPC search flags.
    pub search_flags: u32,
    /// Maximum result rows requested.
    pub max_results: i32,
}

/// Persistent Everything IPC bridge owning a background `HWND_MESSAGE` receiver thread.
pub struct EverythingIpcClient {
    state: Arc<ReceiverState>,
    hwnd: AtomicIsize,
    class_utf16: Vec<u16>,
    thread: Mutex<Option<JoinHandle<()>>>,
    cooldown_until: Mutex<Option<Instant>>,
    ipc_gate: Arc<AsyncMutex<()>>,
    timeout_ms: u64,
}

impl EverythingIpcClient {
    /// Starts the `HWND_MESSAGE` receiver thread with the default `900 ms` reply timeout.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if creating the message-only window fails.
    pub fn new() -> Result<Self, VnCoreError> {
        Self::with_timeout_ms(EVERYTHING_REPLY_TIMEOUT_MS)
    }

    /// Starts the `HWND_MESSAGE` receiver thread with a custom reply timeout.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if creating the message-only window fails.
    pub fn with_timeout_ms(timeout_ms: u64) -> Result<Self, VnCoreError> {
        let id = NEXT_BRIDGE_ID.fetch_add(1, Ordering::Relaxed);
        let class_name = format!("VNotchEverythingBridge_{id}");
        let class_utf16 = to_wide_null(&class_name)?;
        let state = Arc::new(ReceiverState::new());
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<isize, String>>(1);

        let thread_state = Arc::clone(&state);
        let thread_class = class_utf16.clone();
        let handle = thread::Builder::new()
            .name(format!("vn-everything-ipc-{id}"))
            .stack_size(512 * 1024)
            .spawn(move || receiver_thread_main(thread_state, &thread_class, &ready_tx))
            .map_err(|e| VnCoreError::Failure(format!("everything ipc spawn failed: {e}")))?;

        let hwnd = ready_rx
            .recv()
            .map_err(|_| VnCoreError::Failure("everything ipc thread exited early".to_owned()))?
            .map_err(VnCoreError::Failure)?;

        Ok(Self {
            state,
            hwnd: AtomicIsize::new(hwnd),
            class_utf16,
            thread: Mutex::new(Some(handle)),
            cooldown_until: Mutex::new(None),
            ipc_gate: Arc::new(AsyncMutex::new(())),
            timeout_ms,
        })
    }

    /// Returns `true` when the IPC server window is reachable and not currently cooled down.
    #[must_use]
    pub fn is_available(&self) -> bool {
        if self.in_cooldown() {
            return false;
        }
        find_window_by_class(EVERYTHING_IPC_CLASS).is_some()
    }

    /// Queries the default `EVERYTHING_TASKBAR_NOTIFICATION` window asynchronously.
    ///
    /// # Errors
    /// Returns [`VnCoreError::TimedOut`], [`VnCoreError::Failure`], or [`VnCoreError::InvalidArg`].
    pub async fn query_default(
        &self,
        query: &str,
        search_flags: u32,
        max_results: i32,
    ) -> Result<Vec<EverythingReplyRow>, VnCoreError> {
        self.query_window(EverythingQueryReq {
            window_class: EVERYTHING_IPC_CLASS,
            query,
            search_flags,
            max_results,
        })
        .await
    }

    /// Queries `req.window_class` over `WM_COPYDATA` with CSPRNG nonce verification and cooldown.
    ///
    /// Serialized across concurrent callers via `ipc_gate` so in-flight `pending` replies are never clobbered.
    ///
    /// # Errors
    /// Returns [`VnCoreError::TimedOut`], [`VnCoreError::Failure`], or [`VnCoreError::InvalidArg`].
    pub async fn query_window(
        &self,
        req: EverythingQueryReq<'_>,
    ) -> Result<Vec<EverythingReplyRow>, VnCoreError> {
        let gate = self.acquire_ipc_gate().await?;
        if self.in_cooldown() {
            return Err(VnCoreError::Failure(
                "everything ipc in cooldown".to_owned(),
            ));
        }
        let target = find_window_by_class(req.window_class)
            .ok_or_else(|| VnCoreError::Failure("everything ipc window missing".to_owned()))?;
        let reply_hwnd = self.hwnd.load(Ordering::Acquire);
        if reply_hwnd == 0 {
            return Err(VnCoreError::Failure(
                "everything receiver closed".to_owned(),
            ));
        }
        let nonce = next_csprng_nonce()?;
        let hdr = EverythingIpcQueryHeader {
            reply_hwnd: reply_hwnd as i64,
            query_id: nonce,
            search_flags: req.search_flags,
            max_results: req.max_results,
        };
        let packet = pack_everything_ipc_query_vec(hdr, req.query)?;
        let (tx, rx) = oneshot::channel();
        self.state.set_pending(nonce, target, tx);
        let _pending_guard = PendingClearGuard {
            state: &self.state,
            nonce,
        };
        let _gate = self
            .dispatch_query_packet((target, reply_hwnd), packet, gate)
            .await?;
        self.await_reply(nonce, rx).await
    }

    async fn acquire_ipc_gate(&self) -> Result<OwnedMutexGuard<()>, VnCoreError> {
        tokio::time::timeout(
            Duration::from_millis(EVERYTHING_SEND_TIMEOUT_MS + self.timeout_ms),
            Arc::clone(&self.ipc_gate).lock_owned(),
        )
        .await
        .map_err(|_| VnCoreError::TimedOut("everything ipc gate timed out"))
    }

    async fn dispatch_query_packet(
        &self,
        (target, reply_hwnd): (isize, isize),
        packet: Vec<u8>,
        gate: OwnedMutexGuard<()>,
    ) -> Result<OwnedMutexGuard<()>, VnCoreError> {
        // SendMessageTimeoutW can block; keep it off the async provider task.
        // The worker retains serialization if the awaiting query is cancelled.
        let (gate, result) = tokio::task::spawn_blocking(move || {
            let result = send_copydata(target, reply_hwnd, &packet);
            (gate, result)
        })
        .await
        .map_err(|err| VnCoreError::Failure(format!("everything ipc send worker failed: {err}")))?;
        if let Err(err) = result {
            self.arm_cooldown();
            return Err(err);
        }
        Ok(gate)
    }

    async fn await_reply(
        &self,
        nonce: u32,
        rx: oneshot::Receiver<Vec<u8>>,
    ) -> Result<Vec<EverythingReplyRow>, VnCoreError> {
        let Ok(received) = tokio::time::timeout(Duration::from_millis(self.timeout_ms), rx).await
        else {
            self.state.clear_pending(nonce);
            self.arm_cooldown();
            return Err(VnCoreError::TimedOut("everything ipc reply timed out"));
        };
        let bytes = received
            .map_err(|_| VnCoreError::Failure("everything ipc channel dropped".to_owned()))?;
        self.clear_cooldown();
        Ok(parse_everything_reply_bytes(&bytes))
    }

    fn in_cooldown(&self) -> bool {
        let mut guard = self.cooldown_until.lock();
        if let Some(until) = *guard {
            if Instant::now() < until {
                return true;
            }
            *guard = None;
        }
        false
    }

    fn arm_cooldown(&self) {
        *self.cooldown_until.lock() =
            Some(Instant::now() + Duration::from_millis(EVERYTHING_COOLDOWN_MS));
    }

    fn clear_cooldown(&self) {
        *self.cooldown_until.lock() = None;
    }
}

impl Drop for EverythingIpcClient {
    fn drop(&mut self) {
        let hwnd = self.hwnd.swap(0, Ordering::AcqRel);
        if hwnd != 0 {
            // SAFETY: `hwnd` is a valid message-only window owned by our worker thread.
            unsafe {
                let _ = PostMessageW(
                    hwnd as HWND,
                    WM_STOP_RECEIVER,
                    WPARAM::default(),
                    LPARAM::default(),
                );
            }
        }
        if let Some(handle) = self.thread.lock().take() {
            let _ = handle.join();
        }
        // SAFETY: Worker thread exited and destroyed all windows of `class_utf16`.
        unsafe {
            let hinst = GetModuleHandleW(null());
            let _ = UnregisterClassW(self.class_utf16.as_ptr(), hinst);
        }
    }
}

fn find_window_by_class(class_name: &str) -> Option<isize> {
    let wide = to_wide_null(class_name).ok()?;
    // SAFETY: `wide` is NUL-terminated UTF-16.
    let hwnd = unsafe { FindWindowW(wide.as_ptr(), null()) };
    if hwnd.is_null() {
        None
    } else {
        Some(hwnd as isize)
    }
}

fn send_copydata(target: isize, reply_hwnd: isize, packet: &[u8]) -> Result<(), VnCoreError> {
    let Ok(cb_data) = u32::try_from(packet.len()) else {
        return Err(VnCoreError::InvalidArg("everything packet too large"));
    };
    let mut cds = COPYDATASTRUCT {
        dwData: 2, // EVERYTHING_IPC_COPYDATA_QUERY2W
        cbData: cb_data,
        lpData: packet.as_ptr().cast_mut().cast::<c_void>(),
    };
    let mut result = 0usize;
    let timeout = u32::try_from(EVERYTHING_SEND_TIMEOUT_MS).unwrap_or(1000);
    // SAFETY: `target` is an active window handle; `cds` stays valid for synchronous `SendMessageTimeoutW`.
    let ok = unsafe {
        SendMessageTimeoutW(
            target as HWND,
            WM_COPYDATA,
            reply_hwnd.cast_unsigned(),
            (&raw mut cds) as LPARAM,
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            timeout,
            &raw mut result,
        )
    };
    if ok == 0 {
        Err(VnCoreError::Failure(
            "SendMessageTimeoutW failed".to_owned(),
        ))
    } else {
        Ok(())
    }
}

fn next_csprng_nonce() -> Result<u32, VnCoreError> {
    let mut buf = [0u8; 4];
    // SAFETY: Writes 4 random bytes from Windows preferred CSPRNG into stack buffer `buf`.
    let status = unsafe {
        BCryptGenRandom(
            null_mut(),
            buf.as_mut_ptr(),
            4,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != 0 {
        return Err(VnCoreError::Failure(format!(
            "BCryptGenRandom failed (status=0x{:08x})",
            status.cast_unsigned()
        )));
    }
    let val = u32::from_le_bytes(buf);
    Ok(if val == 0 { 1 } else { val })
}

fn receiver_thread_main(
    state: Arc<ReceiverState>,
    class_utf16: &[u16],
    ready_tx: &mpsc::SyncSender<Result<isize, String>>,
) {
    // SAFETY: `GetModuleHandleW(null())` returns the current module HINSTANCE.
    let hinst = unsafe { GetModuleHandleW(null()) };
    if !register_receiver_class(hinst, class_utf16) {
        let _ = ready_tx.send(Err("RegisterClassExW failed".to_owned()));
        return;
    }
    let raw_ptr = Arc::into_raw(Arc::clone(&state));
    // SAFETY: Creates a message-only window (`HWND_MESSAGE`) transferring `raw_ptr` via `lpParam`.
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_utf16.as_ptr(),
            class_utf16.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            hinst,
            raw_ptr.cast::<c_void>(),
        )
    };
    if hwnd.is_null() {
        if !state.reclaimed.swap(true, Ordering::AcqRel) {
            // SAFETY: Neither `WM_DESTROY` nor another path reclaimed `raw_ptr`.
            unsafe { drop(Arc::from_raw(raw_ptr)) };
        }
        // SAFETY: Unregisters the class created above for this failed window startup.
        unsafe {
            let _ = UnregisterClassW(class_utf16.as_ptr(), hinst);
        }
        let _ = ready_tx.send(Err("CreateWindowExW failed".to_owned()));
        return;
    }
    drop(state);
    let _ = ready_tx.send(Ok(hwnd as isize));
    run_message_loop();
}

fn register_receiver_class(hinst: HINSTANCE, class_utf16: &[u16]) -> bool {
    let wc = WNDCLASSEXW {
        cbSize: u32::try_from(size_of::<WNDCLASSEXW>()).unwrap_or(80),
        style: 0,
        lpfnWndProc: Some(receiver_wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: null_mut(),
        hCursor: null_mut(),
        hbrBackground: null_mut(),
        lpszMenuName: null(),
        lpszClassName: class_utf16.as_ptr(),
        hIconSm: null_mut(),
    };
    // SAFETY: `wc` is fully initialized and `class_utf16` is NUL-terminated.
    unsafe { RegisterClassExW(&raw const wc) != 0 }
}

fn run_message_loop() {
    let mut msg = MSG::default();
    loop {
        // SAFETY: Standard Win32 message pump for current thread's `HWND_MESSAGE`.
        let res = unsafe { GetMessageW(&raw mut msg, null_mut(), 0, 0) };
        if res <= 0 {
            break;
        }
        // SAFETY: `msg` was populated by `GetMessageW`.
        unsafe {
            let _ = TranslateMessage(&raw const msg);
            DispatchMessageW(&raw const msg);
        }
    }
}

unsafe extern "system" fn receiver_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        receiver_wndproc_inner(hwnd, msg, wparam, lparam)
    }))
    // SAFETY: Fallback when Rust code unwinds inside a Win32 window procedure.
    .unwrap_or_else(|_| unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) })
}

fn receiver_wndproc_inner(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_NCCREATE => {
            let cs = lparam as *const CREATESTRUCTW;
            if !cs.is_null() {
                // SAFETY: `lparam` points to `CREATESTRUCTW` during `WM_NCCREATE`.
                let ptr = unsafe { (*cs).lpCreateParams } as isize;
                // SAFETY: Stores raw `ReceiverState` pointer in `GWLP_USERDATA`.
                unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr) };
            }
            1
        }
        WM_COPYDATA => {
            if handle_copydata_msg(hwnd, wparam, lparam) {
                return 1;
            }
            // SAFETY: Default window procedure fallback.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_STOP_RECEIVER => {
            // SAFETY: Destroys our owned message window on its creating thread.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            0
        }
        WM_DESTROY => {
            // SAFETY: Reads and clears `GWLP_USERDATA` once before reclaiming `Arc<ReceiverState>`.
            let raw = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            if raw != 0 {
                let ptr = raw as *const ReceiverState;
                // SAFETY: `ptr` stays valid while this single window-owned `Arc` ref is live.
                let already = unsafe { (*ptr).reclaimed.swap(true, Ordering::AcqRel) };
                if !already {
                    // SAFETY: Reclaims the single `Arc::into_raw` reference stashed at creation.
                    unsafe { drop(Arc::from_raw(ptr)) };
                }
            }
            // SAFETY: Terminates `GetMessageW` loop on this thread.
            unsafe { PostQuitMessage(0) };
            0
        }
        // SAFETY: Forwards all other messages to Win32 default handler.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn handle_copydata_msg(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) -> bool {
    if wparam == 0 {
        return false;
    }
    // SAFETY: Retrieves `ReceiverState` pointer stored in `GWLP_USERDATA` until `WM_DESTROY`.
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    let cds_ptr = lparam as *const COPYDATASTRUCT;
    if raw == 0 || cds_ptr.is_null() {
        return false;
    }
    // SAFETY: `cds_ptr` points to a valid `COPYDATASTRUCT` for the duration of `WM_COPYDATA`.
    let cds = unsafe { &*cds_ptr };
    if cds.cbData > MAX_COPYDATA_BYTES || (cds.cbData > 0 && cds.lpData.is_null()) {
        return false;
    }
    let Ok(nonce) = u32::try_from(cds.dwData) else {
        return false;
    };
    let bytes = if cds.cbData == 0 {
        Vec::new()
    } else {
        // SAFETY: `cds.lpData` is valid for `cds.cbData` readable bytes during `WM_COPYDATA`.
        unsafe { std::slice::from_raw_parts(cds.lpData.cast::<u8>(), cds.cbData as usize) }.to_vec()
    };
    // SAFETY: `raw` is a live `Arc<ReceiverState>` until `WM_DESTROY` clears `GWLP_USERDATA`.
    let state = unsafe { &*(raw as *const ReceiverState) };
    state.complete_if_matching(nonce, wparam, bytes)
}
