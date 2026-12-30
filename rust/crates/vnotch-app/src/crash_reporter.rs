use super::inspector;
use std::time::Instant;

static STARTUP_INSTANT: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
static CRASH_HOOK_INSTALLED: std::sync::OnceLock<()> = std::sync::OnceLock::new();

fn crash_log_path(roaming: &std::path::Path, unix_secs: u64) -> std::path::PathBuf {
    roaming
        .join(vnotch_core::security::paths::DIRECTORY_NAME)
        .join("logs")
        .join(format!("crash-{unix_secs}.log"))
}

fn format_crash_entry(thread: &str, payload: &str, location: &str, uptime_secs: f64) -> String {
    let uptime = vnotch_core::log::crash_reporter::format_duration_seconds(uptime_secs);
    format!(
        "V-Notch v{} crash report\nThread: {thread}\nLocation: {location}\nUptime: {uptime}\nError: {payload}\n",
        env!("CARGO_PKG_VERSION"),
    )
}

fn panic_payload_text(info: &std::panic::PanicHookInfo<'_>) -> String {
    if let Some(msg) = info.payload().downcast_ref::<&str>() {
        (*msg).to_owned()
    } else if let Some(msg) = info.payload().downcast_ref::<String>() {
        msg.clone()
    } else {
        "non-string panic payload".to_owned()
    }
}

fn write_panic_crash_report(info: &std::panic::PanicHookInfo<'_>) {
    use std::time::{SystemTime, UNIX_EPOCH};
    use vnotch_core::log::crash_reporter::write_crash_report;
    let thread = std::thread::current()
        .name()
        .unwrap_or("unnamed")
        .to_owned();
    let location = info
        .location()
        .map_or_else(|| "unknown".to_owned(), ToString::to_string);
    let payload = panic_payload_text(info);
    let uptime = STARTUP_INSTANT
        .get()
        .map_or(0.0, |t| t.elapsed().as_secs_f64());
    let unix_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let roaming = vnotch_rust::sys::setup_fs::query_known_setup_folders().roaming_app_data;
    let path = (!roaming.trim().is_empty())
        .then(|| crash_log_path(std::path::Path::new(&roaming), unix_secs));
    let report = format_crash_entry(&thread, &payload, &location, uptime);
    let scrubbed = write_crash_report(path.as_deref(), &report, true);
    inspector::log_service(
        vnotch_core::perf::PerfHealthLevel::Critical,
        "CRASH",
        scrubbed.lines().next().unwrap_or("Unhandled panic"),
    );
}

pub fn install_crash_reporter() {
    let _ = STARTUP_INSTANT.get_or_init(Instant::now);
    if CRASH_HOOK_INSTALLED.set(()).is_err() {
        return;
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        write_panic_crash_report(info);
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crash_report_path_and_formatting_scrub_secrets_into_logs_dir() {
        let dir = std::env::temp_dir().join(format!("vnotch-crash-hook-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = crash_log_path(&dir, 1_700_000_000);
        assert!(path.ends_with(std::path::Path::new("V-Notch\\logs\\crash-1700000000.log")));
        let report = format_crash_entry(
            "worker-1",
            "failed with sk-proj-SecretToken1234567890",
            "window.rs:10:5",
            12.5,
        );
        let scrubbed =
            vnotch_core::log::crash_reporter::write_crash_report(Some(&path), &report, true);
        assert!(path.is_file());
        assert!(!scrubbed.contains("sk-proj-SecretToken1234567890"));
        assert!(scrubbed.contains("12.5s"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
