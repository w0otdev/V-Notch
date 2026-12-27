//! Claude Code status-line bridge command encoding and JSONC `settings.json` inspection/patching.

use serde::{Deserialize, Serialize};

use crate::error::VnCoreError;

const CMD_PREFIX: &str = r#""%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand "#;
const LEGACY_CMD_PREFIX: &str =
    "powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand ";
const B64_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Embedded `claude-statusline.ps1` script deployed by the Claude usage bridge.
pub const CLAUDE_STATUSLINE_PS1: &str =
    include_str!("../../../../../Assets/AiUsage/claude-statusline.ps1");

/// Outcome of `ClaudeUsageBridge::install`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ClaudeBridgeSetup {
    /// Bridge was newly installed into `settings.json`.
    Installed,
    /// Bridge command was already installed (script refreshed).
    AlreadyInstalled,
    /// A custom user `statusLine` already exists (left untouched; script refreshed).
    ExistingStatusLine,
}

/// Current setup state reported by `ClaudeUsageBridge::inspect`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Mirrors C# ClaudeBridgeSetupStatus JSON DTO schema"
)]
pub struct ClaudeBridgeSetupStatus {
    /// Whether `~/.claude/settings.json` exists and parses cleanly.
    pub has_settings_file: bool,
    /// Whether `statusLine` is configured.
    pub has_status_line: bool,
    /// Whether `statusLine.command` matches the V-Notch bridge command.
    pub matches_bridge_command: bool,
    /// Whether custom API key/token/URL overrides are present.
    pub has_custom_api_endpoint: bool,
    /// Whether the owned bridge script is missing, unreadable, or differs from this version.
    #[serde(default)]
    pub needs_repair: bool,
}

impl ClaudeBridgeSetupStatus {
    /// Returns `true` when the V-Notch bridge command is installed and does not need repair.
    #[must_use]
    pub const fn is_connected(self) -> bool {
        self.matches_bridge_command && !self.needs_repair
    }

    /// Packs setup booleans into the `CLAUDE_SETUP_*` bitmask for [`super::resolve_claude_setup_state`].
    #[must_use]
    pub const fn setup_flags(self) -> u32 {
        use super::policy::{
            CLAUDE_SETUP_HAS_CUSTOM_ENDPOINT, CLAUDE_SETUP_HAS_SETTINGS_FILE,
            CLAUDE_SETUP_HAS_STATUS_LINE, CLAUDE_SETUP_MATCHES_BRIDGE, CLAUDE_SETUP_NEEDS_REPAIR,
        };
        (if self.has_settings_file {
            CLAUDE_SETUP_HAS_SETTINGS_FILE
        } else {
            0
        }) | (if self.has_status_line {
            CLAUDE_SETUP_HAS_STATUS_LINE
        } else {
            0
        }) | (if self.matches_bridge_command {
            CLAUDE_SETUP_MATCHES_BRIDGE
        } else {
            0
        }) | (if self.has_custom_api_endpoint {
            CLAUDE_SETUP_HAS_CUSTOM_ENDPOINT
        } else {
            0
        }) | (if self.needs_repair {
            CLAUDE_SETUP_NEEDS_REPAIR
        } else {
            0
        })
    }
}

#[derive(Default)]
struct Base64Utf16Encoder {
    triad: [u8; 3],
    triad_len: usize,
}

impl Base64Utf16Encoder {
    #[inline]
    fn push_u16_le<F>(&mut self, unit: u16, emit: &mut F)
    where
        F: FnMut(&[u8]),
    {
        self.push_byte((unit & 0xFF) as u8, emit);
        self.push_byte((unit >> 8) as u8, emit);
    }

