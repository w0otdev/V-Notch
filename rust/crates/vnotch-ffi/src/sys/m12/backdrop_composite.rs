//! Desktop wallpaper + per-window WGC/PrintWindow strip compositor (`BackdropComposite.cpp`).

use core::mem::size_of;
use core::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use vnotch_core::glass::{
    BlendRectRequest, StripTtlInput, blend_premultiplied_hit, choose_strip_ttl_ms,
    inspect_layer_hit,
};
use windows_sys::Win32::Foundation::{CloseHandle, FALSE, HANDLE, HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, GetMonitorInfoW, HBITMAP, HDC,
    HGDIOBJ, IntersectRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect, PaintDesktop,
    ReleaseDC, SRCCOPY, SelectObject, SetViewportOrgEx, UnionRect,
};
use windows_sys::Win32::Storage::Xps::PrintWindow;
use windows_sys::Win32::System::SystemInformation::GetTickCount64;
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetSystemMetrics, GetWindowLongPtrW, GetWindowThreadProcessId, IsWindow,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WS_EX_LAYERED,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};

use super::backdrop_layers::{
    LayerEnumState, MAX_WINDOWS, OverlayCheck, WindowLayer, collect_layers,
    is_unredirected_tool_overlay,
};
use super::gpu_glass::WindowFrameWake;
use super::window_backdrop::{DEBUG_INFO, WindowCaptureCache};

const PW_RENDERFULLCONTENT: u32 = 2;
const MISMATCH_THRESHOLD: i32 = 40;
const WALLPAPER_TTL_MS: u64 = 500;
const OVERLAY_CACHE_TTL_MS: u64 = 500;
const FULL_PRINT_INTERVAL_MS: u64 = 66;
const MAX_STRIPS: usize = 4;
const MAX_MERGED_STRIP_PIXELS: i64 = 600_000;

#[allow(
    clippy::cast_possible_wrap,
    reason = "Win32 WS_EX_* bitflags are 32-bit unsigned masks widened to LONG_PTR"
)]
const EX_LAYERED_MASK: isize = WS_EX_LAYERED as isize;
#[allow(
    clippy::cast_possible_wrap,
    reason = "Win32 WS_EX_* bitflags are 32-bit unsigned masks widened to LONG_PTR"
)]
const EX_GHOST_BITS: isize =
    (WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TRANSPARENT) as isize;

#[derive(Default, Clone, Copy)]
struct ComposeMetrics {
    strip: StripTtlInput,
    refresh_pending: bool,
}

impl ComposeMetrics {
    const fn new() -> Self {
        Self {
            strip: StripTtlInput {
                static_only: true,
                any_live_wgc: false,
                any_full_print: false,
            },
            refresh_pending: false,
        }
    }

    const fn ttl_ms(self) -> i64 {
        if self.refresh_pending {
            return 0;
        }
        choose_strip_ttl_ms(self.strip)
    }
}

struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    width: i32,
    height: i32,
}

impl Default for Dib {
    fn default() -> Self {
        Self {
            dc: core::ptr::null_mut(),
            bitmap: core::ptr::null_mut(),
            old: core::ptr::null_mut(),
            bits: core::ptr::null_mut(),
            width: 0,
            height: 0,
        }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        self.release();
    }
}

impl Dib {
    fn ensure(&mut self, compatible: HDC, w: i32, h: i32) -> bool {
        if !self.bits.is_null() && self.width == w && self.height == h {
            return true;
        }
        self.release();
        if w <= 0 || h <= 0 {
            return false;
        }
        // SAFETY: zero-initialized `BITMAPINFO` for 32bpp top-down BI_RGB DIB section.
        let mut bi: BITMAPINFO = unsafe { core::mem::zeroed() };
        bi.bmiHeader.biSize = u32::try_from(size_of::<BITMAPINFOHEADER>()).unwrap_or(40);
        bi.bmiHeader.biWidth = w;
        bi.bmiHeader.biHeight = -h;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB;
        self.create_section(compatible, &bi, (w, h))
    }

    fn create_section(&mut self, compatible: HDC, bi: &BITMAPINFO, (w, h): (i32, i32)) -> bool {
        // SAFETY: `CreateCompatibleDC` and `CreateDIBSection` create GDI objects cleaned up by `release`.
        unsafe {
            self.dc = CreateCompatibleDC(compatible);
            if self.dc.is_null() {
                return false;
            }
            let mut raw_bits = core::ptr::null_mut();
            self.bitmap = CreateDIBSection(
                self.dc,
                bi,
                DIB_RGB_COLORS,
                &raw mut raw_bits,
                core::ptr::null_mut(),
                0,
            );
            if self.bitmap.is_null() || raw_bits.is_null() {
                self.release();
                return false;
            }
            self.bits = raw_bits.cast::<u32>();
            self.old = SelectObject(self.dc, self.bitmap);
        }
        self.width = w;
        self.height = h;
        true
    }

    fn release(&mut self) {
        // SAFETY: restores previous GDI selection and deletes owned bitmap and memory DC.
        unsafe {
            if !self.dc.is_null() && !self.old.is_null() {
                let _ = SelectObject(self.dc, self.old);
            }
            if !self.bitmap.is_null() {
                let _ = DeleteObject(self.bitmap);
            }
            if !self.dc.is_null() {
                let _ = DeleteDC(self.dc);
            }
        }
        self.dc = core::ptr::null_mut();
        self.bitmap = core::ptr::null_mut();
        self.old = core::ptr::null_mut();
        self.bits = core::ptr::null_mut();
        self.width = 0;
        self.height = 0;
    }

    fn as_slice(&self) -> &[u32] {
        if self.bits.is_null() || self.width <= 0 || self.height <= 0 {
            return &[];
        }
        let len = usize::try_from(self.width * self.height).unwrap_or(0);
        // SAFETY: `self.bits` owns `width * height` `u32` pixels from `CreateDIBSection`.
        unsafe { core::slice::from_raw_parts(self.bits, len) }
    }

    fn as_mut_slice(&mut self) -> &mut [u32] {
        if self.bits.is_null() || self.width <= 0 || self.height <= 0 {
            return &mut [];
        }
        let len = usize::try_from(self.width * self.height).unwrap_or(0);
        // SAFETY: `&mut self` grants exclusive access to the `CreateDIBSection` pixel buffer.
        unsafe { core::slice::from_raw_parts_mut(self.bits, len) }
    }
}

#[derive(Clone)]
struct AsyncRefreshResult {
    ok: bool,
    full: bool,
    pixels: Vec<u32>,
    updated_ms: u64,
}

#[derive(Default)]
struct AsyncRefresh {
    done: Condvar,
    result: Mutex<Option<AsyncRefreshResult>>,
}

impl AsyncRefresh {
    fn take_until(&self, deadline: Option<Instant>) -> Option<AsyncRefreshResult> {
        let mut result = self.result.lock();
        if let Some(end) = deadline {
            self.done
                .wait_while_until(&mut result, |value| value.is_none(), end);
        }
        result.take()
    }

    fn finish(&self, frame: AsyncRefreshResult) {
        *self.result.lock() = Some(frame);
        self.done.notify_one();
    }
}

static PENDING_LEGACY_REFRESHES: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy, Default)]
enum PrintedOutcome {
    #[default]
    Pending,
    Stale,
    Ok {
        full: bool,
    },
    Failed {
        full: bool,
    },
}

impl PrintedOutcome {
    const fn is_ok(self) -> bool {
        matches!(self, Self::Ok { .. } | Self::Stale)
    }

    const fn is_full(self) -> bool {
        matches!(
            self,
            Self::Ok { full: true } | Self::Failed { full: true } | Self::Stale
        )
    }

    const fn interval_ms(self, interactive: bool) -> u64 {
        if interactive && matches!(self, Self::Ok { .. }) {
            0
        } else if self.is_full() {
            FULL_PRINT_INTERVAL_MS
        } else {
            16
        }
    }

    const fn serve_cached(self, age: u64, pending: bool) -> bool {
        pending || age < self.interval_ms(false)
    }
}

struct PrintedLayer {
    hwnd: isize,
    pid: u32,
    thread: u32,
    window: RECT,
    hit: RECT,
    updated_ms: u64,
    used_ms: u64,
    needs_full: bool,
    outcome: PrintedOutcome,
    pixels: Vec<u32>,
    refresh: Option<Arc<AsyncRefresh>>,
}

impl PrintedLayer {
    fn matches(&self, layer: &WindowLayer, hit: RECT, needs_full: bool) -> bool {
        self.hwnd == layer.hwnd
            && self.pid == layer.pid
            && self.thread == layer.thread
            && self.needs_full == needs_full
            && rects_equal(self.window, layer.window)
            && rects_equal(self.hit, hit)
    }
}

struct LiveWindow {
    hwnd: isize,
    pid: u32,
    thread: u32,
    used_ms: u64,
}

#[derive(Default)]
struct Scratch {
    target: Dib,
    window: Dib,
    full_window: Dib,
    screen_samples: Dib,
    wallpaper: Dib,
    wallpaper_area: RECT,
    wallpaper_tick_ms: u64,
    window_capture: WindowCaptureCache,
    bad: Vec<isize>,
    verified: Vec<isize>,
    full_content: Vec<isize>,
    overlay_checks: Vec<OverlayCheck>,
    printed_layers: Vec<PrintedLayer>,
    live_windows: Vec<LiveWindow>,
    enum_state: Option<LayerEnumState>,
    refresh_deadline: Option<Instant>,
}

#[derive(Default)]
struct StripSlot {
    monitor: isize,
    area: RECT,
    pixels: Vec<u32>,
    updated_ms: i64,
    last_access_ms: i64,
    ttl_ms: i64,
    next_wanted: RECT,
    request_gen: u64,
    completed_gen: u64,
    publication: u64,
    capture_version: u64,
    waiters: Vec<WindowFrameWake>,
    flags: u8,
}

