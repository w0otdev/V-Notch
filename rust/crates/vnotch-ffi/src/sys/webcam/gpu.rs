//! D3D11 -> D3D9Ex shared GPU texture interop (`SurfaceCopy` + `FrameLease` + `ImmortalRegistry`).

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crossbeam_channel::{Sender, bounded};
#[cfg(test)]
use crossbeam_channel::unbounded;
use parking_lot::Mutex;
use vnotch_core::webcam::validate_gpu_dimensions;
use windows::Foundation::IClosable;
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, HANDLE, S_FALSE, S_OK};
use windows::Win32::Graphics::Direct3D9::{
    IDirect3DDevice9Ex, IDirect3DQuery9, IDirect3DSurface9, IDirect3DTexture9,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_ASYNC_GETDATA_DONOTFLUSH, D3D11_QUERY_DESC, D3D11_QUERY_EVENT, D3D11_TEXTURE2D_DESC,
    ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Query, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_UNSUPPORTED;
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::core::{IUnknown, Interface};

use crate::handles::ImmortalRegistry;
use crate::sys::webcam::devices::WinRtMtaGuard;

mod d3d9_consts {
    pub use windows::Win32::Graphics::Direct3D9::{
        D3DFMT_A8R8G8B8, D3DGETDATA_FLUSH, D3DISSUE_END, D3DPOOL_DEFAULT, D3DQUERYTYPE_EVENT,
        D3DTEXF_NONE, D3DUSAGE_RENDERTARGET,
    };
}
use d3d9_consts::{
    D3DFMT_A8R8G8B8, D3DGETDATA_FLUSH, D3DISSUE_END, D3DPOOL_DEFAULT, D3DQUERYTYPE_EVENT,
    D3DTEXF_NONE, D3DUSAGE_RENDERTARGET,
};

static WEBCAM_GPU_COPIES: ImmortalRegistry<SurfaceCopy> = ImmortalRegistry::new();
static REAPER_TX: OnceLock<Option<Sender<FrameLease>>> = OnceLock::new();

fn reap_sender() -> Option<&'static Sender<FrameLease>> {
    REAPER_TX
        .get_or_init(|| {
            let (tx, rx) = bounded::<FrameLease>(64);
            std::thread::Builder::new()
                .name("vnotch-webcam-reap".to_owned())
                .spawn(move || {
                    let _mta = WinRtMtaGuard::enter();
                    while let Ok(mut lease) = rx.recv() {
                        lease.drain();
                        drop(lease);
                    }
                })
                .ok()
                .map(|_| tx)
        })
        .as_ref()
}

fn dispatch_reap_or_drain<T>(
    sender: Option<&Sender<T>>,
    item: T,
    drain_inline: impl FnOnce(&mut T),
) {
    if let Some(tx) = sender {
        if let Err(err) = tx.try_send(item) {
            let mut returned = err.into_inner();
            drain_inline(&mut returned);
        }
    } else {
        let mut inline = item;
        drain_inline(&mut inline);
    }
}

/// Asynchronous GPU completion lease retaining the WinRT `IClosable` owner until `D3D11_QUERY_EVENT` retires.
pub struct FrameLease {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    ready: ID3D11Query,
    owner: Option<IClosable>,
    queued: bool,
}

// SAFETY: `ID3D11Device` / `ID3D11DeviceContext` (protected by `ID3D11Multithread`) / `ID3D11Query` / agile `IClosable`
// are moved across threads exclusively for asynchronous completion polling and `Close()` on retirement.
unsafe impl Send for FrameLease {}

