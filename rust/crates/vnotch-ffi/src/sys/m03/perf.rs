//! Win32 DXGI adapter probe, PDH GPU utilization sampler, OS process/memory telemetry, and `PerfMonitorHost`.

use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex as StdMutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use parking_lot::Mutex;
use vnotch_core::VnCoreError;
use vnotch_core::perf::{
    AllocRateSample, DiagnosticLogEntry, HardwareProfile, NetworkInterfaceTotals, PERF_PRESET_ECO,
    PerfHealthLevel, PerfMonitorCore, PerfSampleInput, PerfSnapshot, PerfTimestamp,
    RuntimeLogInput, SystemMemoryInfo, SystemMonitorState, classify_hardware_tier,
    compute_smoothed_alloc_rate, normalize_memory_info, score_gpu_adapter, step_cpu_sample,
    step_network_sample,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1,
};
use windows_sys::Win32::Foundation::{FILETIME, NO_ERROR};
use windows_sys::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};
use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::Performance::{
    PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE,
    PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery,
    PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW, QueryPerformanceCounter,
    QueryPerformanceFrequency,
};
const PDH_FMT_NOCAP100: u32 = 0x0000_8000;
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows_sys::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::SystemInformation::{
    GetPhysicallyInstalledSystemMemory, GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows_sys::Win32::System::Threading::{
    ALL_PROCESSOR_GROUPS, GetActiveProcessorCount, GetCurrentProcess, GetCurrentProcessId,
    GetProcessHandleCount, GetProcessTimes, GetSystemTimes,
};

use super::win32::{Win32Clock, to_wide_null};
use vnotch_core::seam::Clock;

/// Internal CPU metrics sampler state.
#[derive(Debug, Clone, Copy, Default)]
pub struct VnSystemMetricsState {
    /// Last sampled process kernel+user 100ns ticks.
    pub process_time: u64,
    /// Last sampled system idle 100ns ticks.
    pub idle_time: u64,
    /// Last sampled system kernel 100ns ticks.
    pub kernel_time: u64,
    /// Last sampled system user 100ns ticks.
    pub user_time: u64,
    /// Last QPC timestamp.
    pub timestamp: i64,
    /// Smoothed process CPU percent.
    pub process_cpu: f64,
    /// Smoothed global CPU percent.
    pub global_cpu: f64,
}

/// Internal system metrics snapshot.
#[derive(Debug, Clone, Copy, Default)]
pub struct VnSystemMetricsSnapshot {
    /// Smoothed process CPU percent.
    pub process_cpu: f64,
    /// Smoothed global CPU percent.
    pub global_cpu: f64,
    /// Process working set bytes.
    pub working_set: u64,
    /// System physical RAM used bytes.
    pub ram_used: u64,
    /// System physical RAM total bytes.
    pub ram_total: u64,
    /// System physical RAM utilization percent.
    pub ram_percent: f64,
    /// Process GPU utilization percent.
    pub process_gpu: f64,
    /// Global GPU utilization percent.
    pub global_gpu: f64,
}

/// Enumerates hardware DXGI adapters and selects the highest-scoring adapter `(name, vram_bytes)`.
///
/// # Errors
/// Returns `VnCoreError::Failure` if `CreateDXGIFactory1` fails.
pub fn find_best_gpu_adapter() -> Result<(String, u64), VnCoreError> {
    // SAFETY: `CreateDXGIFactory1` returns an owned COM `IDXGIFactory1` interface pointer.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }
        .map_err(|e| VnCoreError::Failure(format!("CreateDXGIFactory1 failed: {e}")))?;
    let mut best_name = String::new();
    let mut best_vram = 0u64;
    let mut best_score = -1i64;
    let mut idx = 0u32;
    // SAFETY: `EnumAdapters1` and `GetDesc1` operate on valid COM adapter interfaces returned by `factory`.
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(idx) } {
        idx += 1;
        // SAFETY: `GetDesc1` initializes and populates `DXGI_ADAPTER_DESC1`.
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if (desc.Flags & u32::try_from(DXGI_ADAPTER_FLAG_SOFTWARE.0).unwrap_or(2)) != 0 {
            continue;
        }
        let nul_pos = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..nul_pos])
            .trim()
            .to_owned();
        let vram = u64::try_from(desc.DedicatedVideoMemory).unwrap_or(0);
        let score = score_gpu_adapter(&name, vram);
        if score > best_score {
            best_score = score;
            best_vram = vram;
            best_name = name;
        }
    }
    Ok((best_name, best_vram))
}

/// Probes host RAM, logical cores, DXGI VRAM, and battery presence to recommend a preset ID (`0..=3`).
#[must_use]
pub fn recommend_hardware_tier() -> i32 {
    let Ok((_, total, _, _)) = sample_global_memory() else {
        return PERF_PRESET_ECO;
    };
    let ram_gib = total / (1024 * 1024 * 1024);
    // SAFETY: `GetActiveProcessorCount` takes constant `ALL_PROCESSOR_GROUPS`.
    let cores = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
    let logical_cores = cores.max(1);
    let vram_mib = find_best_gpu_adapter().map_or(0, |(_, b)| b / (1024 * 1024));
    let mut power = SYSTEM_POWER_STATUS {
        ACLineStatus: 0,
        BatteryFlag: 255,
        BatteryLifePercent: 0,
        SystemStatusFlag: 0,
        BatteryLifeTime: 0,
        BatteryFullLifeTime: 0,
    };
    // SAFETY: `power` is valid stack struct passed to `GetSystemPowerStatus`.
    let power_ok = unsafe { GetSystemPowerStatus(&raw mut power) } != 0;
    let has_battery = power_ok && power.BatteryFlag != 128 && power.BatteryFlag != 255;
    classify_hardware_tier(HardwareProfile {
        ram_gib,
        logical_cores,
        dedicated_vram_mib: vram_mib,
        has_battery,
    })
}

