//! Model catalog, custom GGUF validation, URI allowlists, selection/app policies, double-Shift state machine, and bounded `NuPkg` extraction.

use std::collections::HashMap;
use std::io::{Read, Seek};

use sha2::{Digest, Sha256};
use zip::ZipArchive;

use crate::error::VnCoreError;

/// Maximum compressed and extracted `NuPkg` runtime size (`150 MiB`).
pub const MAX_RUNTIME_NUPKG_BYTES: u64 = 150 * 1024 * 1024;

/// Prompt family for a catalog or custom translation model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    /// JSON-envelope chat model (Qwen, Gemma 4).
    General,
    /// `TranslateGemma` chat template.
    TranslateGemma,
    /// Hunyuan-MT template.
    Hunyuan,
}

/// Asset file descriptor for downloadable translation models.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelAsset {
    /// Local filename inside model folder.
    pub name: &'static str,
    /// Relative path inside `HuggingFace` repo.
    pub repo_path: &'static str,
    /// Expected byte size.
    pub size_bytes: u64,
    /// Lowercase hex SHA-256 digest.
    pub sha256_hex: &'static str,
}

/// Built-in translation model profile descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinModelProfile {
    /// Stable model identifier.
    pub id: &'static str,
    /// Display name shown in settings.
    pub display_name: &'static str,
    /// `HuggingFace` repository ID (empty for bundled Lite model).
    pub repo_id: &'static str,
    /// Pinned git revision SHA.
    pub revision: &'static str,
    /// Prompt family.
    pub prompt_kind: PromptKind,
    /// Minimum system RAM in GiB.
    pub minimum_ram_gib: i32,
    /// Recommended GPU VRAM in GiB.
    pub gpu_gib: i32,
    /// Quality star rating (`1..=5`).
    pub translation_rating: i32,
    /// Hardware tier label.
    pub tier: &'static str,
    /// License identifier.
    pub license: &'static str,
    /// Downloadable asset descriptors.
    pub assets: &'static [ModelAsset],
}

static TRANSLATEGEMMA_4B_ASSETS: [ModelAsset; 1] = [ModelAsset {
    name: "translategemma-4b-it-Q4_K_M.gguf",
    repo_path: "translategemma-4b-it-Q4_K_M.gguf",
    size_bytes: 2_489_909_312,
    sha256_hex: "7f7357c14abd9da4eb200b38b05da502cd6e10d7e1d403fbc9f78c19f3209b72",
}];

static HUNYUAN_7B_ASSETS: [ModelAsset; 1] = [ModelAsset {
    name: "Hunyuan-MT-7B.Q4_K_M.gguf",
    repo_path: "Hunyuan-MT-7B.Q4_K_M.gguf",
    size_bytes: 4_624_950_272,
    sha256_hex: "08b4dd8f25002592526194defd2481febcc9008fe37e67accde9bbe29d28cecf",
}];

static TRANSLATEGEMMA_12B_ASSETS: [ModelAsset; 1] = [ModelAsset {
    name: "translategemma-12b-it-Q4_K_M.gguf",
    repo_path: "translategemma-12b-it-Q4_K_M.gguf",
    size_bytes: 7_300_793_664,
    sha256_hex: "9196d728812afbf5efc10b539298585725edc3a4ecc092c22fdde5bbaf41879e",
}];

static QWEN25_14B_ASSETS: [ModelAsset; 3] = [
    ModelAsset {
        name: "qwen2.5-14b-instruct-q4_k_m-00001-of-00003.gguf",
        repo_path: "qwen2.5-14b-instruct-q4_k_m-00001-of-00003.gguf",
        size_bytes: 3_991_999_872,
        sha256_hex: "a09ea5e7b1eafb1b30b241726c3cc3c905c96f14ad41e246ffa5f44e53904f68",
    },
    ModelAsset {
        name: "qwen2.5-14b-instruct-q4_k_m-00002-of-00003.gguf",
        repo_path: "qwen2.5-14b-instruct-q4_k_m-00002-of-00003.gguf",
        size_bytes: 3_989_373_504,
        sha256_hex: "21b9457d079680d284e90ef69607c4b2d8ef64a09d4729cb7b5e1357bdba41ae",
    },
    ModelAsset {
        name: "qwen2.5-14b-instruct-q4_k_m-00003-of-00003.gguf",
        repo_path: "qwen2.5-14b-instruct-q4_k_m-00003-of-00003.gguf",
        size_bytes: 1_006_737_120,
        sha256_hex: "c8d37006760a387a35216e070e6664d7da927f10be8eb870fef2e3d4833d9976",
    },
];

static QWEN3_14B_ASSETS: [ModelAsset; 1] = [ModelAsset {
    name: "Qwen3-14B-Q4_K_M.gguf",
    repo_path: "Qwen3-14B-Q4_K_M.gguf",
    size_bytes: 9_001_752_960,
    sha256_hex: "500a8806e85ee9c83f3ae08420295592451379b4f8cf2d0f41c15dffeb6b81f0",
}];

