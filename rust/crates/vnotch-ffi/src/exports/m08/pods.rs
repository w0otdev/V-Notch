//! Naturally aligned `#[repr(C)]` POD request/response structs for M08 Clipboard ABI 2.2.

use std::mem::size_of;

use vnotch_core::clipboard::model::{
    ClipboardPolicy, DEFAULT_APPROVAL_THRESHOLD_BYTES, DEFAULT_MAX_ARCHIVE_EXTRACT_BYTES,
    DEFAULT_MAX_DROP_IMAGE_BYTES, DEFAULT_MAX_IMPORT_CONTENTS, DEFAULT_MAX_IMPORT_ITEMS,
    DEFAULT_MAX_UNPINNED_BYTES, DEFAULT_MAX_UNPINNED_ENTRIES, DEFAULT_RETENTION_DAYS,
    DEFAULT_SENSITIVE_TTL_SECONDS,
};

/// Clipboard policy knobs across ABI 2.2 (56 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VnClipboardPolicyPod {
    /// Maximum unpinned public entries before eviction (`500`).
    pub max_unpinned_entries: i32,
    /// Retention horizon in days (`30`).
    pub retention_days: i32,
    /// Ephemeral sensitive entry lifetime in seconds (`60`).
    pub sensitive_ttl_seconds: i32,
    /// Maximum file paths per clipboard capture (`512`).
    pub max_import_items: i32,
    /// Maximum scanned entries inside directory captures (`100_000`).
    pub max_import_contents: i32,
    /// Non-zero when sensitive TTL expiry auto-deletion is enabled.
    pub auto_delete_sensitive: u8,
    /// Non-zero when `NetworkPrivacy` allows artwork HTTP downloads.
    pub allow_network_artwork: u8,
    /// Explicit 8-byte alignment padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _reserved: [u8; 2],
    /// Maximum total bytes across unpinned public entries (`2 GiB`).
    pub max_unpinned_bytes: i64,
    /// Approval prompt threshold in bytes (`50 MiB`).
    pub approval_threshold_bytes: i64,
    /// Maximum uncompressed ZIP extraction size (`512 MiB`).
    pub max_archive_extract_bytes: i64,
    /// Maximum drop artwork download/encode size (`20 MiB`).
    pub max_drop_image_bytes: i64,
}

const _: () = assert!(size_of::<VnClipboardPolicyPod>() == 56);

impl Default for VnClipboardPolicyPod {
    fn default() -> Self {
        Self {
            max_unpinned_entries: DEFAULT_MAX_UNPINNED_ENTRIES,
            retention_days: DEFAULT_RETENTION_DAYS,
            sensitive_ttl_seconds: DEFAULT_SENSITIVE_TTL_SECONDS,
            max_import_items: DEFAULT_MAX_IMPORT_ITEMS,
            max_import_contents: DEFAULT_MAX_IMPORT_CONTENTS,
            auto_delete_sensitive: 1,
            allow_network_artwork: 0,
            _reserved: [0; 2],
            max_unpinned_bytes: DEFAULT_MAX_UNPINNED_BYTES,
            approval_threshold_bytes: DEFAULT_APPROVAL_THRESHOLD_BYTES,
            max_archive_extract_bytes: DEFAULT_MAX_ARCHIVE_EXTRACT_BYTES,
            max_drop_image_bytes: DEFAULT_MAX_DROP_IMAGE_BYTES,
        }
    }
}

impl From<VnClipboardPolicyPod> for ClipboardPolicy {
    fn from(p: VnClipboardPolicyPod) -> Self {
        Self {
            max_unpinned_entries: p.max_unpinned_entries,
            retention_days: p.retention_days,
            sensitive_ttl_seconds: p.sensitive_ttl_seconds,
            max_import_items: p.max_import_items,
            max_import_contents: p.max_import_contents,
            auto_delete_sensitive: p.auto_delete_sensitive != 0,
            allow_network_artwork: p.allow_network_artwork != 0,
            max_unpinned_bytes: p.max_unpinned_bytes,
            approval_threshold_bytes: p.approval_threshold_bytes,
            max_archive_extract_bytes: p.max_archive_extract_bytes,
            max_drop_image_bytes: p.max_drop_image_bytes,
        }
    }
}