impl StripSlot {
    fn subscribe(&mut self, event: &WindowFrameWake) {
        event.register(&mut self.waiters);
    }

    fn wake_readers(&mut self) {
        for event in self.waiters.drain(..) {
            if let Err(error) = event.notify() {
                eprintln!("Backdrop notification failed: {error}");
            }
        }
    }

    const VALID: u8 = 1 << 0;
    const HAS_NEXT: u8 = 1 << 1;
    const QUEUED: u8 = 1 << 2;
    const IN_FLIGHT: u8 = 1 << 3;
    const LIVE: u8 = 1 << 4;

    const fn has(&self, flag: u8) -> bool {
        (self.flags & flag) != 0
    }

    const fn set(&mut self, flag: u8, on: bool) {
        if on {
            self.flags |= flag;
        } else {
            self.flags &= !flag;
        }
    }

    const fn is_usable(&self, mon: isize, area: RECT, minimum_pub: u64) -> bool {
        self.monitor == mon
            && self.has(Self::VALID)
            && self.publication >= minimum_pub
            && rect_contains(self.area, area)
    }
}

struct SharedState {
    slots: [StripSlot; MAX_STRIPS],
    wake: isize,
    worker_started: bool,
    stopping: bool,
    global_seq: u64,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Default for SharedState {
    fn default() -> Self {
        Self {
            slots: core::array::from_fn(|_| StripSlot::default()),
            wake: 0,
            worker_started: false,
            stopping: false,
            global_seq: 0,
            worker: None,
        }
    }
}

struct CompositorEngine {
    lock: Mutex<SharedState>,
    done: Condvar,
    epoch: Instant,
}

impl CompositorEngine {
    fn now_steady_ms(&self) -> i64 {
        i64::try_from(self.epoch.elapsed().as_millis()).unwrap_or(i64::MAX)
    }
}

fn engine() -> &'static CompositorEngine {
    static ENGINE: OnceLock<CompositorEngine> = OnceLock::new();
    ENGINE.get_or_init(|| CompositorEngine {
        lock: Mutex::new(SharedState::default()),
        done: Condvar::new(),
        epoch: Instant::now(),
    })
}

/// Composes `width x height` desktop BGRA pixels at `(x, y)` excluding own process windows.
pub fn composite_frame(
    rect_xywh: (i32, i32, i32, i32),
    dest: &mut [u32],
    publication: Option<&mut u64>,
    wait_ms: i32,
) -> Option<bool> {
    capture_frame(rect_xywh, dest, publication, wait_ms, CaptureArea::Strip)
}

/// Captures the complete Spotlight lens including its own sampling margin.
/// Set `reuse` only when `dest` still contains the last publication of this same rectangle.
pub fn spotlight_frame(
    rect_xywh: (i32, i32, i32, i32),
    dest: &mut [u32],
    publication: &mut u64,
    wait_ms: i32,
    reuse: bool,
) -> Option<bool> {
    capture_frame(rect_xywh, dest, Some(publication), wait_ms, CaptureArea::Spotlight { reuse })
}

/// Arms one wakeup for a queued publication, including a completion racing the caller.
///
/// # Errors
/// Returns the event error if immediate notification fails.
pub fn on_spotlight_frame(
    (x, y, width, height): (i32, i32, i32, i32),
    publication: u64,
    event: &WindowFrameWake,
) -> std::io::Result<bool> {
    let area = RECT { left: x, top: y, right: x + width, bottom: y + height };
    // SAFETY: the local rectangle is initialized for the duration of the query.
    let mon = unsafe { MonitorFromRect(&raw const area, MONITOR_DEFAULTTONEAREST) } as isize;
    let mut shared = engine().lock.lock();
    let Some(index) = newest_covering_slot(&shared.slots, mon, area, publication) else {
        return Ok(false);
    };
    let slot = &mut shared.slots[index];
    if slot.publication > publication {
        event.notify()?;
    } else if slot.has(StripSlot::IN_FLIGHT) || slot.has(StripSlot::QUEUED) || slot.has(StripSlot::LIVE) {
        slot.subscribe(event);
    } else {
        return Ok(false);
    }
    Ok(true)
}

#[derive(Clone, Copy)]
enum CaptureArea {
    Strip,
    Spotlight { reuse: bool },
}

impl CaptureArea {
    fn requested(self, area: RECT) -> RECT {
        match self {
            Self::Strip => strip_for(area),
            Self::Spotlight { .. } => area,
        }
    }

    fn already_read(self, previous: u64, current: u64) -> bool {
        matches!(self, Self::Spotlight { reuse: true }) && previous == current
    }
}

fn capture_frame(
    rect_xywh: (i32, i32, i32, i32),
    dest: &mut [u32],
    mut publication: Option<&mut u64>,
    wait_ms: i32,
    capture: CaptureArea,
) -> Option<bool> {
    if cfg!(miri) {
        return Some(false);
    }
    let area = RECT {
        left: rect_xywh.0,
        top: rect_xywh.1,
        right: rect_xywh.0 + rect_xywh.2,
        bottom: rect_xywh.1 + rect_xywh.3,
    };
    let tight = capture.requested(area);
    // SAFETY: `MonitorFromRect` safely resolves monitor for `area`.
    let mon = unsafe { MonitorFromRect(&raw const area, MONITOR_DEFAULTTONEAREST) } as isize;
    let eng = engine();
    let mut shared = eng.lock.lock();
    if !ensure_worker(&mut shared) {
        return None;
    }
    let now_ms = eng.now_steady_ms();
    let minimum = allocate_min_publication(&mut shared, publication.as_deref_mut());
    if let Some(slot_idx) = newest_covering_slot(&shared.slots, mon, area, minimum) {
        return Some(serve_cached_slot(
            (eng, &mut shared),
            slot_idx,
            capture,
            (mon, area, tight, minimum, wait_ms, now_ms),
            (dest, publication),
        ));
    }
    Some(wait_and_read_slot(
        (eng, &mut shared),
        (mon, area, tight, minimum, wait_ms, now_ms),
        (dest, publication),
    ))
}

fn allocate_min_publication(shared: &mut SharedState, publication: Option<&mut u64>) -> u64 {
    match publication {
        Some(p) => {
            if *p == 0 {
                shared.global_seq += 1;
                *p = shared.global_seq;
            }
            *p
        }
        None => 0,
    }
}

fn wait_and_read_slot(
    (eng, shared): (
        &CompositorEngine,
        &mut parking_lot::MutexGuard<'_, SharedState>,
    ),
    params: (isize, RECT, RECT, u64, i32, i64),
    (dest, publication): (&mut [u32], Option<&mut u64>),
) -> bool {
    let (mon, area, tight, minimum, wait_ms, now_ms) = params;
    let idx = select_target_slot(&shared.slots, mon, tight);
    enqueue_slot(shared, (idx, mon, now_ms), tight);
    let req_gen = shared.slots[idx].request_gen;
    let timeout = if wait_ms > 0 {
        Duration::from_millis(u64::try_from(wait_ms).unwrap_or(0))
    } else {
        Duration::from_millis(15)
    };
    let _ = eng.done.wait_while_for(
        shared,
        |s| !s.stopping && s.slots[idx].completed_gen < req_gen,
        timeout,
    );
    if let Some(slot_idx) = newest_covering_slot(&shared.slots, mon, area, minimum) {
        copy_slot_crop(&shared.slots[slot_idx], area, dest);
        if let Some(pub_ref) = publication {
            *pub_ref = shared.slots[slot_idx].publication;
        }
        return true;
    }
    false
}

/// Signals and joins the compositor background worker cleanly (`vn_backdrop_shutdown`).
pub fn shutdown() {
    let eng = engine();
    let (worker, wake) = {
        let mut shared = eng.lock.lock();
        if !shared.worker_started {
            return;
        }
        shared.stopping = true;
        let wake = shared.wake;
        if wake != 0 {
            // SAFETY: `wake` is our owned Win32 event handle.
            unsafe {
                let _ = SetEvent(wake as HANDLE);
            }
        }
        eng.done.notify_all();
        (shared.worker.take(), wake)
    };
    if let Some(join) = worker {
        let _ = join.join();
    }
    let mut shared = eng.lock.lock();
    shared.worker_started = false;
    shared.stopping = false;
    for slot in &mut shared.slots {
        slot.pixels = Vec::new();
        slot.flags = 0;
    }
    if wake != 0 {
        // SAFETY: `wake` handle is no longer referenced by the joined worker.
        unsafe {
            let _ = CloseHandle(wake as HANDLE);
        }
        shared.wake = 0;
    }
    drop(shared);
    crate::sys::memory::trim_working_set_debounced();
}

fn queue_stale_slot(
    shared: &mut SharedState,
    slot_idx: usize,
    tight: RECT,
    now_ms: i64,
) -> (bool, bool, u64) {
    let wake = shared.wake;
    let (stale, live, need_queue) = {
        let slot = &mut shared.slots[slot_idx];
        slot.last_access_ms = now_ms;
        merge_next_wanted(slot, tight);
        let stale = now_ms.saturating_sub(slot.updated_ms) >= slot.ttl_ms;
        (
            stale,
            slot.has(StripSlot::LIVE),
            stale && !slot.has(StripSlot::QUEUED),
        )
    };
    if need_queue {
        shared.global_seq += 1;
        let seq = shared.global_seq;
        let slot = &mut shared.slots[slot_idx];
        slot.set(StripSlot::QUEUED, true);
        slot.request_gen = seq;
        if wake != 0 {
            // SAFETY: `wake` is our live Win32 event handle.
            unsafe {
                let _ = SetEvent(wake as HANDLE);
            }
        }
    }
    let slot = &shared.slots[slot_idx];
    (stale, live && slot.has(StripSlot::QUEUED), slot.request_gen)
}