    #[inline]
    fn push_byte<F>(&mut self, b: u8, emit: &mut F)
    where
        F: FnMut(&[u8]),
    {
        self.triad[self.triad_len] = b;
        self.triad_len += 1;
        if self.triad_len == 3 {
            let v = (u32::from(self.triad[0]) << 16)
                | (u32::from(self.triad[1]) << 8)
                | u32::from(self.triad[2]);
            let block = [
                B64_ALPHABET[((v >> 18) & 0x3F) as usize],
                B64_ALPHABET[((v >> 12) & 0x3F) as usize],
                B64_ALPHABET[((v >> 6) & 0x3F) as usize],
                B64_ALPHABET[(v & 0x3F) as usize],
            ];
            emit(&block);
            self.triad_len = 0;
        }
    }

    fn finish<F>(self, emit: &mut F)
    where
        F: FnMut(&[u8]),
    {
        match self.triad_len {
            1 => {
                let v = u32::from(self.triad[0]) << 16;
                emit(&[
                    B64_ALPHABET[((v >> 18) & 0x3F) as usize],
                    B64_ALPHABET[((v >> 12) & 0x3F) as usize],
                    b'=',
                    b'=',
                ]);
            }
            2 => {
                let v = (u32::from(self.triad[0]) << 16) | (u32::from(self.triad[1]) << 8);
                emit(&[
                    B64_ALPHABET[((v >> 18) & 0x3F) as usize],
                    B64_ALPHABET[((v >> 12) & 0x3F) as usize],
                    B64_ALPHABET[((v >> 6) & 0x3F) as usize],
                    b'=',
                ]);
            }
            _ => {}
        }
    }
}

const fn is_ps_single_quote_char(ch: char) -> bool {
    matches!(ch, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}')
}

const fn is_ps_single_quote_u16(unit: u16) -> bool {
    matches!(unit, 0x0027 | 0x2018 | 0x2019 | 0x201A | 0x201B)
}

fn encode_script_u16_le<F>(enc: &mut Base64Utf16Encoder, script: &str, emit: &mut F)
where
    F: FnMut(&[u8]),
{
    if script.is_ascii() {
        for &b in script.as_bytes() {
            enc.push_u16_le(u16::from(b), emit);
            if b == b'\'' {
                enc.push_u16_le(u16::from(b'\''), emit);
            }
        }
        return;
    }
    let mut buf = [0u16; 2];
    for ch in script.chars() {
        let units = ch.encode_utf16(&mut buf);
        for &unit in units.iter() {
            enc.push_u16_le(unit, emit);
        }
        if is_ps_single_quote_char(ch) {
            for &unit in units.iter() {
                enc.push_u16_le(unit, emit);
            }
        }
    }
}

/// Computes the exact base64-encoded PowerShell `-EncodedCommand` string for a UTF-8 `script` path.
#[must_use]
pub fn build_claude_bridge_command_utf8(script: &str) -> String {
    let mut invoke_u16_len = 4usize;
    if script.is_ascii() {
        invoke_u16_len += script.len() + memchr::memchr_iter(b'\'', script.as_bytes()).count();
    } else {
        for ch in script.chars() {
            invoke_u16_len += if is_ps_single_quote_char(ch) {
                2
            } else {
                ch.len_utf16()
            };
        }
    }
    let b64_len = (invoke_u16_len * 2).div_ceil(3) * 4;
    let mut out = Vec::with_capacity(CMD_PREFIX.len() + b64_len);
    out.extend_from_slice(CMD_PREFIX.as_bytes());

    let mut enc = Base64Utf16Encoder::default();
    let mut emit = |chunk: &[u8]| out.extend_from_slice(chunk);
    for unit in [u16::from(b'&'), u16::from(b' '), u16::from(b'\'')] {
        enc.push_u16_le(unit, &mut emit);
    }
    encode_script_u16_le(&mut enc, script, &mut emit);
    enc.push_u16_le(u16::from(b'\''), &mut emit);
    enc.finish(&mut emit);
    String::from_utf8(out).unwrap_or_default()
}