/// Queries Win32 `GlobalMemoryStatusEx`, returning `(used, total, avail, load_percent)`.
///
/// # Errors
/// Returns `VnCoreError::Failure` if `GlobalMemoryStatusEx` fails.
pub fn sample_global_memory() -> Result<(u64, u64, u64, f64), VnCoreError> {
    let mut ms = MEMORYSTATUSEX {
        dwLength: u32::try_from(size_of::<MEMORYSTATUSEX>()).unwrap_or(64),
        dwMemoryLoad: 0,
        ullTotalPhys: 0,
        ullAvailPhys: 0,
        ullTotalPageFile: 0,
        ullAvailPageFile: 0,
        ullTotalVirtual: 0,
        ullAvailVirtual: 0,
        ullAvailExtendedVirtual: 0,
    };
    // SAFETY: `ms.dwLength` is initialized to `size_of::<MEMORYSTATUSEX>()`.
    if unsafe { GlobalMemoryStatusEx(&raw mut ms) } == 0 {
        return Err(VnCoreError::Failure(
            "GlobalMemoryStatusEx failed".to_owned(),
        ));
    }
    let used = ms.ullTotalPhys.saturating_sub(ms.ullAvailPhys);
    let percent = f64::from(ms.dwMemoryLoad).clamp(0.0, 100.0);
    Ok((used, ms.ullTotalPhys, ms.ullAvailPhys, percent))
}

/// Samples process OS thread count (cached for 2s) and current process handle count.
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `stopwatch_freq <= 0`.
#[allow(
    clippy::cast_precision_loss,
    reason = "QPC tick deltas fit well within f64 52-bit mantissa"
)]
pub fn sample_thread_and_handle_counts(
    now_ticks: i64,
    last_thread_ticks: &mut i64,
    cached_thread_count: &mut i32,
    stopwatch_freq: i64,
) -> Result<(i32, i32), VnCoreError> {
    if stopwatch_freq <= 0 {
        return Err(VnCoreError::InvalidArg("stopwatch_freq must be positive"));
    }
    let elapsed_s = (now_ticks - *last_thread_ticks) as f64 / stopwatch_freq as f64;
    if *last_thread_ticks == 0 || elapsed_s >= 10.0 {
        if let Some(count) = count_current_process_threads() {
            *cached_thread_count = count;
        }
        *last_thread_ticks = now_ticks;
    }
    let mut handles = 0u32;
    // SAFETY: `GetCurrentProcess` returns pseudo-handle; `handles` is valid stack out-param.
    let ok = unsafe { GetProcessHandleCount(GetCurrentProcess(), &raw mut handles) };
    let handle_count = if ok != 0 {
        i32::try_from(handles).unwrap_or(i32::MAX)
    } else {
        0
    };
    Ok((*cached_thread_count, handle_count))
}

fn count_current_process_threads() -> Option<i32> {
    // SAFETY: Taking a thread snapshot does not dereference any caller pointer.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if snap == -1isize as windows_sys::Win32::Foundation::HANDLE || snap.is_null() {
        return None;
    }
    // SAFETY: `GetCurrentProcessId` takes no parameters.
    let pid = unsafe { GetCurrentProcessId() };
    let mut te = THREADENTRY32 {
        dwSize: u32::try_from(size_of::<THREADENTRY32>()).unwrap_or(28),
        cntUsage: 0,
        th32ThreadID: 0,
        th32OwnerProcessID: 0,
        tpBasePri: 0,
        tpDeltaPri: 0,
        dwFlags: 0,
    };
    let mut count = 0i32;
    // SAFETY: `snap` is a valid snapshot handle and `te.dwSize` is initialized.
    if unsafe { Thread32First(snap, &raw mut te) } != 0 {
        loop {
            if te.th32OwnerProcessID == pid {
                count += 1;
            }
            te.dwSize = u32::try_from(size_of::<THREADENTRY32>()).unwrap_or(28);
            // SAFETY: Continuing enumeration over valid `snap`.
            if unsafe { Thread32Next(snap, &raw mut te) } == 0 {
                break;
            }
        }
    }
    // SAFETY: `snap` was returned by `CreateToolhelp32Snapshot`.
    unsafe {
        let _ = windows_sys::Win32::Foundation::CloseHandle(snap);
    }
    (count > 0).then_some(count)
}

const fn filetime_ticks(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

/// Samples CPU, working set, and system RAM into `VnSystemMetricsSnapshot`.
pub fn sample_system_metrics(state: &mut VnSystemMetricsState) -> VnSystemMetricsSnapshot {
    let mut out = VnSystemMetricsSnapshot::default();
    let (now, freq) = query_qpc();
    sample_proc_cpu_into(state, now, freq, &mut out);
    sample_sys_cpu_into(state, &mut out);
    if let Ok((used, total, _, percent)) = sample_global_memory() {
        out.ram_total = total;
        out.ram_used = used;
        out.ram_percent = percent;
    }
    let mut pmc = PROCESS_MEMORY_COUNTERS {
        cb: u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS>()).unwrap_or(0),
        PageFaultCount: 0,
        PeakWorkingSetSize: 0,
        WorkingSetSize: 0,
        QuotaPeakPagedPoolUsage: 0,
        QuotaPagedPoolUsage: 0,
        QuotaPeakNonPagedPoolUsage: 0,
        QuotaNonPagedPoolUsage: 0,
        PagefileUsage: 0,
        PeakPagefileUsage: 0,
    };
    // SAFETY: `pmc.cb` matches `size_of::<PROCESS_MEMORY_COUNTERS>()` for `GetCurrentProcess()`.
    if unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &raw mut pmc, pmc.cb) } != 0 {
        out.working_set = u64::try_from(pmc.WorkingSetSize).unwrap_or(0);
    }
    out
}