fn serve_cached_slot(
    (eng, shared): (
        &CompositorEngine,
        &mut parking_lot::MutexGuard<'_, SharedState>,
    ),
    slot_idx: usize,
    capture: CaptureArea,
    params: (isize, RECT, RECT, u64, i32, i64),
    (dest, publication): (&mut [u32], Option<&mut u64>),
) -> bool {
    let (mon, area, tight, minimum, wait_ms, now_ms) = params;
    let live = shared.slots[slot_idx].has(StripSlot::LIVE);
    let (stale, live_queued, req_gen) = queue_stale_slot(shared, slot_idx, tight, now_ms);
    if wait_ms > 0 && (stale || live_queued) {
        let cap_ms = if live { wait_ms.min(8) } else { wait_ms.min(2) };
        let _ = eng.done.wait_while_for(
            shared,
            |s| !s.stopping && s.slots[slot_idx].completed_gen < req_gen,
            Duration::from_millis(u64::try_from(cap_ms).unwrap_or(0)),
        );
    }
    let Some(pick) = newest_covering_slot(&shared.slots, mon, area, minimum) else {
        return false;
    };
    if capture.already_read(minimum, shared.slots[pick].publication) {
        return false;
    }
    copy_slot_crop(&shared.slots[pick], area, dest);
    if let Some(pub_ref) = publication {
        *pub_ref = shared.slots[pick].publication;
    }
    true
}

fn merge_next_wanted(slot: &mut StripSlot, tight: RECT) {
    if !slot.has(StripSlot::HAS_NEXT) {
        slot.next_wanted = tight;
        slot.set(StripSlot::HAS_NEXT, true);
        return;
    }
    let mut merged = RECT::default();
    // SAFETY: `merged`, `slot.next_wanted`, `tight` are valid stack `RECT` values.
    unsafe {
        let _ = UnionRect(
            &raw mut merged,
            &raw const slot.next_wanted,
            &raw const tight,
        );
    }
    if rect_pixels(merged) <= MAX_MERGED_STRIP_PIXELS {
        slot.next_wanted = merged;
    }
}

fn newest_covering_slot(
    slots: &[StripSlot; MAX_STRIPS],
    mon: isize,
    area: RECT,
    min_pub: u64,
) -> Option<usize> {
    slots
        .iter()
        .enumerate()
        .filter(|(_, s)| s.is_usable(mon, area, min_pub))
        .max_by_key(|(_, s)| s.publication)
        .map(|(idx, _)| idx)
}

fn select_target_slot(slots: &[StripSlot; MAX_STRIPS], mon: isize, tight: RECT) -> usize {
    if let Some(idx) = slots.iter().position(|s| {
        s.monitor == mon && s.has(StripSlot::QUEUED | StripSlot::HAS_NEXT)
            && rect_contains(s.next_wanted, tight)
    }) {
        return idx;
    }
    if let Some(idx) = slots
        .iter()
        .enumerate()
        .find(|(_, s)| {
            s.monitor == mon
                && s.has(StripSlot::VALID)
                && rects_intersect_within(s.area, tight, MAX_MERGED_STRIP_PIXELS)
        })
        .map(|(i, _)| i)
    {
        return idx;
    }
    if let Some(idx) = slots
        .iter()
        .position(|s| s.flags & (StripSlot::VALID | StripSlot::QUEUED | StripSlot::IN_FLIGHT) == 0)
    {
        return idx;
    }
    slots
        .iter()
        .enumerate()
        .min_by_key(|(_, s)| (s.has(StripSlot::IN_FLIGHT), s.has(StripSlot::QUEUED), s.last_access_ms))
        .map_or(0, |(i, _)| i)
}

fn enqueue_slot(shared: &mut SharedState, target: (usize, isize, i64), tight: RECT) {
    let (idx, mon, now_ms) = target;
    let wake = shared.wake;
    shared.global_seq += 1;
    let seq = shared.global_seq;
    let s = &mut shared.slots[idx];
    if s.monitor != mon {
        s.set(StripSlot::VALID | StripSlot::HAS_NEXT | StripSlot::LIVE, false);
    }
    s.monitor = mon;
    s.last_access_ms = now_ms;
    let mut wanted = tight;
    if s.has(StripSlot::VALID) && rects_intersect_within(s.area, tight, MAX_MERGED_STRIP_PIXELS) {
        wanted = union_rect(s.area, tight);
    }
    if s.has(StripSlot::HAS_NEXT)
        && rects_intersect_within(s.next_wanted, wanted, MAX_MERGED_STRIP_PIXELS)
    {
        wanted = union_rect(s.next_wanted, wanted);
    }
    s.next_wanted = wanted;
    s.set(StripSlot::HAS_NEXT, true);
    if !s.has(StripSlot::QUEUED) {
        s.set(StripSlot::QUEUED, true);
        s.request_gen = seq;
        if wake != 0 {
            // SAFETY: `wake` is our live Win32 event handle.
            unsafe {
                let _ = SetEvent(wake as HANDLE);
            }
        }
    }
}

fn ensure_worker(shared: &mut SharedState) -> bool {
    if shared.worker_started {
        return true;
    }
    if shared.stopping {
        return false;
    }
    // SAFETY: creates auto-reset event used to wake the background compositor worker.
    let wake = unsafe { CreateEventW(core::ptr::null(), FALSE, FALSE, core::ptr::null()) };
    if wake.is_null() {
        return false;
    }
    let wake_raw = wake as isize;
    shared.wake = wake_raw;
    let Ok(join) = std::thread::Builder::new()
        .name("VNotchBackdrop".into())
        .spawn(move || worker_main(wake_raw))
    else {
        // SAFETY: cleans up event handle on spawn failure.
        unsafe {
            let _ = CloseHandle(wake);
        }
        shared.wake = 0;
        return false;
    };
    shared.worker = Some(join);
    shared.worker_started = true;
    true
}

fn worker_main(wake_raw: isize) {
    let eng = engine();
    let mut scratch = Scratch::default();
    scratch.window_capture.set_frame_wake_event(wake_raw);
    let (mut pixels, mut next_cleanup) = (Vec::new(), 0i64);
    loop {
        let now = eng.now_steady_ms();
        if now >= next_cleanup {
            scratch.window_capture.expire_unused();
            next_cleanup = now + 500;
        }
        let cap_ver = scratch.window_capture.frame_version();
        let Some((pick, monitor, wanted, req_gen, pub_id)) =
            next_work_item(&mut eng.lock.lock(), cap_ver, now)
        else {
            if !wait_for_worker_wake(eng, &scratch.window_capture, wake_raw) {
                break;
            }
            continue;
        };
        let mut metrics = ComposeMetrics::new();
        scratch.refresh_deadline = Some(Instant::now() + Duration::from_millis(10));
        let ok = compose(&mut scratch, wanted, &mut pixels, &mut metrics);
        finish_work_item(
            eng,
            (pick, monitor, wanted, req_gen, pub_id, cap_ver),
            &mut pixels,
            (ok, metrics),
        );
    }
}

fn wait_for_worker_wake(eng: &CompositorEngine, wc: &WindowCaptureCache, wake_raw: isize) -> bool {
    if eng.lock.lock().stopping {
        return false;
    }
    let timeout = if wc.has_entries() { 500 } else { INFINITE };
    // SAFETY: waits for either new slot enqueue, WGC `FrameArrived`, or `shutdown()`.
    unsafe {
        let _ = WaitForSingleObject(wake_raw as HANDLE, timeout);
    }
    true
}

fn next_work_item(
    shared: &mut SharedState,
    cap_ver: u64,
    now: i64,
) -> Option<(usize, isize, RECT, u64, u64)> {
    if shared.stopping {
        return None;
    }
    let queued = shared
        .slots
        .iter()
        .enumerate()
        .filter(|(_, s)| s.has(StripSlot::QUEUED) && !s.has(StripSlot::IN_FLIGHT))
        .min_by_key(|(_, s)| s.request_gen)
        .map(|(i, _)| i);
    let pick = queued.or_else(|| {
        shared
            .slots
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                s.has(StripSlot::VALID | StripSlot::LIVE)
                    && !s.has(StripSlot::IN_FLIGHT)
                    && s.capture_version != cap_ver
                    && now - s.last_access_ms <= 100
            })
            .min_by_key(|(_, s)| s.capture_version)
            .map(|(i, _)| i)
    })?;
    shared.global_seq += 1;
    let pub_id = shared.global_seq;
    let s = &mut shared.slots[pick];
    let wanted = if s.has(StripSlot::HAS_NEXT) {
        s.next_wanted
    } else {
        s.area
    };
    s.set(StripSlot::HAS_NEXT | StripSlot::QUEUED, false);
    s.set(StripSlot::IN_FLIGHT, true);
    Some((pick, s.monitor, wanted, s.request_gen, pub_id))
}

fn finish_work_item(
    eng: &CompositorEngine,
    meta: (usize, isize, RECT, u64, u64, u64),
    pixels: &mut Vec<u32>,
    outcome: (bool, ComposeMetrics),
) {
    let (pick, monitor, wanted, req_gen, pub_id, cap_ver) = meta;
    let (ok, metrics) = outcome;
    let mut shared = eng.lock.lock();
    let s = &mut shared.slots[pick];
    if ok && s.monitor == monitor {
        core::mem::swap(&mut s.pixels, pixels);
        s.publication = pub_id;
        s.area = wanted;
        s.updated_ms = eng.now_steady_ms();
        s.ttl_ms = metrics.ttl_ms();
        s.set(StripSlot::VALID, true);
        s.set(StripSlot::LIVE, metrics.strip.any_live_wgc);
        s.wake_readers();
    }
    s.capture_version = cap_ver;
    if req_gen > s.completed_gen {
        s.completed_gen = req_gen;
    }
    s.set(StripSlot::IN_FLIGHT, false);
    eng.done.notify_all();
}