impl FrameLease {
    fn poll(&self) -> i32 {
        let mut done: i32 = 0;
        let flags = u32::try_from(D3D11_ASYNC_GETDATA_DONOTFLUSH.0).unwrap_or(1);
        let hr = unsafe {
            // SAFETY: `ready` is a valid `D3D11_QUERY_EVENT`; `done` is a 4-byte `BOOL`-compatible out buffer.
            self.context.GetData(
                &self.ready,
                Some((&raw mut done).cast::<c_void>()),
                u32::try_from(size_of::<i32>()).unwrap_or(4),
                flags,
            )
        };
        if let Err(err) = hr {
            return err.code().0;
        }
        // SAFETY: `device` is a live `ID3D11Device`.
        let removed = unsafe { self.device.GetDeviceRemovedReason() };
        if let Err(err) = removed {
            return err.code().0;
        }
        if done != 0 { S_OK.0 } else { S_FALSE.0 }
    }

    fn drain(&mut self) {
        if !self.queued {
            return;
        }
        // SAFETY: `self.context` is a valid deferred/immediate D3D11 device context.
        unsafe { self.context.Flush() };
        let deadline = Instant::now() + Duration::from_millis(250);
        while self.poll() == S_FALSE.0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        if let Some(owner) = self.owner.take() {
            let _ = owner.Close();
        }
        self.queued = false;
    }
}

impl Drop for FrameLease {
    fn drop(&mut self) {
        if self.queued
            && let Some(owner) = self.owner.take()
        {
            if self.poll() == S_FALSE.0 {
                let pending = FrameLease {
                    device: self.device.clone(),
                    context: self.context.clone(),
                    ready: self.ready.clone(),
                    owner: Some(owner),
                    queued: true,
                };
                self.queued = false;
                dispatch_reap_or_drain(reap_sender(), pending, FrameLease::drain);
                return;
            }
            let _ = owner.Close();
            self.queued = false;
        }
    }
}

struct MultithreadGuard<'a>(&'a ID3D11Multithread);

impl Drop for MultithreadGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: Paired with `Enter()` on construction of `MultithreadGuard`.
        unsafe { self.0.Leave() };
    }
}

struct SurfaceCopyInner {
    presentation: IDirect3DDevice9Ex,
    consumed: IDirect3DQuery9,
    target9: Option<IDirect3DTexture9>,
    surface9: Option<IDirect3DSurface9>,
    source_device: Option<ID3D11Device>,
    target11: Option<ID3D11Texture2D>,
    frame: Option<FrameLease>,
    width: i32,
    height: i32,
    consuming: bool,
}

/// D3D11 -> D3D9Ex shared render-target copy bridge.
pub struct SurfaceCopy {
    inner: Mutex<SurfaceCopyInner>,
}

// SAFETY: Synchronized internally by `parking_lot::Mutex` and D3D9Ex `D3DCREATE_MULTITHREADED`.
unsafe impl Send for SurfaceCopy {}
// SAFETY: Synchronized internally by `parking_lot::Mutex` and D3D9Ex `D3DCREATE_MULTITHREADED`.
unsafe impl Sync for SurfaceCopy {}

impl SurfaceCopy {
    /// Creates a new `SurfaceCopy` bound to a borrowed `IDirect3DDevice9Ex*`.
    ///
    /// # Errors
    /// Returns raw Win32/D3D9 `HRESULT` on invalid arguments or query creation failure.
    ///
    /// # Safety
    /// If `device9_ptr != 0`, it must be a valid `IDirect3DDevice9Ex*` interface pointer.
    pub unsafe fn from_raw_device9(
        device9_ptr: isize,
        width: i32,
        height: i32,
    ) -> Result<Self, i32> {
        if device9_ptr == 0 || validate_gpu_dimensions(width, height).is_err() {
            return Err(E_INVALIDARG.0);
        }
        let raw_dev = device9_ptr as *mut c_void;
        // SAFETY: Caller guarantees `device9_ptr` is a valid borrowed `IDirect3DDevice9Ex*`.
        let borrowed =
            unsafe { IDirect3DDevice9Ex::from_raw_borrowed(&raw_dev) }.ok_or(E_INVALIDARG.0)?;
        Self::from_device9(borrowed.clone(), width, height)
    }