fn query_qpc() -> (i64, i64) {
    let mut now = 0i64;
    let mut freq = 0i64;
    // SAFETY: `now` and `freq` are valid stack `i64` out-parameters.
    unsafe {
        let _ = QueryPerformanceCounter(&raw mut now);
        let _ = QueryPerformanceFrequency(&raw mut freq);
    }
    (now, freq)
}

#[allow(
    clippy::cast_precision_loss,
    reason = "FILETIME and QPC deltas fit well within f64 52-bit mantissa"
)]
fn sample_proc_cpu_into(
    state: &mut VnSystemMetricsState,
    now: i64,
    freq: i64,
    out: &mut VnSystemMetricsSnapshot,
) {
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut c, mut e, mut k, mut u) = (zero, zero, zero, zero);
    // SAFETY: Stack-allocated `FILETIME` structs passed to `GetProcessTimes`.
    if unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &raw mut c,
            &raw mut e,
            &raw mut k,
            &raw mut u,
        )
    } != 0
    {
        let total = filetime_ticks(k).saturating_add(filetime_ticks(u));
        let seconds = if freq > 0 {
            (now - state.timestamp) as f64 / freq as f64
        } else {
            0.0
        };
        if state.timestamp != 0 && seconds > 0.005 && total >= state.process_time {
            // SAFETY: `GetActiveProcessorCount` takes constant `ALL_PROCESSOR_GROUPS`.
            let procs = f64::from(unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) }.max(1));
            let raw = (((total - state.process_time) as f64) / 100_000.0 / seconds / procs)
                .clamp(0.0, 100.0);
            state.process_cpu = state.process_cpu * 0.88 + raw * 0.12;
        }
        state.timestamp = now;
        state.process_time = total;
        out.process_cpu = if state.process_cpu < 0.05 {
            0.0
        } else {
            state.process_cpu
        };
    }
}

#[allow(
    clippy::cast_precision_loss,
    reason = "System FILETIME deltas fit well within f64 52-bit mantissa"
)]
fn sample_sys_cpu_into(state: &mut VnSystemMetricsState, out: &mut VnSystemMetricsSnapshot) {
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut i, mut k, mut u) = (zero, zero, zero);
    // SAFETY: Stack-allocated `FILETIME` structs passed to `GetSystemTimes`.
    if unsafe { GetSystemTimes(&raw mut i, &raw mut k, &raw mut u) } != 0 {
        let (it, kt, ut) = (filetime_ticks(i), filetime_ticks(k), filetime_ticks(u));
        if state.idle_time != 0
            && it >= state.idle_time
            && kt >= state.kernel_time
            && ut >= state.user_time
        {
            let total = (kt - state.kernel_time).saturating_add(ut - state.user_time);
            let inactive = it - state.idle_time;
            if total > 0 {
                let busy = total.saturating_sub(inactive) as f64;
                let pct = (100.0 * busy / total as f64).clamp(0.0, 100.0);
                state.global_cpu = state.global_cpu * 0.88 + pct * 0.12;
            }
        }
        state.idle_time = it;
        state.kernel_time = kt;
        state.user_time = ut;
        out.global_cpu = state.global_cpu;
    }
}

/// Exclusive Win32 PDH GPU utilization sampler (closes PDH query on `Drop`).
pub struct PdhGpuSampler {
    query: isize,
    counter: isize,
    buffer: Vec<u64>,
    next_retry_ms: u64,
}

impl Default for PdhGpuSampler {
    fn default() -> Self {
        Self::new()
    }
}

impl PdhGpuSampler {
    /// Creates an uninitialized PDH GPU sampler (lazy-opens on first `sample` call).
    #[must_use]
    pub const fn new() -> Self {
        Self {
            query: 0,
            counter: 0,
            buffer: Vec::new(),
            next_retry_ms: 0,
        }
    }

    /// Closes any active PDH query and releases large buffers.
    pub fn reset(&mut self) {
        if self.query != 0 {
            // SAFETY: `self.query` is a valid `PDH_HQUERY` opened by `PdhOpenQueryW`.
            unsafe {
                let _ = PdhCloseQuery(self.query as PDH_HQUERY);
            }
        }
        self.query = 0;
        self.counter = 0;
        self.next_retry_ms = 0;
        self.buffer = Vec::new();
    }

    /// Samples process and global GPU utilization `[0.0, 100.0]`.
    pub fn sample(&mut self) -> (f64, f64) {
        if self.query == 0 && !self.try_open() {
            return (0.0, 0.0);
        }
        // SAFETY: `self.query` is non-zero open PDH query handle.
        if unsafe { PdhCollectQueryData(self.query as PDH_HQUERY) } != 0 {
            self.schedule_retry(5_000);
            return (0.0, 0.0);
        }
        self.read_counter_array().unwrap_or_else(|| {
            self.schedule_retry(5_000);
            (0.0, 0.0)
        })
    }