/// Request payload for `vn_clipboard_store_open` (72 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnClipboardOpenReq {
    /// UTF-8 pointer to clipboard history root directory.
    pub root_utf8: *const u8,
    /// Byte length of `root_utf8`.
    pub root_len: u32,
    /// Explicit padding to align `policy`.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _pad: u32,
    /// Active clipboard policy knobs.
    pub policy: VnClipboardPolicyPod,
}

const _: () = assert!(size_of::<VnClipboardOpenReq>() == 72);

/// Request payload for `vn_clipboard_store_search` (48 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnClipboardSearchReq {
    /// UTF-8 search query pointer.
    pub query_utf8: *const u8,
    /// Byte length of `query_utf8`.
    pub query_len: u32,
    /// Explicit alignment padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _pad0: u32,
    /// UTF-8 category/label filter pointer.
    pub category_utf8: *const u8,
    /// Byte length of `category_utf8`.
    pub category_len: u32,
    /// Starting item offset.
    pub offset: i32,
    /// Maximum items in page (`0` = default 120).
    pub count: i32,
    /// Search flags since ABI 2.3: bit 0 includes archived public entries.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _pad1: i32,
    /// Caller UTC ticks used for relative age-bucket presentation.
    pub now_utc_ticks: i64,
}

const _: () = assert!(size_of::<VnClipboardSearchReq>() == 48);

/// Request payload for `vn_clipboard_store_get_content` (32 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VnClipboardContentReq {
    /// 16-byte raw `EntryId`.
    pub id_uuid16: [u8; 16],
    /// Bit 0 = include image bytes, bit 1 = preview only (raw PNG/BGRA).
    pub flags: u32,
    /// Optional target width for preview sizing (`0` = default edge).
    pub target_width: i32,
    /// Optional target height for preview sizing (`0` = default edge).
    pub target_height: i32,
    /// Explicit tail padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _pad: i32,
}

const _: () = assert!(size_of::<VnClipboardContentReq>() == 32);

/// Request payload for `vn_clipboard_store_unlock` (16 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnClipboardUnlockReq {
    /// UTF-8 6-digit PIN pointer.
    pub pin_utf8: *const u8,
    /// Byte length of `pin_utf8`.
    pub pin_len: u32,
    /// Non-zero to create/configure vault when no PIN verifier exists yet.
    pub create_if_missing: u8,
    /// Explicit tail padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _reserved: [u8; 3],
}

const _: () = assert!(size_of::<VnClipboardUnlockReq>() == 16);

/// Response payload for `vn_clipboard_store_unlock` (16 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VnClipboardUnlockResp {
    /// Unlock status: `0 = InvalidPin`, `1 = Success`, `2 = RateLimited`.
    pub unlock_status: i32,
    /// Explicit alignment padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _pad: u32,
    /// UTC ticks after which retry is permitted when rate-limited (`0` otherwise).
    pub retry_after_utc_ticks: i64,
}

const _: () = assert!(size_of::<VnClipboardUnlockResp>() == 16);

/// Request payload for `vn_clipboard_store_export` (32 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnClipboardExportReq {
    /// Pointer to packed 16-byte `EntryId` array (`id_count * 16` bytes).
    pub ids_uuid16_ptr: *const u8,
    /// Number of `EntryId` elements.
    pub id_count: u32,
    /// Operation: `0 = export`, `1 = release_paths`, `2 = keep_paths`.
    pub op: u8,
    /// Explicit alignment padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _reserved: [u8; 3],
    /// Optional postcard-encoded `Vec<String>` of export paths to release or keep.
    pub paths_postcard: *const u8,
    /// Byte length of `paths_postcard`.
    pub paths_len: u32,
    /// Explicit tail padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _pad: u32,
}

const _: () = assert!(size_of::<VnClipboardExportReq>() == 32);

