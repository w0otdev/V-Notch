//! Pure safe setup, CLI routing, install manifest, cleanup, and uninstall domain logic.

pub mod claude_cleanup;
pub mod cleanup;
pub mod cli;
pub mod install;
pub mod manifest;
pub mod paths;
pub mod uninstall;

/// Canonical application name.
pub const APP_NAME: &str = "V-Notch";
/// Primary executable filename.
pub const APP_EXE_NAME: &str = "V-Notch.exe";
/// Standalone uninstaller executable filename.
pub const UNINSTALLER_EXE_NAME: &str = "uninstall.exe";
/// Publisher stored in Windows Add/Remove Programs metadata.
pub const PUBLISHER: &str = "w0otdev";
/// Project homepage URL stored in Windows Add/Remove Programs metadata.
pub const APP_URL: &str = "https://github.com/w0otdev/V-Notch";
/// Installation ownership manifest filename (`v2`).
pub const MANIFEST_FILE_NAME: &str = "installed-files.json";

/// Exact runtime log filenames cleaned during uninstall.
pub const RUNTIME_LOG_FILE_NAMES: [&str; 4] = [
    "vnotch-debug.log",
    "vnotch-debug.log.old",
    "vnotch-crash.log",
    "vnotch-crash.log.old",
];

/// Temporary installer executables and manifest/signature sidecars cleaned from `%TEMP%`.
pub const TEMP_INSTALLER_ARTIFACT_NAMES: [&str; 8] = [
    "V-Notch-Setup.exe",
    "V-Notch-Setup-SelfContained.exe",
    "V-Notch-Setup.exe.manifest.json",
    "V-Notch-Setup.exe.sig",
    "V-Notch-Setup.exe.manifest.sig",
    "V-Notch-Setup-SelfContained.exe.manifest.json",
    "V-Notch-Setup-SelfContained.exe.sig",
    "V-Notch-Setup-SelfContained.exe.manifest.sig",
];

/// Current-user/machine Add/Remove Programs uninstall registry key.
pub const UNINSTALL_REGISTRY_PATH: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\V-Notch";
/// Current-user Windows Run startup registry key.
pub const STARTUP_REGISTRY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Application install location registry key.
pub const APP_REGISTRY_PATH: &str = r"Software\V-Notch";
/// Legacy Inno Setup uninstall registry key cleaned during uninstall and probed during discovery.
pub const LEGACY_INNO_UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{B2567AF4-8BAE-46D2-B83E-56539C82F888}_is1";

/// Maximum `installed-files.json` byte size (`16 MiB`).
pub const MAX_MANIFEST_BYTES: usize = 16 * 1024 * 1024;
/// Maximum `installed-files.json` entry count (`100,000`).
pub const MAX_MANIFEST_ENTRIES: usize = 100_000;
/// Grace timeout (ms) waiting for running `V-Notch.exe` instances to exit on `WM_CLOSE`.
pub const PROCESS_EXIT_TIMEOUT_MS: u32 = 8_000;
/// Timeout (ms) for detached cleanup worker waiting on parent uninstaller exit.
pub const CLEANUP_WORKER_WAIT_PARENT_MS: u32 = 120_000;
/// Maximum cleanup retry attempts for transient file-handle locks.
pub const CLEANUP_RETRY_ATTEMPTS: usize = 10;
/// Delay (ms) between cleanup retry attempts.
pub const CLEANUP_RETRY_DELAY_MS: u64 = 500;

/// Generates a 128-bit cryptographic random lowercase hex token (32 chars).
///
/// # Errors
/// Returns [`crate::VnCoreError::Failure`] if OS CSPRNG fills fail.
pub fn random_token_hex_128() -> Result<String, crate::VnCoreError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| crate::VnCoreError::Failure("CSPRNG failed".into()))?;
    let mut out = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    Ok(out)
}

#[cfg(test)]
pub(super) fn miri_safe_proptest_config() -> proptest::test_runner::Config {
    #[cfg(miri)]
    {
        proptest::test_runner::Config {
            cases: 8,
            failure_persistence: None,
            ..proptest::test_runner::Config::default()
        }
    }
    #[cfg(not(miri))]
    {
        proptest::test_runner::Config::default()
    }
}