    fn schedule_retry(&mut self, delay_ms: u64) {
        self.reset();
        // SAFETY: `GetTickCount64` has no preconditions.
        self.next_retry_ms = unsafe { GetTickCount64() }.saturating_add(delay_ms);
    }

    fn try_open(&mut self) -> bool {
        // SAFETY: `GetTickCount64` has no preconditions.
        let now = unsafe { GetTickCount64() };
        if now < self.next_retry_ms {
            return false;
        }
        let Ok(path) = to_wide_null(r"\GPU Engine(*)\Utilization Percentage") else {
            return false;
        };
        let mut q: PDH_HQUERY = null_mut();
        let mut c: PDH_HCOUNTER = null_mut();
        // SAFETY: Opening PDH query and adding English counter with stack output handles.
        let open_ok = unsafe { PdhOpenQueryW(std::ptr::null(), 0, &raw mut q) } == 0
            && unsafe { PdhAddEnglishCounterW(q, path.as_ptr(), 0, &raw mut c) } == 0;
        if !open_ok {
            if !q.is_null() {
                // SAFETY: `q` was opened by `PdhOpenQueryW` before failing `PdhAddEnglishCounterW`.
                unsafe {
                    let _ = PdhCloseQuery(q);
                }
            }
            self.next_retry_ms = now.saturating_add(60_000);
            return false;
        }
        // SAFETY: Initial collection primes rate counters (second call computes utilization).
        unsafe {
            let _ = PdhCollectQueryData(q);
        }
        self.query = q as isize;
        self.counter = c as isize;
        false
    }

    fn read_counter_array(&mut self) -> Option<(f64, f64)> {
        let format = PDH_FMT_DOUBLE | PDH_FMT_NOCAP100;
        let mut count = 0u32;
        let mut bytes = u32::try_from(self.buffer.len() * size_of::<u64>()).unwrap_or(0);
        let mut status = if bytes > 0 {
            // SAFETY: `self.buffer` has at least `bytes` capacity and 8-byte alignment.
            unsafe {
                PdhGetFormattedCounterArrayW(
                    self.counter as PDH_HCOUNTER,
                    format,
                    &raw mut bytes,
                    &raw mut count,
                    self.buffer
                        .as_mut_ptr()
                        .cast::<PDH_FMT_COUNTERVALUE_ITEM_W>(),
                )
            }
        } else {
            PDH_MORE_DATA
        };
        if status == PDH_MORE_DATA {
            (status, count) = self.grow_and_reread(format)?;
        }
        if status != 0 || count == 0 {
            return None;
        }
        let result = sum_gpu_items(&self.buffer, count as usize);
        let cap_bytes = self.buffer.capacity().saturating_mul(size_of::<u64>());
        let used_bytes = usize::try_from(bytes).unwrap_or(0);
        if cap_bytes > 512 * 1024 && used_bytes.saturating_mul(2) < cap_bytes {
            let keep_words = used_bytes.div_ceil(size_of::<u64>());
            self.buffer.truncate(keep_words);
            self.buffer.shrink_to_fit();
        }
        Some(result)
    }

    fn grow_and_reread(&mut self, format: u32) -> Option<(u32, u32)> {
        let mut bytes = 0u32;
        let mut count = 0u32;
        // SAFETY: Querying required byte length with `null_mut()` per PDH contract.
        let probe = unsafe {
            PdhGetFormattedCounterArrayW(
                self.counter as PDH_HCOUNTER,
                format,
                &raw mut bytes,
                &raw mut count,
                null_mut(),
            )
        };
        if probe != PDH_MORE_DATA || bytes == 0 || bytes > 16 * 1024 * 1024 {
            return None;
        }
        let words = (bytes as usize).div_ceil(size_of::<u64>());
        self.buffer.resize(words, 0);
        bytes = u32::try_from(self.buffer.len() * size_of::<u64>()).unwrap_or(u32::MAX);
        // SAFETY: `self.buffer` is resized to at least `bytes` and 8-byte aligned.
        let status = unsafe {
            PdhGetFormattedCounterArrayW(
                self.counter as PDH_HCOUNTER,
                format,
                &raw mut bytes,
                &raw mut count,
                self.buffer
                    .as_mut_ptr()
                    .cast::<PDH_FMT_COUNTERVALUE_ITEM_W>(),
            )
        };
        Some((status, count))
    }
}

impl Drop for PdhGpuSampler {
    fn drop(&mut self) {
        self.reset();
    }
}

const ENGTYPE_3D_U16: [u16; 10] = [
    b'e' as u16,
    b'n' as u16,
    b'g' as u16,
    b't' as u16,
    b'y' as u16,
    b'p' as u16,
    b'e' as u16,
    b'_' as u16,
    b'3' as u16,
    b'D' as u16,
];
const ENGTYPE_COMPUTE_U16: [u16; 15] = [
    b'e' as u16,
    b'n' as u16,
    b'g' as u16,
    b't' as u16,
    b'y' as u16,
    b'p' as u16,
    b'e' as u16,
    b'_' as u16,
    b'C' as u16,
    b'o' as u16,
    b'm' as u16,
    b'p' as u16,
    b'u' as u16,
    b't' as u16,
    b'e' as u16,
];
const ENGTYPE_VR_U16: [u16; 10] = [
    b'e' as u16,
    b'n' as u16,
    b'g' as u16,
    b't' as u16,
    b'y' as u16,
    b'p' as u16,
    b'e' as u16,
    b'_' as u16,
    b'V' as u16,
    b'R' as u16,
];

