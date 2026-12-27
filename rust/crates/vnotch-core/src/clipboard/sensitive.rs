//! Sensitive clipboard content detection, NFC normalization, Luhn, secret filenames, and labels.

use unicode_normalization::{IsNormalized, UnicodeNormalization, is_nfc_quick};
use zeroize::Zeroizing;

use super::classifier::{is_regex_word_char, is_word_boundary};
use super::jwt::verify_jwt_segments;

/// Sensitive detector schema version (`ClipboardSensitiveData.DetectorVersion`).
pub const DETECTOR_VERSION: i32 = 2;
/// Display mask used for sensitive clipboard titles and previews.
pub const MASK: &str = "••••••••";
const MAX_INSPECT_UTF16_LEN: usize = 1_000_000;

const PM_NAMES: [&str; 14] = [
    "1password",
    "bitwarden",
    "keepass",
    "keepassxc",
    "lastpass",
    "enpass",
    "dashlane",
    "nordpass",
    "protonpass",
    "proton pass",
    "roboform",
    "authpass",
    "keeper",
    "safeincloud",
];

const NON_VALUES: [&str; 15] = [
    "null",
    "undefined",
    "true",
    "false",
    "none",
    "required",
    "optional",
    "missing",
    "invalid",
    "incorrect",
    "expired",
    "string",
    "redacted",
    "your_password",
    "your_api_key",
];

const FILE_EXTENSIONS: [&str; 30] = [
    ".cs", ".xaml", ".json", ".png", ".jpg", ".jpeg", ".exe", ".dll", ".md", ".html", ".txt",
    ".ts", ".tsx", ".js", ".jsx", ".py", ".zip", ".pdf", ".docx", ".xlsx", ".csv", ".xml", ".yaml",
    ".yml", ".log", ".sql", ".css", ".svg", ".mp4", ".mp3",
];

const SECRET_FILENAMES: [&str; 8] = [
    "id_rsa",
    "id_ed25519",
    "id_ecdsa",
    "id_dsa",
    ".npmrc",
    ".netrc",
    "credentials",
    ".env",
];

const SECRET_EXTS: [&str; 8] = [
    ".pem", ".key", ".pfx", ".p12", ".kdbx", ".env", ".ppk", ".ovpn",
];

const CRED_EXACT_LABELS: [&str; 12] = [
    "passphrase",
    "password",
    "passcode",
    "passwd",
    "apikey",
    "token",
    "totp",
    "pass",
    "pwd",
    "pin",
    "otp",
    "2fa",
];

const CRED_COMPOUND_LABELS: [(&str, &str); 11] = [
    ("private", "key"),
    ("secret", "key"),
    ("access", "key"),
    ("api", "key"),
    ("client", "secret"),
    ("auth", "token"),
    ("access", "token"),
    ("refresh", "token"),
    ("session", "token"),
    ("id", "token"),
    ("verification", "code"),
];

const SECRET_SUFFIXES: [&str; 7] = ["key", "token", "value", "id", "code", "string", "hash"];

const VN_COMPOUNDS: [(&str, &str); 8] = [
    ("mật", "khẩu"),
    ("mat", "khau"),
    ("mật", "mã"),
    ("mat", "ma"),
    ("mã", "pin"),
    ("ma", "pin"),
    ("mã", "otp"),
    ("ma", "otp"),
];

const VN_TRIPLES: [(&str, &str, &str); 6] = [
    ("mã", "xác", "nhận"),
    ("mã", "xác", "thực"),
    ("ma", "xac", "nhan"),
    ("ma", "xac", "thuc"),
    ("mã", "bảo", "mật"),
    ("ma", "bao", "mat"),
];

const CONTEXT_PHRASES: [&str; 9] = [
    "otp",
    "mã otp",
    "ma otp",
    "mã xác nhận",
    "ma xac nhan",
    "mã xác thực",
    "ma xac thuc",
    "verification code",
    "security code",
];

/// Classification reason for sensitive clipboard detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(i32)]
pub enum SensitivityReason {
    /// Not sensitive.
    #[default]
    None = 0,
    /// Copied from a recognized password manager process/app.
    PasswordManager = 1,
    /// Structured token, key, JWT, or credential URL.
    CredentialFormat = 2,
    /// Key-value credential assignment (`password=...`).
    CredentialLabel = 3,
    /// Contextual or standalone OTP / verification code.
    VerificationCode = 4,
    /// Luhn-valid payment card number.
    PaymentCard = 5,
    /// High-entropy or decorated standalone password.
    StandalonePassword = 6,
    /// Ambiguous token/symbol pattern.
    Ambiguous = 7,
    /// Input exceeded inspection cap or contained invalid UTF-16 surrogates.
    InspectionLimit = 8,
}

/// Confidence level for sensitive clipboard detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(i32)]
pub enum SensitivityConfidence {
    /// No sensitivity detected.
    #[default]
    None = 0,
    /// Possible (not masked).
    Possible = 1,
    /// Likely (masked).
    Likely = 2,
    /// High (masked).
    High = 3,
}

/// Result of sensitive-data analysis without exposing matched spans.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SensitivityResult {
    /// Reason discriminant.
    pub reason: SensitivityReason,
    /// Confidence discriminant.
    pub confidence: SensitivityConfidence,
}

impl SensitivityResult {
    /// Returns `true` when the item should be masked (`Likely` or `High`).
    #[must_use]
    pub const fn should_mask(self) -> bool {
        matches!(
            self.confidence,
            SensitivityConfidence::Likely | SensitivityConfidence::High
        )
    }
}

/// Returns [`MASK`] for non-empty text, or `""` for empty text.
#[must_use]
pub const fn create_layout_mask(text: &str) -> &'static str {
    if text.is_empty() { "" } else { MASK }
}

/// Returns `true` if `path` refers to a known secret filename or extension.
#[must_use]
pub fn is_sensitive_file_name(path: &str) -> bool {
    if path.trim().is_empty() {
        return false;
    }
    let root = if path.len() >= 2
        && path.as_bytes()[0].is_ascii_alphabetic()
        && path.as_bytes()[1] == b':'
    {
        2
    } else {
        0
    };
    let name_start = path[root..]
        .rfind(['\\', '/'])
        .map_or(root, |pos| root + pos + 1);
    let file_name = &path[name_start..];
    if file_name.is_empty() {
        return false;
    }
    if SECRET_FILENAMES
        .iter()
        .any(|s| file_name.eq_ignore_ascii_case(s))
    {
        return true;
    }
    let ext = get_path_ext(file_name);
    !ext.is_empty() && SECRET_EXTS.iter().any(|se| ext.eq_ignore_ascii_case(se))
}

/// Returns `true` if `app` or `exe` belongs to a known password manager.
#[must_use]
pub fn is_from_password_manager(app: &str, exe: &str) -> bool {
    let target = if exe.trim().is_empty() {
        app.trim()
    } else {
        get_file_name_without_ext(exe)
    };
    PM_NAMES.iter().any(|pm| target.eq_ignore_ascii_case(pm))
}

/// Validates a credential RHS value against placeholder/mask/env-var exclusions.
#[must_use]
pub fn is_credential_value(raw_val: &str) -> bool {
    let mut val = raw_val.trim();
    if val.len() >= 2
        && ((val.starts_with('"') && val.ends_with('"'))
            || (val.starts_with('\'') && val.ends_with('\'')))
    {
        val = val[1..val.len() - 1].trim();
    }
    if val.is_empty() || val.encode_utf16().count() > 256 {
        return false;
    }
    if val.starts_with(['$', '%']) || has_env_prefix(val) {
        return false;
    }
    if val.contains(['\r', '\n', '<', '>', '{', '}']) {
        return false;
    }
    if NON_VALUES.iter().any(|nv| val.eq_ignore_ascii_case(nv)) {
        return false;
    }
    !val.chars().all(|c| c == '*' || c == '\u{2022}')
}

