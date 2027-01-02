use super::super::{GpuGlass, OwnedWinHandle};
use super::{Context, extent, failure};
use std::sync::Arc;
use wgpu::TextureFormat;
use wgpu::hal::api::Dx12;
use windows::Win32::Foundation::{E_FAIL, GENERIC_ALL, HANDLE, LUID};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_RENDER_TARGET_VIEW_DESC, D3D11_RTV_DIMENSION_TEXTURE2D, ID3D11Device5,
    ID3D11DeviceContext4, ID3D11Fence, ID3D11RenderTargetView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_COPY, D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE,
    D3D12_FENCE_FLAG_SHARED, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_FLAG_SHARED, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_UPLOAD, D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    D3D12_RANGE, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS, D3D12_RESOURCE_STATE_COMMON,
    D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue,
    ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_TYPELESS, DXGI_FORMAT_R8G8B8A8_TYPELESS, DXGI_FORMAT_R8G8B8A8_UNORM,
    DXGI_SAMPLE_DESC,
};
use windows::core::{Interface, PCWSTR, Result};

pub(super) fn matches(adapter: &wgpu::Adapter, luid: LUID) -> bool {
    // SAFETY: the adapter guard stays alive while reading its DXGI description.
    unsafe {
        adapter
            .as_hal::<Dx12>()
            .and_then(|hal| hal.raw_adapter().GetDesc1().ok())
            .is_some_and(|desc| desc.AdapterLuid == luid)
    }
}

struct Fence {
    producer: ID3D11Fence,
    consumer: ID3D12Fence,
}

impl Fence {
    fn new(device: &ID3D12Device, capture: &ID3D11Device5) -> Result<Self> {
        // SAFETY: both devices use the same adapter. Opening the handle takes an independent reference.
        unsafe {
            let consumer: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_SHARED)?;
            let handle = OwnedWinHandle(device.CreateSharedHandle(
                &consumer,
                None,
                GENERIC_ALL.0,
                PCWSTR::null(),
            )?);
            let mut producer = None;
            capture.OpenSharedFence(handle.0, &raw mut producer)?;
            Ok(Self {
                producer: producer.ok_or(E_FAIL)?,
                consumer,
            })
        }
    }
}

struct CopyQueue {
    commands: ID3D12CommandQueue,
    fence: ID3D12Fence,
}

impl CopyQueue {
    fn new(device: &ID3D12Device) -> Result<Self> {
        let desc = D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_COPY,
            ..Default::default()
        };
        // SAFETY: the fence and queue belong to the same live device.
        unsafe {
            Ok(Self {
                commands: device.CreateCommandQueue(&raw const desc)?,
                fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
            })
        }
    }
}

struct Upload {
    queue: Arc<CopyQueue>,
    command: ID3D12CommandList,
    _allocator: ID3D12CommandAllocator,
    _destination: ID3D12Resource,
    buffer: ID3D12Resource,
    pitch: usize,
    row_bytes: usize,
    rows: usize,
    last_copy: u64,
}

impl Upload {
    fn new(
        device: &ID3D12Device,
        queue: Arc<CopyQueue>,
        destination: &ID3D12Resource,
        desc: &D3D12_RESOURCE_DESC,
    ) -> Result<Self> {
        let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut bytes = 0;
        // SAFETY: the destination descriptor is for a single uncompressed subresource.
        unsafe {
            device.GetCopyableFootprints(
                desc,
                0,
                1,
                0,
                Some(&raw mut footprint),
                None,
                None,
                Some(&raw mut bytes),
            );
        }
        if bytes == u64::MAX || bytes == 0 {
            return Err(E_FAIL.into());
        }
        let buffer = Self::buffer(device, bytes)?;
        let (allocator, command) = Self::record(device, destination, &buffer, footprint)?;
        Ok(Self {
            queue,
            command,
            _allocator: allocator,
            _destination: destination.clone(),
            buffer,
            pitch: footprint.Footprint.RowPitch as usize,
            row_bytes: footprint.Footprint.Width as usize * 4,
            rows: footprint.Footprint.Height as usize,
            last_copy: 0,
        })
    }