fn encode_pid_prefix_u16(mut pid: u32, out: &mut [u16; 20]) -> usize {
    out[0] = u16::from(b'p');
    out[1] = u16::from(b'i');
    out[2] = u16::from(b'd');
    out[3] = u16::from(b'_');
    let mut digits = [0u16; 12];
    let mut dlen = 0usize;
    if pid == 0 {
        digits[0] = u16::from(b'0');
        dlen = 1;
    } else {
        while pid > 0 {
            digits[dlen] = u16::try_from(u32::from(b'0') + (pid % 10)).unwrap_or(u16::from(b'0'));
            pid /= 10;
            dlen += 1;
        }
    }
    for i in 0..dlen {
        out[4 + i] = digits[dlen - 1 - i];
    }
    out[4 + dlen] = u16::from(b'_');
    5 + dlen
}

fn u16_contains(hay: &[u16], needle: &[u16]) -> bool {
    hay.len() >= needle.len() && hay.windows(needle.len()).any(|w| w == needle)
}

fn is_tracked_gpu_engine(name: &[u16]) -> bool {
    u16_contains(name, &ENGTYPE_3D_U16)
        || u16_contains(name, &ENGTYPE_COMPUTE_U16)
        || u16_contains(name, &ENGTYPE_VR_U16)
}

fn sum_gpu_items(buffer: &[u64], count: usize) -> (f64, f64) {
    let mut pid_buf = [0u16; 20];
    // SAFETY: `GetCurrentProcessId` takes no parameters.
    let pid_len = encode_pid_prefix_u16(unsafe { GetCurrentProcessId() }, &mut pid_buf);
    let pid_prefix = &pid_buf[..pid_len];
    let mut proc_gpu = 0.0f64;
    let mut global_gpu = 0.0f64;
    let ptr = buffer.as_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
    for idx in 0..count {
        // SAFETY: `idx < count` within `buffer` populated by `PdhGetFormattedCounterArrayW`.
        let item = unsafe { &*ptr.add(idx) };
        let cstatus = item.FmtValue.CStatus;
        if item.szName.is_null()
            || (cstatus != PDH_CSTATUS_VALID_DATA && cstatus != PDH_CSTATUS_NEW_DATA)
        {
            continue;
        }
        // SAFETY: `item.szName` is a valid NUL-terminated UTF-16 PDH instance name inside `buffer`.
        let name = unsafe { wide_ptr_to_slice(item.szName) };
        if !is_tracked_gpu_engine(name) {
            continue;
        }
        // SAFETY: `PDH_FMT_DOUBLE` selects `doubleValue` field of the PDH union.
        let val = unsafe { item.FmtValue.Anonymous.doubleValue };
        if val.is_finite() && val >= 0.0 {
            global_gpu += val;
            if name.starts_with(pid_prefix) {
                proc_gpu += val;
            }
        }
    }
    (proc_gpu.clamp(0.0, 100.0), global_gpu.clamp(0.0, 100.0))
}

unsafe fn wide_ptr_to_slice<'a>(ptr: *const u16) -> &'a [u16] {
    let mut len = 0usize;
    // SAFETY: `ptr` is NUL-terminated; bounded at 1024 code units as defensive cap.
    while len < 1024 && unsafe { *ptr.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: `len` code units up to NUL are readable within `buffer`.
    unsafe { std::slice::from_raw_parts(ptr, len) }
}

static LEGACY_PDH: Mutex<PdhGpuSampler> = Mutex::new(PdhGpuSampler::new());

/// Process-wide legacy PDH sampler mutex (used only by ABI 2.1 `vn_gpu_monitor_*` shims).
pub fn legacy_pdh_sample() -> (f64, f64) {
    LEGACY_PDH.lock().sample()
}

/// Resets the legacy PDH GPU query (`vn_gpu_monitor_reset`).
pub fn legacy_pdh_reset() {
    LEGACY_PDH.lock().reset();
}

/// Stateful host for an ABI 2.2 `PerfMonitorHandle` owning [`PerfMonitorCore`] + lazy PDH worker thread.
pub struct PerfMonitorHost {
    core: Mutex<PerfMonitorCore>,
    start_mono_ms: u64,
    metrics_state: Mutex<SystemSamplerState>,
    gpu_packed: Arc<AtomicU64>,
    gpu_wake: Arc<(StdMutex<()>, Condvar)>,
    gpu_stop: Arc<AtomicBool>,
    gpu_paused: Arc<AtomicBool>,
    gpu_thread: Mutex<Option<JoinHandle<()>>>,
    best_gpu_vram: u64,
}

fn pack_gpu_usage(proc_gpu: f64, global_gpu: f64) -> u64 {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "GPU utilization [0..=100] packs as f32 lo/hi inside AtomicU64"
    )]
    let lo = u64::from((proc_gpu as f32).to_bits());
    #[allow(
        clippy::cast_possible_truncation,
        reason = "GPU utilization [0..=100] packs as f32 lo/hi inside AtomicU64"
    )]
    let hi = u64::from((global_gpu as f32).to_bits());
    lo | (hi << 32)
}

fn unpack_gpu_usage(bits: u64) -> (f64, f64) {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Lower 32 bits store f32 bit-pattern"
    )]
    let lo = f32::from_bits((bits & 0xFFFF_FFFF) as u32);
    let hi = f32::from_bits((bits >> 32) as u32);
    (f64::from(lo), f64::from(hi))
}