static QWEN35_27B_ASSETS: [ModelAsset; 1] = [ModelAsset {
    name: "Qwen3.5-27B-Q4_K_M.gguf",
    repo_path: "Qwen3.5-27B-Q4_K_M.gguf",
    size_bytes: 16_740_812_704,
    sha256_hex: "84b5f7f112156d63836a01a69dc3f11a6ba63b10a23b8ca7a7efaf52d5a2d806",
}];

static GEMMA4_26B_ASSETS: [ModelAsset; 1] = [ModelAsset {
    name: "gemma-4-26B_q4_0-it.gguf",
    repo_path: "gemma-4-26B_q4_0-it.gguf",
    size_bytes: 14_439_363_584,
    sha256_hex: "3eca3b8f6d7baf218a7dd6bba5fb59a56ee25fe2d567b6f5f589b4f697eca51d",
}];

static GEMMA4_31B_ASSETS: [ModelAsset; 1] = [ModelAsset {
    name: "gemma-4-31B_q4_0-it.gguf",
    repo_path: "gemma-4-31B_q4_0-it.gguf",
    size_bytes: 17_651_001_568,
    sha256_hex: "179cfb99212709597eae5929112cfca677e1bbf566178b479ae1da0c4772874b",
}];

/// Built-in GGUF catalog matching `TranslationModelCatalog.All`.
pub static BUILTIN_GGUF_CATALOG: [BuiltinModelProfile; 9] = [
    BuiltinModelProfile {
        id: "qwen3-4b-instruct-2507-q4km-v1",
        display_name: "Qwen3 4B Instruct",
        repo_id: "unsloth/Qwen3-4B-Instruct-2507-GGUF",
        revision: "a06e946bb6b655725eafa393f4a9745d460374c9",
        prompt_kind: PromptKind::General,
        minimum_ram_gib: 8,
        gpu_gib: 4,
        translation_rating: 3,
        tier: "light",
        license: "Apache 2.0",
        assets: &[ModelAsset {
            name: "Qwen3-4B-Instruct-2507-Q4_K_M.gguf",
            repo_path: "Qwen3-4B-Instruct-2507-Q4_K_M.gguf",
            size_bytes: 2_497_281_120,
            sha256_hex: "3605803b982cb64aead44f6c1b2ae36e3acdb41d8e46c8a94c6533bc4c67e597",
        }],
    },
    BuiltinModelProfile {
        id: "translategemma-4b",
        display_name: "TranslateGemma 4B",
        repo_id: "bullerwins/translategemma-4b-it-GGUF",
        revision: "7c938465a870d8624bcfa98a8e4a3510053c19a8",
        prompt_kind: PromptKind::TranslateGemma,
        minimum_ram_gib: 8,
        gpu_gib: 4,
        translation_rating: 4,
        tier: "light",
        license: "Gemma",
        assets: &TRANSLATEGEMMA_4B_ASSETS,
    },
    BuiltinModelProfile {
        id: "hunyuan-mt-7b",
        display_name: "Hunyuan-MT 7B",
        repo_id: "mradermacher/Hunyuan-MT-7B-GGUF",
        revision: "6d6882aea2529efcfc898e54091ffa912744a3df",
        prompt_kind: PromptKind::Hunyuan,
        minimum_ram_gib: 16,
        gpu_gib: 8,
        translation_rating: 4,
        tier: "balanced",
        license: "Tencent Hunyuan",
        assets: &HUNYUAN_7B_ASSETS,
    },
    BuiltinModelProfile {
        id: "translategemma-12b",
        display_name: "TranslateGemma 12B",
        repo_id: "bullerwins/translategemma-12b-it-GGUF",
        revision: "d7d1d8cc4ff53d4bc883ef33eae3894f07833b63",
        prompt_kind: PromptKind::TranslateGemma,
        minimum_ram_gib: 24,
        gpu_gib: 12,
        translation_rating: 5,
        tier: "powerful",
        license: "Gemma",
        assets: &TRANSLATEGEMMA_12B_ASSETS,
    },
    BuiltinModelProfile {
        id: "qwen25-14b",
        display_name: "Qwen2.5 14B Instruct",
        repo_id: "Qwen/Qwen2.5-14B-Instruct-GGUF",
        revision: "b466e1f8c07172155743e8e1307507d8a4f91fbd",
        prompt_kind: PromptKind::General,
        minimum_ram_gib: 24,
        gpu_gib: 12,
        translation_rating: 4,
        tier: "powerful",
        license: "Apache 2.0",
        assets: &QWEN25_14B_ASSETS,
    },
    BuiltinModelProfile {
        id: "qwen3-14b",
        display_name: "Qwen3 14B",
        repo_id: "Qwen/Qwen3-14B-GGUF",
        revision: "530227a7d994db8eca5ab5ced2fb692b614357fd",
        prompt_kind: PromptKind::General,
        minimum_ram_gib: 24,
        gpu_gib: 12,
        translation_rating: 4,
        tier: "powerful",
        license: "Apache 2.0",
        assets: &QWEN3_14B_ASSETS,
    },
    BuiltinModelProfile {
        id: "qwen35-27b",
        display_name: "Qwen3.5 27B",
        repo_id: "unsloth/Qwen3.5-27B-GGUF",
        revision: "3221f178a6b842d04f1fb42f1c413534adcc0a6a",
        prompt_kind: PromptKind::General,
        minimum_ram_gib: 32,
        gpu_gib: 24,
        translation_rating: 5,
        tier: "workstation",
        license: "Apache 2.0",
        assets: &QWEN35_27B_ASSETS,
    },
    BuiltinModelProfile {
        id: "gemma4-26b",
        display_name: "Gemma 4 26B A4B",
        repo_id: "google/gemma-4-26B-A4B-it-qat-q4_0-gguf",
        revision: "d1c082be9cf3c8a514acf63b8761f4b41935842e",
        prompt_kind: PromptKind::General,
        minimum_ram_gib: 32,
        gpu_gib: 20,
        translation_rating: 4,
        tier: "workstation",
        license: "Apache 2.0",
        assets: &GEMMA4_26B_ASSETS,
    },
    BuiltinModelProfile {
        id: "gemma4-31b",
        display_name: "Gemma 4 31B",
        repo_id: "google/gemma-4-31B-it-qat-q4_0-gguf",
        revision: "59dde24573e7e61570dba08b18a2e1fe246955ed",
        prompt_kind: PromptKind::General,
        minimum_ram_gib: 48,
        gpu_gib: 24,
        translation_rating: 5,
        tier: "workstation",
        license: "Apache 2.0",
        assets: &GEMMA4_31B_ASSETS,
    },
];

