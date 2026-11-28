//! Screen-recorder detection heuristics: Bandicam output path, `FFmpeg` CLI, and OBS log tailing.

use memchr::memchr;

const RESERVED_3: [&str; 4] = ["con", "prn", "aux", "nul"];
const MAX_OBS_PARTIAL_BYTES: usize = 4096;

const OBS_REC_START: &[u8] = b"==== Recording Start ===";
const OBS_REC_STOP: &[u8] = b"==== Recording Stop ===";
const OBS_STR_START: &[u8] = b"==== Streaming Start ===";
const OBS_STR_STOP: &[u8] = b"==== Streaming Stop ===";
const OBS_REP_START: &[u8] = b"==== Replay Buffer Start ===";
const OBS_REP_STOP: &[u8] = b"==== Replay Buffer Stop ===";

fn is_reserved_device_name(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or(segment);
    let stem = stem.trim_end_matches(' ');
    if stem.len() == 3 {
        return RESERVED_3.iter().any(|r| stem.eq_ignore_ascii_case(r));
    }
    if stem.len() == 4 {
        let bytes = stem.as_bytes();
        if !bytes[3].is_ascii_digit() || bytes[3] == b'0' {
            return false;
        }
        let prefix = &stem[..3];
        return prefix.eq_ignore_ascii_case("com") || prefix.eq_ignore_ascii_case("lpt");
    }
    stem.eq_ignore_ascii_case("conin$") || stem.eq_ignore_ascii_case("conout$")
}

fn validate_path_segments(rest: &str) -> bool {
    for segment in rest.split('\\') {
        if segment.is_empty()
            || segment == "."
            || segment == ".."
            || segment.ends_with([' ', '.'])
            || is_reserved_device_name(segment)
        {
            return false;
        }
    }
    true
}

/// Validates whether `path` is a canonical local Bandicam media output file path.
#[must_use]
pub fn bandicam_is_supported_output_path(path: &str) -> bool {
    let u16_len: usize = path.chars().map(char::len_utf16).sum();
    if !(7..32768).contains(&u16_len) {
        return false;
    }
    let bytes = path.as_bytes();
    if !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' || bytes[2] != b'\\' {
        return false;
    }
    let rest = &path[3..];
    for ch in rest.chars() {
        if matches!(ch, '\0' | '/' | ':' | '<' | '>' | '"' | '|' | '?' | '*') || (ch as u32) < 0x20
        {
            return false;
        }
    }
    if !validate_path_segments(rest) {
        return false;
    }
    let Some(ext) = path
        .len()
        .checked_sub(4)
        .and_then(|start| path.as_bytes().get(start..))
    else {
        return false;
    };
    ext.eq_ignore_ascii_case(b".mp4")
        || ext.eq_ignore_ascii_case(b".avi")
        || ext.eq_ignore_ascii_case(b".wav")
        || ext.eq_ignore_ascii_case(b".mp3")
}

fn skip_win_spaces(chars: &[char], idx: &mut usize) {
    while *idx < chars.len() && (chars[*idx] == ' ' || chars[*idx] == '\t') {
        *idx += 1;
    }
}

fn parse_first_win_arg(chars: &[char], idx: &mut usize) -> String {
    let mut exe = String::new();
    if chars[*idx] == '"' {
        *idx += 1;
        while *idx < chars.len() && chars[*idx] != '"' {
            exe.push(chars[*idx]);
            *idx += 1;
        }
        if *idx < chars.len() {
            *idx += 1;
        }
    } else {
        while *idx < chars.len() && chars[*idx] != ' ' && chars[*idx] != '\t' {
            exe.push(chars[*idx]);
            *idx += 1;
        }
    }
    exe
}

/// Splits a Windows command line using `CommandLineToArgvW` quoting and backslash rules.
#[must_use]
pub fn split_windows_command_line(cmd: &str) -> Vec<String> {
    let chars: Vec<char> = cmd.chars().collect();
    let mut parsed = Vec::new();
    let mut idx = 0usize;
    skip_win_spaces(&chars, &mut idx);
    if idx >= chars.len() {
        return parsed;
    }
    parsed.push(parse_first_win_arg(&chars, &mut idx));
    while idx < chars.len() {
        skip_win_spaces(&chars, &mut idx);
        if idx >= chars.len() {
            break;
        }
        parsed.push(parse_next_win_arg(&chars, &mut idx));
    }
    parsed
}