fn compose(
    scratch: &mut Scratch,
    area: RECT,
    out: &mut Vec<u32>,
    out_metrics: &mut ComposeMetrics,
) -> bool {
    let width = area.right - area.left;
    let height = area.bottom - area.top;
    // SAFETY: acquires desktop screen DC paired with `ReleaseDC` below.
    let screen = unsafe { GetDC(core::ptr::null_mut()) };
    if screen.is_null() {
        return false;
    }
    let result = compose_with_screen(scratch, (screen, area, width, height), (out, out_metrics));
    // SAFETY: releases desktop screen DC acquired above.
    unsafe {
        let _ = ReleaseDC(core::ptr::null_mut(), screen);
    }
    result
}

fn compose_with_screen(
    scratch: &mut Scratch,
    (screen, area, width, height): (HDC, RECT, i32, i32),
    (out, out_metrics): (&mut Vec<u32>, &mut ComposeMetrics),
) -> bool {
    if !scratch.target.ensure(screen, width, height) {
        return false;
    }
    prune_compose_caches(scratch);
    let mut state = scratch
        .enum_state
        .take()
        .unwrap_or_else(|| LayerEnumState::new(area, false));
    let ok = compose_layer_passes(
        scratch,
        &mut state,
        (screen, area, width, height),
        (out, out_metrics),
    );
    scratch.enum_state = Some(state);
    ok
}

fn compose_layer_passes(
    scratch: &mut Scratch,
    state: &mut LayerEnumState,
    (screen, area, width, height): (HDC, RECT, i32, i32),
    (out, out_metrics): (&mut Vec<u32>, &mut ComposeMetrics),
) -> bool {
    let mut had_full_print = false;
    for _ in 0..=(MAX_WINDOWS * 2) {
        let mut metrics = ComposeMetrics::new();
        metrics.strip.any_full_print = had_full_print;
        state.reset(area);
        state.bad_hwnds.clone_from(&scratch.bad);
        state.overlay_checks.clone_from(&scratch.overlay_checks);
        collect_layers(state);
        DEBUG_INFO[22].store(
            i32::try_from(state.layers.len()).unwrap_or(0),
            Ordering::Relaxed,
        );
        if !render_layer_stack(scratch, screen, (state, area), &mut metrics) {
            return false;
        }
        had_full_print |= metrics.strip.any_full_print;
        if state.layers.is_empty() || !retry_mismatched_layer(scratch, screen, area, state) {
            *out_metrics = metrics;
            out.resize(usize::try_from(width * height).unwrap_or(0), 0);
            for (d, s) in out.iter_mut().zip(scratch.target.as_slice()) {
                *d = *s | 0xFF00_0000;
            }
            return true;
        }
    }
    false
}

fn queue_visible_prints(scratch: &mut Scratch, state: &LayerEnumState, area: RECT) {
    for entry in &mut scratch.printed_layers {
        poll_async_refresh(entry, None);
    }
    if !super::window_backdrop::borderless_capture_unavailable() {
        return;
    }
    for layer in &state.layers {
        if layer.live_wallpaper {
            continue;
        }
        let Some((hit, _, _)) = validate_layer_hit(layer, area) else {
            continue;
        };
        if !layer_needs_full_print(layer, &scratch.full_content, hit, &state.self_rects) {
            continue;
        }
        if let Some(entry) = scratch
            .printed_layers
            .iter_mut()
            .find(|e| e.matches(layer, hit, true))
            && matches!(entry.outcome, PrintedOutcome::Ok { full: true })
            && entry.refresh.is_none()
        {
            spawn_async_print_refresh(entry, *layer, hit, true);
        }
    }
}

fn render_layer_stack(
    scratch: &mut Scratch,
    screen: HDC,
    (state, area): (&mut LayerEnumState, RECT),
    metrics: &mut ComposeMetrics,
) -> bool {
    queue_visible_prints(scratch, state, area);
    let source = (screen, area, state.self_rects.as_slice());
    let mut end = state.layers.len();
    let mut opaque_base = false;
    if let Some(index) = state
        .layers
        .iter()
        .position(|l| rect_contains(l.visible, area))
    {
        let base = &mut state.layers[index];
        let captured =
            composite_window_layer(scratch, source, base, (metrics, Some(&mut opaque_base)));
        if !captured && !may_omit_failed_layer(scratch, base.hwnd) {
            return false;
        }
        if captured && opaque_base {
            metrics.strip.static_only = false;
            end = index;
        }
    }
    if !opaque_base && !draw_wallpaper_base(scratch, screen, area) {
        return false;
    }
    for layer in state.layers[..end].iter_mut().rev() {
        if composite_window_layer(scratch, source, layer, (metrics, None)) {
            metrics.strip.static_only = false;
        } else if !may_omit_failed_layer(scratch, layer.hwnd) {
            return false;
        }
    }
    true
}

fn draw_wallpaper_base(scratch: &mut Scratch, screen: HDC, area: RECT) -> bool {
    let now = now_u64();
    let cached = !scratch.wallpaper.bits.is_null()
        && rect_contains(scratch.wallpaper_area, area)
        && now.saturating_sub(scratch.wallpaper_tick_ms) < WALLPAPER_TTL_MS;
    if !cached && !paint_wallpaper_cache(scratch, screen, area, now) {
        return false;
    }
    let ox = usize::try_from(area.left - scratch.wallpaper_area.left).unwrap_or(0);
    let oy = usize::try_from(area.top - scratch.wallpaper_area.top).unwrap_or(0);
    let width = usize::try_from(area.right - area.left).unwrap_or(0);
    let height = usize::try_from(area.bottom - area.top).unwrap_or(0);
    let src_w = usize::try_from(scratch.wallpaper.width).unwrap_or(0);
    let src = scratch.wallpaper.as_slice();
    let dst = scratch.target.as_mut_slice();
    for row in 0..height {
        let s0 = (oy + row) * src_w + ox;
        let d0 = row * width;
        for (d, s) in dst[d0..d0 + width].iter_mut().zip(&src[s0..s0 + width]) {
            *d = *s | 0xFF00_0000;
        }
    }
    true
}

fn paint_wallpaper_cache(scratch: &mut Scratch, screen: HDC, area: RECT, now: u64) -> bool {
    let padded = compute_wallpaper_rect(area);
    let (pw, ph) = (padded.right - padded.left, padded.bottom - padded.top);
    if !scratch.wallpaper.ensure(screen, pw, ph) {
        scratch.wallpaper_area = RECT::default();
        return false;
    }
    // SAFETY: paints desktop wallpaper into our memory DIB at padded screen origin.
    let painted = unsafe {
        let _ = SetViewportOrgEx(
            scratch.wallpaper.dc,
            -padded.left,
            -padded.top,
            core::ptr::null_mut(),
        );
        let ok = PaintDesktop(scratch.wallpaper.dc) != 0;
        let _ = SetViewportOrgEx(scratch.wallpaper.dc, 0, 0, core::ptr::null_mut());
        let _ = GdiFlush();
        ok
    };
    if !painted {
        scratch.wallpaper_area = RECT::default();
        return false;
    }
    scratch.wallpaper_area = padded;
    scratch.wallpaper_tick_ms = now;
    true
}

fn compute_wallpaper_rect(area: RECT) -> RECT {
    const PAD: i32 = 160;
    let desk = virtual_screen_rect();
    let padded = RECT {
        left: (area.left - PAD).max(desk.left),
        top: (area.top - PAD).max(desk.top),
        right: (area.right + PAD).min(desk.right),
        bottom: (area.bottom + PAD).min(desk.bottom),
    };
    if rect_contains(padded, area) {
        padded
    } else {
        area
    }
}

fn layer_needs_full_print(
    layer: &WindowLayer,
    full_content: &[isize],
    hit: RECT,
    self_rects: &[RECT],
) -> bool {
    layer.live_wallpaper
        || full_content.contains(&layer.hwnd)
        || self_rects
            .iter()
            .any(|&rect| intersect_rect(hit, rect).is_some())
}

fn composite_window_layer(
    scratch: &mut Scratch,
    (screen, area, self_rects): (HDC, RECT, &[RECT]),
    layer: &mut WindowLayer,
    out: (&mut ComposeMetrics, Option<&mut bool>),
) -> bool {
    let (metrics, out_all_opaque) = out;
    layer.from_wgc = false;
    let Some((hit, hw, hh)) = validate_layer_hit(layer, area) else {
        return false;
    };
    if let Some(region) = scratch.window_capture.read_window(
        layer.hwnd,
        (
            to_win_rect(hit),
            to_win_rect(layer.visible),
            to_win_rect(layer.window),
        ),
    ) {
        return composite_wgc_region(
            (&mut scratch.target, &mut scratch.live_windows),
            (area, hit, (hw, hh)),
            (layer, &region),
            (metrics, out_all_opaque),
        );
    }
    let previously_live = is_live_capture(&scratch.live_windows, layer.hwnd);
    if previously_live || scratch.window_capture.has_window(layer.hwnd) {
        return false;
    }
    let needs_full = layer_needs_full_print(layer, &scratch.full_content, hit, self_rects);
    composite_printed_fallback(
        (scratch, screen),
        (area, hit, needs_full),
        layer,
        (metrics, out_all_opaque),
    )
}

fn validate_layer_hit(layer: &WindowLayer, area: RECT) -> Option<(RECT, usize, usize)> {
    let mut hit = RECT::default();
    // SAFETY: intersects `layer.visible` with `area`.
    if unsafe { IntersectRect(&raw mut hit, &raw const layer.visible, &raw const area) } == 0 {
        return None;
    }
    let (ww, wh) = (
        layer.window.right - layer.window.left,
        layer.window.bottom - layer.window.top,
    );
    let (ox, oy) = (hit.left - layer.window.left, hit.top - layer.window.top);
    let (hw, hh) = (hit.right - hit.left, hit.bottom - hit.top);
    if ww <= 0 || wh <= 0 || ox < 0 || oy < 0 || ox + hw > ww || oy + hh > wh {
        return None;
    }
    Some((hit, usize::try_from(hw).ok()?, usize::try_from(hh).ok()?))
}