/// Checks whether `ram_gib` satisfies `minimum_ram_gib` with `0.5 GiB` rounding tolerance.
#[must_use]
pub const fn hardware_fits(ram_gib: f64, minimum_ram_gib: i32) -> bool {
    ram_gib + 0.5 >= minimum_ram_gib as f64
}

/// Selects the recommended built-in GGUF model ID for the host hardware (`None` if < 7.5 GiB RAM).
#[must_use]
pub const fn recommended_model_id(
    ram_gib: f64,
    vram_gib: f64,
    logical_processors: i32,
) -> Option<&'static str> {
    if !ram_gib.is_finite() || ram_gib < 7.5 {
        return None;
    }
    if ram_gib >= 47.5 && vram_gib.is_finite() && vram_gib >= 23.5 {
        return Some("gemma4-31b");
    }
    if ram_gib >= 31.5 && vram_gib.is_finite() && vram_gib >= 19.5 {
        return Some("gemma4-26b");
    }
    if ram_gib >= 23.5 && vram_gib.is_finite() && vram_gib >= 11.5 && logical_processors >= 8 {
        return Some("translategemma-12b");
    }
    if ram_gib >= 15.5 && vram_gib.is_finite() && vram_gib >= 7.5 && logical_processors >= 8 {
        return Some("hunyuan-mt-7b");
    }
    Some("translategemma-4b")
}