fn has_env_prefix(val: &str) -> bool {
    starts_icase(val, "process.env.")
        || starts_icase(val, "os.environ")
        || starts_icase(val, "env.")
        || starts_icase(val, "system.environment")
}

/// Performs Luhn validation over 13..=19 ASCII digits (rejecting repeated single-digit runs).
#[must_use]
pub fn luhn_check(candidate: &str) -> bool {
    let mut digits = [0u8; 19];
    let mut count = 0usize;
    for b in candidate.bytes() {
        if b.is_ascii_digit() {
            if count >= 19 {
                return false;
            }
            digits[count] = b - b'0';
            count += 1;
        }
    }
    if count < 13 {
        return false;
    }
    let first = digits[0];
    let mut repeated = true;
    let mut sum = 0u32;
    for (pos, &d) in digits[..count].iter().rev().enumerate() {
        repeated &= d == first;
        let mut n = u32::from(d);
        if pos % 2 == 1 {
            n *= 2;
            if n > 9 {
                n -= 9;
            }
        }
        sum += n;
    }
    !repeated && sum.is_multiple_of(10)
}

const HINT_ASCII: u8 = 1 << 0;
const HINT_NON_WS: u8 = 1 << 1;
const HINT_DOT: u8 = 1 << 2;
const HINT_COLON: u8 = 1 << 3;
const HINT_AT: u8 = 1 << 4;
const HINT_SCHEME_SEP: u8 = 1 << 5;
const HINT_HEX_32: u8 = 1 << 6;

#[derive(Default)]
struct TextScanHints {
    flags: u8,
    total_digits: usize,
    max_digit_run: usize,
}

impl TextScanHints {
    #[inline]
    const fn has(&self, mask: u8) -> bool {
        (self.flags & mask) != 0
    }
}

const PCLS_NON_WS: u8 = HINT_NON_WS;
const PCLS_DOT: u8 = HINT_DOT;
const PCLS_COLON: u8 = HINT_COLON;
const PCLS_AT: u8 = HINT_AT;
const PCLS_DIGIT: u8 = 1 << 5;
const PCLS_HEX_ALPHA: u8 = 1 << 6;
const PCLS_NON_ASCII: u8 = 1 << 7;
const PCLS_DIRECT_HINTS: u8 = PCLS_NON_WS | PCLS_DOT | PCLS_COLON | PCLS_AT;

const PRESCAN_CLASS: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut byte = 0u8;
    loop {
        let mut c = 0u8;
        if byte >= 0x80 {
            c = PCLS_NON_ASCII | PCLS_NON_WS;
        } else {
            if !matches!(byte, b' ' | b'\t'..=b'\r') {
                c |= PCLS_NON_WS;
            }
            if byte == b'.' {
                c |= PCLS_DOT;
            } else if byte == b':' {
                c |= PCLS_COLON;
            } else if byte == b'@' {
                c |= PCLS_AT;
            } else if byte.is_ascii_digit() {
                c |= PCLS_DIGIT;
            } else if matches!(byte, b'a'..=b'f' | b'A'..=b'F') {
                c |= PCLS_HEX_ALPHA;
            }
        }
        t[byte as usize] = c;
        if byte == u8::MAX {
            break;
        }
        byte += 1;
    }
    t
};

#[inline]
fn bump_hex_run(cur_hex: &mut usize, flags: &mut u8) {
    *cur_hex += 1;
    if *cur_hex >= 32 {
        *flags |= HINT_HEX_32;
    }
}

fn prescan_text_hints(text: &str) -> TextScanHints {
    let bytes = text.as_bytes();
    let (mut flags, mut total_digits, mut max_digit_run) = (HINT_ASCII, 0usize, 0usize);
    let (mut cur_digits, mut cur_hex) = (0usize, 0usize);
    for (idx, &b) in bytes.iter().enumerate() {
        let cls = PRESCAN_CLASS[usize::from(b)];
        flags |= cls & PCLS_DIRECT_HINTS;
        if (cls & PCLS_NON_ASCII) != 0 {
            flags &= !HINT_ASCII;
            (cur_digits, cur_hex) = (0, 0);
        } else if (cls & PCLS_DIGIT) != 0 {
            total_digits += 1;
            cur_digits += 1;
            max_digit_run = max_digit_run.max(cur_digits);
            bump_hex_run(&mut cur_hex, &mut flags);
        } else {
            cur_digits = 0;
            if (cls & PCLS_HEX_ALPHA) != 0 {
                bump_hex_run(&mut cur_hex, &mut flags);
            } else {
                cur_hex = 0;
                if (cls & PCLS_COLON) != 0 && bytes.get(idx + 1..idx + 3) == Some(b"//") {
                    flags |= HINT_SCHEME_SEP;
                }
            }
        }
    }
    TextScanHints {
        flags,
        total_digits,
        max_digit_run,
    }
}

/// Analyzes UTF-8 text and source app/exe for sensitive data.
#[must_use]
pub fn analyze(text: &str, app: &str, exe: &str) -> SensitivityResult {
    if is_from_password_manager(app, exe) {
        return SensitivityResult {
            reason: SensitivityReason::PasswordManager,
            confidence: SensitivityConfidence::High,
        };
    }
    analyze_text_only(text, None)
}

fn analyze_text_only(text: &str, known_utf16_len: Option<usize>) -> SensitivityResult {
    let hints = prescan_text_hints(text);
    if hints.has(HINT_ASCII) {
        if !hints.has(HINT_NON_WS) {
            return SensitivityResult::default();
        }
        if text.len() > MAX_INSPECT_UTF16_LEN {
            return SensitivityResult {
                reason: SensitivityReason::InspectionLimit,
                confidence: SensitivityConfidence::High,
            };
        }
        return inspect_normalized_with_hints(text, &hints);
    }
    analyze_non_ascii(text, &hints, known_utf16_len)
}

fn analyze_non_ascii(
    text: &str,
    hints: &TextScanHints,
    known_utf16_len: Option<usize>,
) -> SensitivityResult {
    if text.trim().is_empty() {
        return SensitivityResult::default();
    }
    let utf16_len = known_utf16_len.unwrap_or_else(|| text.encode_utf16().count());
    if utf16_len > MAX_INSPECT_UTF16_LEN {
        return SensitivityResult {
            reason: SensitivityReason::InspectionLimit,
            confidence: SensitivityConfidence::High,
        };
    }
    if is_nfc_quick(text.chars()) == IsNormalized::Yes {
        inspect_normalized_with_hints(text, hints)
    } else {
        let normalized: Zeroizing<String> = Zeroizing::new(text.nfc().collect());
        let norm_hints = prescan_text_hints(&normalized);
        inspect_normalized_with_hints(&normalized, &norm_hints)
    }
}

/// Analyzes raw UTF-16 code units (catching unpaired surrogates as `InspectionLimit`).
#[must_use]
pub fn analyze_utf16(text_u16: &[u16], app_u16: &[u16], exe_u16: &[u16]) -> SensitivityResult {
    let app = String::from_utf16_lossy(app_u16);
    let exe = String::from_utf16_lossy(exe_u16);
    if is_from_password_manager(&app, &exe) {
        return SensitivityResult {
            reason: SensitivityReason::PasswordManager,
            confidence: SensitivityConfidence::High,
        };
    }
    if text_u16.iter().all(|&u| is_u16_ws(u)) {
        return SensitivityResult::default();
    }
    if text_u16.len() > MAX_INSPECT_UTF16_LEN {
        return SensitivityResult {
            reason: SensitivityReason::InspectionLimit,
            confidence: SensitivityConfidence::High,
        };
    }
    let Ok(text) = String::from_utf16(text_u16) else {
        return SensitivityResult {
            reason: SensitivityReason::InspectionLimit,
            confidence: SensitivityConfidence::High,
        };
    };
    let text = Zeroizing::new(text);
    analyze_text_only(&text, Some(text_u16.len()))
}