fn composite_wgc_region(
    (target, live_windows): (&mut Dib, &mut Vec<LiveWindow>),
    geom: (RECT, RECT, (usize, usize)),
    (layer, region): (
        &mut WindowLayer,
        &super::window_backdrop::CpuPixelRegion<'_>,
    ),
    out: (&mut ComposeMetrics, Option<&mut bool>),
) -> bool {
    let (area, hit, (hw, hh)) = geom;
    let (metrics, out_all_opaque) = out;
    let stride = usize::try_from(region.stride).unwrap_or(0);
    let summary = inspect_layer_hit(&region.pixels[region.offset..], stride, hw, hh);
    layer.from_wgc = true;
    metrics.strip.any_live_wgc = true;
    track_live_capture(live_windows, layer.hwnd, true);
    if !summary.any_pixel {
        return false;
    }
    if let Some(flag) = out_all_opaque {
        *flag = summary.all_opaque;
    }
    let dst_w = usize::try_from(area.right - area.left).unwrap_or(0);
    let dx = usize::try_from(hit.left - area.left).unwrap_or(0);
    let dy = usize::try_from(hit.top - area.top).unwrap_or(0);
    blit_or_blend_region(
        (&region.pixels[region.offset..], stride),
        (target.as_mut_slice(), dst_w),
        (dx, dy, hw, hh),
        summary.needs_blend,
    );
    true
}

fn composite_printed_fallback(
    (scratch, screen): (&mut Scratch, HDC),
    geom: (RECT, RECT, bool),
    layer: &WindowLayer,
    out: (&mut ComposeMetrics, Option<&mut bool>),
) -> bool {
    let (area, hit, needs_full) = geom;
    let (metrics, out_all_opaque) = out;
    let (hit_w, hit_h) = (hit.right - hit.left, hit.bottom - hit.top);
    let (Ok(hw), Ok(hh)) = (usize::try_from(hit_w), usize::try_from(hit_h)) else {
        return false;
    };
    let Some(index) = printed_layer_index(scratch, screen, (layer, hit, needs_full), metrics)
    else {
        return false;
    };
    let src = &scratch.printed_layers[index].pixels;
    let summary = inspect_layer_hit(src, hw, hw, hh);
    if !summary.any_pixel {
        return false;
    }
    if let Some(flag) = out_all_opaque {
        *flag = summary.all_opaque;
    }
    let dst_w = usize::try_from(area.right - area.left).unwrap_or(0);
    let dx = usize::try_from(hit.left - area.left).unwrap_or(0);
    let dy = usize::try_from(hit.top - area.top).unwrap_or(0);
    blit_or_blend_region(
        (src, hw),
        (scratch.target.as_mut_slice(), dst_w),
        (dx, dy, hw, hh),
        summary.needs_blend,
    );
    true
}

fn blit_or_blend_region(
    src_buf: (&[u32], usize),
    dst_buf: (&mut [u32], usize),
    rect: (usize, usize, usize, usize),
    needs_blend: bool,
) {
    let (src, src_stride) = src_buf;
    let (dst, dst_stride) = dst_buf;
    let (dx, dy, hw, hh) = rect;
    if !needs_blend {
        for row in 0..hh {
            let s0 = row * src_stride;
            let d0 = (dy + row) * dst_stride + dx;
            for (d, s) in dst[d0..d0 + hw].iter_mut().zip(&src[s0..s0 + hw]) {
                *d = *s | 0xFF00_0000;
            }
        }
        return;
    }
    blend_premultiplied_hit(
        src,
        dst,
        BlendRectRequest {
            src_stride_px: src_stride,
            dst_stride_px: dst_stride,
            dst_x: dx,
            dst_y: dy,
            hw,
            hh,
        },
    );
}

fn printed_layer_index(
    scratch: &mut Scratch,
    screen: HDC,
    req: (&WindowLayer, RECT, bool),
    metrics: &mut ComposeMetrics,
) -> Option<usize> {
    let (layer, hit, needs_full) = req;
    let (pid, thread) = window_pid_thread(layer.hwnd);
    if pid == 0 || thread == 0 || (pid, thread) != (layer.pid, layer.thread) {
        return None;
    }
    let now = now_u64();
    if let Some(pos) = scratch
        .printed_layers
        .iter()
        .position(|e| e.matches(layer, hit, needs_full))
        && let Some(cached) =
            try_serve_printed_cache(scratch, pos, (layer, hit, needs_full, now), metrics)
    {
        return cached.then_some(pos);
    }
    if !scratch
        .window
        .ensure(screen, hit.right - hit.left, hit.bottom - hit.top)
    {
        return None;
    }
    let idx = acquire_printed_slot(&mut scratch.printed_layers, req, (pid, thread, now));
    let ok = perform_print_capture(scratch, screen, req, metrics);
    let full = needs_full || ok;
    let outcome = if ok {
        PrintedOutcome::Ok { full }
    } else {
        PrintedOutcome::Failed { full }
    };
    store_printed_layer_result(scratch, idx, hit, outcome);
    metrics.refresh_pending |= ok && needs_full && !layer.live_wallpaper;
    ok.then_some(idx)
}

fn store_printed_layer_result(
    scratch: &mut Scratch,
    idx: usize,
    hit: RECT,
    outcome: PrintedOutcome,
) {
    let ok = matches!(outcome, PrintedOutcome::Ok { .. });
    let len = usize::try_from((hit.right - hit.left) * (hit.bottom - hit.top)).unwrap_or(0);
    let entry = &mut scratch.printed_layers[idx];
    entry.updated_ms = now_u64();
    entry.outcome = outcome;
    entry.pixels.clear();
    if ok {
        entry
            .pixels
            .extend_from_slice(&scratch.window.as_slice()[..len]);
    }
}

fn poll_async_refresh(entry: &mut PrintedLayer, deadline: Option<Instant>) {
    let Some(ref refresh) = entry.refresh else {
        return;
    };
    if let Some(res) = refresh.take_until(deadline) {
        if res.ok || !entry.outcome.is_ok() {
            entry.outcome = if res.ok {
                PrintedOutcome::Ok { full: res.full }
            } else {
                PrintedOutcome::Failed { full: res.full }
            };
            entry.pixels = res.pixels;
        } else {
            entry.outcome = PrintedOutcome::Stale;
        }
        entry.updated_ms = res.updated_ms;
        entry.refresh = None;
    }
}

fn try_serve_printed_cache(
    scratch: &mut Scratch,
    pos: usize,
    meta: (&WindowLayer, RECT, bool, u64),
    metrics: &mut ComposeMetrics,
) -> Option<bool> {
    let (layer, hit, needs_full, now) = meta;
    let entry = &mut scratch.printed_layers[pos];
    entry.used_ms = now;
    if !entry.matches(layer, hit, needs_full) {
        return None;
    }
    let interactive = needs_full && !layer.live_wallpaper;
    let age = now.saturating_sub(entry.updated_ms);
    if scratch.refresh_deadline.is_some()
        && entry.outcome.is_full()
        && entry.refresh.is_none()
        && age >= entry.outcome.interval_ms(interactive)
    {
        spawn_async_print_refresh(entry, *layer, hit, needs_full);
    }
    if interactive {
        poll_async_refresh(entry, scratch.refresh_deadline);
    }
    if entry.outcome.serve_cached(
        now.saturating_sub(entry.updated_ms),
        entry.refresh.is_some(),
    ) {
        metrics.strip.any_full_print |= entry.outcome.is_full();
        metrics.refresh_pending |= entry.refresh.is_some() || interactive && entry.outcome.is_ok();
        return Some(entry.outcome.is_ok());
    }
    None
}

struct AsyncPrintJob {
    worker_job: Arc<AsyncRefresh>,
    layer: WindowLayer,
    hit: RECT,
    needs_full: bool,
}

fn print_worker_tx() -> Option<&'static crossbeam_channel::Sender<AsyncPrintJob>> {
    const PRINT_WORKER_COUNT: usize = 2;
    static TX: OnceLock<Option<crossbeam_channel::Sender<AsyncPrintJob>>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = crossbeam_channel::bounded::<AsyncPrintJob>(MAX_WINDOWS);
        let mut spawned = 0_usize;
        // Two bounded MPMC workers ensure a single hung legacy PrintWindow call cannot stall all refreshes.
        for idx in 0..PRINT_WORKER_COUNT {
            let worker_rx = rx.clone();
            if std::thread::Builder::new()
                .name(format!("VNotchPrint-{idx}"))
                .spawn(move || {
                    let mut temp = Scratch::default();
                    while let Ok(job) = worker_rx.recv() {
                        run_async_print_worker(&mut temp, &job);
                    }
                })
                .is_ok()
            {
                spawned += 1;
            }
        }
        (spawned > 0).then_some(tx)
    })
    .as_ref()
}