struct SystemSamplerState {
    metrics: VnSystemMetricsState,
    last_thread_ticks: i64,
    cached_thread_count: i32,
    last_allocated_bytes: i64,
    last_alloc_sample_ticks: i64,
    smoothed_alloc_bytes_per_sec: f64,
}

impl PerfMonitorHost {
    /// Creates a new `PerfMonitorHost`, deferring PDH GPU sampler thread startup while paused.
    #[must_use]
    pub fn new(start_paused: bool) -> Self {
        let mono_ms = Win32Clock.monotonic_ms();
        let utc_ticks = Win32Clock.utc_ticks();
        let best_gpu_vram = find_best_gpu_adapter().map_or(0, |(_, vram)| vram);
        let gpu_packed = Arc::new(AtomicU64::new(0));
        let gpu_wake = Arc::new((StdMutex::new(()), Condvar::new()));
        let gpu_stop = Arc::new(AtomicBool::new(false));
        let gpu_paused = Arc::new(AtomicBool::new(start_paused));
        let handle = (!start_paused).then(|| {
            spawn_gpu_sampler_thread(
                Arc::clone(&gpu_packed),
                Arc::clone(&gpu_wake),
                Arc::clone(&gpu_stop),
                Arc::clone(&gpu_paused),
            )
        });
        Self {
            core: Mutex::new(PerfMonitorCore::new(mono_ms, utc_ticks, 0)),
            start_mono_ms: mono_ms,
            metrics_state: Mutex::new(SystemSamplerState {
                metrics: VnSystemMetricsState::default(),
                last_thread_ticks: 0,
                cached_thread_count: 0,
                last_allocated_bytes: 0,
                last_alloc_sample_ticks: 0,
                smoothed_alloc_bytes_per_sec: 0.0,
            }),
            gpu_packed,
            gpu_wake,
            gpu_stop,
            gpu_paused,
            gpu_thread: Mutex::new(handle),
            best_gpu_vram,
        }
    }

    /// Enables or pauses the background PDH GPU sampling thread (spawning lazily on first enable).
    pub fn set_gpu_sampling(&self, enable: bool) {
        if enable {
            let mut slot = self.gpu_thread.lock();
            if slot.is_none() && !self.gpu_stop.load(Ordering::Acquire) {
                *slot = Some(spawn_gpu_sampler_thread(
                    Arc::clone(&self.gpu_packed),
                    Arc::clone(&self.gpu_wake),
                    Arc::clone(&self.gpu_stop),
                    Arc::clone(&self.gpu_paused),
                ));
            }
        }
        let _guard = self.gpu_wake.0.lock();
        self.gpu_paused.store(!enable, Ordering::Release);
        self.gpu_wake.1.notify_all();
    }

    /// Lock-free O(1) read of the latest `(process_gpu_percent, global_gpu_percent)` pair.
    #[must_use]
    pub fn gpu_usage(&self) -> (f64, f64) {
        if self.gpu_paused.load(Ordering::Acquire) {
            return (0.0, 0.0);
        }
        unpack_gpu_usage(self.gpu_packed.load(Ordering::Acquire))
    }

    /// Executes one full diagnostics sampling + anomaly evaluation tick.
    #[must_use]
    pub fn tick(&self, input: &PerfSampleInput) -> PerfSnapshot {
        let mut snap = PerfSnapshot {
            fps: input.fps,
            refresh_rate_hz: input.hz,
            frame_time_ms: input.frame_time_ms,
            dispatcher_latency_ms: input.dispatcher_latency_ms,
            dedicated_vram_bytes: self.best_gpu_vram,
            managed_heap_bytes: input.managed_heap_bytes,
            gc_gen0_count: input.gc_gen0,
            gc_gen1_count: input.gc_gen1,
            gc_gen2_count: input.gc_gen2,
            net_down_bytes_per_sec: input.net_down_bytes_per_sec,
            net_up_bytes_per_sec: input.net_up_bytes_per_sec,
            ..PerfSnapshot::default()
        };
        self.populate_os_metrics(&mut snap, input.total_allocated_bytes);
        let (proc_gpu, glob_gpu) = self.gpu_usage();
        snap.process_gpu_percent = proc_gpu;
        snap.global_gpu_percent = glob_gpu;
        let ts = PerfTimestamp {
            mono_ms: Win32Clock.monotonic_ms(),
            utc_ticks: Win32Clock.utc_ticks(),
        };
        self.core.lock().record_sample(input, &mut snap, ts);
        snap
    }

    /// Evaluates anomalies over caller-supplied deterministic OS/render inputs without reading OS counters.
    #[must_use]
    pub fn sample_snapshot_with_inputs(
        &self,
        input: &PerfSampleInput,
        mut snap: PerfSnapshot,
        ts: PerfTimestamp,
    ) -> PerfSnapshot {
        snap.dedicated_vram_bytes = self.best_gpu_vram;
        let effective_ts = PerfTimestamp {
            mono_ms: self.start_mono_ms.saturating_add(ts.mono_ms),
            utc_ticks: if ts.utc_ticks != 0 {
                ts.utc_ticks
            } else {
                Win32Clock.utc_ticks()
            },
        };
        self.core
            .lock()
            .sample_snapshot_with_inputs(input, &mut snap, effective_ts);
        snap
    }

