//! Windows Search OLE DB COM client (`Search.CollatorDSO`) with `1 s` command timeout, `1500 ms` cancel event, and `30 s` cooldown.

use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use vnotch_core::VnCoreError;
use vnotch_core::spotlight::{
    WSearchSqlRequest, build_wsearch_query_sql, normalize_wsearch_result_path,
    sanitize_wsearch_query,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, HANDLE, SysFreeString, SysStringLen, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};
use windows_sys::core::{GUID, HRESULT};

use crate::sys::m03::to_wide_null;

const S_OK: HRESULT = 0;
const WSEARCH_EXECUTE_TIMEOUT_MS: u64 = 1500;
const WSEARCH_COOLDOWN_MS: u64 = 30_000;
const E_INVALIDARG: HRESULT = -2_147_024_809_i32; // 0x80070057
const E_ABORT: HRESULT = -2_147_467_260_i32; // 0x80004004
const RPC_E_CHANGED_MODE: HRESULT = -2_147_417_850_i32; // 0x80010106

const DBPROP_COMMANDTIMEOUT: u32 = 34;
const DBPROPOPTIONS_OPTIONAL: u32 = 1;
const VT_I4: u16 = 3;
const DBACCESSOR_ROWDATA: u32 = 2;
const DBPART_VALUE: u32 = 1;
const DBPART_STATUS: u32 = 4;
const DBTYPE_BSTR: u16 = 8;
const DBMEMOWNER_CLIENTOWNED: u32 = 0;
const DBSTATUS_S_OK: u32 = 0;

const CLSID_MSDAINITIALIZE: GUID = GUID::from_u128(0x2206_CDB0_19C1_11D1_89E0_00C0_4FD7_A829);
const IID_IDATA_INITIALIZE: GUID = GUID::from_u128(0x2206_CCB1_19C1_11D1_89E0_00C0_4FD7_A829);
const IID_IDB_INITIALIZE: GUID = GUID::from_u128(0x0C73_3A8B_2A1C_11CE_ADE5_00AA_0044_773D);
const IID_IDB_CREATE_SESSION: GUID = GUID::from_u128(0x0C73_3A5D_2A1C_11CE_ADE5_00AA_0044_773D);
const IID_IDB_CREATE_COMMAND: GUID = GUID::from_u128(0x0C73_3A1D_2A1C_11CE_ADE5_00AA_0044_773D);
const IID_ICOMMAND_TEXT: GUID = GUID::from_u128(0x0C73_3A27_2A1C_11CE_ADE5_00AA_0044_773D);
const IID_ICOMMAND_PROPERTIES: GUID = GUID::from_u128(0x0C73_3A79_2A1C_11CE_ADE5_00AA_0044_773D);
const IID_IROWSET: GUID = GUID::from_u128(0x0C73_3A7C_2A1C_11CE_ADE5_00AA_0044_773D);
const IID_IACCESSOR: GUID = GUID::from_u128(0x0C73_3A8C_2A1C_11CE_ADE5_00AA_0044_773D);
const DBGUID_DEFAULT: GUID = GUID::from_u128(0xC8B5_21FB_5CF3_11CE_ADE5_00AA_0044_773D);
const DBPROPSET_ROWSET: GUID = GUID::from_u128(0xC8B5_22BE_5CF3_11CE_ADE5_00AA_0044_773D);

#[repr(C)]
#[derive(Clone, Copy)]
struct DbId {
    guid: GUID,
    e_kind: u32,
    _pad: u32,
    name: u64,
}
const _: () = assert!(size_of::<DbId>() == 32);

#[repr(C)]
#[derive(Clone, Copy)]
struct VariantI4 {
    vt: u16,
    w_reserved1: u16,
    w_reserved2: u16,
    w_reserved3: u16,
    l_val: i32,
    _pad0: u32,
    _pad1: u64,
}
const _: () = assert!(size_of::<VariantI4>() == 24);

#[repr(C)]
#[derive(Clone, Copy)]
struct DbProp {
    property_id: u32,
    options: u32,
    status: u32,
    _pad: u32,
    col_id: DbId,
    value: VariantI4,
}
const _: () = assert!(size_of::<DbProp>() == 72);