    /// Rebinds this `SurfaceCopy` to new frame dimensions using its owned `IDirect3DDevice9Ex`.
    ///
    /// # Errors
    /// Returns raw Win32/D3D9 `HRESULT` on invalid dimensions or D3D9 event query creation error.
    pub fn clone_for_dimensions(&self, width: i32, height: i32) -> Result<Self, i32> {
        let presentation = self.inner.lock().presentation.clone();
        Self::from_device9(presentation, width, height)
    }

    fn from_device9(
        presentation: IDirect3DDevice9Ex,
        width: i32,
        height: i32,
    ) -> Result<Self, i32> {
        if validate_gpu_dimensions(width, height).is_err() {
            return Err(E_INVALIDARG.0);
        }
        // SAFETY: `presentation` is an owned valid `IDirect3DDevice9Ex` COM interface.
        let consumed =
            unsafe { presentation.CreateQuery(D3DQUERYTYPE_EVENT) }.map_err(|e| e.code().0)?;
        Ok(Self {
            inner: Mutex::new(SurfaceCopyInner {
                presentation,
                consumed,
                target9: None,
                surface9: None,
                source_device: None,
                target11: None,
                frame: None,
                width,
                height,
                consuming: false,
            }),
        })
    }

    /// Submits a WinRT `IDirect3DSurface` (`surface_unknown`) and `IClosable` owner (`owner_unknown`).
    ///
    /// Returns raw `HRESULT`: `S_OK`, `S_FALSE` (busy), `E_INVALIDARG`, `E_NOINTERFACE`,
    /// `DXGI_ERROR_UNSUPPORTED`, or device-removed `HRESULT`.
    ///
    /// # Safety
    /// `surface_unknown` and `owner_unknown` must be valid borrowed `IUnknown*` pointers if non-zero.
    pub unsafe fn submit(&self, surface_unknown: isize, owner_unknown: isize) -> i32 {
        if surface_unknown == 0 || owner_unknown == 0 {
            return E_INVALIDARG.0;
        }
        let mut guard = self.inner.lock();
        if guard.frame.is_some() {
            return S_FALSE.0;
        }
        if guard.consuming {
            let hr = unsafe {
                // SAFETY: `consumed` is a live `IDirect3DQuery9`.
                guard
                    .consumed
                    .GetData(core::ptr::null_mut(), 0, D3DGETDATA_FLUSH)
            };
            if let Err(err) = hr {
                if err.code() == S_FALSE {
                    return S_FALSE.0;
                }
                return err.code().0;
            }
            guard.consuming = false;
        }

        // SAFETY: Caller checked non-zero borrowed `IUnknown*` pointers.
        match unsafe { submit_locked(&mut guard, surface_unknown, owner_unknown) } {
            Ok(()) => S_OK.0,
            Err(hr) => hr,
        }
    }

    /// Polls the pending GPU copy and blits to `destination_surface9` via `StretchRect`.
    ///
    /// # Safety
    /// If `destination_surface9 != 0`, it must be a valid borrowed `IDirect3DSurface9*`.
    pub unsafe fn present(&self, destination_surface9: isize) -> i32 {
        if destination_surface9 == 0 {
            return E_INVALIDARG.0;
        }
        let mut guard = self.inner.lock();
        let Some(ref lease) = guard.frame else {
            return S_FALSE.0;
        };
        let poll_hr = lease.poll();
        if poll_hr == S_FALSE.0 {
            return S_FALSE.0;
        }
        drop(guard.frame.take());
        if poll_hr < 0 {
            reset_shared_targets(&mut guard);
            return poll_hr;
        }
        // SAFETY: Caller guarantees `destination_surface9` is a valid borrowed `IDirect3DSurface9*`.
        unsafe { stretch_and_issue_consumed(&mut guard, destination_surface9) }
    }
}