    fn populate_os_metrics(&self, snap: &mut PerfSnapshot, total_allocated_bytes: i64) {
        let (now, freq) = query_qpc();
        let mut st = self.metrics_state.lock();
        let st_ref = &mut *st;
        let sys = sample_system_metrics(&mut st_ref.metrics);
        snap.process_cpu_percent = sys.process_cpu;
        snap.global_cpu_percent = sys.global_cpu;
        snap.process_working_set_bytes = sys.working_set;
        snap.process_private_bytes = sample_process_private_bytes();
        snap.global_ram_used_bytes = sys.ram_used;
        snap.global_ram_total_bytes = sys.ram_total;
        snap.global_ram_avail_bytes = sys.ram_total.saturating_sub(sys.ram_used);
        snap.global_ram_percent = sys.ram_percent;
        update_alloc_rate(st_ref, total_allocated_bytes, now, freq);
        snap.alloc_bytes_per_sec = st_ref.smoothed_alloc_bytes_per_sec;
        if let Ok((threads, handles)) = sample_thread_and_handle_counts(
            now,
            &mut st_ref.last_thread_ticks,
            &mut st_ref.cached_thread_count,
            freq,
        ) {
            snap.process_thread_count = threads;
            snap.process_handle_count = handles;
        }
    }

    /// Pushes a runtime log entry if rate/verbose limits allow.
    #[must_use]
    pub fn push_log(&self, severity: PerfHealthLevel, category: &str, message: &str) -> bool {
        let ts = PerfTimestamp {
            mono_ms: Win32Clock.monotonic_ms(),
            utc_ticks: Win32Clock.utc_ticks(),
        };
        self.core.lock().push_runtime_log(
            RuntimeLogInput {
                severity,
                category,
                message,
            },
            ts,
        )
    }

    /// Unconditionally appends a log entry to diagnostic (`false`) or service (`true`) ring buffer.
    pub fn push_direct_log(&self, is_service: bool, entry: RuntimeLogInput<'_>) {
        self.core
            .lock()
            .push_direct_log(is_service, entry, Win32Clock.utc_ticks());
    }

    /// Serializes diagnostic or service logs to Tier 2 `postcard` bytes.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` if `postcard` encoding fails.
    pub fn encode_logs_postcard(&self, is_service: bool) -> Result<Vec<u8>, VnCoreError> {
        self.core.lock().encode_logs_postcard(is_service)
    }

    /// Reads the latest diagnostic alert without copying the log ring.
    pub fn latest_health_alert(&self) -> u8 {
        self.core.lock().latest_health_alert()
    }

    /// Returns a cloned snapshot of logs.
    #[must_use]
    pub fn get_logs(&self, is_service: bool) -> Vec<DiagnosticLogEntry> {
        self.core.lock().get_logs(is_service)
    }

    /// Clears diagnostic or service logs.
    pub fn clear_logs(&self, is_service: bool) {
        self.core
            .lock()
            .clear_logs(is_service, Win32Clock.utc_ticks());
    }

    /// Updates verbose log capture reference count.
    #[must_use]
    pub fn set_verbose(&self, enable: bool) -> bool {
        self.core.lock().set_verbose_capture(enable)
    }
}

impl Drop for PerfMonitorHost {
    fn drop(&mut self) {
        {
            let _guard = self.gpu_wake.0.lock();
            self.gpu_stop.store(true, Ordering::Release);
            self.gpu_wake.1.notify_all();
        }
        if let Some(handle) = self.gpu_thread.lock().take() {
            let _ = handle.join();
        }
    }
}

fn spawn_gpu_sampler_thread(
    packed: Arc<AtomicU64>,
    wake: Arc<(StdMutex<()>, Condvar)>,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("vnotch-pdh-gpu".to_owned())
        .stack_size(256 * 1024)
        .spawn(move || {
            let mut sampler = PdhGpuSampler::new();
            while !stop.load(Ordering::Acquire) {
                if paused.load(Ordering::Acquire) {
                    sampler.reset();
                    packed.store(0, Ordering::Release);
                    let Ok(guard) = wake.0.lock() else {
                        break;
                    };
                    drop(wake.1.wait_while(guard, |()| {
                        paused.load(Ordering::Acquire) && !stop.load(Ordering::Acquire)
                    }));
                    continue;
                }
                let sample = sampler.sample();
                packed.store(pack_gpu_usage(sample.0, sample.1), Ordering::Release);
                let Ok(guard) = wake.0.lock() else {
                    break;
                };
                if stop.load(Ordering::Acquire) || paused.load(Ordering::Acquire) {
                    continue;
                }
                let _ = wake.1.wait_timeout(guard, Duration::from_millis(1000));
            }
        })
        .unwrap_or_else(|_| thread::spawn(|| {}))
}

fn sample_process_private_bytes() -> u64 {
    // SAFETY: `PROCESS_MEMORY_COUNTERS_EX` is a plain C POD struct of integers (`cb` set below).
    let mut pmc: PROCESS_MEMORY_COUNTERS_EX = unsafe { std::mem::zeroed() };
    pmc.cb = u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS_EX>()).unwrap_or(0);
    // SAFETY: `pmc` has `cb == size_of::<PROCESS_MEMORY_COUNTERS_EX>()` per Win32 `GetProcessMemoryInfo` contract.
    let ok = unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&raw mut pmc).cast::<PROCESS_MEMORY_COUNTERS>(),
            pmc.cb,
        )
    };
    if ok != 0 {
        u64::try_from(pmc.PrivateUsage).unwrap_or(0)
    } else {
        0
    }
}