#[repr(C)]
#[derive(Clone, Copy)]
struct DbPropSet {
    properties: *mut DbProp,
    count: u32,
    _pad: u32,
    guid_property_set: GUID,
}
const _: () = assert!(size_of::<DbPropSet>() == 32);

#[repr(C)]
#[derive(Clone, Copy)]
struct DbBinding {
    ordinal: usize,
    ob_value: usize,
    ob_length: usize,
    ob_status: usize,
    type_info: *mut c_void,
    object: *mut c_void,
    bind_ext: *mut c_void,
    part: u32,
    mem_owner: u32,
    param_io: u32,
    _pad0: u32,
    cb_max_len: usize,
    flags: u32,
    w_type: u16,
    precision: u8,
    scale: u8,
}
const _: () = assert!(size_of::<DbBinding>() == 88);

#[repr(C)]
#[derive(Clone, Copy)]
struct OleDbColumn {
    value: *mut u16,
    status: u32,
    _pad: u32,
}

/// Owned raw row returned by OLE DB (`BSTR` fields already decoded to UTF-8).
#[derive(Debug, Clone)]
pub struct WSearchRawRow {
    /// Display name (`System.ItemNameDisplay`).
    pub name: String,
    /// Normalized filesystem or UNC path (`System.ItemPathDisplay`).
    pub path: String,
    /// True when `System.ItemType` equals `"Directory"`.
    pub is_folder: bool,
}

/// Owned raw `BSTR` row for frozen ABI 2.1 `vn_windows_search_execute` parity.
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct LegacyWSearchResult {
    /// Owned `BSTR` item name (`SysFreeString` responsibility transfers to caller).
    pub name: *mut u16,
    /// Owned `BSTR` item path (`SysFreeString` responsibility transfers to caller).
    pub path: *mut u16,
    /// `1` when directory, `0` otherwise.
    pub folder: i32,
}
const _: () = assert!(size_of::<LegacyWSearchResult>() == 20);

struct ComPtr(*mut c_void);

impl ComPtr {
    fn from_raw(ptr: *mut c_void) -> Option<Self> {
        if ptr.is_null() { None } else { Some(Self(ptr)) }
    }

    fn vtable_slot(&self, index: usize) -> *const c_void {
        // SAFETY: `self.0` is a live COM interface pointer whose first field is its vtable pointer.
        unsafe {
            let vtbl = *self.0.cast::<*const *const c_void>();
            *vtbl.add(index)
        }
    }

    fn query_interface(&self, iid: &GUID) -> Result<Self, HRESULT> {
        type QiFn =
            unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;
        let mut out: *mut c_void = null_mut();
        // SAFETY: Slot 0 of every COM vtable is `IUnknown::QueryInterface`.
        let hr = unsafe {
            let func: QiFn = std::mem::transmute(self.vtable_slot(0));
            func(self.0, iid, &raw mut out)
        };
        if hr < 0 {
            Err(hr)
        } else {
            Self::from_raw(out).ok_or(hr)
        }
    }
}

impl Drop for ComPtr {
    fn drop(&mut self) {
        type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;
        if !self.0.is_null() {
            // SAFETY: Slot 2 of every COM vtable is `IUnknown::Release`.
            unsafe {
                let func: ReleaseFn = std::mem::transmute(self.vtable_slot(2));
                let _ = func(self.0);
            }
        }
    }
}

struct MtaApartment(HRESULT);

impl MtaApartment {
    fn enter() -> Result<Self, HRESULT> {
        // SAFETY: Initializes COM MTA on the worker thread; matched by `CoUninitialize` in `Drop`.
        let hr = unsafe { CoInitializeEx(null_mut(), COINIT_MULTITHREADED as u32) };
        if hr < 0 && hr != RPC_E_CHANGED_MODE {
            Err(hr)
        } else {
            Ok(Self(hr))
        }
    }
}