fn push_backslashes(chars: &[char], idx: &mut usize, out: &mut String, in_quotes: &mut bool) {
    let mut slashes = 0usize;
    while *idx < chars.len() && chars[*idx] == '\\' {
        slashes += 1;
        *idx += 1;
    }
    if *idx < chars.len() && chars[*idx] == '"' {
        for _ in 0..(slashes / 2) {
            out.push('\\');
        }
        if slashes % 2 == 1 {
            out.push('"');
        } else {
            *in_quotes = !*in_quotes;
        }
        *idx += 1;
    } else {
        for _ in 0..slashes {
            out.push('\\');
        }
    }
}

fn parse_next_win_arg(chars: &[char], idx: &mut usize) -> String {
    let mut out = String::new();
    let mut in_quotes = false;
    while *idx < chars.len() {
        let ch = chars[*idx];
        if !in_quotes && (ch == ' ' || ch == '\t') {
            break;
        }
        if ch == '\\' {
            push_backslashes(chars, idx, &mut out, &mut in_quotes);
        } else if ch == '"' {
            *idx += 1;
            if in_quotes && *idx < chars.len() && chars[*idx] == '"' {
                out.push('"');
                *idx += 1;
            } else {
                in_quotes = !in_quotes;
            }
        } else {
            out.push(ch);
            *idx += 1;
        }
    }
    out
}

fn matches_filter_token(value: &str, token: &str) -> bool {
    let bytes = value.as_bytes();
    let mut pos = 0usize;
    while let Some(rel) = value[pos..].find(token) {
        let start = pos + rel;
        let mut left = start;
        while left > 0 && chars_before_is_ws(value, &mut left) {}
        let valid_prefix = left == 0 || matches!(bytes[left - 1], b';' | b',' | b']');

        let end = start + token.len();
        let after = value[end..].trim_start_matches(char::is_whitespace);
        let valid_suffix = after.is_empty() || after.starts_with(['=', ',', ';', '[']);

        if valid_prefix && valid_suffix {
            return true;
        }
        pos = start + 1;
    }
    false
}

fn chars_before_is_ws(value: &str, left: &mut usize) -> bool {
    let Some(ch) = value[..*left].chars().next_back() else {
        return false;
    };
    if ch.is_whitespace() {
        *left -= ch.len_utf8();
        true
    } else {
        false
    }
}

fn has_desktop_filter(value: &str) -> bool {
    matches_filter_token(value, "ddagrab") || matches_filter_token(value, "gfxcapture")
}

fn is_ffmpeg_input_capture(format: &str, value: &str) -> bool {
    match format {
        "gdigrab" => {
            value == "desktop" || value.starts_with("title=") || value.starts_with("hwnd=")
        }
        "dshow" => value
            .get(..29)
            .is_some_and(|p| p.eq_ignore_ascii_case("video=screen-capture-recorder")),
        "lavfi" => has_desktop_filter(value),
        _ => false,
    }
}

fn is_ffmpeg_abort_flag(arg: &str) -> bool {
    matches!(
        arg,
        "-h" | "-help" | "-version" | "-list_devices" | "-list_options"
    )
}

/// Returns `true` if an `ffmpeg` command line represents active desktop/screen capture.
#[must_use]
pub fn ffmpeg_is_screen_capture_command(command: &str) -> bool {
    if command.trim().is_empty() {
        return false;
    }
    let args = split_windows_command_line(command);
    let mut format: Option<&str> = None;
    let mut capture = false;
    let mut i = 1usize;

    while let Some(arg) = args.get(i).map(String::as_str) {
        if is_ffmpeg_abort_flag(arg) {
            return false;
        }
        let Some(value) = args.get(i + 1).map(String::as_str) else {
            break;
        };
        if matches!(arg, "-frames:v" | "-vframes") && value == "1" {
            return false;
        }
        match arg {
            "-f" => format = Some(value),
            "-i" => {
                capture |= format
                    .take()
                    .is_some_and(|f| is_ffmpeg_input_capture(f, value));
            }
            "-filter_complex" | "-lavfi" => capture |= has_desktop_filter(value),
            _ => {
                i += 1;
                continue;
            }
        }
        i += 2;
    }
    capture
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    let first = needle[0];
    let mut offset = 0usize;
    while offset + needle.len() <= haystack.len() {
        let rel = memchr(first, &haystack[offset..=(haystack.len() - needle.len())])?;
        let pos = offset + rel;
        if &haystack[pos..pos + needle.len()] == needle {
            return Some(pos);
        }
        offset = pos + 1;
    }
    None
}