const fn is_u16_ws(u: u16) -> bool {
    matches!(u, 0x09..=0x0D | 0x20 | 0x85 | 0xA0)
}

fn inspect_normalized_with_hints(normalized: &str, hints: &TextScanHints) -> SensitivityResult {
    if let Some(res) = scan_credentials_single_pass(normalized, hints) {
        return res;
    }
    if normalized.len() >= 32
        && hints.has(HINT_HEX_32)
        && let Some(hex_res) = inspect_hex_payload(normalized)
    {
        return hex_res;
    }
    inspect_codes_cards_and_standalone(normalized, hints.total_digits, hints.max_digit_run)
}

#[inline]
fn maybe_token_starter(bytes: &[u8], i: usize, has_scheme_sep: bool) -> bool {
    let b0 = bytes[i].to_ascii_lowercase();
    let b1 = bytes.get(i + 1).copied().unwrap_or(0).to_ascii_lowercase();
    match b0 {
        b's' => matches!(b1, b'k' | b'g') || has_scheme_sep,
        b'g' => matches!(b1, b'h' | b'i') || has_scheme_sep,
        b'a' => matches!(b1, b'k' | b'i') || has_scheme_sep,
        b'x' => b1 == b'o' || has_scheme_sep,
        b'r' => b1 == b'k' || has_scheme_sep,
        b'b' => b1 == b'e' || has_scheme_sep,
        b'm' | b'n' => (bytes.len() - i >= 59 && b1.is_ascii_alphanumeric()) || has_scheme_sep,
        _ => has_scheme_sep && b0.is_ascii_alphabetic(),
    }
}

#[inline]
fn maybe_english_label_starter(bytes: &[u8], i: usize) -> bool {
    let b0 = bytes[i].to_ascii_lowercase();
    let b1 = bytes.get(i + 1).copied().unwrap_or(0).to_ascii_lowercase();
    matches!(
        (b0, b1),
        (b's', b'e' | b'k')
            | (b'p', b'a' | b'r' | b'w' | b'i')
            | (b'a', b'p' | b'u' | b'c')
            | (b'c', b'l')
            | (b'r' | b'v', b'e')
            | (b'i', b'd')
            | (b't', b'o')
            | (b'o', b't')
            | (b'2', b'f')
    )
}

struct AsciiScanState {
    idx: usize,
    word_flags: u8,
}

impl AsciiScanState {
    const CUR_WORD: u8 = 1;
    const PREV_WORD: u8 = 2;

    const fn is_word_start(&self) -> bool {
        (self.word_flags & (Self::CUR_WORD | Self::PREV_WORD)) == Self::CUR_WORD
    }

    const fn prev_is_word(&self) -> bool {
        (self.word_flags & Self::PREV_WORD) != 0
    }
}

fn has_jwt_fast(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i + 10 <= bytes.len() {
        let Some(rel) = memchr::memchr2(b'e', b'E', &bytes[i..bytes.len() - 9]) else {
            return false;
        };
        let pos = i + rel;
        if bytes[pos + 1..pos + 3].eq_ignore_ascii_case(b"yj")
            && is_word_boundary(text, pos)
            && try_jwt_at(text, pos) == Some(usize::MAX)
        {
            return true;
        }
        i = pos + 1;
    }
    false
}

const SCLS_WORD: u8 = 1 << 0;
const SCLS_TOKEN_START: u8 = 1 << 1;
const SCLS_LABEL_START: u8 = 1 << 2;
const SCLS_ALPHA: u8 = 1 << 3;
const SCLS_DASH: u8 = 1 << 4;
const SCLS_W: u8 = 1 << 5;

const ASCII_SCAN_CLASS: [u8; 128] = {
    let mut t = [0u8; 128];
    let mut b = 0u8;
    while b < 128 {
        let lo = b.to_ascii_lowercase();
        let mut c = 0u8;
        if b.is_ascii_alphanumeric() || b == b'_' {
            c |= SCLS_WORD;
        }
        if b.is_ascii_alphabetic() {
            c |= SCLS_ALPHA;
        }
        if matches!(lo, b's' | b'g' | b'a' | b'x' | b'r' | b'b' | b'm' | b'n') {
            c |= SCLS_TOKEN_START;
        }
        if matches!(
            lo,
            b's' | b'p' | b'a' | b'c' | b'r' | b'v' | b'i' | b't' | b'o' | b'2' | b'm'
        ) {
            c |= SCLS_LABEL_START;
        }
        if b == b'-' {
            c |= SCLS_DASH;
        }
        if lo == b'w' {
            c |= SCLS_W;
        }
        t[b as usize] = c;
        b += 1;
    }
    t
};

const CRED_FORMAT_RESULT: SensitivityResult = SensitivityResult {
    reason: SensitivityReason::CredentialFormat,
    confidence: SensitivityConfidence::High,
};

const CRED_LABEL_RESULT: SensitivityResult = SensitivityResult {
    reason: SensitivityReason::CredentialLabel,
    confidence: SensitivityConfidence::High,
};

fn scan_credentials_ascii(text: &str, hints: &TextScanHints) -> Option<SensitivityResult> {
    let has_colon = hints.has(HINT_COLON);
    let word_start_mask = SCLS_TOKEN_START
        | SCLS_LABEL_START
        | if hints.has(HINT_SCHEME_SEP) {
            SCLS_ALPHA
        } else {
            0
        };
    let (mut found_label, mut prev_is_word, mut prev_is_underscore) = (false, false, false);
    for (i, &b) in text.as_bytes().iter().enumerate() {
        let cls = ASCII_SCAN_CLASS[usize::from(b & 0x7F)];
        let cur_is_word = (cls & SCLS_WORD) != 0;
        let may_trigger = if cur_is_word {
            if !prev_is_word {
                (cls & word_start_mask) != 0 || (has_colon && (cls & SCLS_W) != 0)
            } else if prev_is_underscore {
                (!found_label && (cls & SCLS_LABEL_START) != 0)
                    || (has_colon && (cls & SCLS_W) != 0)
            } else {
                has_colon && (cls & SCLS_W) != 0
            }
        } else {
            (cls & SCLS_DASH) != 0
        };
        if may_trigger {
            let flags = u8::from(cur_is_word) | (u8::from(prev_is_word) << 1);
            if step_ascii_credential(text, (i, flags), hints, &mut found_label) {
                return Some(CRED_FORMAT_RESULT);
            }
        }
        prev_is_word = cur_is_word;
        prev_is_underscore = b == b'_';
    }
    found_label.then_some(CRED_LABEL_RESULT)
}

fn scan_credentials_unicode(text: &str, hints: &TextScanHints) -> Option<SensitivityResult> {
    let bytes = text.as_bytes();
    let has_colon = hints.has(HINT_COLON);
    let (mut found_label, mut i, mut prev_is_word) = (false, 0usize, false);
    while i < bytes.len() {
        let b = bytes[i];
        let (cur_is_word, step) = if b < 0x80 {
            let cls = ASCII_SCAN_CLASS[usize::from(b)];
            let cur_is_word = (cls & SCLS_WORD) != 0;
            let trigger = (cur_is_word && (!prev_is_word || (i > 0 && bytes[i - 1] == b'_')))
                || (cls & SCLS_DASH) != 0
                || (has_colon && (cls & SCLS_W) != 0);
            if trigger {
                let flags = u8::from(cur_is_word) | (u8::from(prev_is_word) << 1);
                if step_ascii_credential(text, (i, flags), hints, &mut found_label) {
                    return Some(CRED_FORMAT_RESULT);
                }
            }
            (cur_is_word, 1)
        } else {
            step_non_ascii_credential(text, i, prev_is_word, &mut found_label)
        };
        prev_is_word = cur_is_word;
        i += step;
    }
    found_label.then_some(CRED_LABEL_RESULT)
}