unsafe fn stretch_and_issue_consumed(
    guard: &mut SurfaceCopyInner,
    destination_surface9: isize,
) -> i32 {
    let Some(ref surface9) = guard.surface9 else {
        return E_FAIL.0;
    };
    let raw_dst = destination_surface9 as *mut c_void;
    // SAFETY: Caller guarantees `destination_surface9` is a valid borrowed `IDirect3DSurface9*`.
    let Some(dst) = (unsafe { IDirect3DSurface9::from_raw_borrowed(&raw_dst) }) else {
        return E_INVALIDARG.0;
    };
    // SAFETY: `surface9` and `dst` are valid D3D9 surfaces on `guard.presentation`.
    if let Err(err) = unsafe {
        guard.presentation.StretchRect(
            surface9,
            core::ptr::null(),
            dst,
            core::ptr::null(),
            D3DTEXF_NONE,
        )
    } {
        return err.code().0;
    }
    // SAFETY: `guard.consumed` is a valid `D3DQUERYTYPE_EVENT` query on `guard.presentation`.
    if let Err(err) = unsafe { guard.consumed.Issue(D3DISSUE_END) } {
        return err.code().0;
    }
    guard.consuming = true;
    // SAFETY: `guard.consumed` is valid; non-blocking flush kicks GPU command buffer.
    let _ = unsafe {
        guard
            .consumed
            .GetData(core::ptr::null_mut(), 0, D3DGETDATA_FLUSH)
    };
    S_OK.0
}

fn reset_shared_targets(guard: &mut SurfaceCopyInner) {
    guard.target11 = None;
    guard.surface9 = None;
    guard.target9 = None;
    guard.source_device = None;
}

unsafe fn submit_locked(
    guard: &mut SurfaceCopyInner,
    surface_unknown: isize,
    owner_unknown: isize,
) -> Result<(), i32> {
    let raw_surface = surface_unknown as *mut c_void;
    let raw_owner = owner_unknown as *mut c_void;
    // SAFETY: Caller checked non-zero borrowed `IUnknown*`.
    let input_unk = unsafe { IUnknown::from_raw_borrowed(&raw_surface) }.ok_or(E_INVALIDARG.0)?;
    // SAFETY: Caller checked non-zero borrowed `IUnknown*`.
    let owner_unk = unsafe { IUnknown::from_raw_borrowed(&raw_owner) }.ok_or(E_INVALIDARG.0)?;
    let access: IDirect3DDxgiInterfaceAccess = input_unk.cast().map_err(|e| e.code().0)?;
    // SAFETY: Valid COM `IDirect3DDxgiInterfaceAccess` interface.
    let source: ID3D11Texture2D = unsafe { access.GetInterface() }.map_err(|e| e.code().0)?;
    let device = validate_bgra_texture_and_get_device(&source, guard.width, guard.height)?;
    if guard.source_device.as_ref() != Some(&device) {
        ensure_shared_targets(guard, &device)?;
    }
    let owner: IClosable = owner_unk.cast().map_err(|e| e.code().0)?;
    guard.frame = Some(enqueue_gpu_copy(guard, &device, &source, owner)?);
    Ok(())
}

fn validate_bgra_texture_and_get_device(
    source: &ID3D11Texture2D,
    width: i32,
    height: i32,
) -> Result<ID3D11Device, i32> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: `source` is a valid `ID3D11Texture2D`.
    unsafe { source.GetDesc(&raw mut desc) };
    let expected_w = u32::try_from(width).map_err(|_| E_INVALIDARG.0)?;
    let expected_h = u32::try_from(height).map_err(|_| E_INVALIDARG.0)?;
    if desc.Width != expected_w
        || desc.Height != expected_h
        || desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM
        || desc.ArraySize != 1
        || desc.MipLevels != 1
        || desc.SampleDesc.Count != 1
    {
        return Err(DXGI_ERROR_UNSUPPORTED.0);
    }
    // SAFETY: `source` is a valid `ID3D11Texture2D`.
    unsafe { source.GetDevice() }.map_err(|e| e.code().0)
}