/// Returns `true` if `id` matches `custom-<32 lowercase hex chars>`.
#[must_use]
pub fn is_valid_custom_model_id(id: &str) -> bool {
    let Some(hex) = id.strip_prefix("custom-") else {
        return false;
    };
    hex.len() == 32 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Returns `true` if `hash` is a 64-character hex SHA-256 digest.
#[must_use]
pub fn is_valid_sha256_hex(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Returns `true` if `file_name` ends with `-NNNNN-of-NNNNN.gguf` (case-insensitive).
#[must_use]
pub fn is_split_gguf_file_name(file_name: &str) -> bool {
    if file_name.len() < 20 {
        return false;
    }
    let tail = &file_name.as_bytes()[file_name.len() - 20..];
    tail[0] == b'-'
        && tail[1..=5].iter().all(u8::is_ascii_digit)
        && tail[6..10].eq_ignore_ascii_case(b"-of-")
        && tail[10..=14].iter().all(u8::is_ascii_digit)
        && tail[15..20].eq_ignore_ascii_case(b".gguf")
}

/// Validates a 24+ byte GGUF header (`GGUF` magic, version 2 or 3, non-zero tensor count).
#[must_use]
pub fn validate_gguf_header(header: &[u8]) -> bool {
    if header.len() < 24 || &header[0..4] != b"GGUF" {
        return false;
    }
    let version = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    if version != 2 && version != 3 {
        return false;
    }
    let tensor_count = u64::from_le_bytes([
        header[8], header[9], header[10], header[11], header[12], header[13], header[14],
        header[15],
    ]);
    tensor_count != 0
}

fn ends_with_icase(s: &str, suffix: &str) -> bool {
    s.len() >= suffix.len() && s[s.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

fn has_valid_dns_labels(host: &str) -> bool {
    !host.is_empty()
        && !host.starts_with('.')
        && !host.ends_with('.')
        && !host.contains("..")
        && host.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn is_valid_subdomain_of(host: &str, suffix: &str) -> bool {
    host.len() > suffix.len() && ends_with_icase(host, suffix) && has_valid_dns_labels(host)
}

/// Returns `true` if a model download URL points to `huggingface.co` or `*.hf.co` over HTTPS default port with no userinfo.
#[must_use]
pub fn is_allowed_model_download_uri(
    scheme: &str,
    user_info_len: i32,
    is_default_port: bool,
    host: &str,
) -> bool {
    if !scheme.eq_ignore_ascii_case("https")
        || user_info_len != 0
        || !is_default_port
        || host.contains('@')
        || !has_valid_dns_labels(host)
    {
        return false;
    }
    host.eq_ignore_ascii_case("huggingface.co")
        || is_valid_subdomain_of(host, ".huggingface.co")
        || is_valid_subdomain_of(host, ".hf.co")
}

/// Returns `true` if a runtime `NuPkg` URL points to `api.nuget.org` or `*.nuget.org` over HTTPS default port with no userinfo.
#[must_use]
pub fn is_allowed_runtime_download_uri(
    scheme: &str,
    user_info_len: i32,
    is_default_port: bool,
    host: &str,
) -> bool {
    if !scheme.eq_ignore_ascii_case("https")
        || user_info_len != 0
        || !is_default_port
        || host.contains('@')
        || !has_valid_dns_labels(host)
    {
        return false;
    }
    host.eq_ignore_ascii_case("api.nuget.org") || is_valid_subdomain_of(host, ".nuget.org")
}

/// Strips a trailing `.exe` suffix (ASCII case-insensitive).
#[must_use]
pub fn normalize_app_name(name: &str) -> &str {
    if ends_with_icase(name, ".exe") {
        &name[..name.len() - 4]
    } else {
        name
    }
}

/// Splits `,`/`;`/newline-separated app names, trims whitespace, strips `.exe`, and joins with `\n`.
#[must_use]
pub fn parse_apps_joined(apps: &str) -> String {
    let mut out = String::new();
    for part in apps.split([';', ',', '\r', '\n']) {
        let token = normalize_app_name(part.trim());
        if !token.is_empty() {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(token);
        }
    }
    out
}

fn contains_ascii_icase(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
}

fn starts_with_ascii_icase(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

/// Win32 class-name matchers for [`super`] native text controls.
#[must_use]
pub fn is_edit_class_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("Edit")
        || starts_with_ascii_icase(name, "RichEdit")
        || starts_with_ascii_icase(name, "WindowsForms10.EDIT.")
        || starts_with_ascii_icase(name, "WindowsForms10.RichEdit")
        || contains_ascii_icase(name, ".EDIT.")
        || contains_ascii_icase(name, "RichEdit")
        || name.eq_ignore_ascii_case("TEdit")
        || name.eq_ignore_ascii_case("TMemo")
        || name.eq_ignore_ascii_case("TRichEdit")
        || name.eq_ignore_ascii_case("TSynEdit")
        || name.eq_ignore_ascii_case("ThunderRT6TextBox")
}

/// Returns `true` if `name` is a Scintilla editor class name.
#[must_use]
pub fn is_scintilla_class_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("Scintilla") || contains_ascii_icase(name, "Scintilla")
}

/// Returns `true` if `name` is a native `ComboBox` class name.
#[must_use]
pub fn is_combobox_class_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("ComboBox")
        || name.eq_ignore_ascii_case("ComboBoxEx32")
        || starts_with_ascii_icase(name, "WindowsForms10.COMBOBOX.")
        || contains_ascii_icase(name, ".COMBOBOX.")
        || name.eq_ignore_ascii_case("TComboBox")
}

/// Returns `true` if `name` is a native `ListBox` class name.
#[must_use]
pub fn is_listbox_class_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("ListBox")
        || starts_with_ascii_icase(name, "WindowsForms10.LISTBOX.")
        || contains_ascii_icase(name, ".LISTBOX.")
        || name.eq_ignore_ascii_case("TListBox")
}

/// Resolves a Win32 selection range from `(raw_start, raw_end)` or packed `EM_GETSEL` `LRESULT`.
#[must_use]
pub const fn resolve_selection_range(
    raw_start: i32,
    raw_end: i32,
    packed_selection: i64,
) -> Option<(i32, i32)> {
    let mut start = raw_start;
    let mut end = raw_end;
    if end <= start || start < 0 {
        let [b0, b1, b2, b3, ..] = packed_selection.to_le_bytes();
        let packed = u32::from_le_bytes([b0, b1, b2, b3]);
        if packed == 0xFFFF_FFFF {
            return None;
        }
        start = (packed & 0xFFFF).cast_signed();
        end = (packed >> 16).cast_signed();
    }
    if end > start && start >= 0 {
        Some((start, end))
    } else {
        None
    }
}

/// Returns `true` if `part` contains NUL or `\u{FFFC}` needing sanitization.
#[must_use]
pub fn selection_needs_sanitization(part: &str) -> bool {
    part.contains(['\0', '\u{FFFC}'])
}

/// Bounding rectangle inputs for [`selection_valid_bounds`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SelectionBounds {
    /// Whether the rectangle was reported as empty.
    pub is_empty: bool,
    /// Left X coordinate.
    pub x: f64,
    /// Top Y coordinate.
    pub y: f64,
    /// Rectangle width.
    pub width: f64,
    /// Rectangle height.
    pub height: f64,
}

/// Validates selection bounding rectangle dimensions.
#[must_use]
pub const fn selection_valid_bounds(bounds: SelectionBounds) -> bool {
    !bounds.is_empty
        && bounds.x.is_finite()
        && bounds.y.is_finite()
        && bounds.width.is_finite()
        && bounds.height.is_finite()
        && bounds.width > 0.0
        && bounds.height > 0.0
}

/// Returns `true` if `text` can be typed via `SendInput` (`<= 4000` UTF-16 code units, no `\r`/`\n`).
#[must_use]
pub fn can_send_unicode_input(text: &str) -> bool {
    let mut u16_len = 0usize;
    for ch in text.chars() {
        if ch == '\n' || ch == '\r' {
            return false;
        }
        u16_len += ch.len_utf16();
        if u16_len > 4000 {
            return false;
        }
    }
    true
}

/// Tap-arming phase for [`ShiftTapState`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ShiftTapPhase {
    /// No tap armed.
    #[default]
    Idle,
    /// First tap completed within window; waiting for second tap.
    Armed,
    /// Second Shift key-down observed while armed; waiting for quick key-up.
    SecondCandidate,
    /// First Shift key-down observed while not armed.
    FirstHold,
}