fn scan_credentials_single_pass(text: &str, hints: &TextScanHints) -> Option<SensitivityResult> {
    if (hints.has(HINT_AT) && hints.has(HINT_COLON) && matches_email_credential_whole(text))
        || (hints.has(HINT_DOT) && has_jwt_fast(text))
    {
        return Some(CRED_FORMAT_RESULT);
    }
    if hints.has(HINT_ASCII) {
        scan_credentials_ascii(text, hints)
    } else {
        scan_credentials_unicode(text, hints)
    }
}

#[inline]
fn step_ascii_credential(
    text: &str,
    pos_flags: (usize, u8),
    hints: &TextScanHints,
    found_label: &mut bool,
) -> bool {
    let state = AsciiScanState {
        idx: pos_flags.0,
        word_flags: pos_flags.1,
    };
    if ascii_credential_format_at(text, &state, hints) {
        return true;
    }
    if !*found_label
        && (state.word_flags & AsciiScanState::CUR_WORD) != 0
        && ascii_credential_label_at(text, &state)
    {
        *found_label = true;
    }
    false
}

fn step_non_ascii_credential(
    text: &str,
    i: usize,
    prev_is_word: bool,
    found_label: &mut bool,
) -> (bool, usize) {
    let Some(ch) = text[i..].chars().next() else {
        return (false, text.len() - i);
    };
    let cur_is_word = is_regex_word_char(ch);
    if !*found_label
        && cur_is_word
        && !prev_is_word
        && ch.eq_ignore_ascii_case(&'m')
        && match_vietnamese_label_at(text, i)
    {
        *found_label = true;
    }
    (cur_is_word, ch.len_utf8())
}

#[inline]
fn ascii_credential_format_at(text: &str, state: &AsciiScanState, hints: &TextScanHints) -> bool {
    let bytes = text.as_bytes();
    let i = state.idx;
    let b = bytes[i];
    if b == b'-' && bytes.get(i..i + 5) == Some(b"-----") && matches_pem_private_key_at(&text[i..])
    {
        return true;
    }
    if matches!(b, b'W' | b'w')
        && hints.has(HINT_COLON)
        && bytes
            .get(i + 1)
            .is_some_and(|&c| c.eq_ignore_ascii_case(&b'i'))
        && matches_wifi_password_at(&text[i..])
    {
        return true;
    }
    if !state.is_word_start() {
        return false;
    }
    maybe_token_starter(bytes, i, hints.has(HINT_SCHEME_SEP))
        && matches_token_format_at(text, i, char::from(b))
}

#[inline]
fn ascii_credential_label_at(text: &str, state: &AsciiScanState) -> bool {
    let bytes = text.as_bytes();
    let i = state.idx;
    let c0 = bytes[i].to_ascii_lowercase();
    if c0 == b'm' {
        return !state.prev_is_word() && match_vietnamese_label_at(text, i);
    }
    maybe_english_label_starter(bytes, i)
        && (!state.prev_is_word()
            || (i > 0 && bytes[i - 1] == b'_' && has_english_label_prefix_boundary(text, i)))
        && match_english_label_at(text, i, char::from(c0))
}

fn inspect_codes_cards_and_standalone(
    normalized: &str,
    total_digits: usize,
    max_digit_run: usize,
) -> SensitivityResult {
    if max_digit_run >= 4 && contains_contextual_code(normalized) {
        return SensitivityResult {
            reason: SensitivityReason::VerificationCode,
            confidence: SensitivityConfidence::High,
        };
    }
    if total_digits >= 13 && contains_payment_card(normalized) {
        return SensitivityResult {
            reason: SensitivityReason::PaymentCard,
            confidence: SensitivityConfidence::High,
        };
    }
    let candidate = normalized.trim();
    if is_standalone_verification_code(candidate) {
        return SensitivityResult {
            reason: SensitivityReason::VerificationCode,
            confidence: SensitivityConfidence::Likely,
        };
    }
    inspect_standalone_candidate(candidate)
}

fn inspect_standalone_candidate(candidate: &str) -> SensitivityResult {
    let u16_len = if candidate.is_ascii() {
        candidate.len()
    } else {
        candidate.encode_utf16().count()
    };
    if !(8..=256).contains(&u16_len) {
        return SensitivityResult::default();
    }
    let kind = if is_guid_candidate(candidate)
        || is_email_candidate(candidate)
        || is_version_candidate(candidate)
    {
        StandaloneShape::GuidEmailVersion
    } else if is_identifier_candidate(candidate) {
        StandaloneShape::Identifier
    } else {
        StandaloneShape::Normal
    };
    analyze_standalone(candidate, kind)
}

fn get_file_name_without_ext(path: &str) -> &str {
    let name = match path.rfind(['\\', '/', ':']) {
        Some(pos) => &path[pos + 1..],
        None => path,
    };
    match name.rfind('.') {
        Some(dot) => &name[..dot],
        None => name,
    }
}

fn get_path_ext(path: &str) -> &str {
    let bytes = path.as_bytes();
    for (idx, &b) in bytes.iter().enumerate().rev() {
        if b == b'.' {
            if idx > 0 && !matches!(bytes[idx - 1], b'\\' | b'/' | b':') {
                return &path[idx..];
            }
            return "";
        }
        if matches!(b, b'\\' | b'/' | b':') {
            break;
        }
    }
    ""
}

fn starts_icase(haystack: &str, prefix: &str) -> bool {
    if prefix.is_ascii() {
        return haystack.len() >= prefix.len()
            && haystack.is_char_boundary(prefix.len())
            && haystack[..prefix.len()].eq_ignore_ascii_case(prefix);
    }
    let mut h_chars = haystack.chars();
    for p_ch in prefix.chars() {
        let Some(h_ch) = h_chars.next() else {
            return false;
        };
        if !h_ch.to_lowercase().eq(p_ch.to_lowercase()) {
            return false;
        }
    }
    true
}

fn eq_icase(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(b);
    }
    a.chars()
        .flat_map(char::to_lowercase)
        .eq(b.chars().flat_map(char::to_lowercase))
}

fn match_greedy_with_boundary(
    s: &str,
    start: usize,
    bounds: (usize, Option<usize>),
    pred: fn(u8) -> bool,
) -> Option<usize> {
    let (min_len, max_len) = bounds;
    let bytes = s.as_bytes();
    let limit = max_len.map_or(bytes.len(), |m| start.saturating_add(m).min(bytes.len()));
    let mut end = start;
    while end < limit && pred(bytes[end]) {
        end += 1;
    }
    while end >= start + min_len {
        if is_word_boundary(s, end) {
            return Some(end);
        }
        end -= 1;
    }
    None
}