fn spawn_async_print_refresh(
    entry: &mut PrintedLayer,
    layer: WindowLayer,
    hit: RECT,
    needs_full: bool,
) {
    let cur = PENDING_LEGACY_REFRESHES.load(Ordering::Relaxed);
    if cur >= MAX_WINDOWS
        || PENDING_LEGACY_REFRESHES
            .compare_exchange(cur, cur + 1, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    let job = Arc::new(AsyncRefresh::default());
    let queued = print_worker_tx().is_some_and(|tx| {
        tx.try_send(AsyncPrintJob {
            worker_job: Arc::clone(&job),
            layer,
            hit,
            needs_full,
        })
        .is_ok()
    });
    if queued {
        entry.refresh = Some(job);
    } else {
        PENDING_LEGACY_REFRESHES.fetch_sub(1, Ordering::Relaxed);
    }
}

fn run_async_print_worker(temp: &mut Scratch, job: &AsyncPrintJob) {
    // SAFETY: acquires desktop screen DC on this helper thread.
    let screen = unsafe { GetDC(core::ptr::null_mut()) };
    let mut res = AsyncRefreshResult {
        ok: false,
        full: false,
        pixels: Vec::new(),
        updated_ms: now_u64(),
    };
    if !screen.is_null() {
        let mut ignored = ComposeMetrics::new();
        if temp.window.ensure(
            screen,
            job.hit.right - job.hit.left,
            job.hit.bottom - job.hit.top,
        ) && perform_print_capture(
            temp,
            screen,
            (&job.layer, job.hit, job.needs_full),
            &mut ignored,
        ) {
            res = AsyncRefreshResult {
                ok: true,
                full: ignored.strip.any_full_print,
                pixels: temp.window.as_slice().to_vec(),
                updated_ms: now_u64(),
            };
        }
        // SAFETY: releases desktop screen DC acquired above.
        unsafe {
            let _ = ReleaseDC(core::ptr::null_mut(), screen);
        }
    }
    job.worker_job.finish(res);
    PENDING_LEGACY_REFRESHES.fetch_sub(1, Ordering::Relaxed);
}

fn acquire_printed_slot(
    cache: &mut Vec<PrintedLayer>,
    req: (&WindowLayer, RECT, bool),
    meta: (u32, u32, u64),
) -> usize {
    let (layer, hit, needs_full) = req;
    let (pid, thread, now) = meta;
    if let Some(pos) = cache.iter().position(|e| e.matches(layer, hit, needs_full)) {
        cache[pos].used_ms = now;
        cache[pos].refresh = None;
        return pos;
    }
    let same_window = cache.iter().filter(|e| e.hwnd == layer.hwnd).count();
    if same_window >= MAX_STRIPS || cache.len() >= MAX_WINDOWS {
        let oldest = cache.iter().enumerate()
            .filter(|(_, e)| same_window < MAX_STRIPS || e.hwnd == layer.hwnd)
            .min_by_key(|(_, e)| (e.refresh.is_some(), e.used_ms));
        if let Some((old, _)) = oldest {
            cache.swap_remove(old);
        }
    }
    cache.push(PrintedLayer {
        hwnd: layer.hwnd,
        pid,
        thread,
        window: layer.window,
        hit,
        updated_ms: now,
        used_ms: now,
        needs_full,
        outcome: PrintedOutcome::Pending,
        pixels: Vec::new(),
        refresh: None,
    });
    cache.len() - 1
}

fn perform_print_capture(
    scratch: &mut Scratch,
    screen: HDC,
    req: (&WindowLayer, RECT, bool),
    metrics: &mut ComposeMetrics,
) -> bool {
    let (layer, hit, needs_full) = req;
    if try_print_mode(scratch, screen, (layer, hit, needs_full), metrics) {
        return true;
    }
    if !needs_full {
        return try_print_mode(scratch, screen, (layer, hit, true), metrics);
    }
    false
}

fn try_print_mode(
    scratch: &mut Scratch,
    screen: HDC,
    req: (&WindowLayer, RECT, bool),
    metrics: &mut ComposeMetrics,
) -> bool {
    let (layer, hit, full) = req;
    let (hit_w, hit_h) = (hit.right - hit.left, hit.bottom - hit.top);
    let (ww, wh) = (
        layer.window.right - layer.window.left,
        layer.window.bottom - layer.window.top,
    );
    let (ox, oy) = (hit.left - layer.window.left, hit.top - layer.window.top);
    let dib = if full {
        &mut scratch.full_window
    } else {
        &mut scratch.window
    };
    if !dib.ensure(
        screen,
        if full { ww } else { hit_w },
        if full { wh } else { hit_h },
    ) {
        return false;
    }
    metrics.strip.any_full_print |= full;
    if !invoke_print_window(dib.dc, layer.hwnd, (ox, oy), full) {
        return false;
    }
    copy_printed_dib_hit(scratch, (hit_w, hit_h), (ox, oy), full)
}

fn invoke_print_window(dc: HDC, hwnd: isize, offset: (i32, i32), full: bool) -> bool {
    let flags = if full { PW_RENDERFULLCONTENT } else { 0 };
    // SAFETY: invokes `PrintWindow` on `hwnd` into our owned DIB DC with optional viewport origin shift.
    unsafe {
        if !full {
            let _ = SetViewportOrgEx(dc, -offset.0, -offset.1, core::ptr::null_mut());
        }
        let ok = PrintWindow(hwnd as HWND, dc, flags) != 0;
        if !full {
            let _ = SetViewportOrgEx(dc, 0, 0, core::ptr::null_mut());
        }
        let _ = GdiFlush();
        ok
    }
}

fn has_printed_pixels(pixels: &[u32], stride: usize, width: usize, height: usize) -> bool {
    (0..height).any(|row| {
        pixels[row * stride..][..width]
            .iter()
            .any(|&pixel| pixel != 0)
    })
}

fn copy_printed_dib_hit(
    scratch: &mut Scratch,
    hit_wh: (i32, i32),
    offset: (i32, i32),
    full: bool,
) -> bool {
    let (Ok(hw), Ok(hh)) = (usize::try_from(hit_wh.0), usize::try_from(hit_wh.1)) else {
        return false;
    };
    if !full {
        let stride = usize::try_from(scratch.window.width).unwrap_or(0);
        return has_printed_pixels(scratch.window.as_slice(), stride, hw, hh);
    }
    let sx = usize::try_from(offset.0).unwrap_or(0);
    let sy = usize::try_from(offset.1).unwrap_or(0);
    let stride = usize::try_from(scratch.full_window.width).unwrap_or(0);
    let slice = scratch.full_window.as_slice();
    if !has_printed_pixels(&slice[sy * stride + sx..], stride, hw, hh) {
        return false;
    }
    let dst = scratch.window.as_mut_slice();
    for row in 0..hh {
        let s0 = (sy + row) * stride + sx;
        dst[row * hw..(row + 1) * hw].copy_from_slice(&slice[s0..s0 + hw]);
    }
    true
}

fn retry_mismatched_layer(
    scratch: &mut Scratch,
    screen: HDC,
    area: RECT,
    state: &LayerEnumState,
) -> bool {
    let Some(bad) = find_mismatched_layer(screen, area, state, scratch) else {
        return false;
    };
    // SAFETY: reads extended window style of valid enumerated `bad` HWND.
    let ex = unsafe { GetWindowLongPtrW(bad as HWND, GWL_EXSTYLE) };
    let is_overlay = is_unredirected_tool_overlay(ex);
    if !is_overlay && !scratch.full_content.contains(&bad) {
        scratch.full_content.push(bad);
        return true;
    }
    if !is_overlay && (ex & EX_GHOST_BITS) == 0 {
        scratch.verified.push(bad);
        return false;
    }
    if is_overlay {
        scratch.overlay_checks.push(OverlayCheck {
            hwnd: bad,
            until_ms: now_u64() + OVERLAY_CACHE_TTL_MS,
            bad: true,
        });
    } else {
        scratch.bad.push(bad);
    }
    true
}

fn find_mismatched_layer(
    screen: HDC,
    area: RECT,
    state: &LayerEnumState,
    scratch: &mut Scratch,
) -> Option<isize> {
    let bounds = collect_sample_bounds(area, state, scratch)?;
    let desktop = virtual_screen_rect();
    let sampled_area = intersect_rect(bounds, desktop)?;
    let (sw, sh) = (
        sampled_area.right - sampled_area.left,
        sampled_area.bottom - sampled_area.top,
    );
    if !scratch.screen_samples.ensure(screen, sw, sh) {
        return None;
    }
    // SAFETY: copies screen region into `screen_samples` DIB once for point comparison.
    let copied = unsafe {
        let ok = BitBlt(
            scratch.screen_samples.dc,
            0,
            0,
            sw,
            sh,
            screen,
            sampled_area.left,
            sampled_area.top,
            SRCCOPY,
        ) != 0;
        let _ = GdiFlush();
        ok
    };
    if !copied {
        return None;
    }
    check_layer_samples(area, sampled_area, state, scratch)
}

fn virtual_screen_rect() -> RECT {
    // SAFETY: `GetSystemMetrics` has no preconditions.
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        RECT {
            left: vx,
            top: vy,
            right: vx + GetSystemMetrics(SM_CXVIRTUALSCREEN),
            bottom: vy + GetSystemMetrics(SM_CYVIRTUALSCREEN),
        }
    }
}

fn check_layer_samples(
    area: RECT,
    sampled_area: RECT,
    state: &LayerEnumState,
    scratch: &mut Scratch,
) -> Option<isize> {
    let target_w = area.right - area.left;
    let tpx = scratch.target.as_slice();
    let spx = scratch.screen_samples.as_slice();
    let sw = scratch.screen_samples.width;
    for (idx, layer) in state.layers.iter().enumerate() {
        // SAFETY: `GetWindowLongPtrW` reads `GWL_EXSTYLE` on enumerated `layer.hwnd`.
        let live_overlay = is_unredirected_tool_overlay(unsafe {
            GetWindowLongPtrW(layer.hwnd as HWND, GWL_EXSTYLE)
        });
        if is_layer_verified(layer, live_overlay, scratch) {
            continue;
        }
        let Some(hit) = intersect_rect(layer.visible, area) else {
            continue;
        };
        let (count, mismatches) = compare_hit_points(
            (tpx, target_w, area),
            (spx, sw, sampled_area),
            (state, idx, hit),
        );
        if (count > 0 && mismatches * 2 >= count) || (live_overlay && count == 0) {
            return Some(layer.hwnd);
        }
        if count > 0 {
            record_verified_layer(
                (&mut scratch.verified, &mut scratch.overlay_checks),
                layer.hwnd,
                live_overlay,
            );
        }
    }
    None
}