/// Double-Shift shortcut state machine matching `VnShiftTapState` in `TranslationShiftShortcut.cpp`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShiftTapState {
    /// Currently held Shift VK (`0x10`, `0xA0`, or `0xA1`).
    pub held_key: u32,
    /// Timestamp when `held_key` was pressed.
    pub down_time: u32,
    /// Timestamp of the first completed Shift tap.
    pub last_tap: u32,
    /// Timestamp of the most recent Shift key event.
    pub last_shift_event: u32,
    /// Timestamp of the most recent non-Shift key event.
    pub last_other_event: u32,
    /// Foreground window handle associated with the active tap sequence.
    pub window: isize,
    /// Tap arming phase (`Idle`, `FirstHold`, `Armed`, `SecondCandidate`).
    pub phase: ShiftTapPhase,
    /// Guard requiring `> 500 ms` quiet after a trigger before re-arming.
    pub waiting_for_quiet: bool,
    /// Whether a non-Shift key event has been observed.
    pub has_other_event: bool,
}

/// Input event fed into [`ShiftTapState::process`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShiftKeyEvent {
    /// Win32 virtual key code.
    pub key: u32,
    /// `true` on key-down, `false` on key-up.
    pub down: bool,
    /// Event timestamp in milliseconds.
    pub time: u32,
    /// Foreground HWND (`0` = none).
    pub window: isize,
    /// `true` if fullscreen or blocked app suppresses the shortcut.
    pub blocked: bool,
}

impl ShiftTapState {
    /// Returns whether a prior tap is armed (`has_tap` in ABI 2.1).
    #[must_use]
    pub const fn has_tap(&self) -> bool {
        matches!(
            self.phase,
            ShiftTapPhase::Armed | ShiftTapPhase::SecondCandidate
        )
    }

    /// Returns whether the second tap candidate is active (`second_tap` in ABI 2.1).
    #[must_use]
    pub const fn is_second_tap(&self) -> bool {
        matches!(self.phase, ShiftTapPhase::SecondCandidate)
    }

    /// Resets all tap and quiet state (`vn_transshift_reset`).
    pub fn reset(&mut self) {
        self.reset_taps();
        self.waiting_for_quiet = false;
        self.has_other_event = false;
    }

    fn reset_taps(&mut self) {
        self.held_key = 0;
        self.phase = ShiftTapPhase::Idle;
        self.window = 0;
    }

    fn handle_shift_down(&mut self, ev: ShiftKeyEvent) -> bool {
        if !self.has_tap()
            && self.has_other_event
            && ev.time.wrapping_sub(self.last_other_event) < 150
        {
            self.reset_taps();
            return false;
        }
        if self.held_key == ev.key {
            return false;
        }
        if self.held_key != 0 {
            self.reset_taps();
            return false;
        }
        self.phase = if self.has_tap() && ev.time.wrapping_sub(self.last_tap) <= 500 {
            ShiftTapPhase::SecondCandidate
        } else {
            ShiftTapPhase::FirstHold
        };
        self.held_key = ev.key;
        self.down_time = ev.time;
        false
    }