impl Drop for MtaApartment {
    fn drop(&mut self) {
        if self.0 >= 0 {
            // SAFETY: Matches the successful `CoInitializeEx` call in `MtaApartment::enter`.
            unsafe { CoUninitialize() };
        }
    }
}

struct OwnedWinEvent(HANDLE);
// SAFETY: Win32 auto-reset/manual-reset `HANDLE`s can be signalled across threads with `SetEvent`.
unsafe impl Send for OwnedWinEvent {}
// SAFETY: `SetEvent` on a valid event handle is thread-safe.
unsafe impl Sync for OwnedWinEvent {}

impl Drop for OwnedWinEvent {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was created via `CreateEventW` and is owned exclusively here.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Query parameters for [`WSearchClient::search`].
#[derive(Debug, Clone, Copy)]
pub struct WSearchQueryParams<'a> {
    /// Raw query string.
    pub query: &'a str,
    /// Optional exclusion scope clause.
    pub scope_clause: &'a str,
    /// Whether `query` is a rooted local path prefix.
    pub is_explicit_path: bool,
    /// Maximum rows requested (`1..=500`).
    pub fetch_limit: i32,
}

/// Persistent Windows Search OLE DB coordinator tracking failure cooldowns and cancel handles.
#[derive(Default)]
pub struct WSearchClient {
    cooldown_until: Mutex<Option<Instant>>,
}

impl WSearchClient {
    /// Returns `true` when Windows Search has not recently tripped its `30 s` cooldown.
    #[must_use]
    pub fn is_available(&self) -> bool {
        !self.in_cooldown()
    }

    /// Queries Windows Search asynchronously with `1500 ms` timeout and immediate cancellation.
    ///
    /// # Errors
    /// Returns [`VnCoreError::TimedOut`], [`VnCoreError::Cancelled`], or [`VnCoreError::Failure`].
    pub async fn search(
        &self,
        params: &WSearchQueryParams<'_>,
        cancelled: Arc<AtomicBool>,
    ) -> Result<Vec<WSearchRawRow>, VnCoreError> {
        if self.in_cooldown() {
            return Err(VnCoreError::Failure(
                "windows search in cooldown".to_owned(),
            ));
        }
        let sql_wide = prepare_sql_wide(params)?;
        // SAFETY: Manual-reset non-signalled anonymous Win32 event for COM loop cancellation.
        let raw_ev = unsafe { CreateEventW(null(), 1, 0, null()) };
        if raw_ev.is_null() {
            return Err(VnCoreError::Failure("CreateEventW failed".to_owned()));
        }
        let cancel_ev = Arc::new(OwnedWinEvent(raw_ev));
        let limit = usize::try_from(params.fetch_limit.max(1)).unwrap_or(1);
        let task = spawn_wsearch_blocking(sql_wide, Arc::clone(&cancel_ev), cancelled, limit);
        self.await_wsearch_task(task, &cancel_ev).await
    }

    async fn await_wsearch_task(
        &self,
        mut task: tokio::task::JoinHandle<Result<Vec<WSearchRawRow>, VnCoreError>>,
        cancel_ev: &OwnedWinEvent,
    ) -> Result<Vec<WSearchRawRow>, VnCoreError> {
        let timeout = Duration::from_millis(WSEARCH_EXECUTE_TIMEOUT_MS);
        let outcome = tokio::select! {
            res = &mut task => res,
            () = tokio::time::sleep(timeout) => {
                // SAFETY: Signals the Win32 cancel event before returning timeout.
                unsafe { let _ = SetEvent(cancel_ev.0); }
                self.arm_cooldown();
                return Err(VnCoreError::TimedOut("windows search timed out"));
            }
        };
        match outcome {
            Ok(Ok(rows)) => {
                self.clear_cooldown();
                Ok(rows)
            }
            Ok(Err(VnCoreError::Cancelled)) => Err(VnCoreError::Cancelled),
            Ok(Err(err)) => {
                self.arm_cooldown();
                Err(err)
            }
            Err(_) => {
                self.arm_cooldown();
                Err(VnCoreError::Failure(
                    "windows search worker panicked".to_owned(),
                ))
            }
        }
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
            Some(Instant::now() + Duration::from_millis(WSEARCH_COOLDOWN_MS));
    }