fn try_jwt_at(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut p0_end = start + 3;
    while p0_end < bytes.len() && is_alnum_dash_under(bytes[p0_end]) {
        p0_end += 1;
    }
    if p0_end == start + 3 || bytes.get(p0_end) != Some(&b'.') {
        return None;
    }
    let p1_start = p0_end + 1;
    let mut p1_end = p1_start;
    while p1_end < bytes.len() && is_alnum_dash_under(bytes[p1_end]) {
        p1_end += 1;
    }
    if p1_end == p1_start || bytes.get(p1_end) != Some(&b'.') {
        return None;
    }
    let p2_start = p1_end + 1;
    let p2_end = match_greedy_with_boundary(text, p2_start, (1, None), is_alnum_dash_under)?;
    if p2_end - start <= 16_384
        && verify_jwt_segments(
            &text[start..p0_end],
            &text[p1_start..p1_end],
            &text[p2_start..p2_end],
        )
    {
        Some(usize::MAX)
    } else {
        Some(p2_end)
    }
}

fn matches_token_format_at(text: &str, i: usize, ch: char) -> bool {
    let rem = &text[i..];
    matches_openai_or_github_at(text, i, rem)
        || matches_aws_google_slack_stripe_at(text, i, rem)
        || matches_sendgrid_discord_bearer_url_at(text, i, rem, ch)
}

fn matches_openai_or_github_at(text: &str, i: usize, rem: &str) -> bool {
    if rem.len() >= 23 && starts_icase(rem, "sk-") {
        let mut body = i + 3;
        if starts_icase(&text[body..], "proj-") {
            body += 5;
        } else if starts_icase(&text[body..], "ant-") {
            body += 4;
        }
        if match_greedy_with_boundary(text, body, (20, None), is_alnum_dash_under).is_some() {
            return true;
        }
    }
    if rem.len() >= 24
        && ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"]
            .iter()
            .any(|p| starts_icase(rem, p))
        && match_greedy_with_boundary(text, i + 4, (20, None), is_ascii_alnum).is_some()
    {
        return true;
    }
    rem.len() >= 31
        && starts_icase(rem, "github_pat_")
        && match_greedy_with_boundary(text, i + 11, (20, None), is_ascii_alnum_under).is_some()
}

fn matches_aws_google_slack_stripe_at(text: &str, i: usize, rem: &str) -> bool {
    if rem.len() >= 20
        && starts_icase(rem, "AKIA")
        && match_greedy_with_boundary(text, i + 4, (16, Some(16)), is_ascii_alnum).is_some()
    {
        return true;
    }
    if rem.len() >= 39
        && starts_icase(rem, "AIza")
        && match_greedy_with_boundary(text, i + 4, (35, Some(35)), is_alnum_dash_under).is_some()
    {
        return true;
    }
    if rem.len() >= 15
        && ["xoxb-", "xoxp-", "xoxa-", "xoxr-", "xoxs-"]
            .iter()
            .any(|p| starts_icase(rem, p))
        && match_greedy_with_boundary(text, i + 5, (10, Some(48)), is_ascii_alnum).is_some()
    {
        return true;
    }
    rem.len() >= 32
        && ["sk_live_", "rk_live_", "sk_test_", "rk_test_"]
            .iter()
            .any(|p| starts_icase(rem, p))
        && match_greedy_with_boundary(text, i + 8, (24, None), is_ascii_alnum).is_some()
}

fn matches_sendgrid_discord_bearer_url_at(text: &str, i: usize, rem: &str, ch: char) -> bool {
    if matches_sendgrid_token_at(text, i, rem) || matches_discord_token_at(text, i, rem) {
        return true;
    }
    if rem.len() >= 27
        && starts_icase(rem, "Bearer")
        && rem[6..].chars().next().is_some_and(char::is_whitespace)
    {
        let trimmed_off = 6 + rem[6..].len() - rem[6..].trim_start().len();
        if match_greedy_with_boundary(text, i + trimmed_off, (20, None), is_bearer_char).is_some() {
            return true;
        }
    }
    ch.is_ascii_alphabetic() && matches_url_with_credentials_at(rem)
}

fn matches_email_credential_whole(text: &str) -> bool {
    if text.len() < 7 {
        return false;
    }
    let Some((user_dom, pass)) = text.split_once(':') else {
        return false;
    };
    if pass.is_empty() || pass.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((local, dom)) = user_dom.split_once('@') else {
        return false;
    };
    if local.is_empty()
        || !local
            .chars()
            .all(|c| is_regex_word_char(c) || matches!(c, '.' | '+' | '-'))
    {
        return false;
    }
    let Some((dom1, dom2)) = dom.split_once('.') else {
        return false;
    };
    !dom1.is_empty()
        && dom1.chars().all(|c| is_regex_word_char(c) || c == '-')
        && !dom2.is_empty()
        && dom2
            .chars()
            .all(|c| is_regex_word_char(c) || matches!(c, '.' | '-'))
}

fn matches_pem_private_key_at(rem: &str) -> bool {
    let Some(mut rest) = (rem.len() >= 27)
        .then(|| starts_icase(rem, "-----BEGIN ").then(|| &rem[11..]))
        .flatten()
    else {
        return false;
    };
    loop {
        if starts_icase(rest, "PRIVATE KEY-----") || starts_icase(rest, "PRIVATE KEY BLOCK-----") {
            return true;
        }
        let word_len = rest.bytes().take_while(|&b| is_alnum_dash_under(b)).count();
        if word_len == 0 || !rest[word_len..].starts_with(' ') {
            return false;
        }
        rest = &rest[word_len + 1..];
    }
}

fn matches_wifi_password_at(rem: &str) -> bool {
    let Some(rest) = (rem.len() >= 8)
        .then(|| starts_icase(rem, "WIFI:").then(|| &rem[5..]))
        .flatten()
    else {
        return false;
    };
    let mut pos = 0usize;
    while let Some(semi) = rest[pos..].find(';') {
        let seg = &rest[pos..pos + semi];
        if seg.len() >= 3 && (seg.starts_with("P:") || seg.starts_with("p:")) {
            return true;
        }
        pos += semi + 1;
    }
    false
}

fn matches_sendgrid_token_at(text: &str, i: usize, rem: &str) -> bool {
    if rem.len() < 69 || !starts_icase(rem, "SG.") {
        return false;
    }
    let bytes = text.as_bytes();
    let mut p1 = i + 3;
    while p1 < bytes.len() && p1 < i + 25 && is_alnum_dash_under(bytes[p1]) {
        p1 += 1;
    }
    p1 == i + 25
        && bytes.get(p1) == Some(&b'.')
        && match_greedy_with_boundary(text, p1 + 1, (43, Some(43)), is_alnum_dash_under).is_some()
}

fn matches_discord_token_at(text: &str, i: usize, rem: &str) -> bool {
    let bytes = rem.as_bytes();
    if bytes.len() < 59 || !matches!(bytes[0], b'M' | b'm' | b'N' | b'n') {
        return false;
    }
    let p1_len = bytes[1..]
        .iter()
        .take_while(|&&b| is_ascii_alnum(b))
        .count();
    let p1 = i + 1 + p1_len;
    if p1_len < 23 || p1 + 8 >= text.len() || text.as_bytes()[p1] != b'.' {
        return false;
    }
    let p2_len = text.as_bytes()[p1 + 1..]
        .iter()
        .take_while(|&&b| is_alnum_dash_under(b))
        .count();
    let p2 = p1 + 1 + p2_len;
    p2_len == 6
        && text.as_bytes().get(p2) == Some(&b'.')
        && match_greedy_with_boundary(text, p2 + 1, (27, None), is_alnum_dash_under).is_some()
}