fn record_verified_layer(
    (verified, overlay_checks): (&mut Vec<isize>, &mut Vec<OverlayCheck>),
    hwnd: isize,
    live_overlay: bool,
) {
    if live_overlay {
        overlay_checks.push(OverlayCheck {
            hwnd,
            until_ms: now_u64() + OVERLAY_CACHE_TTL_MS,
            bad: false,
        });
    } else {
        verified.push(hwnd);
    }
}

fn visit_hit_sample_points<F>(state: &LayerEnumState, layer_index: usize, hit: RECT, mut f: F)
where
    F: FnMut(i32, i32),
{
    let hit_w = hit.right - hit.left;
    let xs = [
        hit.left + hit_w / 10,
        hit.left + hit_w / 2,
        hit.right - hit_w / 10 - 1,
    ];
    let ys = [hit.top + 3, hit.top + (hit.bottom - hit.top) / 2];
    for y in ys {
        for x in xs {
            if point_in_rect(hit, x, y) && !point_covered_before(state, layer_index, x, y) {
                f(x, y);
            }
        }
    }
}

fn compare_hit_points(
    target: (&[u32], i32, RECT),
    samples: (&[u32], i32, RECT),
    layer_info: (&LayerEnumState, usize, RECT),
) -> (i32, i32) {
    let (tpx, tw, area) = target;
    let (spx, sw, s_area) = samples;
    let (state, idx, hit) = layer_info;
    let (mut count, mut mismatches) = (0, 0);
    visit_hit_sample_points(state, idx, hit, |x, y| {
        if !point_in_rect(s_area, x, y) {
            return;
        }
        let s_idx = usize::try_from((y - s_area.top) * sw + (x - s_area.left)).unwrap_or(0);
        let t_idx = usize::try_from((y - area.top) * tw + (x - area.left)).unwrap_or(0);
        if let (Some(&real), Some(&mine)) = (spx.get(s_idx), tpx.get(t_idx)) {
            count += 1;
            if pixel_diff_exceeds(mine, real) {
                mismatches += 1;
            }
        }
    });
    (count, mismatches)
}

fn collect_sample_bounds(area: RECT, state: &LayerEnumState, scratch: &Scratch) -> Option<RECT> {
    let mut bounds: Option<RECT> = None;
    for (idx, layer) in state.layers.iter().enumerate() {
        // SAFETY: `GetWindowLongPtrW` reads `GWL_EXSTYLE` on enumerated `layer.hwnd`.
        let live_overlay = is_unredirected_tool_overlay(unsafe {
            GetWindowLongPtrW(layer.hwnd as HWND, GWL_EXSTYLE)
        });
        if is_layer_verified(layer, live_overlay, scratch) {
            continue;
        }
        let Some(hit) = intersect_rect(layer.visible, area) else {
            continue;
        };
        visit_hit_sample_points(state, idx, hit, |x, y| {
            let pt = RECT {
                left: x,
                top: y,
                right: x + 1,
                bottom: y + 1,
            };
            bounds = Some(bounds.map_or(pt, |b| union_rect(b, pt)));
        });
    }
    bounds
}

fn is_layer_verified(layer: &WindowLayer, live_overlay: bool, scratch: &Scratch) -> bool {
    if layer.from_wgc || layer.live_wallpaper {
        return true;
    }
    if live_overlay {
        return scratch
            .overlay_checks
            .iter()
            .find(|c| c.hwnd == layer.hwnd)
            .is_some_and(|c| !c.bad);
    }
    scratch.verified.contains(&layer.hwnd)
}

fn prune_compose_caches(scratch: &mut Scratch) {
    let now = now_u64();
    scratch
        .overlay_checks
        .retain(|c| now < c.until_ms && is_valid_win(c.hwnd));
    let keep = |h: &isize| {
        // SAFETY: `is_valid_win` verifies `h` is a live `HWND` before querying `GWL_EXSTYLE`.
        is_valid_win(*h)
            && !is_unredirected_tool_overlay(unsafe { GetWindowLongPtrW(*h as HWND, GWL_EXSTYLE) })
    };
    scratch.bad.retain(keep);
    scratch.verified.retain(keep);
    scratch.full_content.retain(keep);
    scratch
        .printed_layers
        .retain(|e| now.saturating_sub(e.used_ms) <= 2000 && is_valid_win(e.hwnd));
    if scratch.printed_layers.is_empty() {
        scratch.full_window.release();
        scratch.screen_samples.release();
    }
}

fn update_live_capture(
    live: &mut Vec<LiveWindow>,
    hwnd: isize,
    owner: (u32, u32),
    (captured, now): (bool, u64),
) -> bool {
    let (pid, thread) = owner;
    live.retain(|e| now.saturating_sub(e.used_ms) <= 2000);
    let previously_live = pid != 0
        && thread != 0
        && live
            .iter()
            .any(|e| e.hwnd == hwnd && e.pid == pid && e.thread == thread);
    live.retain(|e| e.hwnd != hwnd);
    if captured && pid != 0 && thread != 0 {
        live.push(LiveWindow {
            hwnd,
            pid,
            thread,
            used_ms: now,
        });
    }
    previously_live
}

fn track_live_capture(live: &mut Vec<LiveWindow>, hwnd: isize, captured: bool) -> bool {
    update_live_capture(live, hwnd, window_pid_thread(hwnd), (captured, now_u64()))
}

fn is_live_capture(live: &[LiveWindow], hwnd: isize) -> bool {
    let (pid, thread) = window_pid_thread(hwnd);
    if pid == 0 || thread == 0 {
        return false;
    }
    let now = now_u64();
    live.iter().any(|e| {
        e.hwnd == hwnd
            && e.pid == pid
            && e.thread == thread
            && now.saturating_sub(e.used_ms) <= 2000
    })
}

fn may_omit_failed_layer(scratch: &mut Scratch, hwnd: isize) -> bool {
    let (_, thread) = window_pid_thread(hwnd);
    if thread == 0 {
        return true;
    }
    let was_live = track_live_capture(&mut scratch.live_windows, hwnd, false);
    if was_live {
        return false;
    }
    // SAFETY: reads extended style of valid `hwnd`.
    let ex = unsafe { GetWindowLongPtrW(hwnd as HWND, GWL_EXSTYLE) };
    is_unredirected_tool_overlay(ex) || (ex & EX_LAYERED_MASK) != 0 || scratch.bad.contains(&hwnd)
}

fn strip_for(area: RECT) -> RECT {
    // SAFETY: resolves monitor info for `area` to pad capture strip by `(128, 32)`.
    unsafe {
        let mon = MonitorFromRect(&raw const area, MONITOR_DEFAULTTONEAREST);
        if !mon.is_null() {
            let mut info = MONITORINFO {
                cbSize: u32::try_from(size_of::<MONITORINFO>()).unwrap_or(40),
                ..core::mem::zeroed()
            };
            if GetMonitorInfoW(mon, &raw mut info) != 0 {
                let padded = RECT {
                    left: info.rcMonitor.left.max(area.left - 128),
                    top: info.rcMonitor.top.max(area.top - 32),
                    right: info.rcMonitor.right.min(area.right + 128),
                    bottom: info.rcMonitor.bottom.min(area.bottom + 32),
                };
                return union_rect(padded, area);
            }
        }
    }
    area
}

fn copy_slot_crop(slot: &StripSlot, area: RECT, dest: &mut [u32]) {
    let strip_w = usize::try_from(slot.area.right - slot.area.left).unwrap_or(0);
    let width = usize::try_from(area.right - area.left).unwrap_or(0);
    let height = usize::try_from(area.bottom - area.top).unwrap_or(0);
    let ox = usize::try_from(area.left - slot.area.left).unwrap_or(0);
    let oy = usize::try_from(area.top - slot.area.top).unwrap_or(0);
    for row in 0..height {
        let s0 = (oy + row) * strip_w + ox;
        let d0 = row * width;
        dest[d0..d0 + width].copy_from_slice(&slot.pixels[s0..s0 + width]);
    }
}