fn update_alloc_rate(
    state: &mut SystemSamplerState,
    total_allocated_bytes: i64,
    now_ticks: i64,
    freq: i64,
) {
    if state.last_alloc_sample_ticks == 0 {
        state.last_alloc_sample_ticks = now_ticks;
        state.last_allocated_bytes = total_allocated_bytes;
        return;
    }
    let (next_rate, updated) = compute_smoothed_alloc_rate(&AllocRateSample {
        current_total_alloc: total_allocated_bytes,
        last_allocated_bytes: state.last_allocated_bytes,
        now_ticks,
        last_alloc_sample_ticks: state.last_alloc_sample_ticks,
        stopwatch_freq: freq,
        smoothed_alloc_bytes_per_sec: state.smoothed_alloc_bytes_per_sec,
    });
    if updated {
        state.smoothed_alloc_bytes_per_sec = next_rate;
        state.last_allocated_bytes = total_allocated_bytes;
        state.last_alloc_sample_ticks = now_ticks;
    }
}

const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;
const IF_TYPE_TUNNEL: u32 = 131;

fn qpc_counter_and_freq() -> (i64, i64) {
    let (mut counter, mut freq) = (0_i64, 0_i64);
    // SAFETY: `QueryPerformanceCounter` and `QueryPerformanceFrequency` write scalar `i64` outputs.
    unsafe {
        let _ = QueryPerformanceCounter(&raw mut counter);
        let _ = QueryPerformanceFrequency(&raw mut freq);
    }
    (counter, freq.max(1))
}

/// Samples OS CPU times via `GetSystemTimes` and advances [`SystemMonitorState`].
#[must_use]
pub fn sysmon_sample_cpu(state: &mut SystemMonitorState) -> f64 {
    let (now_qpc, freq) = qpc_counter_and_freq();
    let (mut idle, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: All three `FILETIME` out pointers are valid stack locals.
    let ok = unsafe { GetSystemTimes(&raw mut idle, &raw mut kernel, &raw mut user) };
    let times = (ok != 0).then(|| {
        (
            filetime_ticks(idle),
            filetime_ticks(kernel),
            filetime_ticks(user),
        )
    });
    step_cpu_sample(state, now_qpc, freq, times)
}

/// Samples active non-loopback/non-tunnel interface throughput via `GetIfTable2`.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] when `GetIfTable2` fails.
pub fn sysmon_sample_network(state: &mut SystemMonitorState) -> Result<(f64, f64), VnCoreError> {
    let (now_qpc, freq) = qpc_counter_and_freq();
    let mut table: *mut MIB_IF_TABLE2 = null_mut();
    // SAFETY: `table` receives an OS-allocated `MIB_IF_TABLE2*` freed via `FreeMibTable` below.
    let status = unsafe { GetIfTable2(&raw mut table) };
    let totals = if status == NO_ERROR && !table.is_null() {
        // SAFETY: `table` is valid for `NumEntries` `MIB_IF_ROW2` elements until `FreeMibTable`.
        let rows = unsafe {
            let count = usize::try_from((*table).NumEntries).unwrap_or(0);
            std::slice::from_raw_parts((*table).Table.as_ptr(), count)
        };
        let mut acc = NetworkInterfaceTotals::default();
        for row in rows {
            if row.OperStatus != IfOperStatusUp
                || row.Type == IF_TYPE_SOFTWARE_LOOPBACK
                || row.Type == IF_TYPE_TUNNEL
            {
                continue;
            }
            acc.any_up = true;
            acc.received = acc.received.saturating_add(row.InOctets);
            acc.sent = acc.sent.saturating_add(row.OutOctets);
        }
        // SAFETY: `table` was allocated by `GetIfTable2`.
        unsafe { FreeMibTable(table.cast()) };
        Some(acc)
    } else {
        if !table.is_null() {
            // SAFETY: `table` was allocated by `GetIfTable2`.
            unsafe { FreeMibTable(table.cast()) };
        }
        None
    };
    step_network_sample(state, now_qpc, freq, totals)
}

/// Reads OS physical memory and optional installed RAM via `GlobalMemoryStatusEx`.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] when `GlobalMemoryStatusEx` returns `0`.
pub fn sysmon_read_memory(include_installed: bool) -> Result<SystemMemoryInfo, VnCoreError> {
    // SAFETY: `MEMORYSTATUSEX` is a plain C struct initialized with `dwLength`.
    let mut mem: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    mem.dwLength = u32::try_from(size_of::<MEMORYSTATUSEX>()).unwrap_or(0);
    // SAFETY: `mem` has valid `dwLength`.
    if unsafe { GlobalMemoryStatusEx(&raw mut mem) } == 0 {
        return Err(VnCoreError::Failure(
            "GlobalMemoryStatusEx failed".to_owned(),
        ));
    }
    let installed_kb = if include_installed {
        let mut kb = 0_u64;
        // SAFETY: `kb` is a valid stack `u64` out pointer.
        (unsafe { GetPhysicallyInstalledSystemMemory(&raw mut kb) } != 0 && kb > 0).then_some(kb)
    } else {
        None
    };
    Ok(normalize_memory_info(
        mem.ullTotalPhys,
        mem.ullAvailPhys,
        mem.dwMemoryLoad,
        installed_kb,
    ))
}

#[cfg(test)]
mod lazy_gpu_thread_tests {
    use super::PerfMonitorHost;

    #[test]
    fn paused_perf_monitor_defers_pdh_thread_until_enabled() {
        let host = PerfMonitorHost::new(true);
        assert!(host.gpu_thread.lock().is_none());
        assert_eq!(host.gpu_usage(), (0.0, 0.0));
        host.set_gpu_sampling(true);
        assert!(host.gpu_thread.lock().is_some());
        host.set_gpu_sampling(false);
        assert_eq!(host.gpu_usage(), (0.0, 0.0));
    }
}