    fn handle_shift_up(&mut self, ev: ShiftKeyEvent) -> bool {
        if self.held_key != ev.key {
            self.reset_taps();
            return false;
        }
        self.held_key = 0;
        if ev.time.wrapping_sub(self.down_time) > 300 {
            self.phase = ShiftTapPhase::Idle;
            return false;
        }
        let triggered = self.is_second_tap();
        self.phase = if triggered {
            ShiftTapPhase::Idle
        } else {
            ShiftTapPhase::Armed
        };
        self.last_tap = ev.time;
        if triggered {
            self.waiting_for_quiet = true;
        }
        triggered
    }

    /// Processes a single keyboard hook event, returning `true` when double-Shift triggers.
    pub fn process(&mut self, ev: ShiftKeyEvent) -> bool {
        let shift = matches!(ev.key, 0x10 | 0xA0 | 0xA1);
        if shift {
            let quiet = ev.time.wrapping_sub(self.last_shift_event) > 500;
            self.last_shift_event = ev.time;
            if self.waiting_for_quiet && !quiet {
                self.reset_taps();
                return false;
            }
            if quiet {
                self.waiting_for_quiet = false;
            }
        }
        if ev.blocked || ev.window == 0 {
            self.reset_taps();
            return false;
        }
        if !shift {
            self.last_other_event = ev.time;
            self.has_other_event = true;
            self.reset_taps();
            return false;
        }
        if self.window != ev.window {
            self.reset_taps();
            self.window = ev.window;
        }
        if ev.down {
            self.handle_shift_down(ev)
        } else {
            self.handle_shift_up(ev)
        }
    }
}

/// Pinned asset descriptor for bounded pure-Rust `.nupkg` extraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NupkgAssetSpec<'a> {
    /// Target asset file name (e.g., `"llama.dll"`).
    pub name: &'a str,
    /// Lowercase or uppercase 64-char hex SHA-256 expected digest.
    pub sha256_hex: &'a str,
}

/// Looks up the expected SHA-256 hex digest for `name` in an asset manifest.
#[must_use]
pub fn find_asset_sha256<'a>(assets: &[NupkgAssetSpec<'a>], name: &str) -> Option<&'a str> {
    assets
        .iter()
        .find(|spec| spec.name.eq_ignore_ascii_case(name))
        .map(|spec| spec.sha256_hex)
}

/// Extracts and SHA-256-verifies pinned assets from a `.nupkg` ZIP reader within `max_total_bytes`.
///
/// # Errors
/// Returns [`VnCoreError::LimitExceeded`] if uncompressed/extracted bytes exceed `max_total_bytes`,
/// [`VnCoreError::Unauthorized`] if a SHA-256 digest mismatches, or [`VnCoreError::Failure`] on malformed ZIP/missing entry.
pub fn extract_nupkg_assets<R: Read + Seek>(
    reader: R,
    prefixes: &[&str],
    assets: &[NupkgAssetSpec<'_>],
    max_total_bytes: u64,
) -> Result<HashMap<String, Vec<u8>>, VnCoreError> {
    let mut archive = ZipArchive::new(reader)
        .map_err(|e| VnCoreError::Failure(format!("invalid runtime nupkg archive: {e}")))?;
    let mut total_extracted: u64 = 0;
    let mut out = HashMap::with_capacity(assets.len());

    for spec in assets {
        let entry_name = resolve_entry_name(&mut archive, prefixes, spec.name)?;
        let mut entry = archive
            .by_name(&entry_name)
            .map_err(|e| VnCoreError::Failure(format!("missing asset {}: {e}", spec.name)))?;
        let declared_size = entry.size();
        let remaining = max_total_bytes.saturating_sub(total_extracted);
        if declared_size > remaining {
            return Err(VnCoreError::LimitExceeded(
                "extracted nupkg runtime exceeds maximum size",
            ));
        }

        let cap = usize::try_from(declared_size.min(remaining))
            .map_err(|_| VnCoreError::LimitExceeded("entry size exceeds addressable memory"))?;
        let mut buf = Vec::with_capacity(cap);
        let read_bytes = (&mut entry)
            .take(remaining.saturating_add(1))
            .read_to_end(&mut buf)
            .map_err(|e| VnCoreError::Failure(format!("failed reading {}: {e}", spec.name)))?;
        let read_u64 = u64::try_from(read_bytes)
            .map_err(|_| VnCoreError::LimitExceeded("entry read exceeds u64"))?;
        if read_u64 > remaining {
            return Err(VnCoreError::LimitExceeded(
                "extracted nupkg runtime exceeds maximum size",
            ));
        }
        total_extracted += read_u64;

        verify_sha256_hex(&buf, spec.sha256_hex)?;
        out.insert(spec.name.to_owned(), buf);
    }
    Ok(out)
}

fn resolve_entry_name<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    prefixes: &[&str],
    name: &str,
) -> Result<String, VnCoreError> {
    if name.is_empty() || name.contains(['/', '\\']) || name.contains("..") {
        return Err(VnCoreError::InvalidArg("invalid nupkg asset name"));
    }
    for prefix in prefixes {
        let candidate = format!("{prefix}{name}");
        if archive.index_for_name(&candidate).is_some() {
            return Ok(candidate);
        }
    }
    Err(VnCoreError::Failure(format!(
        "missing {name} in runtime nupkg"
    )))
}