fn update_marker(line: &[u8], start: &[u8], stop: &[u8], active: &mut bool) {
    let start_pos = find_subslice(line, start);
    let stop_pos = find_subslice(line, stop);
    match (start_pos, stop_pos) {
        (Some(_st), None) => *active = true,
        (Some(st), Some(sp)) if st > sp => *active = true,
        (_, Some(_)) => *active = false,
        (None, None) => {}
    }
}

/// Incremental OBS Studio log tailer preserving partial lines across chunk boundaries.
#[derive(Debug, Default, Clone)]
pub struct ObsLogTailer {
    partial: Vec<u8>,
    /// Whether OBS recording is active.
    pub recording: bool,
    /// Whether OBS streaming is active.
    pub streaming: bool,
    /// Whether OBS replay buffer is active.
    pub replay: bool,
}

impl ObsLogTailer {
    /// Resets all active flags and buffered partial bytes (e.g. on file rotation/truncation).
    pub fn reset(&mut self) {
        self.partial.clear();
        self.recording = false;
        self.streaming = false;
        self.replay = false;
    }

    /// Returns whether any OBS capture mode is currently active.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.recording || self.streaming || self.replay
    }

    fn process_line(&mut self, line: &[u8]) {
        // Fast prefilter: every OBS activity marker contains "====".
        if find_subslice(line, b"====").is_none() {
            return;
        }
        update_marker(line, OBS_REC_START, OBS_REC_STOP, &mut self.recording);
        update_marker(line, OBS_STR_START, OBS_STR_STOP, &mut self.streaming);
        update_marker(line, OBS_REP_START, OBS_REP_STOP, &mut self.replay);
    }

    /// Feeds incremental log bytes and returns `true` if any OBS recording/stream/replay is active.
    pub fn feed(&mut self, bytes: &[u8]) -> bool {
        let mut start = 0usize;

        // If a partial line is pending, complete it first using the incoming slice.
        if !self.partial.is_empty() {
            if let Some(nl) = memchr(b'\n', bytes) {
                self.partial.extend_from_slice(&bytes[..nl]);
                let completed = std::mem::take(&mut self.partial);
                self.process_line(&completed);
                start = nl + 1;
            } else {
                self.partial.extend_from_slice(bytes);
                if self.partial.len() > MAX_OBS_PARTIAL_BYTES {
                    self.partial.clear();
                }
                return self.is_active();
            }
        }

        // Zero-copy scan over complete lines directly inside `bytes`.
        while let Some(rel) = memchr(b'\n', &bytes[start..]) {
            let line = &bytes[start..start + rel];
            self.process_line(line);
            start += rel + 1;
        }

        if start < bytes.len() {
            let tail = &bytes[start..];
            if tail.len() <= MAX_OBS_PARTIAL_BYTES {
                self.partial.extend_from_slice(tail);
            }
        }
        self.is_active()
    }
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
    fn obs_log_tailer_handles_chunked_lines_and_stop() {
        let mut tailer = ObsLogTailer::default();
        assert!(!tailer.feed(b"12:00:00.000: ==== Recording "));
        assert!(tailer.feed(b"Start ===\n12:00:01.000: info\n"));
        assert!(!tailer.feed(b"12:00:02.000: ==== Recording Stop ===\n"));
    }

    #[test]
    fn bandicam_and_ffmpeg_edge_cases() {
        assert!(bandicam_is_supported_output_path(r"C:\Videos\capture.mp4"));
        assert!(!bandicam_is_supported_output_path(r"C:\Videos\CON.mp4"));
        assert!(!bandicam_is_supported_output_path(r"C:\a😀"));
        assert!(bandicam_is_supported_output_path(r"C:\😀\clip.mp4"));
        assert!(ffmpeg_is_screen_capture_command(
            r#""C:\ffmpeg\bin\ffmpeg.exe" -f gdigrab -i "title=My Window" out.mp4"#
        ));
        assert!(!ffmpeg_is_screen_capture_command(
            "ffmpeg.exe -f gdigrab -i desktop -vframes 1 shot.png"
        ));
    }

    proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        #[test]
        fn split_command_line_never_panics(cmd in "\\PC*") {
            let _ = split_windows_command_line(&cmd);
        }

        #[test]
        fn obs_tailer_partial_buffer_stays_bounded(chunks in proptest::collection::vec(proptest::collection::vec(any::<u8>(), 0..256), 0..16)) {
            let mut tailer = ObsLogTailer::default();
            for c in chunks {
                let _ = tailer.feed(&c);
                prop_assert!(tailer.partial.len() <= MAX_OBS_PARTIAL_BYTES);
            }
        }
    }
}