/// Reads `(width, height)` from a borrowed WinRT `IDirect3DSurface` (`IUnknown*`).
///
/// # Safety
/// If `surface_unknown != 0`, it must be a valid borrowed `IUnknown*` pointer.
pub(crate) unsafe fn probe_surface_dimensions(surface_unknown: isize) -> Option<(i32, i32)> {
    if surface_unknown == 0 {
        return None;
    }
    let raw_surface = surface_unknown as *mut c_void;
    // SAFETY: Caller guarantees `surface_unknown` is a valid borrowed `IUnknown*`.
    let unk = unsafe { IUnknown::from_raw_borrowed(&raw_surface) }?;
    let access: IDirect3DDxgiInterfaceAccess = unk.cast().ok()?;
    // SAFETY: Valid COM `IDirect3DDxgiInterfaceAccess`.
    let tex: ID3D11Texture2D = unsafe { access.GetInterface() }.ok()?;
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: `tex` is a valid `ID3D11Texture2D`.
    unsafe { tex.GetDesc(&raw mut desc) };
    let w = i32::try_from(desc.Width).ok()?;
    let h = i32::try_from(desc.Height).ok()?;
    Some((w, h))
}

fn enqueue_gpu_copy(
    guard: &SurfaceCopyInner,
    device: &ID3D11Device,
    source: &ID3D11Texture2D,
    owner: IClosable,
) -> Result<FrameLease, i32> {
    // SAFETY: `device` is a live `ID3D11Device`.
    let context = unsafe { device.GetImmediateContext() }.map_err(|e| e.code().0)?;
    let query_desc = D3D11_QUERY_DESC {
        Query: D3D11_QUERY_EVENT,
        MiscFlags: 0,
    };
    let mut ready: Option<ID3D11Query> = None;
    // SAFETY: `device` is valid and `ready` receives the created event query.
    unsafe { device.CreateQuery(&raw const query_desc, Some(&raw mut ready)) }
        .map_err(|e| e.code().0)?;
    let ready = ready.ok_or(E_FAIL.0)?;
    let multithread: ID3D11Multithread = context.cast().map_err(|e| e.code().0)?;
    let target11 = guard.target11.as_ref().ok_or(E_FAIL.0)?;
    // SAFETY: `multithread` protects immediate context calls across threads; `Enter`/`Leave` paired by guard.
    unsafe {
        let _ = multithread.SetMultithreadProtected(true);
        multithread.Enter();
        let _mt_guard = MultithreadGuard(&multithread);
        context.CopyResource(target11, source);
        context.End(&ready);
        context.Flush();
    }
    Ok(FrameLease {
        device: device.clone(),
        context,
        ready,
        owner: Some(owner),
        queued: true,
    })
}

fn ensure_shared_targets(guard: &mut SurfaceCopyInner, device: &ID3D11Device) -> Result<(), i32> {
    reset_shared_targets(guard);
    let w = u32::try_from(guard.width).map_err(|_| E_INVALIDARG.0)?;
    let h = u32::try_from(guard.height).map_err(|_| E_INVALIDARG.0)?;
    let mut target9: Option<IDirect3DTexture9> = None;
    let mut shared = HANDLE(core::ptr::null_mut());
    let usage = u32::try_from(D3DUSAGE_RENDERTARGET).unwrap_or(1);
    // SAFETY: `guard.presentation` is a live `IDirect3DDevice9Ex`; `shared` receives an adapter-local handle.
    unsafe {
        guard.presentation.CreateTexture(
            w,
            h,
            1,
            usage,
            D3DFMT_A8R8G8B8,
            D3DPOOL_DEFAULT,
            &raw mut target9,
            &raw mut shared,
        )
    }
    .map_err(|e| e.code().0)?;
    let target9 = target9.ok_or(E_FAIL.0)?;
    // SAFETY: Level `0` always exists on `target9` (`Levels == 1`).
    let surface9 = unsafe { target9.GetSurfaceLevel(0) }.map_err(|e| e.code().0)?;
    let mut target11: Option<ID3D11Texture2D> = None;
    // SAFETY: `shared` came from `CreateTexture` on the same adapter; cross-adapter fails cleanly.
    unsafe { device.OpenSharedResource(shared, &raw mut target11) }.map_err(|e| e.code().0)?;
    let target11 = target11.ok_or(E_FAIL.0)?;
    guard.target9 = Some(target9);
    guard.surface9 = Some(surface9);
    guard.target11 = Some(target11);
    guard.source_device = Some(device.clone());
    Ok(())
}