/// Writes the UTF-16 PowerShell `-EncodedCommand` invocation into `out_buf` (legacy ABI 2.1).
///
/// # Errors
/// Returns `Err(required_len)` if `out_buf.len() < required_len`.
pub fn build_claude_bridge_command_utf16_into(
    script: &[u16],
    out_buf: &mut [u16],
) -> Result<usize, usize> {
    let mut invoke_u16_len = 4usize;
    for &unit in script {
        invoke_u16_len += if is_ps_single_quote_u16(unit) { 2 } else { 1 };
    }
    let b64_len = (invoke_u16_len * 2).div_ceil(3) * 4;
    let total_len = CMD_PREFIX.len() + b64_len;
    if out_buf.len() < total_len {
        return Err(total_len);
    }

    for (dst, src) in out_buf.iter_mut().zip(CMD_PREFIX.bytes()) {
        *dst = u16::from(src);
    }
    let mut write_idx = CMD_PREFIX.len();
    let mut enc = Base64Utf16Encoder::default();
    let mut emit = |chunk: &[u8]| {
        for &b in chunk {
            out_buf[write_idx] = u16::from(b);
            write_idx += 1;
        }
    };
    for unit in [u16::from(b'&'), u16::from(b' '), u16::from(b'\'')] {
        enc.push_u16_le(unit, &mut emit);
    }
    for &unit in script {
        enc.push_u16_le(unit, &mut emit);
        if is_ps_single_quote_u16(unit) {
            enc.push_u16_le(unit, &mut emit);
        }
    }
    enc.push_u16_le(u16::from(b'\''), &mut emit);
    enc.finish(&mut emit);
    Ok(total_len)
}

fn strip_jsonc_comments(b: &[u8]) -> Vec<u8> {
    let mut no_comments = Vec::with_capacity(b.len());
    let mut i = 0usize;
    let mut in_str = false;
    let mut escaped = false;

    while i < b.len() {
        let ch = b[i];
        if in_str {
            no_comments.push(ch);
            let was_escaped = escaped;
            escaped = !was_escaped && ch == b'\\';
            if !was_escaped && ch == b'"' {
                in_str = false;
            }
            i += 1;
        } else if ch == b'"' {
            in_str = true;
            no_comments.push(ch);
            i += 1;
        } else if ch == b'/' && b.get(i + 1) == Some(&b'/') {
            i += 2;
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if ch == b'/' && b.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(b.len());
        } else {
            no_comments.push(ch);
            i += 1;
        }
    }
    no_comments
}