/// Request payload for `vn_clipboard_store_update` (48 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnClipboardUpdateReq {
    /// Op: `0=Pin`, `1=Archive`, `2=SetGroups`, `3=MovePersonal`, `4=SetLabels`, `5=CategoryOrder`, `6=TrimCaches`, `7=SetPolicy`, `8=GetEntry`, `9=GetMetadata`.
    pub op: u32,
    /// Explicit alignment padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _pad: u32,
    /// 16-byte raw `EntryId`.
    pub id_uuid16: [u8; 16],
    /// Boolean flag (`pin/archive/personal/assign`).
    pub flag: u8,
    /// Explicit alignment padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _reserved: [u8; 7],
    /// Optional postcard payload (labels/groups/category order/policy).
    pub payload_postcard: *const u8,
    /// Byte length of `payload_postcard`.
    pub payload_len: u32,
    /// Explicit tail padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _pad2: u32,
}

const _: () = assert!(size_of::<VnClipboardUpdateReq>() == 48);

/// Request payload for `vn_clipboard_store_drop_resolve` (120 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnClipboardDropResolveReq {
    /// UTF-8 plain text pointer.
    pub text_utf8: *const u8,
    /// Byte length of `text_utf8`.
    pub text_len: u32,
    /// Explicit alignment padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _pad0: u32,
    /// UTF-8 `CF_HTML` fragment pointer.
    pub html_utf8: *const u8,
    /// Byte length of `html_utf8`.
    pub html_len: u32,
    /// Explicit alignment padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _pad1: u32,
    /// UTF-8 `DownloadURL` data object text pointer.
    pub download_url_utf8: *const u8,
    /// Byte length of `download_url_utf8`.
    pub download_url_len: u32,
    /// Explicit alignment padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _pad2: u32,
    /// UTF-8 `text/uri-list` pointer.
    pub uri_list_utf8: *const u8,
    /// Byte length of `uri_list_utf8`.
    pub uri_list_len: u32,
    /// Explicit alignment padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _pad3: u32,
    /// Optional pre-resolved image URL UTF-8 pointer.
    pub image_url_utf8: *const u8,
    /// Byte length of `image_url_utf8`.
    pub image_url_len: u32,
    /// Explicit alignment padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _pad4: u32,
    /// Encoded PNG stream or raw BGRA32 pixels.
    pub raw_image_bytes: *const u8,
    /// Byte length of `raw_image_bytes`.
    pub raw_image_len: u32,
    /// Positive when `raw_image_bytes` holds raw BGRA32 pixels.
    pub raw_width: i32,
    /// Pixel height for raw BGRA32 pixels.
    pub raw_height: i32,
    /// Row stride in bytes for raw BGRA32 pixels.
    pub raw_stride: i32,
    /// Optional postcard-encoded `Vec<String>` file drop paths.
    pub file_paths_postcard: *const u8,
    /// Byte length of `file_paths_postcard`.
    pub file_paths_len: u32,
    /// Caller `NetworkPrivacy` artwork permission snapshot.
    pub allow_network: u8,
    /// Explicit tail padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _reserved: [u8; 3],
}

const _: () = assert!(size_of::<VnClipboardDropResolveReq>() == 120);