    fn clear_cooldown(&self) {
        *self.cooldown_until.lock() = None;
    }
}

fn prepare_sql_wide(params: &WSearchQueryParams<'_>) -> Result<Vec<u16>, VnCoreError> {
    let sanitized = sanitize_wsearch_query(params.query);
    let sql = build_wsearch_query_sql(WSearchSqlRequest {
        sanitized: &sanitized,
        original: params.query,
        scope: params.scope_clause,
        is_explicit_path: params.is_explicit_path,
        fetch: params.fetch_limit,
    })?;
    to_wide_null(&sql)
}

fn spawn_wsearch_blocking(
    sql_wide: Vec<u16>,
    cancel_ev: Arc<OwnedWinEvent>,
    cancelled: Arc<AtomicBool>,
    limit: usize,
) -> tokio::task::JoinHandle<Result<Vec<WSearchRawRow>, VnCoreError>> {
    tokio::task::spawn_blocking(move || {
        let mut rows = Vec::with_capacity(limit.min(64));
        if cancelled.load(Ordering::Acquire) {
            return Err(VnCoreError::Cancelled);
        }
        let hr = execute_oledb_utf8(&sql_wide, cancel_ev.0, &mut rows, limit);
        if hr == E_ABORT {
            Err(VnCoreError::Cancelled)
        } else if hr < 0 {
            Err(VnCoreError::Failure(format!("oledb HRESULT 0x{hr:08X}")))
        } else {
            Ok(rows)
        }
    })
}

/// Output buffer descriptor for [`execute_legacy_wsearch`].
pub struct LegacyWSearchOut {
    /// Output array of [`LegacyWSearchResult`] elements.
    pub output: *mut LegacyWSearchResult,
    /// Maximum element count writable at `output`.
    pub capacity: i32,
    /// Receives actual rows written.
    pub count: *mut i32,
}

/// Executes raw Windows Search SQL filling `out` (`LegacyWSearchResult` BSTR ownership transfers to caller).
///
/// # Safety
/// `sql` must be NUL-terminated UTF-16, `cancel` a valid Win32 event handle, and `out` writable for `capacity`.
pub unsafe fn execute_legacy_wsearch(
    sql: *const u16,
    cancel: HANDLE,
    out: &LegacyWSearchOut,
) -> HRESULT {
    if sql.is_null()
        || cancel.is_null()
        || out.output.is_null()
        || out.capacity <= 0
        || out.count.is_null()
    {
        return E_INVALIDARG;
    }
    // SAFETY: Caller verified `out.count` is non-null and writable.
    unsafe { *out.count = 0 };
    let Ok(cap) = usize::try_from(out.capacity) else {
        return E_INVALIDARG;
    };
    let mut fetched = 0usize;
    let hr = run_oledb_pipeline(sql, cancel, cap, |cols| {
        if fetched >= cap {
            return false;
        }
        // SAFETY: `cols[2].value` is a valid BSTR returned by `IRowset::GetData`.
        let is_dir = cols[2].status == DBSTATUS_S_OK
            && !cols[2].value.is_null()
            && unsafe { bstr_eq_icase(cols[2].value, "Directory") };
        let item = LegacyWSearchResult {
            name: cols[0].value,
            path: cols[1].value,
            folder: i32::from(is_dir),
        };
        // SAFETY: `fetched < cap` and `out.output` points to `capacity` writable elements.
        unsafe { out.output.add(fetched).write_unaligned(item) };
        fetched += 1;
        cols[0].value = null_mut();
        cols[1].value = null_mut();
        true
    });
    // SAFETY: Caller verified `out.count` is non-null; `fetched <= capacity`.
    unsafe { *out.count = i32::try_from(fetched).unwrap_or(i32::MAX) };
    hr
}

