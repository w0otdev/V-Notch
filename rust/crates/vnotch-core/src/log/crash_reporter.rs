//! Crash report rotation, uptime duration formatting, secret redaction, and safe disk append.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::OnceLock;

use parking_lot::Mutex;

use crate::security::scrubber;

/// Maximum crash log size before rotating to `.old` (`2 MiB`).
pub const MAX_CRASH_LOG_SIZE_BYTES: i64 = 2 * 1024 * 1024;
/// Standard crash log filename inside `%APPDATA%\V-Notch`.
pub const CRASH_LOG_FILE_NAME: &str = "vnotch-crash.log";

static CRASH_FILE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn crash_lock() -> &'static Mutex<()> {
    CRASH_FILE_LOCK.get_or_init(|| Mutex::new(()))
}

/// Returns `true` when the crash log exceeds [`MAX_CRASH_LOG_SIZE_BYTES`].
#[must_use]
pub const fn should_rotate_log(current_size_bytes: i64) -> bool {
    current_size_bytes > MAX_CRASH_LOG_SIZE_BYTES
}

#[inline]
fn safe_double_to_int(v: f64) -> i32 {
    if !v.is_finite() {
        return 0;
    }
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Value is explicitly clamped within [-2147483647.0, 2147483647.0] before truncation"
    )]
    let truncated = v.clamp(-2_147_483_647.0, 2_147_483_647.0) as i32;
    truncated
}

/// Input duration components for [`format_duration`].
#[derive(Debug, Clone, Copy)]
pub struct DurationParts {
    /// Total fractional days (`TimeSpan.TotalDays`).
    pub total_days: f64,
    /// Total fractional hours (`TimeSpan.TotalHours`).
    pub total_hours: f64,
    /// Total fractional minutes (`TimeSpan.TotalMinutes`).
    pub total_minutes: f64,
    /// Total fractional seconds (`TimeSpan.TotalSeconds`).
    pub total_seconds: f64,
    /// Whole hours component (`TimeSpan.Hours`).
    pub hours: i32,
    /// Whole minutes component (`TimeSpan.Minutes`).
    pub minutes: i32,
    /// Whole seconds component (`TimeSpan.Seconds`).
    pub seconds: i32,
}

/// Formats process uptime identically to `CrashReporter.cpp::FormatDuration`.
#[must_use]
pub fn format_duration(parts: &DurationParts) -> String {
    if parts.total_days.is_finite() && parts.total_days >= 1.0 {
        format!(
            "{}d {}h {}m {}s",
            safe_double_to_int(parts.total_days),
            parts.hours,
            parts.minutes,
            parts.seconds
        )
    } else if parts.total_hours.is_finite() && parts.total_hours >= 1.0 {
        format!(
            "{}h {}m {}s",
            safe_double_to_int(parts.total_hours),
            parts.minutes,
            parts.seconds
        )
    } else if parts.total_minutes.is_finite() && parts.total_minutes >= 1.0 {
        format!(
            "{}m {}s",
            safe_double_to_int(parts.total_minutes),
            parts.seconds
        )
    } else {
        let safe_sec = if parts.total_seconds.is_finite() {
            parts.total_seconds.clamp(-1e9, 1e9)
        } else {
            0.0
        };
        format!("{safe_sec:.1}s")
    }
}

/// Formats total elapsed seconds into the canonical crash-report uptime string.
#[must_use]
pub fn format_duration_seconds(total_seconds: f64) -> String {
    if !total_seconds.is_finite() {
        return "0.0s".to_owned();
    }
    let whole_secs = if total_seconds >= 0.0 {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Clamped within [0.0, 9.0e15] which fits losslessly in i64"
        )]
        let s = total_seconds.clamp(0.0, 9_000_000_000_000_000.0) as i64;
        s
    } else {
        0
    };
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Remainder values are strictly in [0, 59] or [0, 23]"
    )]
    let (hours, minutes, seconds) = (
        ((whole_secs / 3_600) % 24) as i32,
        ((whole_secs / 60) % 60) as i32,
        (whole_secs % 60) as i32,
    );
    format_duration(&DurationParts {
        total_days: total_seconds / 86_400.0,
        total_hours: total_seconds / 3_600.0,
        total_minutes: total_seconds / 60.0,
        total_seconds,
        hours,
        minutes,
        seconds,
    })
}