    fn buffer(device: &ID3D12Device, bytes: u64) -> Result<ID3D12Resource> {
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_UPLOAD,
            CreationNodeMask: 1,
            VisibleNodeMask: 1,
            ..Default::default()
        };
        let buffer_desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut buffer: Option<ID3D12Resource> = None;
        // SAFETY: the buffer covers the entire footprint and the upload heap starts in GENERIC_READ.
        unsafe {
            device.CreateCommittedResource(
                &raw const heap,
                D3D12_HEAP_FLAG_NONE,
                &raw const buffer_desc,
                D3D12_RESOURCE_STATE_GENERIC_READ,
                None,
                &raw mut buffer,
            )?;
            buffer.ok_or_else(|| E_FAIL.into())
        }
    }

    fn record(
        device: &ID3D12Device,
        destination: &ID3D12Resource,
        buffer: &ID3D12Resource,
        footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    ) -> Result<(ID3D12CommandAllocator, ID3D12CommandList)> {
        // SAFETY: the upload owns both resources and the allocator until the copy fence completes.
        unsafe {
            let allocator: ID3D12CommandAllocator =
                device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY)?;
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &allocator, None)?;
            let mut dst = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(Some(destination.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            };
            let mut src = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(Some(buffer.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: footprint,
                },
            };
            list.CopyTextureRegion(&raw const dst, 0, 0, 0, &raw const src, None);
            std::mem::ManuallyDrop::drop(&mut src.pResource);
            std::mem::ManuallyDrop::drop(&mut dst.pResource);
            list.Close()?;
            Ok((allocator, list.cast()?))
        }
    }

    fn wait(&self) -> Result<()> {
        // SAFETY: a null event waits synchronously only if this upload buffer is still in use.
        unsafe {
            if self.queue.fence.GetCompletedValue() < self.last_copy {
                self.queue
                    .fence
                    .SetEventOnCompletion(self.last_copy, HANDLE::default())?;
            }
        }
        Ok(())
    }

    fn write(&mut self, pixels: &[u8], value: u64) -> Result<()> {
        if self.row_bytes > self.pitch
            || self.row_bytes.checked_mul(self.rows) != Some(pixels.len())
        {
            return Err(E_FAIL.into());
        }
        self.wait()?;
        let mut mapped = std::ptr::null_mut();
        // SAFETY: the caller checked the complete BGRA extent. RowPitch includes any required padding.
        unsafe {
            self.buffer
                .Map(0, Some(&D3D12_RANGE::default()), Some(&raw mut mapped))?;
            for (i, src) in pixels.chunks_exact(self.row_bytes).enumerate() {
                std::ptr::copy_nonoverlapping(
                    src.as_ptr(),
                    mapped.cast::<u8>().add(i * self.pitch),
                    src.len(),
                );
            }
            self.buffer.Unmap(0, None);
            self.queue
                .commands
                .ExecuteCommandLists(&[Some(self.command.clone())]);
            self.queue.commands.Signal(&self.queue.fence, value)?;
        }
        self.last_copy = value;
        Ok(())
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        if let Err(error) = self.wait() {
            super::super::report_glass_error("DX12 upload completion failed", &error);
        }
    }
}

enum Producer {
    Capture(ID3D11RenderTargetView),
    Upload(Upload),
}

struct Slot {
    released: Option<u64>,
    writer: Producer,
    source: Arc<wgpu::TextureView>,
}

pub(in super::super) struct SharedCapture {
    context: Arc<Context>,
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    capture: ID3D11Device5,
    commands: ID3D11DeviceContext4,
    ready: Fence,
    copy: Option<Arc<CopyQueue>>,
    consumed: Fence,
    slots: [Option<Slot>; 3],
    current: usize,
    sequence: u64,
    pending: bool,
}

impl SharedCapture {
    pub(super) fn new(context: &Arc<Context>, gpu: &GpuGlass) -> Result<Self> {
        // SAFETY: retain owned COM references while the context keeps the HAL device alive.
        let (device, queue) = unsafe {
            let hal = context.device.as_hal::<Dx12>().ok_or(E_FAIL)?;
            (hal.raw_device().clone(), hal.raw_queue().clone())
        };
        // SAFETY: the DXGI adapter and device are live, and both descriptions are returned by value.
        if unsafe { gpu.adapter.GetDesc1()?.AdapterLuid != device.GetAdapterLuid() } {
            return Err(E_FAIL.into());
        }
        let capture = gpu.device.cast()?;
        Ok(Self {
            context: Arc::clone(context),
            copy: None,
            ready: Fence::new(&device, &capture)?,
            consumed: Fence::new(&device, &capture)?,
            device,
            queue,
            capture,
            commands: gpu.context.cast()?,
            slots: Default::default(),
            current: 0,
            sequence: 0,
            pending: false,
        })
    }