fn execute_oledb_utf8(
    sql: &[u16],
    cancel: HANDLE,
    out: &mut Vec<WSearchRawRow>,
    capacity: usize,
) -> HRESULT {
    run_oledb_pipeline(sql.as_ptr(), cancel, capacity, |cols| {
        // SAFETY: Valid `BSTR`s returned by OLE DB `GetData`.
        let raw_name = unsafe { bstr_to_string(cols[0].value) };
        // SAFETY: Valid `BSTR`s returned by OLE DB `GetData`.
        let raw_path = unsafe { bstr_to_string(cols[1].value) };
        let path = normalize_wsearch_result_path(&raw_path);
        if !path.is_empty() && !raw_name.is_empty() {
            // SAFETY: `cols[2].value` is a valid BSTR returned by `IRowset::GetData`.
            let is_folder = cols[2].status == DBSTATUS_S_OK
                && !cols[2].value.is_null()
                && unsafe { bstr_eq_icase(cols[2].value, "Directory") };
            out.push(WSearchRawRow {
                name: raw_name,
                path,
                is_folder,
            });
        }
        out.len() < capacity
    })
}

fn run_oledb_pipeline<F>(sql: *const u16, cancel: HANDLE, capacity: usize, mut on_row: F) -> HRESULT
where
    F: FnMut(&mut [OleDbColumn; 3]) -> bool,
{
    let Ok(_mta) = MtaApartment::enter() else {
        return E_ABORT;
    };
    let (rowset, _hr) = match open_rowset(sql, cancel) {
        Ok(r) => (r, S_OK),
        Err(hr) => return hr,
    };
    let Ok(accessor) = rowset.query_interface(&IID_IACCESSOR) else {
        return E_ABORT;
    };
    let (h_accessor, hr) = create_bstr_accessor(&accessor);
    if hr < 0 {
        return hr;
    }
    let fetch_hr = fetch_rowset_rows(
        &RowsetFetchCtx {
            rowset: &rowset,
            h_accessor,
            cancel,
            capacity,
        },
        &mut on_row,
    );
    release_accessor(&accessor, h_accessor);
    fetch_hr
}

fn open_rowset(sql: *const u16, cancel: HANDLE) -> Result<ComPtr, HRESULT> {
    let mut init_ptr: *mut c_void = null_mut();
    // SAFETY: MTA is active; creates `MSDAINITIALIZE` instance for `IDataInitialize`.
    let hr = unsafe {
        CoCreateInstance(
            &CLSID_MSDAINITIALIZE,
            null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_IDATA_INITIALIZE,
            &raw mut init_ptr,
        )
    };
    if hr < 0 {
        return Err(hr);
    }
    let initializer = ComPtr::from_raw(init_ptr).ok_or(hr)?;
    let source = get_search_data_source(&initializer)?;
    let command = create_command_text(&source, sql)?;
    set_command_timeout_1s(&command);
    // SAFETY: Checks non-blocking cancellation before invoking `ICommand::Execute`.
    if unsafe { WaitForSingleObject(cancel, 0) } == WAIT_OBJECT_0 {
        return Err(E_ABORT);
    }
    execute_command_rowset(&command)
}

fn get_search_data_source(initializer: &ComPtr) -> Result<ComPtr, HRESULT> {
    type GetDsFn = unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        u32,
        *const u16,
        *const GUID,
        *mut *mut c_void,
    ) -> HRESULT;
    type InitFn = unsafe extern "system" fn(*mut c_void) -> HRESULT;
    let Ok(conn) =
        to_wide_null("Provider=Search.CollatorDSO;Extended Properties='Application=Windows'")
    else {
        return Err(E_INVALIDARG);
    };
    let mut ds_ptr: *mut c_void = null_mut();
    // SAFETY: `IDataInitialize::GetDataSource` is vtable slot 3.
    let hr = unsafe {
        let func: GetDsFn = std::mem::transmute(initializer.vtable_slot(3));
        func(
            initializer.0,
            null_mut(),
            CLSCTX_INPROC_SERVER,
            conn.as_ptr(),
            &IID_IDB_INITIALIZE,
            &raw mut ds_ptr,
        )
    };
    if hr < 0 {
        return Err(hr);
    }
    let source = ComPtr::from_raw(ds_ptr).ok_or(hr)?;
    // SAFETY: `IDBInitialize::Initialize` is vtable slot 3.
    let hr_init = unsafe {
        let init: InitFn = std::mem::transmute(source.vtable_slot(3));
        init(source.0)
    };
    if hr_init < 0 {
        Err(hr_init)
    } else {
        Ok(source)
    }
}