fn matches_url_with_credentials_at(rem: &str) -> bool {
    let mut p = 1usize;
    let bytes = rem.as_bytes();
    while p < bytes.len()
        && (bytes[p].is_ascii_alphanumeric() || matches!(bytes[p], b'+' | b'.' | b'-'))
    {
        p += 1;
    }
    if !rem[p..].starts_with("://") {
        return false;
    }
    let after_scheme = &rem[p + 3..];
    let user_len = scan_url_cred_chars(after_scheme);
    let after_user = &after_scheme[user_len..];
    let Some(after_colon) = after_user.strip_prefix(':') else {
        return false;
    };
    let pw_len = scan_url_cred_chars(after_colon);
    if pw_len == 0 {
        return false;
    }
    let Some(after_at) = after_colon[pw_len..].strip_prefix('@') else {
        return false;
    };
    scan_url_cred_chars(after_at) > 0
}

fn scan_url_cred_chars(s: &str) -> usize {
    for (idx, ch) in s.char_indices() {
        if matches!(ch, '/' | ':' | '@') || ch.is_whitespace() {
            return idx;
        }
    }
    s.len()
}

fn has_english_label_prefix_boundary(text: &str, kw_pos: usize) -> bool {
    if is_word_boundary(text, kw_pos) {
        return true;
    }
    if kw_pos == 0 || !text[..kw_pos].ends_with('_') {
        return false;
    }
    let mut p = kw_pos - 1;
    while p > 0 {
        let Some(prev) = text[..p].chars().next_back() else {
            break;
        };
        if !(prev.is_ascii_alphanumeric() || matches!(prev, '_' | '.' | '-')) {
            break;
        }
        p -= prev.len_utf8();
        if is_word_boundary(text, p) {
            return true;
        }
    }
    is_word_boundary(text, p)
}

fn match_english_label_at(text: &str, i: usize, c0: char) -> bool {
    let rem = &text[i..];
    if c0 == 's' && starts_icase(rem, "secret") && match_secret_label_variants(text, i, rem) {
        return true;
    }
    for &(first, second) in &CRED_COMPOUND_LABELS {
        if first.as_bytes()[0] as char == c0
            && let Some(clen) = match_compound_at(rem, first, second, true)
            && try_match_label_value_at(text, i + clen)
        {
            return true;
        }
    }
    for &kw in &CRED_EXACT_LABELS {
        if kw.as_bytes()[0] as char == c0
            && starts_icase(rem, kw)
            && try_match_label_value_at(text, i + kw.len())
        {
            return true;
        }
    }
    false
}

fn match_secret_label_variants(text: &str, i: usize, rem: &str) -> bool {
    let base_len = 6;
    if try_match_label_value_at(text, i + base_len) {
        return true;
    }
    let mut p = base_len;
    if rem[p..].starts_with(['_', '-', ' ']) {
        p += 1;
    }
    if starts_icase(&rem[p..], "access") {
        let end = p + 6;
        if try_match_label_value_at(text, i + end) || check_secret_suffixes(text, i, rem, end) {
            return true;
        }
    }
    check_secret_suffixes(text, i, rem, base_len)
}

fn check_secret_suffixes(text: &str, i: usize, rem: &str, start_pos: usize) -> bool {
    let mut sp = start_pos;
    if rem[sp..].starts_with(['_', '-', ' ']) {
        sp += 1;
    }
    SECRET_SUFFIXES.iter().any(|suf| {
        starts_icase(&rem[sp..], suf) && try_match_label_value_at(text, i + sp + suf.len())
    })
}

fn match_vietnamese_label_at(text: &str, i: usize) -> bool {
    let rem = &text[i..];
    for &(first, second) in &VN_COMPOUNDS {
        if let Some(clen) = match_compound_at(rem, first, second, false)
            && try_match_label_value_at(text, i + clen)
        {
            return true;
        }
    }
    if starts_icase(rem, "mk") && try_match_label_value_at(text, i + 2) {
        return true;
    }
    for &(w1, w2, w3) in &VN_TRIPLES {
        if let Some(p12) = match_compound_at(rem, w1, w2, false) {
            let mut p = p12;
            if rem[p..].starts_with(['_', ' ']) {
                p += 1;
            }
            if starts_icase(&rem[p..], w3) && try_match_label_value_at(text, i + p + w3.len()) {
                return true;
            }
        }
    }
    false
}

fn match_compound_at(rem: &str, first: &str, second: &str, allow_hyphen: bool) -> Option<usize> {
    if !starts_icase(rem, first) {
        return None;
    }
    let mut pos = first.len();
    if let Some(sep) = rem[pos..].chars().next()
        && (sep == '_' || sep == ' ' || (allow_hyphen && sep == '-'))
    {
        pos += 1;
    }
    if !starts_icase(&rem[pos..], second) {
        return None;
    }
    Some(pos + second.len())
}

fn try_match_label_value_at(text: &str, mut pos: usize) -> bool {
    if text[pos..].starts_with(['"', '\'']) {
        pos += 1;
    }
    pos = skip_ws_offset(text, pos);
    if pos >= text.len() {
        return false;
    }
    let rem = &text[pos..];
    let after_op = if rem.starts_with("=>") || rem.starts_with("->") {
        pos + 2
    } else if rem.starts_with([':', '=']) {
        pos + 1
    } else if let Some(op_end) = match_word_operator(text, pos) {
        op_end
    } else {
        return false;
    };
    let val_pos = skip_ws_offset(text, after_op);
    extract_label_rhs(&text[val_pos..]).is_some_and(is_credential_value)
}

fn match_word_operator(text: &str, pos: usize) -> Option<usize> {
    if !is_word_boundary(text, pos) {
        return None;
    }
    for op in ["is", "la", "là"] {
        if starts_icase(&text[pos..], op) && is_word_boundary(text, pos + op.len()) {
            return Some(pos + op.len());
        }
    }
    None
}

fn extract_label_rhs(rest: &str) -> Option<&str> {
    let first = rest.chars().next()?;
    if matches!(first, '"' | '\'') {
        let after = &rest[1..];
        let close = after.find([first, '\r', '\n'])?;
        if close == 0 || !after[close..].starts_with(first) {
            return None;
        }
        return Some(&after[..close]);
    }
    let end = rest
        .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ';' | ',' | '}' | '<' | '>'))
        .unwrap_or(rest.len());
    (end > 0).then_some(&rest[..end])
}

fn is_sensitive_credential_label(raw_label: &str) -> bool {
    let mut label = raw_label.trim();
    if label.len() >= 2
        && ((label.starts_with('"') && label.ends_with('"'))
            || (label.starts_with('\'') && label.ends_with('\'')))
    {
        label = label[1..label.len() - 1].trim();
    }
    if label.is_empty() {
        return false;
    }
    if is_sensitive_label_tail(label) {
        return true;
    }
    for (idx, ch) in label.char_indices() {
        if matches!(ch, '_' | '-' | ' ') {
            if idx + 1 < label.len() && is_sensitive_label_tail(&label[idx + 1..]) {
                return true;
            }
        } else if !(ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-')) {
            return false;
        }
    }
    false
}

fn is_sensitive_label_tail(tail: &str) -> bool {
    if CRED_EXACT_LABELS.iter().any(|k| eq_icase(tail, k)) {
        return true;
    }
    if starts_icase(tail, "secret") && is_secret_suffix(&tail[6..]) {
        return true;
    }
    CRED_COMPOUND_LABELS.iter().any(|&(f, s)| {
        if !starts_icase(tail, f) {
            return false;
        }
        let mut rem = &tail[f.len()..];
        if rem.starts_with(['_', '-', ' ']) {
            rem = &rem[1..];
        }
        eq_icase(rem, s)
    })
}

fn is_secret_suffix(mut rem: &str) -> bool {
    if rem.is_empty() {
        return true;
    }
    if rem.starts_with(['_', '-', ' ']) {
        rem = &rem[1..];
    }
    if starts_icase(rem, "access") {
        rem = &rem[6..];
        if rem.is_empty() {
            return true;
        }
        if rem.starts_with(['_', '-', ' ']) {
            rem = &rem[1..];
        }
    }
    SECRET_SUFFIXES.iter().any(|s| eq_icase(rem, s))
}