fn strip_trailing_commas(no_comments: &[u8]) -> String {
    let mut out = Vec::with_capacity(no_comments.len());
    let mut j = 0usize;
    let mut in_str = false;
    let mut escaped = false;

    while j < no_comments.len() {
        let ch = no_comments[j];
        if in_str {
            out.push(ch);
            let was_escaped = escaped;
            escaped = !was_escaped && ch == b'\\';
            if !was_escaped && ch == b'"' {
                in_str = false;
            }
        } else if ch == b'"' {
            in_str = true;
            out.push(ch);
        } else if ch == b',' {
            let next = no_comments[j + 1..]
                .iter()
                .copied()
                .find(|c| !c.is_ascii_whitespace());
            if !matches!(next, Some(b'}' | b']')) {
                out.push(ch);
            }
        } else {
            out.push(ch);
        }
        j += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Strips JSONC (`//`, `/* */`) comments and trailing commas before `}` or `]` outside strings.
#[must_use]
pub fn strip_jsonc_comments_and_trailing_commas(input: &str) -> String {
    let no_comments = strip_jsonc_comments(input.as_bytes());
    strip_trailing_commas(&no_comments)
}

fn parse_settings_object(
    text: Option<&str>,
) -> Result<serde_json::Map<String, serde_json::Value>, VnCoreError> {
    let Some(raw) = text else {
        return Ok(serde_json::Map::new());
    };
    let clean = strip_jsonc_comments_and_trailing_commas(raw);
    let val: serde_json::Value = serde_json::from_str(&clean)
        .map_err(|_| VnCoreError::InvalidArg("Invalid Claude settings."))?;
    match val {
        serde_json::Value::Object(map) => Ok(map),
        _ => Err(VnCoreError::InvalidArg("Invalid Claude settings.")),
    }
}

fn json_val_non_blank(val: Option<&serde_json::Value>) -> bool {
    match val {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::String(s)) => !s.trim().is_empty(),
        Some(v) => !v.to_string().trim().is_empty(),
    }
}

fn extract_host_case_insensitive(url: &str) -> Option<&str> {
    let rest = url.split_once("://").map(|(_, r)| r)?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() {
        return None;
    }
    let host_port = authority.rsplit('@').next()?;
    let host = if host_port.starts_with('[') {
        host_port.split(']').next()?
    } else {
        host_port.split(':').next()?
    };
    Some(host)
}

fn has_custom_endpoint(settings: &serde_json::Map<String, serde_json::Value>) -> bool {
    if settings.get("apiKeyHelper").is_some_and(|v| !v.is_null()) {
        return true;
    }
    let Some(env) = settings.get("env").and_then(serde_json::Value::as_object) else {
        return false;
    };
    if json_val_non_blank(env.get("ANTHROPIC_API_KEY"))
        || json_val_non_blank(env.get("ANTHROPIC_AUTH_TOKEN"))
    {
        return true;
    }
    let Some(base_url) = env
        .get("ANTHROPIC_BASE_URL")
        .and_then(serde_json::Value::as_str)
    else {
        return false;
    };
    if base_url.trim().is_empty() {
        return false;
    }
    !extract_host_case_insensitive(base_url.trim())
        .is_some_and(|h| h.eq_ignore_ascii_case("api.anthropic.com"))
}

fn matches_legacy_bridge_command(existing: &str, expected_command: &str) -> bool {
    expected_command
        .strip_prefix(CMD_PREFIX)
        .is_some_and(|payload| existing.strip_prefix(LEGACY_CMD_PREFIX) == Some(payload))
}

/// Inspects `~/.claude/settings.json` text against `expected_command`.
#[must_use]
pub fn inspect_claude_settings_json(
    settings_text: Option<&str>,
    expected_command: &str,
) -> ClaudeBridgeSetupStatus {
    let Some(text) = settings_text else {
        return ClaudeBridgeSetupStatus::default();
    };
    let Ok(settings) = parse_settings_object(Some(text)) else {
        return ClaudeBridgeSetupStatus::default();
    };
    let status_line = settings.get("statusLine").filter(|v| !v.is_null());
    let has_status_line = status_line.is_some();
    let existing_cmd = status_line
        .and_then(serde_json::Value::as_object)
        .and_then(|obj| obj.get("command"))
        .and_then(serde_json::Value::as_str);
    let is_exact = existing_cmd == Some(expected_command);
    let is_legacy =
        existing_cmd.is_some_and(|cmd| matches_legacy_bridge_command(cmd, expected_command));
    ClaudeBridgeSetupStatus {
        has_settings_file: true,
        has_status_line,
        matches_bridge_command: is_exact || is_legacy,
        has_custom_api_endpoint: has_custom_endpoint(&settings),
        needs_repair: is_legacy,
    }
}

fn serialize_settings_pretty(
    settings: serde_json::Map<String, serde_json::Value>,
) -> Result<String, VnCoreError> {
    let mut json = serde_json::to_string_pretty(&serde_json::Value::Object(settings))
        .map_err(|_| VnCoreError::Failure("Failed to serialize Claude settings.".to_owned()))?;
    json.push('\n');
    Ok(json)
}

fn try_upgrade_legacy_status_line(
    settings: &mut serde_json::Map<String, serde_json::Value>,
    expected_command: &str,
) -> Option<ClaudeBridgeSetup> {
    let existing_cmd = settings
        .get("statusLine")
        .filter(|v| !v.is_null())?
        .as_object()
        .and_then(|obj| obj.get("command"))
        .and_then(serde_json::Value::as_str);
    if existing_cmd == Some(expected_command) {
        return Some(ClaudeBridgeSetup::AlreadyInstalled);
    }
    if !existing_cmd.is_some_and(|cmd| matches_legacy_bridge_command(cmd, expected_command)) {
        return Some(ClaudeBridgeSetup::ExistingStatusLine);
    }
    if let Some(obj) = settings
        .get_mut("statusLine")
        .and_then(serde_json::Value::as_object_mut)
    {
        obj.insert(
            "command".to_owned(),
            serde_json::Value::String(expected_command.to_owned()),
        );
    }
    None
}

/// Patches `settings.json` to install the Claude bridge if no custom `statusLine` exists.
///
/// Returns `(outcome, optional_updated_json)`.
///
/// # Errors
/// Returns `VnCoreError::Failure` if `original` is invalid JSON.
pub fn patch_claude_settings_install(
    original: Option<&str>,
    expected_command: &str,
) -> Result<(ClaudeBridgeSetup, Option<String>), VnCoreError> {
    let mut settings = parse_settings_object(original)?;
    if settings.get("statusLine").is_some_and(|v| !v.is_null()) {
        if let Some(outcome) = try_upgrade_legacy_status_line(&mut settings, expected_command) {
            return Ok((outcome, None));
        }
        return Ok((
            ClaudeBridgeSetup::Installed,
            Some(serialize_settings_pretty(settings)?),
        ));
    }

    let mut line = serde_json::Map::new();
    line.insert(
        "type".to_owned(),
        serde_json::Value::String("command".to_owned()),
    );
    line.insert(
        "command".to_owned(),
        serde_json::Value::String(expected_command.to_owned()),
    );
    settings.insert("statusLine".to_owned(), serde_json::Value::Object(line));
    Ok((
        ClaudeBridgeSetup::Installed,
        Some(serialize_settings_pretty(settings)?),
    ))
}

/// Removes the V-Notch `statusLine` entry from `settings.json` if it matches `expected_command`.
///
/// # Errors
/// Returns `VnCoreError::Failure` if `original` is invalid JSON.
pub fn patch_claude_settings_remove(
    original: &str,
    expected_command: &str,
) -> Result<Option<String>, VnCoreError> {
    let mut settings = parse_settings_object(Some(original))?;
    let matches = settings
        .get("statusLine")
        .and_then(serde_json::Value::as_object)
        .and_then(|obj| obj.get("command"))
        .and_then(serde_json::Value::as_str)
        .is_some_and(|cmd| {
            cmd == expected_command || matches_legacy_bridge_command(cmd, expected_command)
        });
    if !matches {
        return Ok(None);
    }
    settings.remove("statusLine");
    Ok(Some(serialize_settings_pretty(settings)?))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn miri_safe_proptest_config() -> ProptestConfig {
        #[cfg(miri)]
        {
            ProptestConfig {
                cases: 8,
                failure_persistence: None,
                ..ProptestConfig::default()
            }
        }
        #[cfg(not(miri))]
        {
            ProptestConfig::default()
        }
    }

    #[test]
    fn bridge_command_and_settings_patching_work() {
        let cmd = build_claude_bridge_command_utf8("");
        assert_eq!(
            cmd,
            r#""%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand JgAgACcAJwA="#
        );

        let installed = patch_claude_settings_install(None, &cmd).unwrap();
        assert_eq!(installed.0, ClaudeBridgeSetup::Installed);
        let json = installed.1.unwrap();
        let st = inspect_claude_settings_json(Some(&json), &cmd);
        assert!(st.has_settings_file && st.has_status_line && st.matches_bridge_command);
        assert!(!st.has_custom_api_endpoint);
        assert!(!st.needs_repair);

        let removed = patch_claude_settings_remove(&json, &cmd).unwrap();
        assert!(removed.is_some());

        let legacy_json = r#"{"statusLine":{"type":"command","command":"powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand JgAgACcAJwA="}}"#;
        let legacy_status = inspect_claude_settings_json(Some(legacy_json), &cmd);
        assert!(legacy_status.matches_bridge_command && legacy_status.needs_repair);

        let upgraded = patch_claude_settings_install(Some(legacy_json), &cmd).unwrap();
        assert_eq!(upgraded.0, ClaudeBridgeSetup::Installed);
        let upgraded_json = upgraded.1.unwrap();
        let upgraded_status = inspect_claude_settings_json(Some(&upgraded_json), &cmd);
        assert!(upgraded_status.matches_bridge_command && !upgraded_status.needs_repair);

        assert!(
            patch_claude_settings_remove(legacy_json, &cmd)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn jsonc_trailing_commas_and_comments_strip_cleanly() {
        let raw = r#"{
            // comment
            "env": { "ANTHROPIC_BASE_URL": "https://proxy.example.com", }, /* block */
        }"#;
        let st = inspect_claude_settings_json(Some(raw), "cmd");
        assert!(st.has_settings_file);
        assert!(st.has_custom_api_endpoint);
    }

    #[test]
    fn setup_status_flags_and_is_connected_match_policy_bits() {
        let full = ClaudeBridgeSetupStatus {
            has_settings_file: true,
            has_status_line: true,
            matches_bridge_command: true,
            has_custom_api_endpoint: true,
            needs_repair: true,
        };
        assert_eq!(full.setup_flags(), 0b1_1111);
        assert!(!full.is_connected());

        let connected = ClaudeBridgeSetupStatus {
            has_settings_file: true,
            has_status_line: true,
            matches_bridge_command: true,
            has_custom_api_endpoint: false,
            needs_repair: false,
        };
        assert_eq!(connected.setup_flags(), 0b0_0111);
        assert!(connected.is_connected());
        assert_eq!(ClaudeBridgeSetupStatus::default().setup_flags(), 0);
    }

    #[test]
    fn setup_flags_drive_resolve_claude_setup_state_modes() {
        use super::super::parsing::AiUsageState as S;
        use super::super::policy::{ClaudeSetupStateInput, resolve_claude_setup_state};
        let resolve = |state: S, status: ClaudeBridgeSetupStatus| {
            resolve_claude_setup_state(ClaudeSetupStateInput {
                usage_state: state as i32,
                flags: status.setup_flags(),
            })
        };
        let base = ClaudeBridgeSetupStatus::default();
        let connected = ClaudeBridgeSetupStatus {
            has_settings_file: true,
            has_status_line: true,
            matches_bridge_command: true,
            ..base
        };
        let (mut api, mut existing, mut repair) = (connected, connected, connected);
        api.has_custom_api_endpoint = true;
        existing.matches_bridge_command = false;
        repair.needs_repair = true;
        assert_eq!(resolve(S::Waiting, connected), (0, 0));
        assert_eq!(resolve(S::Waiting, base), (1, 1));
        assert_eq!(resolve(S::Waiting, api), (1, 2));
        assert_eq!(resolve(S::Waiting, existing), (1, 3));
        assert_eq!(resolve(S::Ready, repair), (1, 1));
        assert_eq!(resolve(S::Disabled, repair), (1, 0));
        assert_eq!(resolve(S::Loading, repair), (0, 0));
        assert_eq!(resolve(S::PrivacyBlocked, repair), (1, 0));
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn utf8_and_utf16_bridge_encoders_always_agree(script in "\\PC{0,80}") {
            let utf8_cmd = build_claude_bridge_command_utf8(&script);
            let script_u16: Vec<u16> = script.encode_utf16().collect();
            let req_len = build_claude_bridge_command_utf16_into(&script_u16, &mut []).unwrap_err();
            let mut out = vec![0u16; req_len];
            let written = build_claude_bridge_command_utf16_into(&script_u16, &mut out).unwrap();
            let utf16_cmd = String::from_utf16(&out[..written]).unwrap();
            prop_assert_eq!(utf8_cmd, utf16_cmd);
        }

        #[test]
        fn jsonc_stripper_never_panics(s in "\\PC*") {
            let _ = strip_jsonc_comments_and_trailing_commas(&s);
        }
    }
}