fn create_command_text(source: &ComPtr, sql: *const u16) -> Result<ComPtr, HRESULT> {
    type CreateSessFn = unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *const GUID,
        *mut *mut c_void,
    ) -> HRESULT;
    type CreateCmdFn = unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *const GUID,
        *mut *mut c_void,
    ) -> HRESULT;
    type SetTextFn = unsafe extern "system" fn(*mut c_void, *const GUID, *const u16) -> HRESULT;

    let sessions = source.query_interface(&IID_IDB_CREATE_SESSION)?;
    let mut cmd_unk: *mut c_void = null_mut();
    // SAFETY: `IDBCreateSession::CreateSession` is vtable slot 3.
    let hr1 = unsafe {
        let f: CreateSessFn = std::mem::transmute(sessions.vtable_slot(3));
        f(
            sessions.0,
            null_mut(),
            &IID_IDB_CREATE_COMMAND,
            &raw mut cmd_unk,
        )
    };
    if hr1 < 0 {
        return Err(hr1);
    }
    let commands = ComPtr::from_raw(cmd_unk).ok_or(hr1)?;
    let mut text_ptr: *mut c_void = null_mut();
    // SAFETY: `IDBCreateCommand::CreateCommand` is vtable slot 3.
    let hr2 = unsafe {
        let f: CreateCmdFn = std::mem::transmute(commands.vtable_slot(3));
        f(
            commands.0,
            null_mut(),
            &IID_ICOMMAND_TEXT,
            &raw mut text_ptr,
        )
    };
    if hr2 < 0 {
        return Err(hr2);
    }
    let cmd = ComPtr::from_raw(text_ptr).ok_or(hr2)?;
    // SAFETY: `ICommandText::SetCommandText` is vtable slot 7.
    let hr3 = unsafe {
        let f: SetTextFn = std::mem::transmute(cmd.vtable_slot(7));
        f(cmd.0, &DBGUID_DEFAULT, sql)
    };
    if hr3 < 0 { Err(hr3) } else { Ok(cmd) }
}

fn set_command_timeout_1s(command: &ComPtr) {
    type SetPropsFn = unsafe extern "system" fn(*mut c_void, u32, *mut DbPropSet) -> HRESULT;
    let Ok(props) = command.query_interface(&IID_ICOMMAND_PROPERTIES) else {
        return;
    };
    let mut prop = DbProp {
        property_id: DBPROP_COMMANDTIMEOUT,
        options: DBPROPOPTIONS_OPTIONAL,
        status: 0,
        _pad: 0,
        col_id: DbId {
            guid: GUID::from_u128(0),
            e_kind: 0,
            _pad: 0,
            name: 0,
        },
        value: VariantI4 {
            vt: VT_I4,
            w_reserved1: 0,
            w_reserved2: 0,
            w_reserved3: 0,
            l_val: 1,
            _pad0: 0,
            _pad1: 0,
        },
    };
    let mut set = DbPropSet {
        properties: &raw mut prop,
        count: 1,
        _pad: 0,
        guid_property_set: DBPROPSET_ROWSET,
    };
    // SAFETY: `ICommandProperties::SetProperties` is vtable slot 4; `set` and `prop` stay alive across call.
    unsafe {
        let f: SetPropsFn = std::mem::transmute(props.vtable_slot(4));
        let _ = f(props.0, 1, &raw mut set);
    }
}