fn inspect_hex_payload(normalized: &str) -> Option<SensitivityResult> {
    let decoded = try_decode_hex_payload(normalized)?;
    let hints = prescan_text_hints(&decoded);
    scan_credentials_single_pass(&decoded, &hints)
}

fn try_decode_hex_payload(text: &str) -> Option<Zeroizing<String>> {
    let trimmed = text.trim();
    if trimmed.len() < 32 {
        return None;
    }
    let hex_span = find_first_hex_run_32(trimmed)?;
    let byte_len = (hex_span.len() / 2).min(8192);
    if byte_len < 16 {
        return None;
    }
    let mut utf8 = Zeroizing::new(Vec::with_capacity(byte_len));
    let raw = hex_span.as_bytes();
    for idx in 0..byte_len {
        let hi = hex_nibble(raw[idx * 2])?;
        let lo = hex_nibble(raw[idx * 2 + 1])?;
        let b = (hi << 4) | lo;
        utf8.push(if b == 0 { b' ' } else { b });
    }
    Some(Zeroizing::new(String::from_utf8_lossy(&utf8).into_owned()))
}

fn find_first_hex_run_32(trimmed: &str) -> Option<&str> {
    let bytes = trimmed.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if i + 2 < bytes.len()
            && bytes[i] == b'0'
            && matches!(bytes[i + 1], b'x' | b'X')
            && bytes[i + 2].is_ascii_hexdigit()
        {
            i += 2;
        }
        if !bytes[i].is_ascii_hexdigit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
            i += 1;
        }
        let run_len = i - start;
        if run_len >= 32 {
            return Some(&trimmed[start..start + (run_len & !1usize)]);
        }
    }
    None
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn contains_contextual_code(text: &str) -> bool {
    for (i, _) in text.char_indices() {
        if !is_word_boundary(text, i) {
            continue;
        }
        let rem = &text[i..];
        for phrase in CONTEXT_PHRASES {
            if starts_icase(rem, phrase) && is_word_boundary(text, i + phrase.len()) {
                let scan_start = i + phrase.len();
                if has_code_digits_within_35_chars(text, scan_start) {
                    return true;
                }
            }
        }
    }
    false
}

fn has_code_digits_within_35_chars(text: &str, scan_start: usize) -> bool {
    for (chars_seen, (rel, ch)) in text[scan_start..].char_indices().enumerate() {
        if chars_seen > 35 || matches!(ch, '\r' | '\n') {
            break;
        }
        let pos = scan_start + rel;
        if ch.is_ascii_digit()
            && is_word_boundary(text, pos)
            && match_greedy_with_boundary(text, pos, (4, Some(8)), |b| b.is_ascii_digit()).is_some()
        {
            return true;
        }
    }
    false
}

fn contains_payment_card(text: &str) -> bool {
    let bytes = text.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if !b.is_ascii_digit() || !is_word_boundary(text, i) {
            continue;
        }
        let mut digit_ends = [0usize; 19];
        digit_ends[0] = i + 1;
        let mut dcount = 1usize;
        let mut p = i + 1;
        while dcount < 19 && p < bytes.len() {
            let next_d = if matches!(bytes[p], b' ' | b'-') {
                p + 1
            } else {
                p
            };
            if next_d < bytes.len() && bytes[next_d].is_ascii_digit() {
                digit_ends[dcount] = next_d + 1;
                dcount += 1;
                p = next_d + 1;
            } else {
                break;
            }
        }
        for &end_pos in digit_ends[..dcount].iter().skip(12).rev() {
            if is_word_boundary(text, end_pos) {
                if luhn_check(&text[i..end_pos]) {
                    return true;
                }
                break;
            }
        }
    }
    false
}

fn is_standalone_verification_code(candidate: &str) -> bool {
    let b = candidate.as_bytes();
    if (6..=8).contains(&b.len()) && b.iter().all(u8::is_ascii_digit) {
        return true;
    }
    if b.len() == 7
        && matches!(b[3], b' ' | b'-')
        && b[..3].iter().all(u8::is_ascii_digit)
        && b[4..].iter().all(u8::is_ascii_digit)
    {
        return true;
    }
    b.len() == 8
        && matches!(b[0], b'G' | b'g')
        && b[1] == b'-'
        && b[2..].iter().all(u8::is_ascii_digit)
}

fn is_guid_candidate(mut s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() == 38 && ((b[0] == b'{' && b[37] == b'}') || (b[0] == b'(' && b[37] == b')')) {
        s = &s[1..37];
    }
    if s.len() == 32 {
        return s.bytes().all(|c| c.is_ascii_hexdigit());
    }
    if s.len() == 36 {
        return s.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        });
    }
    false
}

fn is_email_candidate(s: &str) -> bool {
    if s.len() < 5 {
        return false;
    }
    let Some((local, dom)) = s.split_once('@') else {
        return false;
    };
    if local.is_empty()
        || !local
            .chars()
            .all(|c| is_regex_word_char(c) || matches!(c, '.' | '+' | '-'))
    {
        return false;
    }
    let mut segs = dom.split('.');
    let Some(first) = segs.next() else {
        return false;
    };
    if first.is_empty() || !first.chars().all(|c| is_regex_word_char(c) || c == '-') {
        return false;
    }
    let mut has_dot_seg = false;
    for seg in segs {
        has_dot_seg = true;
        if seg.is_empty() || !seg.chars().all(|c| is_regex_word_char(c) || c == '-') {
            return false;
        }
    }
    has_dot_seg
}

fn is_version_candidate(s: &str) -> bool {
    let mut rest = s.strip_prefix(['v', 'V']).unwrap_or(s);
    let d0 = scan_digits(rest);
    if d0 == 0 {
        return false;
    }
    rest = &rest[d0..];
    let mut dots = 0usize;
    while rest.starts_with('.') && dots < 3 {
        rest = &rest[1..];
        let ds = scan_digits(rest);
        if ds == 0 {
            return false;
        }
        rest = &rest[ds..];
        dots += 1;
    }
    if dots < 1 {
        return false;
    }
    if rest.is_empty() {
        return true;
    }
    let Some(tail) = rest.strip_prefix(['-', '+']) else {
        return false;
    };
    !tail.is_empty()
        && tail
            .chars()
            .all(|c| is_regex_word_char(c) || matches!(c, '.' | '-'))
}

fn scan_digits(s: &str) -> usize {
    for (idx, ch) in s.char_indices() {
        if !ch.is_numeric() {
            return idx;
        }
    }
    s.len()
}

fn is_identifier_candidate(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if first.is_numeric() || !is_regex_word_char(first) {
        return false;
    }
    chars.all(is_regex_word_char)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StandaloneShape {
    Normal,
    GuidEmailVersion,
    Identifier,
}

fn analyze_standalone(text: &str, shape: StandaloneShape) -> SensitivityResult {
    let u16_len = text.encode_utf16().count();
    if !(8..=256).contains(&u16_len)
        || shape == StandaloneShape::GuidEmailVersion
        || text.chars().any(char::is_whitespace)
    {
        return SensitivityResult::default();
    }
    if is_path_or_url_or_hex_token(text) {
        return SensitivityResult::default();
    }
    if let Some(res) = check_standalone_assignment_or_code(text) {
        return res;
    }
    score_standalone_entropy(text, u16_len, shape == StandaloneShape::Identifier)
}

fn is_path_or_url_or_hex_token(text: &str) -> bool {
    let b = text.as_bytes();
    if text.contains("://")
        || starts_icase(text, "mailto:")
        || text.starts_with(['/', '\\', '~'])
        || text.starts_with("./")
        || text.starts_with("../")
        || (b.len() > 2
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'\\' | b'/'))
    {
        return true;
    }
    let ext = get_path_ext(text);
    if !ext.is_empty()
        && FILE_EXTENSIONS
            .iter()
            .any(|fe| ext.eq_ignore_ascii_case(fe))
    {
        return true;
    }
    if text.starts_with('#')
        && matches!(text.len(), 4 | 7 | 9)
        && text[1..].bytes().all(|c| c.is_ascii_hexdigit())
    {
        return true;
    }
    matches!(text.len(), 32 | 40 | 64) && text.bytes().all(|c| c.is_ascii_hexdigit())
}