/// Request payload for `vn_clipboard_selection_eval` (168 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnClipboardSelectionReq {
    /// Op: `0=ClampRange`, `1=ResolveSelectAction`, `2=ScrollSpeed`, `3=LassoRange`, `4=FilterOrdered`, `5=MergeOptimistic`.
    pub op: u32,
    /// Total item count.
    pub item_count: i32,
    /// First/anchor index.
    pub first_or_anchor: i32,
    /// Last/target index.
    pub last_or_index: i32,
    /// Reference index for lasso hits.
    pub ref_index: i32,
    /// Flags: bit 0=shift, bit 1=`has_anchor`, bit 2=control, bit 3=`already_in_targets`, bit 4=swept.
    pub flags: u32,
    /// Horizontal cursor coordinate.
    pub x: f64,
    /// Container width.
    pub width: f64,
    /// Left card margin.
    pub margin_left: f64,
    /// Right card margin.
    pub margin_right: f64,
    /// Card container origin X.
    pub origin_x: f64,
    /// Card container origin Y.
    pub origin_y: f64,
    /// Container height.
    pub container_height: f64,
    /// Horizontal scroll offset.
    pub scroll_offset: f64,
    /// Lasso rect left.
    pub rect_left: f64,
    /// Lasso rect top.
    pub rect_top: f64,
    /// Lasso rect right.
    pub rect_right: f64,
    /// Lasso rect bottom.
    pub rect_bottom: f64,
    /// Row bounds top.
    pub row_top: f64,
    /// Row bounds bottom.
    pub row_bottom: f64,
    /// Optional input `i32` index array.
    pub indices_ptr: *const i32,
    /// Element count of `indices_ptr`.
    pub indices_len: u32,
    /// Explicit alignment padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _pad: u32,
    /// Optional output `i32` index array.
    pub out_indices_ptr: *mut i32,
    /// Capacity in `i32` elements of `out_indices_ptr`.
    pub out_indices_cap: u32,
    /// Explicit tail padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _pad2: u32,
}

const _: () = assert!(size_of::<VnClipboardSelectionReq>() == 168);

/// Response payload for `vn_clipboard_selection_eval` (32 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct VnClipboardSelectionResp {
    /// Resolved `SelectionAction` discriminant.
    pub action: i32,
    /// Resolved start/first index.
    pub start_or_first: i32,
    /// Resolved end/last index.
    pub end_or_last: i32,
    /// Written index count (`FilterOrdered` / `MergeOptimistic`).
    pub written_count: i32,
    /// Non-zero when lasso hits row.
    pub hits_row: u8,
    /// Non-zero when lasso expands vertically.
    pub expand_vertical: u8,
    /// Explicit alignment padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _reserved: [u8; 6],
    /// Auto-scroll speed.
    pub scroll_speed: f64,
}

const _: () = assert!(size_of::<VnClipboardSelectionResp>() == 32);

/// Request payload for `vn_clipboard_tray_eval` (72 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnClipboardTrayReq {
    /// Op: `0=ReconcileDiff`, `1=AgeBucket`, `2=CardPresentation`.
    pub op: u32,
    /// Desired item count.
    pub desired_count: i32,
    /// Existing item count.
    pub existing_count: i32,
    /// File count for card presentation.
    pub file_count: i32,
    /// Input desired-to-existing index map (`ReconcileDiff`).
    pub desired_to_existing_ptr: *const i32,
    /// Output survivor mask (`ReconcileDiff`, length `existing_count`).
    pub out_survivor_mask_ptr: *mut u8,
    /// Current UTC ticks.
    pub now_utc_ticks: i64,
    /// Entry copied UTC ticks.
    pub copied_utc_ticks: i64,
    /// Entry byte size.
    pub byte_size: i64,
    /// Optional primary extension UTF-8 pointer.
    pub primary_ext_utf8: *const u8,
    /// Byte length of `primary_ext_utf8`.
    pub primary_ext_len: u32,
    /// `ClipboardKind` integer discriminant.
    pub kind: i32,
}

const _: () = assert!(size_of::<VnClipboardTrayReq>() == 72);

/// Response payload for `vn_clipboard_tray_eval` (48 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VnClipboardTrayResp {
    /// Reconcile changes count or age bucket discriminant.
    pub changes_or_bucket: i32,
    /// Relative age magnitude.
    pub age_value: i32,
    /// `SizeUnit`: `0=Bytes`, `1=Kb`, `2=Mb`.
    pub size_unit: u8,
    /// `FileVisualStyle` discriminant.
    pub file_visual_style: u8,
    /// `TrayIconKind` discriminant.
    pub icon_kind: u8,
    /// Explicit alignment padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _reserved: u8,
    /// Accent color ARGB.
    pub accent_argb: u32,
    /// Badge color ARGB.
    pub badge_argb: u32,
    /// Segoe Fluent icon UTF-16 codepoint.
    pub glyph_utf16: u16,
    /// UTF-8 byte length inside `tag_utf8`.
    pub tag_len: u8,
    /// UTF-8 byte length inside `ext_utf8`.
    pub ext_len: u8,
    /// Short uppercase file type tag bytes.
    pub tag_utf8: [u8; 8],
    /// Lowercase normalized extension bytes.
    pub ext_utf8: [u8; 16],
}