fn execute_command_rowset(command: &ComPtr) -> Result<ComPtr, HRESULT> {
    type ExecuteFn = unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *const GUID,
        *mut c_void,
        *mut isize,
        *mut *mut c_void,
    ) -> HRESULT;
    let mut rows_ptr: *mut c_void = null_mut();
    // SAFETY: `ICommand::Execute` is vtable slot 4.
    let hr = unsafe {
        let f: ExecuteFn = std::mem::transmute(command.vtable_slot(4));
        f(
            command.0,
            null_mut(),
            &IID_IROWSET,
            null_mut(),
            null_mut(),
            &raw mut rows_ptr,
        )
    };
    if hr < 0 {
        Err(hr)
    } else {
        ComPtr::from_raw(rows_ptr).ok_or(hr)
    }
}

fn build_bstr_bindings() -> [DbBinding; 3] {
    let col_size = size_of::<OleDbColumn>();
    let mut bindings = [DbBinding {
        ordinal: 0,
        ob_value: 0,
        ob_length: 0,
        ob_status: 0,
        type_info: null_mut(),
        object: null_mut(),
        bind_ext: null_mut(),
        part: DBPART_VALUE | DBPART_STATUS,
        mem_owner: DBMEMOWNER_CLIENTOWNED,
        param_io: 0,
        _pad0: 0,
        cb_max_len: 0,
        flags: 0,
        w_type: DBTYPE_BSTR,
        precision: 0,
        scale: 0,
    }; 3];
    for (i, b) in bindings.iter_mut().enumerate() {
        b.ordinal = i + 1;
        b.ob_value = i * col_size;
        b.ob_status = i * col_size + size_of::<*mut u16>();
    }
    bindings
}

fn create_bstr_accessor(accessor: &ComPtr) -> (usize, HRESULT) {
    type CreateAccFn = unsafe extern "system" fn(
        *mut c_void,
        u32,
        usize,
        *const DbBinding,
        usize,
        *mut usize,
        *mut u32,
    ) -> HRESULT;
    let bindings = build_bstr_bindings();
    let mut handle = 0usize;
    // SAFETY: `IAccessor::CreateAccessor` is vtable slot 4.
    let hr = unsafe {
        let f: CreateAccFn = std::mem::transmute(accessor.vtable_slot(4));
        f(
            accessor.0,
            DBACCESSOR_ROWDATA,
            3,
            bindings.as_ptr(),
            3 * size_of::<OleDbColumn>(),
            &raw mut handle,
            null_mut(),
        )
    };
    (handle, hr)
}

fn release_accessor(accessor: &ComPtr, handle: usize) {
    type ReleaseAccFn = unsafe extern "system" fn(*mut c_void, usize, *mut u32) -> HRESULT;
    if handle != 0 {
        // SAFETY: `IAccessor::ReleaseAccessor` is vtable slot 6.
        unsafe {
            let f: ReleaseAccFn = std::mem::transmute(accessor.vtable_slot(6));
            let _ = f(accessor.0, handle, null_mut());
        }
    }
}

struct RowsetFetchCtx<'a> {
    rowset: &'a ComPtr,
    h_accessor: usize,
    cancel: HANDLE,
    capacity: usize,
}