/// Verifies a computed 32-byte SHA-256 digest against a 64-character hex string.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] on malformed hex or [`VnCoreError::Unauthorized`] on mismatch.
pub fn verify_sha256_digest(actual: &[u8; 32], expected_hex: &str) -> Result<(), VnCoreError> {
    if expected_hex.len() != 64 {
        return Err(VnCoreError::InvalidArg(
            "expected sha256 hex must be 64 chars",
        ));
    }
    let mut expected = [0u8; 32];
    for (idx, chunk) in expected_hex
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .enumerate()
    {
        let hi = hex_nibble(chunk[0]).ok_or(VnCoreError::InvalidArg("invalid sha256 hex"))?;
        let lo = hex_nibble(chunk[1]).ok_or(VnCoreError::InvalidArg("invalid sha256 hex"))?;
        expected[idx] = (hi << 4) | lo;
    }
    let mut diff = 0u8;
    for (a, b) in actual.iter().zip(expected.iter()) {
        diff |= a ^ b;
    }
    if diff != 0 {
        return Err(VnCoreError::Unauthorized(
            "runtime asset sha256 digest mismatch",
        ));
    }
    Ok(())
}

/// Computes SHA-256 over `bytes` and verifies it matches `expected_hex`.
///
/// # Errors
/// Returns [`VnCoreError::InvalidArg`] on malformed hex or [`VnCoreError::Unauthorized`] on mismatch.
pub fn verify_sha256_hex(bytes: &[u8], expected_hex: &str) -> Result<(), VnCoreError> {
    let actual: [u8; 32] = Sha256::digest(bytes).into();
    verify_sha256_digest(&actual, expected_hex)
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Computes lowercase hex SHA-256 of `bytes`.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Pinned Vulkan runtime `NuPkg` constants matching `TranslationNativeRuntime.cs`.
pub const VULKAN_NUPKG_URL: &str = "https://api.nuget.org/v3-flatcontainer/llamasharp.backend.vulkan.windows/0.27.0/llamasharp.backend.vulkan.windows.0.27.0.nupkg";

/// Primary and legacy `NuPkg` archive path prefixes for Vulkan DLLs.
pub const VULKAN_NUPKG_PREFIXES: [&str; 2] = [
    "LLamaSharpRuntimes/win-x64/native/vulkan/",
    "runtimes/win-x64/native/vulkan/",
];

/// Pinned Vulkan DLLs and SHA-256 digests (`llamasharp.backend.vulkan.windows.0.27.0`).
pub const VULKAN_ASSETS: [NupkgAssetSpec<'static>; 4] = [
    NupkgAssetSpec {
        name: "llama.dll",
        sha256_hex: "E9F3127597085CE9D9A0E49E4BD1F62EFE35624C76F0964E802DC7C60B5156BB",
    },
    NupkgAssetSpec {
        name: "ggml-vulkan.dll",
        sha256_hex: "515171EFA8556572795EA37F78193EF56D3DD5079D3D221979BE89C107938038",
    },
    NupkgAssetSpec {
        name: "ggml-base.dll",
        sha256_hex: "7E838BA129672C59AD728F56FC5685CADEFDA56AD50A8FCBCCBB9C851ED90B4A",
    },
    NupkgAssetSpec {
        name: "ggml.dll",
        sha256_hex: "7465A5E0B304255A62FB2E5D01C106CC39FC0F4362BFD99FF99ACB1278CACCCC",
    },
];

/// Pinned CTranslate2 runtime DLLs and SHA-256 digests.
pub const CT2_RUNTIME_ASSETS: [NupkgAssetSpec<'static>; 2] = [
    NupkgAssetSpec {
        name: "ctranslate2.dll",
        sha256_hex: "A9009AD682A2C5A11F6942C3B8DAC68189D629685EF02FBC3E1AB6E4C6082AB8",
    },
    NupkgAssetSpec {
        name: "libiomp5md.dll",
        sha256_hex: "982233366B0AFCDA1E0F55A0B134097E35B779613F54DDB69E685E6CD06B755F",
    },
];

/// Pinned `llama.cpp` CPU AVX2 runtime DLLs and SHA-256 digests.
pub const CPU_AVX2_ASSETS: [NupkgAssetSpec<'static>; 4] = [
    NupkgAssetSpec {
        name: "ggml-base.dll",
        sha256_hex: "09835B5FAEC3ACC7E88F0DDEE1DDF8A303108C9664FC581C6B5BFF03F1032353",
    },
    NupkgAssetSpec {
        name: "ggml-cpu.dll",
        sha256_hex: "5C579F09D7B4F782C534B03F5962FF82CDDDF9374AA443175F9DB3CBC86B7B3C",
    },
    NupkgAssetSpec {
        name: "ggml.dll",
        sha256_hex: "44EC41894EB611C9BB86055CEDB6759603FCB6A9DC994ABCCB15F08A031B486A",
    },
    NupkgAssetSpec {
        name: "llama.dll",
        sha256_hex: "1AA8F6F65386B7B977F9A0BB631D6D7E2A30D3BEB3F5747E80E1B114F4885FB8",
    },
];

/// Pinned `llama.cpp` CPU non-AVX runtime DLLs and SHA-256 digests.
pub const CPU_NOAVX_ASSETS: [NupkgAssetSpec<'static>; 4] = [
    NupkgAssetSpec {
        name: "ggml-base.dll",
        sha256_hex: "57803FBA605D6E3EAE4BFC48BF6B120C03DDD3926AD5A0E3BB2B11598B20F598",
    },
    NupkgAssetSpec {
        name: "ggml-cpu.dll",
        sha256_hex: "BB3D65715350DF4B9F2D605367E7063E27C40146330E6ED9807598C41AEC08A5",
    },
    NupkgAssetSpec {
        name: "ggml.dll",
        sha256_hex: "905EC5EA9DB9BD1E795CF2CB4F7F9399C50E82A74379EFE75815DE7715DA45CF",
    },
    NupkgAssetSpec {
        name: "llama.dll",
        sha256_hex: "6E18361B4FDCE03588C19CC21A818FFCB4D3326D3DEBAA898AF4CC27FD10C877",
    },
];

/// Pinned ONNX Runtime + DirectML DLLs and SHA-256 digests.
pub const ORT_DIRECTML_ASSETS: [NupkgAssetSpec<'static>; 2] = [
    NupkgAssetSpec {
        name: "onnxruntime.dll",
        sha256_hex: "E7EEDEC6A6F26DC39DC948276A75EF6D2BEE3FFF944D874CEED0BBD3B97BFF40",
    },
    NupkgAssetSpec {
        name: "DirectML.dll",
        sha256_hex: "9C9E6D822561C6C41B90E6994B3E8857CF1D66DBFB1E0C4C799C7C89B4E92DA1",
    },
];

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    use super::*;

    #[test]
    fn model_uri_accepts_case_insensitive_huggingface_host() {
        assert!(is_allowed_model_download_uri(
            "https",
            0,
            true,
            "HUGGINGFACE.CO"
        ));
        assert!(is_allowed_model_download_uri("https", 0, true, "cdn.HF.CO"));
        assert!(!is_allowed_model_download_uri(
            "http",
            0,
            true,
            "huggingface.co"
        ));
    }

    #[test]
    fn extract_nupkg_assets_rejects_traversal_names() {
        let mut buf = Vec::new();
        {
            let mut zw = ZipWriter::new(Cursor::new(&mut buf));
            let opts = SimpleFileOptions::default();
            zw.start_file("runtimes/win-x64/native/vulkan/ok.dll", opts)
                .ok();
            let _ = zw.write_all(b"abc");
            let _ = zw.finish();
        }
        for bad in ["", "../ok.dll", "sub/ok.dll", r"sub\ok.dll", ".."] {
            let specs = [NupkgAssetSpec {
                name: bad,
                sha256_hex: &"0".repeat(64),
            }];
            let res = extract_nupkg_assets(
                Cursor::new(buf.as_slice()),
                &VULKAN_NUPKG_PREFIXES,
                &specs,
                1024,
            );
            assert!(matches!(res, Err(VnCoreError::InvalidArg(_))), "{bad}");
        }
    }

    #[test]
    fn rejects_nan_ram_and_malformed_allowlist_hosts() {
        assert_eq!(recommended_model_id(f64::NAN, 24.0, 16), None);
        assert_eq!(recommended_model_id(f64::INFINITY, 24.0, 16), None);
        assert_eq!(
            recommended_model_id(48.0, f64::NAN, 16),
            Some("translategemma-4b")
        );

        for bad_host in [
            ".hf.co",
            ".huggingface.co",
            "foo..hf.co",
            "-bad.hf.co",
            "u@cdn.hf.co",
        ] {
            assert!(
                !is_allowed_model_download_uri("https", 0, true, bad_host),
                "{bad_host}"
            );
        }
        assert!(is_allowed_model_download_uri(
            "HTTPS",
            0,
            true,
            "cdn-lfs.hf.co"
        ));
    }

    #[test]
    fn rejects_malformed_runtime_allowlist_hosts() {
        assert!(!is_allowed_runtime_download_uri(
            "https",
            0,
            true,
            ".nuget.org"
        ));
        assert!(is_allowed_runtime_download_uri(
            "HTTPS",
            0,
            true,
            "dist.nuget.org"
        ));
    }
}