const _: () = assert!(size_of::<VnClipboardTrayResp>() == 48);

/// Request payload for `vn_clipboard_category_reorder_eval` (112 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnClipboardCategoryReorderReq {
    /// Op: `0=EvalGhost`, `1=ResolveMove`, `2=ComputePreviewShift`, `3=ComputeGapX`.
    pub op: u32,
    /// Category pill count.
    pub count: i32,
    /// Dragged source index.
    pub source_index: i32,
    /// Target `before_index` or item index.
    pub before_or_item_index: i32,
    /// Computed destination index (for `ComputePreviewShift`).
    pub destination_index: i32,
    /// Non-zero when drag state is valid.
    pub state_valid: u8,
    /// Explicit alignment padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _reserved: [u8; 3],
    /// Cursor X inside scroll container.
    pub point_x: f64,
    /// Cursor Y inside scroll container.
    pub point_y: f64,
    /// Pointer grip offset X.
    pub grip_x: f64,
    /// Scroll container width.
    pub scroll_width: f64,
    /// Scroll container height.
    pub scroll_height: f64,
    /// Source pill height.
    pub source_height: f64,
    /// Source pill horizontal span including margin.
    pub span: f64,
    /// `before` pill origin X.
    pub before_origin_x: f64,
    /// Last pill origin X.
    pub last_origin_x: f64,
    /// Last pill width.
    pub last_width: f64,
    /// Last pill right margin.
    pub last_margin_right: f64,
}

const _: () = assert!(size_of::<VnClipboardCategoryReorderReq>() == 112);

/// Response payload for `vn_clipboard_category_reorder_eval` (40 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct VnClipboardCategoryReorderResp {
    /// Ghost X offset.
    pub ghost_left: f64,
    /// Ghost Y offset.
    pub ghost_top: f64,
    /// Ghost opacity (`1.0` or `0.5`).
    pub ghost_opacity: f64,
    /// Computed preview shift or insertion gap X.
    pub shift_or_gap_x: f64,
    /// Resolved destination index.
    pub destination_index: i32,
    /// Non-zero when ghost drop position is valid.
    pub reorder_valid: u8,
    /// Non-zero when move changed item index.
    pub changed: u8,
    /// Explicit tail padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _reserved: [u8; 2],
}

const _: () = assert!(size_of::<VnClipboardCategoryReorderResp>() == 40);

/// Request payload for `vn_clipboard_scroll_eval` (48 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnClipboardScrollReq {
    /// Op: `0=CategoryDropSpeed`, `1=CategoryOverscroll`, `2=StepCategoryFrame`, `3=StepCardsFrame`.
    pub op: u32,
    /// Non-zero when system reduce-motion is enabled.
    pub reduce_motion: u8,
    /// Explicit alignment padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _reserved: [u8; 3],
    /// Input `x`, `excess`, or `target` depending on `op`.
    pub x_or_excess_or_target: f64,
    /// Container `width` or `scrollable` extent.
    pub width_or_scrollable: f64,
    /// Current scroll offset.
    pub current_offset: f64,
    /// Current elastic overscroll X.
    pub current_elastic_x: f64,
    /// Frame delta seconds.
    pub seconds: f64,
}

const _: () = assert!(size_of::<VnClipboardScrollReq>() == 48);

/// Response payload for `vn_clipboard_scroll_eval` (32 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct VnClipboardScrollResp {
    /// Clamped scroll target.
    pub clamped_target: f64,
    /// Next scroll offset or speed.
    pub next_offset_or_speed: f64,
    /// Next elastic overscroll X.
    pub next_elastic_x: f64,
    /// Non-zero when scroll animation has settled.
    pub stop: u8,
    /// Explicit tail padding.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _reserved: [u8; 7],
}

const _: () = assert!(size_of::<VnClipboardScrollResp>() == 32);