fn fetch_rowset_rows<F>(ctx: &RowsetFetchCtx<'_>, on_row: &mut F) -> HRESULT
where
    F: FnMut(&mut [OleDbColumn; 3]) -> bool,
{
    let mut count = 0usize;
    let mut last_hr = S_OK;
    while count < ctx.capacity {
        // SAFETY: Checks non-blocking Win32 cancel event before fetching next row.
        if unsafe { WaitForSingleObject(ctx.cancel, 0) } == WAIT_OBJECT_0 {
            return E_ABORT;
        }
        let Some(h_row) = next_row_handle(ctx.rowset, &mut last_hr) else {
            break;
        };
        let mut cols = [OleDbColumn {
            value: null_mut(),
            status: 0,
            _pad: 0,
        }; 3];
        last_hr = read_and_release_row(ctx.rowset, h_row, ctx.h_accessor, &mut cols);
        let keep = should_continue_row(last_hr, &mut cols, &mut count, on_row);
        free_row_bstrs(&cols);
        if last_hr < 0 || !keep {
            break;
        }
    }
    last_hr
}

fn next_row_handle(rowset: &ComPtr, last_hr: &mut HRESULT) -> Option<usize> {
    type GetNextRowsFn = unsafe extern "system" fn(
        *mut c_void,
        usize,
        isize,
        isize,
        *mut usize,
        *mut *mut usize,
    ) -> HRESULT;
    let mut h_row = 0usize;
    let mut buf_ptr: *mut usize = &raw mut h_row;
    let mut fetched = 0usize;
    // SAFETY: `IRowset::GetNextRows` is vtable slot 5.
    *last_hr = unsafe {
        let f: GetNextRowsFn = std::mem::transmute(rowset.vtable_slot(5));
        f(rowset.0, 0, 0, 1, &raw mut fetched, &raw mut buf_ptr)
    };
    (*last_hr >= 0 && fetched > 0).then_some(h_row)
}

fn read_and_release_row(
    rowset: &ComPtr,
    h_row: usize,
    h_accessor: usize,
    cols: &mut [OleDbColumn; 3],
) -> HRESULT {
    type GetDataFn = unsafe extern "system" fn(*mut c_void, usize, usize, *mut c_void) -> HRESULT;
    type ReleaseRowsFn = unsafe extern "system" fn(
        *mut c_void,
        usize,
        *const usize,
        *const u32,
        *mut u32,
        *mut u32,
    ) -> HRESULT;
    // SAFETY: `IRowset::GetData` is slot 4 and `IRowset::ReleaseRows` is slot 6.
    unsafe {
        let get_data: GetDataFn = std::mem::transmute(rowset.vtable_slot(4));
        let hr = get_data(
            rowset.0,
            h_row,
            h_accessor,
            cols.as_mut_ptr().cast::<c_void>(),
        );
        let rel: ReleaseRowsFn = std::mem::transmute(rowset.vtable_slot(6));
        let _ = rel(
            rowset.0,
            1,
            &raw const h_row,
            null(),
            null_mut(),
            null_mut(),
        );
        hr
    }
}

fn should_continue_row<F>(
    hr: HRESULT,
    cols: &mut [OleDbColumn; 3],
    count: &mut usize,
    on_row: &mut F,
) -> bool
where
    F: FnMut(&mut [OleDbColumn; 3]) -> bool,
{
    if hr >= 0
        && cols[0].status == DBSTATUS_S_OK
        && cols[1].status == DBSTATUS_S_OK
        && !cols[0].value.is_null()
        && !cols[1].value.is_null()
    {
        *count += 1;
        on_row(cols)
    } else {
        true
    }
}

fn free_row_bstrs(cols: &[OleDbColumn; 3]) {
    for col in cols {
        if !col.value.is_null() {
            // SAFETY: Frees non-null OLE DB `BSTR` allocated via `GetData`.
            unsafe { SysFreeString(col.value) };
        }
    }
}

unsafe fn bstr_to_string(bstr: *const u16) -> String {
    if bstr.is_null() {
        return String::new();
    }
    // SAFETY: Caller guarantees `bstr` is a valid Win32 `BSTR`.
    let len = unsafe { SysStringLen(bstr) } as usize;
    if len == 0 {
        return String::new();
    }
    // SAFETY: `bstr` points to `len` readable UTF-16 code units.
    let slice = unsafe { std::slice::from_raw_parts(bstr, len) };
    String::from_utf16_lossy(slice)
}

unsafe fn bstr_eq_icase(bstr: *const u16, expected_ascii: &str) -> bool {
    if bstr.is_null() {
        return false;
    }
    // SAFETY: Caller guarantees `bstr` is a valid Win32 `BSTR`.
    let len = unsafe { SysStringLen(bstr) } as usize;
    if len != expected_ascii.len() {
        return false;
    }
    // SAFETY: `bstr` points to `len` readable UTF-16 code units.
    let slice = unsafe { std::slice::from_raw_parts(bstr, len) };
    slice
        .iter()
        .zip(expected_ascii.bytes())
        .all(|(&u, b)| u8::try_from(u).is_ok_and(|ch| ch.eq_ignore_ascii_case(&b)))
}