/// Scrubs secrets from `raw_report` and optionally appends UTF-8 (no BOM) to `crash_path`,
/// rotating to `<crash_path>.old` when exceeding `2 MiB`.
#[must_use]
pub fn write_crash_report(crash_path: Option<&Path>, raw_report: &str, write_disk: bool) -> String {
    let scrubbed = scrubber::scrub(raw_report).into_owned();
    if write_disk && let Some(path) = crash_path.filter(|p| !p.as_os_str().is_empty()) {
        try_append_crash_file(path, &scrubbed);
    }
    scrubbed
}

pub(crate) fn is_safe_non_symlink_path(path: &Path) -> bool {
    for anc in path.ancestors() {
        if anc.as_os_str().is_empty() {
            break;
        }
        match fs::symlink_metadata(anc) {
            Ok(meta) if meta.file_type().is_symlink() => return false,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return false,
        }
    }
    match fs::symlink_metadata(path) {
        Ok(meta) => !meta.file_type().is_symlink() && meta.is_file(),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

fn try_append_crash_file(path: &Path, content: &str) {
    let _guard = crash_lock().lock();
    if !is_safe_non_symlink_path(path) {
        return;
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty())
        && fs::create_dir_all(parent).is_err()
    {
        return;
    }
    if !is_safe_non_symlink_path(path) {
        return;
    }
    rotate_crash_file_if_needed(path);
    if !is_safe_non_symlink_path(path) {
        return;
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(content.as_bytes());
        let _ = file.flush();
    }
}

fn rotate_crash_file_if_needed(path: &Path) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return;
    }
    let len = i64::try_from(meta.len()).unwrap_or(i64::MAX);
    if !should_rotate_log(len) {
        return;
    }
    let backup = backup_path_for(path);
    if fs::symlink_metadata(&backup).is_ok_and(|m| m.file_type().is_symlink()) {
        return;
    }
    if backup.exists() {
        let _ = fs::remove_file(&backup);
    }
    let _ = fs::rename(path, backup);
}

pub(crate) fn backup_path_for(path: &Path) -> std::path::PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".old");
    std::path::PathBuf::from(os)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_threshold_and_duration_formatting_match_cpp() {
        assert!(!should_rotate_log(MAX_CRASH_LOG_SIZE_BYTES));
        assert!(should_rotate_log(MAX_CRASH_LOG_SIZE_BYTES + 1));

        let cases = [
            ((2.5, 60.0, 3600.0, 216_000.0, 12, 3, 4), "2d 12h 3m 4s"),
            ((0.5, 12.2, 732.0, 43920.0, 12, 12, 0), "12h 12m 0s"),
            ((0.0, 0.5, 30.0, 1800.0, 0, 30, 5), "30m 5s"),
            ((0.0, 0.0, 0.5, 12.34, 0, 0, 12), "12.3s"),
            ((f64::NAN, f64::NAN, f64::NAN, f64::NAN, 0, 0, 0), "0.0s"),
        ];
        for ((d, h, m, s, hours, minutes, seconds), expected) in cases {
            let actual = format_duration(&DurationParts {
                total_days: d,
                total_hours: h,
                total_minutes: m,
                total_seconds: s,
                hours,
                minutes,
                seconds,
            });
            assert_eq!(actual, expected);
        }
    }

    // Windows Miri rejects `CreateFileW` access mode `0x1` inside `std::fs::remove_dir_all`.
    #[cfg(not(miri))]
    #[test]
    fn write_crash_report_scrubs_and_rotates_over_two_mib() {
        let dir = std::env::temp_dir().join("vnotch-core-crash-rotate-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(CRASH_LOG_FILE_NAME);
        fs::write(&path, vec![b'x'; (2 * 1024 * 1024) + 64]).unwrap();

        let out = write_crash_report(Some(&path), "secret=sk-proj-TestKey123456\n", true);
        assert!(!out.contains("TestKey123456"));
        assert!(backup_path_for(&path).exists());
        assert_eq!(fs::read_to_string(&path).unwrap(), out);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn format_duration_seconds_matches_parts_helper() {
        assert_eq!(format_duration_seconds(216_000.0), "2d 12h 0m 0s");
        assert_eq!(format_duration_seconds(43_920.0), "12h 12m 0s");
        assert_eq!(format_duration_seconds(1_805.0), "30m 5s");
        assert_eq!(format_duration_seconds(12.34), "12.3s");
        assert_eq!(format_duration_seconds(f64::NAN), "0.0s");
    }
}