/// Creates a `SurfaceCopy` registered in `WEBCAM_GPU_COPIES`, returning `(handle, S_OK)` or `(0, hr)`.
///
/// # Safety
/// If `device9_ptr != 0`, it must be a valid borrowed `IDirect3DDevice9Ex*`.
pub unsafe fn gpu_create(device9_ptr: isize, width: i32, height: i32) -> (i64, i32) {
    // SAFETY: Forwarded from caller.
    let copy = match unsafe { SurfaceCopy::from_raw_device9(device9_ptr, width, height) } {
        Ok(c) => c,
        Err(hr) => return (0, hr),
    };
    match WEBCAM_GPU_COPIES.insert(copy) {
        Ok(handle) => (handle, S_OK.0),
        Err(_) => (0, E_FAIL.0),
    }
}

/// Submits a frame to a registered `SurfaceCopy` handle, returning raw `HRESULT`.
///
/// # Safety
/// `surface_unknown` and `owner_unknown` must be valid borrowed `IUnknown*` pointers if non-zero.
pub unsafe fn gpu_submit(handle: i64, surface_unknown: isize, owner_unknown: isize) -> i32 {
    let Some(copy) = WEBCAM_GPU_COPIES.acquire(handle) else {
        return E_INVALIDARG.0;
    };
    // SAFETY: Forwarded from caller.
    unsafe { copy.submit(surface_unknown, owner_unknown) }
}

/// Presents a completed frame from a registered `SurfaceCopy` handle, returning raw `HRESULT`.
///
/// # Safety
/// `destination_surface9` must be a valid borrowed `IDirect3DSurface9*` if non-zero.
pub unsafe fn gpu_present(handle: i64, destination_surface9: isize) -> i32 {
    let Some(copy) = WEBCAM_GPU_COPIES.acquire(handle) else {
        return E_INVALIDARG.0;
    };
    // SAFETY: Forwarded from caller.
    unsafe { copy.present(destination_surface9) }
}

/// Unpublishes `handle` from `WEBCAM_GPU_COPIES` (safe no-op on zero/negative/stale handles).
pub fn gpu_destroy(handle: i64) -> bool {
    WEBCAM_GPU_COPIES.remove(handle)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    struct ReentryCheck<'a> {
        queued: bool,
        drops: &'a AtomicUsize,
        drains: &'a AtomicUsize,
    }

    impl Drop for ReentryCheck<'_> {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
            assert!(
                !self.queued,
                "recursive Drop observed while queued was still true"
            );
        }
    }

    #[test]
    fn failed_send_or_missing_reaper_drains_inline_without_drop_recursion() {
        let drops = AtomicUsize::new(0);
        let drains = AtomicUsize::new(0);
        let (tx, rx) = unbounded::<ReentryCheck<'_>>();
        drop(rx);
        let drain_fn = |pending: &mut ReentryCheck<'_>| {
            pending.drains.fetch_add(1, Ordering::SeqCst);
            pending.queued = false;
        };
        dispatch_reap_or_drain(
            Some(&tx),
            ReentryCheck {
                queued: true,
                drops: &drops,
                drains: &drains,
            },
            drain_fn,
        );
        dispatch_reap_or_drain(
            None,
            ReentryCheck {
                queued: true,
                drops: &drops,
                drains: &drains,
            },
            drain_fn,
        );
        assert_eq!(drains.load(Ordering::SeqCst), 2);
        assert_eq!(drops.load(Ordering::SeqCst), 2);
    }
}