/// Request payload for `vn_clipboard_eval_drop_category_v2` (104 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnClipboardDropEvalReq {
    /// UTF-8 target category name pointer.
    pub category_utf8: *const u8,
    /// Optional array of `ClipboardKind` (`i32`) values for dragged entries (`mode == 0`).
    pub entry_kinds_ptr: *const i32,
    /// Optional postcard-encoded `Vec<String>` of local/drop file paths.
    pub file_paths_postcard: *const u8,
    /// Optional UTF-8 plain text (`mode == 1`).
    pub text_utf8: *const u8,
    /// Optional UTF-8 `CF_HTML` fragment (`mode == 1`).
    pub html_utf8: *const u8,
    /// Optional UTF-8 `text/uri-list` (`mode == 1`).
    pub uri_list_utf8: *const u8,
    /// Optional UTF-8 pre-resolved image URL (`mode == 1`).
    pub image_url_utf8: *const u8,
    /// Optional UTF-8 `DownloadURL` string (`mode == 1`).
    pub download_url_utf8: *const u8,
    /// Byte length of `category_utf8`.
    pub category_len: u32,
    /// Number of elements in `entry_kinds_ptr`.
    pub entry_count: u32,
    /// Byte length of `file_paths_postcard`.
    pub file_paths_len: u32,
    /// Byte length of `text_utf8`.
    pub text_len: u32,
    /// Byte length of `html_utf8`.
    pub html_len: u32,
    /// Byte length of `uri_list_utf8`.
    pub uri_list_len: u32,
    /// Byte length of `image_url_utf8`.
    pub image_url_len: u32,
    /// Byte length of `download_url_utf8`.
    pub download_url_len: u32,
    /// `0 = CanDropCategory` (entries/files), `1 = CanDropPayloadCategory` (payload).
    pub mode: u8,
    /// Non-zero when raw bitmap/image bytes are present (`mode == 1`).
    pub has_raw_image: u8,
    /// Explicit tail padding for 8-byte alignment.
    #[allow(
        clippy::pub_underscore_fields,
        reason = "Explicit natural-alignment padding field matching C ABI POD layout"
    )]
    pub _reserved: [u8; 6],
}

const _: () = assert!(size_of::<VnClipboardDropEvalReq>() == 104);
const _: () = assert!(std::mem::align_of::<VnClipboardDropEvalReq>() == 8);

/// Request POD for `vn_tray_icons_match_source_v2` (`sizeof == 24`, `align == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct VnTraySourceMatchReq {
    /// UTF-8 application source name pointer.
    pub app_utf8: *const u8,
    /// UTF-8 executable path pointer.
    pub exe_utf8: *const u8,
    /// Byte length of `app_utf8`.
    pub app_len: u32,
    /// Byte length of `exe_utf8`.
    pub exe_len: u32,
}

/// Request POD for `vn_tray_icons_compute_color_sector_v2` (`sizeof == 32`, `align == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnTrayColorSectorReq {
    /// Center X coordinate.
    pub cx: f64,
    /// Center Y coordinate.
    pub cy: f64,
    /// Circle radius (`>= 0.0`).
    pub radius: f64,
    /// Zero-based sector index.
    pub index: i32,
    /// Total sector count (`> 0`).
    pub count: i32,
}

/// Output POD for `vn_tray_icons_compute_color_sector_v2` (`sizeof == 32`, `align == 8`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct VnTrayColorSectorOut {
    /// Arc start X coordinate.
    pub x1: f64,
    /// Arc start Y coordinate.
    pub y1: f64,
    /// Arc end X coordinate.
    pub x2: f64,
    /// Arc end Y coordinate.
    pub y2: f64,
}

const _: () = assert!(
    size_of::<VnTraySourceMatchReq>() == 24 && std::mem::align_of::<VnTraySourceMatchReq>() == 8
);
const _: () = assert!(
    size_of::<VnTrayColorSectorReq>() == 32 && std::mem::align_of::<VnTrayColorSectorReq>() == 8
);
const _: () = assert!(
    size_of::<VnTrayColorSectorOut>() == 32 && std::mem::align_of::<VnTrayColorSectorOut>() == 8
);