    fn description(
        size: (u32, u32),
        format: TextureFormat,
    ) -> Result<(
        D3D12_RESOURCE_DESC,
        windows::Win32::Graphics::Direct3D12::D3D12_HEAP_FLAGS,
    )> {
        let (resource_format, sharing, flags) = match format {
            TextureFormat::Bgra8UnormSrgb => (
                DXGI_FORMAT_B8G8R8A8_TYPELESS,
                D3D12_HEAP_FLAG_NONE,
                D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS,
            ),
            TextureFormat::Rgba8UnormSrgb => (
                DXGI_FORMAT_R8G8B8A8_TYPELESS,
                D3D12_HEAP_FLAG_SHARED,
                D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET
                    | D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS,
            ),
            _ => return Err(E_FAIL.into()),
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(size.0),
            Height: size.1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: resource_format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: flags,
            ..Default::default()
        };
        Ok((desc, sharing))
    }

    fn allocate(&mut self, size: (u32, u32), format: TextureFormat) -> Result<Slot> {
        let (desc, sharing) = Self::description(size, format)?;
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            CreationNodeMask: 1,
            VisibleNodeMask: 1,
            ..Default::default()
        };
        let mut resource: Option<ID3D12Resource> = None;
        // SAFETY: a zero-initialized resource starts in COMMON and is used on this device only.
        let resource = unsafe {
            self.device.CreateCommittedResource(
                &raw const heap,
                sharing,
                &raw const desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &raw mut resource,
            )?;
            resource.ok_or(E_FAIL)?
        };
        let writer = self.writer(format, &resource, &desc)?;
        let source = self.import(size, format, resource);
        Ok(Slot {
            released: None,
            writer,
            source: Arc::new(source),
        })
    }

    fn writer(
        &mut self,
        format: TextureFormat,
        resource: &ID3D12Resource,
        desc: &D3D12_RESOURCE_DESC,
    ) -> Result<Producer> {
        if format == TextureFormat::Bgra8UnormSrgb {
            if self.copy.is_none() {
                self.copy = Some(Arc::new(CopyQueue::new(&self.device)?));
            }
            let copy = Arc::clone(self.copy.as_ref().ok_or(E_FAIL)?);
            return Upload::new(&self.device, copy, resource, desc).map(Producer::Upload);
        }
        let mut target = None;
        // SAFETY: D3D11 opens the same allocation on the matching adapter and the RTV retains it.
        unsafe {
            let handle = OwnedWinHandle(self.device.CreateSharedHandle(
                resource,
                None,
                GENERIC_ALL.0,
                PCWSTR::null(),
            )?);
            let image: ID3D11Texture2D = self.capture.OpenSharedResource1(handle.0)?;
            let view = D3D11_RENDER_TARGET_VIEW_DESC {
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            self.capture.CreateRenderTargetView(
                &image,
                Some(&raw const view),
                Some(&raw mut target),
            )?;
        }
        Ok(Producer::Capture(target.ok_or(E_FAIL)?))
    }

    fn import(
        &self,
        size: (u32, u32),
        format: TextureFormat,
        resource: ID3D12Resource,
    ) -> wgpu::TextureView {
        let texture = wgpu::TextureDescriptor {
            label: Some("Glass capture"),
            size: extent(size),
            dimension: wgpu::TextureDimension::D2,
            format,
            mip_level_count: 1,
            sample_count: 1,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        };
        // SAFETY: descriptor and device match the allocation. Fences order writes before sampling.
        let source = unsafe {
            let raw = wgpu::hal::dx12::Device::texture_from_raw(
                resource,
                texture.format,
                texture.dimension,
                texture.size,
                1,
                1,
            );
            self.context.device.create_texture_from_hal::<Dx12>(
                raw,
                &texture,
                wgpu::TextureUses::empty(),
            )
        };
        source.create_view(&wgpu::TextureViewDescriptor::default())
    }

    pub(in super::super) fn begin(&mut self, size: (u32, u32)) -> Result<ID3D11RenderTargetView> {
        self.acquire(size, TextureFormat::Rgba8UnormSrgb)?;
        match &self.slots[self.current].as_ref().ok_or(E_FAIL)?.writer {
            Producer::Capture(rtv) => Ok(rtv.clone()),
            Producer::Upload(_) => Err(E_FAIL.into()),
        }
    }

    pub(super) fn upload_bgra(&mut self, size: (u32, u32), pixels: &[u8]) -> Result<()> {
        let pitch = size.0.checked_mul(4).ok_or(E_FAIL)?;
        if pixels.len() as u64 != u64::from(pitch) * u64::from(size.1) {
            return Err(E_FAIL.into());
        }
        self.acquire(size, TextureFormat::Bgra8UnormSrgb)?;
        let Producer::Upload(upload) = &mut self.slots[self.current].as_mut().ok_or(E_FAIL)?.writer
        else {
            return Err(E_FAIL.into());
        };
        self.sequence = self.sequence.checked_add(1).ok_or(E_FAIL)?;
        upload.write(pixels, self.sequence)?;
        self.pending = true;
        Ok(())
    }

    fn acquire(&mut self, size: (u32, u32), format: TextureFormat) -> Result<()> {
        if self.pending || size.0 == 0 || size.1 == 0 {
            return Err(E_FAIL.into());
        }
        let count = self.slots.len();
        let reusable = (0..count).map(|i| (self.current + i) % count).find(|&i| {
            self.slots[i].as_mut().is_none_or(|slot| {
                slot.source.texture().size() == extent(size)
                    && slot.source.texture().format() == format
                    && Arc::get_mut(&mut slot.source).is_some()
            })
        });
        self.current = reusable.unwrap_or(self.current);
        if let Some(index) = reusable
            && self.slots[index].is_some()
        {
            self.wait_for_slot(index)?;
        } else {
            self.slots[self.current] = Some(self.allocate(size, format)?);
        }
        Ok(())
    }

    fn wait_for_slot(&mut self, index: usize) -> Result<()> {
        let slot = self.slots[index].as_mut().ok_or(E_FAIL)?;
        // SAFETY: no retained frame can enqueue new reads. A late viewport release
        // needs its own signal after the last redraw on this queue.
        unsafe {
            let value = if let Some(value) = slot.released.take() {
                value
            } else {
                self.sequence = self.sequence.checked_add(1).ok_or(E_FAIL)?;
                self.queue.Signal(&self.consumed.consumer, self.sequence)?;
                self.sequence
            };
            if self.consumed.consumer.GetCompletedValue() < value {
                match &slot.writer {
                    Producer::Capture(_) => {
                        self.commands.Wait(&self.consumed.producer, value)?;
                    }
                    Producer::Upload(upload) => {
                        upload.queue.commands.Wait(&self.consumed.consumer, value)?;
                    }
                }
            }
        }
        Ok(())
    }

    pub(in super::super) fn publish(&mut self) -> Result<()> {
        self.sequence = self.sequence.checked_add(1).ok_or(E_FAIL)?;
        // SAFETY: the caller holds the capture command lock through the crop and signal.
        unsafe {
            self.commands.Signal(&self.ready.producer, self.sequence)?;
            self.commands.Flush();
            self.capture.GetDeviceRemovedReason()?;
        }
        self.pending = true;
        Ok(())
    }

    pub(in super::super) fn pending(&self) -> bool {
        self.pending
    }

    pub(in super::super) fn discard(&mut self) {
        self.pending = false;
    }

    pub(super) fn source(&self, context: &Arc<Context>) -> Result<Arc<wgpu::TextureView>> {
        if !Arc::ptr_eq(context, &self.context) || !self.pending {
            return Err(E_FAIL.into());
        }
        let slot = self.slots[self.current].as_ref().ok_or(E_FAIL)?;
        Ok(Arc::clone(&slot.source))
    }

    pub(super) fn submit(&mut self, command: wgpu::CommandBuffer) -> Result<()> {
        let context = &self.context;
        let _lock = context.submission.lock().map_err(failure)?;
        let mut released = false;
        for slot in self.slots.iter_mut().flatten() {
            if slot.released.is_none() && Arc::get_mut(&mut slot.source).is_some() {
                if !released {
                    // SAFETY: all reads of these unreferenced slots have been submitted on this queue.
                    unsafe {
                        self.queue.Signal(&self.consumed.consumer, self.sequence)?;
                    }
                    released = true;
                }
                slot.released = Some(self.sequence);
            }
        }
        // SAFETY: the shared fence signal has been flushed before the first DX12 sample.
        unsafe {
            let ready = match &self.slots[self.current].as_ref().ok_or(E_FAIL)?.writer {
                Producer::Capture(_) => &self.ready.consumer,
                Producer::Upload(upload) => &upload.queue.fence,
            };
            self.queue.Wait(ready, self.sequence)?;
            context.queue.submit([command]);
        }
        self.current = (self.current + 1) % self.slots.len();
        self.pending = false;
        Ok(())
    }
}