const fn to_win_rect(r: RECT) -> windows::Win32::Foundation::RECT {
    windows::Win32::Foundation::RECT {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

fn rect_pixels(r: RECT) -> i64 {
    i64::from((r.right - r.left).max(0)) * i64::from((r.bottom - r.top).max(0))
}

const fn rect_contains(outer: RECT, inner: RECT) -> bool {
    inner.left >= outer.left
        && inner.top >= outer.top
        && inner.right <= outer.right
        && inner.bottom <= outer.bottom
}

const fn rects_equal(a: RECT, b: RECT) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}

const fn point_in_rect(r: RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn point_covered_before(state: &LayerEnumState, layer_index: usize, x: i32, y: i32) -> bool {
    state.self_rects.iter().any(|&r| point_in_rect(r, x, y))
        || state.layers[..layer_index]
            .iter()
            .any(|l| point_in_rect(l.visible, x, y))
}

fn intersect_rect(a: RECT, b: RECT) -> Option<RECT> {
    let mut out = RECT::default();
    // SAFETY: valid `RECT` args.
    (unsafe { IntersectRect(&raw mut out, &raw const a, &raw const b) } != 0).then_some(out)
}

fn union_rect(a: RECT, b: RECT) -> RECT {
    let mut out = RECT::default();
    // SAFETY: valid `RECT` args.
    unsafe {
        let _ = UnionRect(&raw mut out, &raw const a, &raw const b);
    }
    out
}

fn rects_intersect_within(a: RECT, b: RECT, max_px: i64) -> bool {
    intersect_rect(a, b).is_some() && rect_pixels(union_rect(a, b)) <= max_px
}

fn pixel_diff_exceeds(mine: u32, real: u32) -> bool {
    let mr = i32::try_from((mine >> 16) & 0xFF).unwrap_or(0);
    let mg = i32::try_from((mine >> 8) & 0xFF).unwrap_or(0);
    let mb = i32::try_from(mine & 0xFF).unwrap_or(0);
    let rr = i32::try_from((real >> 16) & 0xFF).unwrap_or(0);
    let rg = i32::try_from((real >> 8) & 0xFF).unwrap_or(0);
    let rb = i32::try_from(real & 0xFF).unwrap_or(0);
    ((mr - rr).abs() + (mg - rg).abs() + (mb - rb).abs()) / 3 > MISMATCH_THRESHOLD
}

fn window_pid_thread(hwnd: isize) -> (u32, u32) {
    if hwnd == 0 {
        return (0, 0);
    }
    let mut pid = 0u32;
    // SAFETY: `GetWindowThreadProcessId` safely reads PID/TID.
    let thread = unsafe { GetWindowThreadProcessId(hwnd as HWND, &raw mut pid) };
    (pid, thread)
}

fn is_valid_win(hwnd: isize) -> bool {
    // SAFETY: `IsWindow` safely probes window handle validity.
    hwnd != 0 && unsafe { IsWindow(hwnd as HWND) } != 0
}

fn now_u64() -> u64 {
    // SAFETY: `GetTickCount64` is always safe.
    unsafe { GetTickCount64() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_publication_wakes_each_waiting_menu_once() -> std::io::Result<()> {
        let mut slot = StripSlot::default();
        let first = WindowFrameWake::new()?;
        let second = WindowFrameWake::new()?;
        slot.subscribe(&first);
        slot.subscribe(&first);
        slot.subscribe(&second);
        assert_eq!(slot.waiters.len(), 2);
        slot.wake_readers();
        assert!(first.wait(Duration::ZERO)?);
        assert!(second.wait(Duration::ZERO)?);
        assert!(slot.waiters.is_empty());
        Ok(())
    }

    #[test]
    fn separate_menu_requests_do_not_replace_in_flight_or_pending_captures() {
        let mut shared = SharedState::default();
        let first = RECT { left: 90, top: 50, right: 140, bottom: 90 };
        let second = RECT { left: 800, top: 50, right: 940, bottom: 140 };
        enqueue_slot(&mut shared, (0, 1, 0), first);
        assert_eq!(select_target_slot(&shared.slots, 1, first), 0);
        assert_eq!(select_target_slot(&shared.slots, 1, second), 1);
        let job = next_work_item(&mut shared, 0, 1).unwrap();
        assert_eq!(job.0, 0);
        assert_eq!(select_target_slot(&shared.slots, 1, second), 1);
        shared.slots[1].set(StripSlot::VALID, true);
        assert_eq!(select_target_slot(&shared.slots, 2, second), 2);
    }

    #[test]
    fn spotlight_uses_only_the_physical_source_and_skips_an_unchanged_publication() {
        let area = RECT { left: 468, top: 480, right: 2092, bottom: 796 };
        let capture = CaptureArea::Spotlight { reuse: true };
        assert!(rects_equal(capture.requested(area), area));
        assert!(capture.already_read(19, 19));
        assert!(!capture.already_read(19, 20));
        assert!(!CaptureArea::Spotlight { reuse: false }.already_read(19, 19));
        assert!(!CaptureArea::Strip.already_read(19, 19));
    }

    #[test]
    fn live_capture_tracking_checks_previously_live_before_mutating_with_2s_ttl() {
        let mut live = Vec::new();
        assert!(!update_live_capture(&mut live, 101, (7, 8), (true, 1_000)));
        assert!(update_live_capture(&mut live, 101, (7, 8), (false, 2_900)));
        assert!(!update_live_capture(&mut live, 101, (7, 8), (false, 3_000)));
        assert!(!update_live_capture(&mut live, 202, (7, 8), (true, 1_000)));
        assert!(!update_live_capture(&mut live, 202, (7, 8), (false, 3_001)));
    }

    #[test]
    fn pending_print_refresh_is_polled_before_the_next_full_capture() {
        let mut metrics = ComposeMetrics::new();
        metrics.strip.static_only = false;
        metrics.strip.any_full_print = true;
        let full_interval = metrics.ttl_ms();
        metrics.refresh_pending = true;
        assert!(full_interval > 0);
        assert_eq!(metrics.ttl_ms(), 0);
    }

    #[test]
    fn opaque_and_transparent_prints_ignore_pixels_outside_the_crop() {
        let pixels = [0, 0, u32::MAX, 0, 0, u32::MAX];
        assert!(!has_printed_pixels(&pixels, 3, 2, 2));
        assert!(has_printed_pixels(&pixels[1..], 3, 2, 2));
        assert!(has_printed_pixels(&[0, 0, 0, 0x0000_0001], 2, 2, 2));
    }

    #[test]
    fn expired_print_deadline_preserves_the_job_and_returns_its_next_image() {
        let job = Arc::new(AsyncRefresh::default());
        assert!(job.take_until(Some(Instant::now())).is_none());
        job.finish(AsyncRefreshResult {
            ok: true,
            full: true,
            pixels: vec![0xff44_6688],
            updated_ms: 42,
        });
        let pixels = job.take_until(None).map(|frame| frame.pixels);
        assert_eq!(pixels, Some(vec![0xff44_6688]));
        assert!(job.take_until(None).is_none());
    }

    #[test]
    fn a_busy_print_queue_keeps_the_current_frame_available() {
        let ok = PrintedOutcome::Ok { full: true };
        assert!(ok.serve_cached(20, false));
        assert!(!ok.serve_cached(FULL_PRINT_INTERVAL_MS, false));
        assert!(ok.serve_cached(FULL_PRINT_INTERVAL_MS, true));
    }

    #[test]
    fn failed_refresh_keeps_the_last_good_pixels_and_backs_off() {
        let mut entry = PrintedLayer {
            hwnd: 1,
            pid: 2,
            thread: 3,
            window: RECT::default(),
            hit: RECT::default(),
            used_ms: 1,
            updated_ms: 1,
            needs_full: true,
            outcome: PrintedOutcome::Ok { full: true },
            pixels: vec![0xff01_0203],
            refresh: Some(Arc::new(AsyncRefresh::default())),
        };
        entry.refresh.as_ref().unwrap().finish(AsyncRefreshResult {
            ok: false,
            full: true,
            pixels: Vec::new(),
            updated_ms: 40,
        });
        poll_async_refresh(&mut entry, None);
        assert_eq!(entry.pixels, [0xff01_0203]);
        assert!(entry.outcome.is_ok());
        assert_eq!(entry.outcome.interval_ms(true), FULL_PRINT_INTERVAL_MS);
        assert!(entry.refresh.is_none());
    }

    #[test]
    fn covered_windows_refresh_on_demand_but_failures_keep_their_backoff() {
        let ok = PrintedOutcome::Ok { full: true };
        let failed = PrintedOutcome::Failed { full: true };
        assert_eq!(ok.interval_ms(true), 0);
        assert_eq!(failed.interval_ms(true), FULL_PRINT_INTERVAL_MS);
        assert_eq!(ok.interval_ms(false), FULL_PRINT_INTERVAL_MS);
    }

    #[test]
    fn spotlight_needs_the_composited_client_even_after_a_matching_edge_sample() {
        let hit = RECT {
            left: 481,
            top: 657,
            right: 1445,
            bottom: 945,
        };
        let layer = WindowLayer {
            hwnd: 1,
            window: hit,
            visible: hit,
            from_wgc: false,
            live_wallpaper: false,
            pid: 2,
            thread: 3,
        };
        let spotlight = RECT {
            left: 525,
            top: 740,
            right: 1735,
            bottom: 1553,
        };
        let mut scratch = Scratch::default();
        scratch.verified.push(layer.hwnd);
        let index = acquire_printed_slot(
            &mut scratch.printed_layers,
            (&layer, hit, true),
            (layer.pid, layer.thread, 100),
        );
        let entry = &scratch.printed_layers[index];
        assert!(entry.matches(&layer, hit, true));
        assert!(!entry.matches(&layer, hit, false));
        assert!(!entry.matches(&layer, spotlight, true));
        assert!(!entry.matches(&WindowLayer { pid: 4, ..layer }, hit, true));
        let pending = Arc::new(AsyncRefresh::default());
        scratch.printed_layers[index].refresh = Some(Arc::clone(&pending));
        let submenu = RECT { left: hit.left + 45, ..hit };
        let adjacent = acquire_printed_slot(
            &mut scratch.printed_layers,
            (&layer, submenu, true),
            (layer.pid, layer.thread, 101),
        );
        assert_ne!(index, adjacent);
        let original = &scratch.printed_layers[index];
        assert!(original.matches(&layer, hit, true));
        assert!(Arc::ptr_eq(original.refresh.as_ref().unwrap(), &pending));
        assert!(is_layer_verified(&layer, false, &scratch));
        assert!(layer_needs_full_print(
            &layer,
            &scratch.full_content,
            hit,
            &[spotlight]
        ));
        let above = RECT {
            bottom: spotlight.top,
            ..hit
        };
        assert!(!layer_needs_full_print(
            &layer,
            &scratch.full_content,
            above,
            &[spotlight]
        ));
    }

    #[test]
    fn live_wallpaper_layer_forces_full_print_and_stays_verified() {
        let scratch = Scratch::default();
        let rect = RECT {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1440,
        };
        let wallpaper = WindowLayer {
            hwnd: 0x1025E,
            window: rect,
            visible: rect,
            from_wgc: false,
            live_wallpaper: true,
            pid: 7320,
            thread: 1,
        };
        assert!(layer_needs_full_print(
            &wallpaper,
            &scratch.full_content,
            rect,
            &[]
        ));
        assert!(is_layer_verified(&wallpaper, false, &scratch));
        let normal = WindowLayer {
            live_wallpaper: false,
            ..wallpaper
        };
        assert!(!layer_needs_full_print(
            &normal,
            &scratch.full_content,
            rect,
            &[]
        ));
        assert!(!is_layer_verified(&normal, false, &scratch));
    }
}