fn check_standalone_assignment_or_code(text: &str) -> Option<SensitivityResult> {
    let eq_pos = text.find('=');
    if let Some(eq) = eq_pos
        && eq > 0
        && eq + 1 < text.len()
        && !text.contains("=>")
        && !text.contains("==")
        && !text.contains("!=")
    {
        let lhs = &text[..eq];
        let rhs = &text[eq + 1..];
        if is_sensitive_credential_label(lhs) && is_credential_value(rhs) {
            return Some(SensitivityResult {
                reason: SensitivityReason::CredentialLabel,
                confidence: SensitivityConfidence::High,
            });
        }
    }
    if text.contains("=>")
        || text.contains("==")
        || text.contains("!=")
        || text.contains("::")
        || eq_pos.is_some_and(|eq| eq < text.len() - 2)
        || text.contains(['(', ')', '{', '}', ';'])
    {
        return Some(SensitivityResult {
            reason: SensitivityReason::Ambiguous,
            confidence: SensitivityConfidence::Possible,
        });
    }
    None
}

fn score_standalone_entropy(text: &str, u16_len: usize, is_identifier: bool) -> SensitivityResult {
    let mut stats = EntropyStats::default();
    for ch in text.chars() {
        stats.push(ch);
    }
    let entropy = stats.shannon_entropy(u16_len);
    let decorated = stats.strong_sym
        && (stats.lower + stats.upper > 0)
        && (stats.digits > 0 || (stats.lower > 0 && stats.upper > 0));
    #[allow(clippy::cast_precision_loss, reason = "u16_len is in 8..=256")]
    let transition_ratio = f64::from(stats.transitions) / ((u16_len - 1) as f64);
    let generated = stats.symbols == 0
        && stats.lower >= 2
        && stats.upper >= 2
        && stats.digits >= 2
        && u16_len >= 10
        && stats.transitions >= 5
        && transition_ratio >= 0.45
        && entropy >= 3.0;
    if decorated || generated {
        return SensitivityResult {
            reason: SensitivityReason::StandalonePassword,
            confidence: SensitivityConfidence::Likely,
        };
    }
    if stats.symbols > 0 || stats.digits > 0 || is_identifier {
        return SensitivityResult {
            reason: SensitivityReason::Ambiguous,
            confidence: SensitivityConfidence::Possible,
        };
    }
    SensitivityResult::default()
}

struct EntropyStats {
    lower: i32,
    upper: i32,
    digits: i32,
    symbols: i32,
    transitions: i32,
    previous: i32,
    strong_sym: bool,
    unique_chars: [char; 256],
    counts: [i32; 256],
    unique_len: usize,
}

impl Default for EntropyStats {
    fn default() -> Self {
        Self {
            lower: 0,
            upper: 0,
            digits: 0,
            symbols: 0,
            transitions: 0,
            previous: -1,
            strong_sym: false,
            unique_chars: ['\0'; 256],
            counts: [0; 256],
            unique_len: 0,
        }
    }
}

impl EntropyStats {
    #[allow(clippy::cast_precision_loss, reason = "u16_len is <= 256")]
    fn shannon_entropy(&self, u16_len: usize) -> f64 {
        let inv_len = 1.0 / (u16_len as f64);
        let mut entropy = 0.0_f64;
        for &cnt in &self.counts[..self.unique_len] {
            let p = f64::from(cnt) * inv_len;
            entropy -= p * p.log2();
        }
        entropy
    }

    fn push(&mut self, c: char) {
        let cat = self.classify(c);
        if self.previous >= 0 && self.previous != cat {
            self.transitions += 1;
        }
        self.previous = cat;
        if let Some(pos) = self.unique_chars[..self.unique_len]
            .iter()
            .position(|&x| x == c)
        {
            self.counts[pos] += 1;
        } else if self.unique_len < 256 {
            self.unique_chars[self.unique_len] = c;
            self.counts[self.unique_len] = 1;
            self.unique_len += 1;
        }
    }

    fn classify(&mut self, c: char) -> i32 {
        if c.is_ascii_lowercase() {
            self.lower += 1;
            return 0;
        }
        if c.is_ascii_uppercase() {
            self.upper += 1;
            return 1;
        }
        if c.is_ascii_digit() {
            self.digits += 1;
            return 2;
        }
        if !c.is_ascii() {
            if c.is_lowercase() {
                self.lower += 1;
                return 0;
            }
            if c.is_uppercase() {
                self.upper += 1;
                return 1;
            }
            if c.is_numeric() {
                self.digits += 1;
                return 2;
            }
            if c.is_alphabetic() {
                self.lower += 1;
                return 0;
            }
        }
        self.symbols += 1;
        if "@#$%!^&*?~+=".contains(c) {
            self.strong_sym = true;
        }
        3
    }
}

fn skip_ws_offset(text: &str, mut pos: usize) -> usize {
    while let Some(ch) = text[pos..].chars().next() {
        if ch.is_whitespace() {
            pos += ch.len_utf8();
        } else {
            break;
        }
    }
    pos
}

const fn is_ascii_alnum(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}

const fn is_ascii_alnum_under(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

const fn is_alnum_dash_under(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

const fn is_bearer_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'+' | b'/' | b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_scan_detects_tokens_labels_cards_and_limits() {
        assert!(analyze("ghp_0123456789abcdefghijKLMN", "", "").should_mask());
        assert_eq!(
            analyze("anything", "", r"C:\Program Files\Bitwarden\Bitwarden.exe").reason,
            SensitivityReason::PasswordManager
        );
        assert_eq!(
            analyze("password=null", "", "").reason,
            SensitivityReason::Ambiguous
        );
        assert_eq!(
            analyze("Card 4111-1111-1111-1111", "", "").reason,
            SensitivityReason::PaymentCard
        );
        assert_eq!(
            analyze_utf16(&[0xD800], &[], &[]).reason,
            SensitivityReason::InspectionLimit
        );
        assert!(is_sensitive_file_name(r"C:\Users\dev\.ssh\id_ed25519"));
        assert!(!is_sensitive_file_name(r"C:\dir.pem\readme.md"));
    }

    #[test]
    fn nfc_fast_path_matches_nfd_and_utf16_for_unicode_labels() {
        for (nfc, expect_mask) in [
            ("mật khẩu: s3cr3tValue!9", false),
            ("código ghp_0123456789abcdefghijKLMN", true),
        ] {
            let nfd: String = nfc.nfd().collect();
            let composed = analyze(nfc, "", "");
            let decomposed = analyze(&nfd, "", "");
            assert_eq!(composed, decomposed);
            if expect_mask {
                assert!(composed.should_mask());
            }
            let composed_u16: Vec<u16> = nfc.encode_utf16().collect();
            let decomposed_u16: Vec<u16> = nfd.encode_utf16().collect();
            assert_eq!(analyze_utf16(&composed_u16, &[], &[]), composed);
            assert_eq!(analyze_utf16(&decomposed_u16, &[], &[]), decomposed);
        }
    }
}
