//! Personal vault (`personal-key.json`, PBKDF2-HMAC-SHA256 600k, DPAPI pepper, rate limit, VNC1).

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aes_gcm::aead::inout::InOutBuf;
use aes_gcm::{AeadInOut, Aes256Gcm, KeyInit, Nonce, Tag};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use hmac::Hmac;
use pbkdf2::pbkdf2;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::{Zeroize, Zeroizing};

use crate::error::VnCoreError;
use crate::seam::{Clock, SecretProtector};

use super::blob::{
    AES_GCM_NONCE_SIZE, AES_GCM_TAG_SIZE, VAULT_CHUNK_SIZE, Vnc1FileReader, create_temp_file_near,
    decrypt_vnc1_stream, fill_random, is_vault_stream_magic, open_vault_bytes, seal_vault_bytes,
    write_vnc1_stream,
};
use super::model::{ClipboardUnlockResult, ClipboardUnlockStatus, UtcTicks};

/// Required PIN digit count (`ClipboardPasscode.Length`).
pub const PASSCODE_LENGTH: usize = 6;
/// PBKDF2-HMAC-SHA256 iteration count (`ClipboardVault.Iterations`).
pub const VAULT_PBKDF2_ITERATIONS: u32 = 600_000;
const TICKS_PER_SECOND: i64 = 10_000_000;
const VERIFICATION_MARKER: &[u8] = b"VNotch.Personal.v1";

/// Validates and copies 6 ASCII digits from `pin` into `out_digits` (zeroing on failure).
#[must_use]
pub fn try_copy_passcode_digits(pin: &str, out_digits: &mut [u8]) -> bool {
    out_digits.zeroize();
    if pin.len() != PASSCODE_LENGTH || out_digits.len() != PASSCODE_LENGTH {
        return false;
    }
    let bytes = pin.as_bytes();
    if !bytes.iter().all(u8::is_ascii_digit) {
        return false;
    }
    out_digits.copy_from_slice(bytes);
    true
}

/// Validates and copies 6 UTF-16 ASCII digits (`vn_clipboard_passcode_try_copy_digits` parity).
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    reason = "Validated u16 is in b'0'..=b'9'"
)]
pub fn try_copy_passcode_digits_u16(pin_u16: &[u16], out_digits: &mut [u8]) -> bool {
    out_digits.zeroize();
    if pin_u16.len() != PASSCODE_LENGTH || out_digits.len() != PASSCODE_LENGTH {
        return false;
    }
    for (idx, &u) in pin_u16.iter().enumerate() {
        if !(u16::from(b'0')..=u16::from(b'9')).contains(&u) {
            out_digits.zeroize();
            return false;
        }
        out_digits[idx] = u as u8;
    }
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct VaultConfiguration {
    version: i32,
    salt: String,
    pepper: String,
    verification: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lockout: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedLockoutState {
    failed_attempts: u32,
    retry_after_utc_ticks: i64,
}

enum VaultState {
    Locked {
        failed_attempts: u32,
        retry_after_utc_ticks: i64,
        epoch: u64,
    },
    Unlocked {
        cipher: Box<Aes256Gcm>,
        key: Zeroizing<[u8; 32]>,
        epoch: u64,
    },
}

/// Snapshot of vault config and rate-limit state taken without holding a write lock.
pub struct UnlockSnapshot {
    config_path: PathBuf,
    protector: Arc<dyn SecretProtector>,
    iterations: u32,
    expected_epoch: u64,
    rate_limited_until: Option<i64>,
}

impl UnlockSnapshot {
    /// Returns `Some(retry_after_utc)` if the vault is currently in exponential backoff.
    #[must_use]
    pub const fn rate_limited_result(&self) -> Option<ClipboardUnlockResult> {
        match self.rate_limited_until {
            Some(ticks) => Some(ClipboardUnlockResult {
                status: ClipboardUnlockStatus::RateLimited,
                retry_after_utc: UtcTicks(ticks),
            }),
            None => None,
        }
    }
}

enum PreparedOutcome {
    Derived(Zeroizing<[u8; 32]>),
    InvalidInput,
    AuthFailed,
}

/// Prepared result of running PBKDF2-HMAC-SHA256 outside any store lock.
pub struct PreparedUnlock {
    expected_epoch: u64,
    new_config_json: Option<Vec<u8>>,
    outcome: PreparedOutcome,
}

/// Personal vault session state machine with `Zeroizing` key material and exponential backoff.
pub struct ClipboardVault {
    config_path: PathBuf,
    clock: Arc<dyn Clock>,
    protector: Arc<dyn SecretProtector>,
    iterations: u32,
    state: VaultState,
}

impl Drop for ClipboardVault {
    fn drop(&mut self) {
        self.lock();
    }
}

impl ClipboardVault {
    /// Creates a new [`ClipboardVault`] using `VAULT_PBKDF2_ITERATIONS` (`600_000`).
    #[must_use]
    pub fn new(root: &Path, clock: Arc<dyn Clock>, protector: Arc<dyn SecretProtector>) -> Self {
        Self::with_iterations(root, clock, protector, VAULT_PBKDF2_ITERATIONS)
    }

    /// Creates a [`ClipboardVault`] with explicit PBKDF2 iterations (for fast non-KDF unit tests).
    #[must_use]
    pub fn with_iterations(
        root: &Path,
        clock: Arc<dyn Clock>,
        protector: Arc<dyn SecretProtector>,
        iterations: u32,
    ) -> Self {
        let config_path = root.join("personal-key.json");
        let lockout = load_persisted_lockout(&config_path, &*protector);
        Self {
            config_path,
            clock,
            protector,
            iterations: iterations.max(1),
            state: VaultState::Locked {
                failed_attempts: lockout.failed_attempts,
                retry_after_utc_ticks: lockout.retry_after_utc_ticks,
                epoch: 0,
            },
        }
    }

    /// Returns `true` when `personal-key.json` exists on disk.
    #[must_use]
    pub fn is_configured(&self) -> bool {
        self.config_path.exists()
    }

    /// Returns `true` when the vault key is currently unlocked in memory.
    #[must_use]
    pub const fn is_unlocked(&self) -> bool {
        matches!(self.state, VaultState::Unlocked { .. })
    }

    /// Returns the monotonic lock epoch (incremented on every lock/unlock).
    #[must_use]
    pub const fn epoch(&self) -> u64 {
        match &self.state {
            VaultState::Locked { epoch, .. } | VaultState::Unlocked { epoch, .. } => *epoch,
        }
    }

    /// Captures config path, clock, protector, and rate-limit state so PBKDF2 can run lock-free.
    #[must_use]
    pub fn snapshot_unlock_inputs(&self) -> UnlockSnapshot {
        let now_ticks = self.clock.utc_ticks();
        let rate_limited_until = match self.state {
            VaultState::Locked {
                retry_after_utc_ticks,
                ..
            } if now_ticks < retry_after_utc_ticks => Some(retry_after_utc_ticks),
            _ => None,
        };
        UnlockSnapshot {
            config_path: self.config_path.clone(),
            protector: Arc::clone(&self.protector),
            iterations: self.iterations,
            expected_epoch: self.epoch(),
            rate_limited_until,
        }
    }

    /// Runs PIN validation and 600k-iteration PBKDF2-HMAC-SHA256 without holding any store lock.
    #[must_use]
    pub fn derive_unlock_off_lock(
        snapshot: &UnlockSnapshot,
        pin: &str,
        create_if_missing: bool,
    ) -> Option<PreparedUnlock> {
        if snapshot.rate_limited_until.is_some() {
            return None;
        }
        let mut digits = Zeroizing::new([0u8; PASSCODE_LENGTH]);
        let configured = snapshot.config_path.exists();
        if !try_copy_passcode_digits(pin, &mut *digits) || (!configured && !create_if_missing) {
            return Some(PreparedUnlock {
                expected_epoch: snapshot.expected_epoch,
                new_config_json: None,
                outcome: PreparedOutcome::InvalidInput,
            });
        }
        let (outcome, new_config_json) =
            match derive_with_digits_from_paths(snapshot, &*digits, configured) {
                Ok(derived) => (
                    PreparedOutcome::Derived(derived.key),
                    derived.new_config_json,
                ),
                Err(()) => (PreparedOutcome::AuthFailed, None),
            };
        Some(PreparedUnlock {
            expected_epoch: snapshot.expected_epoch,
            new_config_json,
            outcome,
        })
    }

    fn check_rate_limit(&self, now_ticks: i64) -> Option<ClipboardUnlockResult> {
        if let VaultState::Locked {
            retry_after_utc_ticks,
            ..
        } = self.state
            && now_ticks < retry_after_utc_ticks
        {
            Some(ClipboardUnlockResult {
                status: ClipboardUnlockStatus::RateLimited,
                retry_after_utc: UtcTicks(retry_after_utc_ticks),
            })
        } else {
            None
        }
    }

    const fn invalid_pin_result() -> ClipboardUnlockResult {
        ClipboardUnlockResult {
            status: ClipboardUnlockStatus::InvalidPin,
            retry_after_utc: UtcTicks(0),
        }
    }

    /// Commits a pre-derived unlock outcome under the vault write lock.
    pub fn commit_prepared_unlock(&mut self, prepared: PreparedUnlock) -> ClipboardUnlockResult {
        let now_ticks = self.clock.utc_ticks();
        if let Some(limited) = self.check_rate_limit(now_ticks) {
            return limited;
        }
        if matches!(prepared.outcome, PreparedOutcome::InvalidInput) {
            return Self::invalid_pin_result();
        }
        if prepared.new_config_json.is_some()
            && (self.epoch() != prepared.expected_epoch || self.is_configured())
        {
            return Self::invalid_pin_result();
        }
        if self.epoch() != prepared.expected_epoch {
            return self.handle_stale_epoch_unlock(
                matches!(prepared.outcome, PreparedOutcome::Derived(_)),
                now_ticks,
            );
        }
        match prepared.outcome {
            PreparedOutcome::Derived(key) => {
                if let Some(json) = prepared.new_config_json
                    && !self.is_configured()
                    && atomic_write_bytes(&self.config_path, &json).is_err()
                {
                    return self.record_failed_attempt(now_ticks);
                }
                self.publish_unlocked(key)
            }
            PreparedOutcome::AuthFailed => self.record_failed_attempt(now_ticks),
            PreparedOutcome::InvalidInput => Self::invalid_pin_result(),
        }
    }

    /// Attempts to unlock (or create when `create_if_missing == true`) the vault with a 6-digit PIN.
    pub fn unlock(&mut self, pin: &str, create_if_missing: bool) -> ClipboardUnlockResult {
        let now_ticks = self.clock.utc_ticks();
        if let Some(limited) = self.check_rate_limit(now_ticks) {
            return limited;
        }

        let mut digits = Zeroizing::new([0u8; PASSCODE_LENGTH]);
        if !try_copy_passcode_digits(pin, &mut *digits)
            || (!self.is_configured() && !create_if_missing)
        {
            return Self::invalid_pin_result();
        }
        match self.unlock_with_digits(&*digits) {
            Ok(key) => self.publish_unlocked(key),
            Err(()) => self.record_failed_attempt(now_ticks),
        }
    }

    fn handle_stale_epoch_unlock(
        &mut self,
        outcome_ok: bool,
        now_ticks: i64,
    ) -> ClipboardUnlockResult {
        if matches!(self.state, VaultState::Unlocked { .. }) {
            let status = if outcome_ok {
                ClipboardUnlockStatus::Success
            } else {
                ClipboardUnlockStatus::InvalidPin
            };
            return ClipboardUnlockResult {
                status,
                retry_after_utc: UtcTicks(0),
            };
        }
        self.record_failed_attempt(now_ticks)
    }

    fn publish_unlocked(&mut self, key: Zeroizing<[u8; 32]>) -> ClipboardUnlockResult {
        let Ok(cipher) = Aes256Gcm::new_from_slice(&*key) else {
            return ClipboardUnlockResult {
                status: ClipboardUnlockStatus::InvalidPin,
                retry_after_utc: UtcTicks(0),
            };
        };
        let next_epoch = self.epoch().wrapping_add(1);
        self.state = VaultState::Unlocked {
            cipher: Box::new(cipher),
            key,
            epoch: next_epoch,
        };
        clear_persisted_lockout(&self.config_path);
        ClipboardUnlockResult {
            status: ClipboardUnlockStatus::Success,
            retry_after_utc: UtcTicks(0),
        }
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "Backoff exponent <= 6 fits in i32 and backoff_sec <= 60 fits in i64"
    )]
    fn record_failed_attempt(&mut self, now_ticks: i64) -> ClipboardUnlockResult {
        let (attempts, epoch) = match self.state {
            VaultState::Locked {
                failed_attempts,
                epoch,
                ..
            } => (failed_attempts.saturating_add(1), epoch),
            VaultState::Unlocked { epoch, .. } => (1, epoch),
        };
        let exp = (attempts.saturating_sub(1)).min(6) as i32;
        let backoff_sec = 60.0_f64.min(2.0_f64.powi(exp)) as i64;
        let retry_after = now_ticks.saturating_add(backoff_sec * TICKS_PER_SECOND);
        self.state = VaultState::Locked {
            failed_attempts: attempts,
            retry_after_utc_ticks: retry_after,
            epoch,
        };
        persist_lockout_state(
            &self.config_path,
            &*self.protector,
            PersistedLockoutState {
                failed_attempts: attempts,
                retry_after_utc_ticks: retry_after,
            },
        );
        ClipboardUnlockResult {
            status: ClipboardUnlockStatus::InvalidPin,
            retry_after_utc: UtcTicks(retry_after),
        }
    }

    fn unlock_with_digits(&self, digits: &[u8]) -> Result<Zeroizing<[u8; 32]>, ()> {
        let configured = self.is_configured();
        let mut config = if configured {
            serde_json::from_str::<VaultConfiguration>(
                &fs::read_to_string(&self.config_path).map_err(|_| ())?,
            )
            .map_err(|_| ())?
        } else {
            self.create_initial_config().map_err(|_| ())?
        };
        let salt = BASE64_STANDARD.decode(&config.salt).map_err(|_| ())?;
        if config.version != 1 || salt.len() != 32 || config.pepper.trim().is_empty() {
            return Err(());
        }
        let pepper = self.decode_pepper(&config.pepper).map_err(|_| ())?;
        let candidate = self.derive_candidate_key(digits, &pepper, &salt)?;
        let cipher = Aes256Gcm::new_from_slice(candidate.as_slice()).map_err(|_| ())?;
        if configured {
            self.verify_existing_config(&cipher, &config.verification)?;
        } else {
            let sealed = seal_vault_bytes(&cipher, VERIFICATION_MARKER).map_err(|_| ())?;
            config.verification = BASE64_STANDARD.encode(&sealed);
            let json = serde_json::to_vec(&config).map_err(|_| ())?;
            atomic_write_bytes(&self.config_path, &json).map_err(|_| ())?;
        }
        Ok(candidate)
    }

    fn derive_candidate_key(
        &self,
        digits: &[u8],
        pepper: &[u8],
        salt: &[u8],
    ) -> Result<Zeroizing<[u8; 32]>, ()> {
        let mut password = Zeroizing::new(Vec::with_capacity(digits.len() + pepper.len()));
        password.extend_from_slice(digits);
        password.extend_from_slice(pepper);
        let mut candidate = Zeroizing::new([0u8; 32]);
        pbkdf2::<Hmac<Sha256>>(&password, salt, self.iterations, &mut *candidate)
            .map_err(|_| ())?;
        Ok(candidate)
    }

    fn verify_existing_config(&self, cipher: &Aes256Gcm, verification: &str) -> Result<(), ()> {
        let _ = self;
        let ver_bytes = BASE64_STANDARD.decode(verification).map_err(|_| ())?;
        if ver_bytes.len() < 28 {
            return Err(());
        }
        let plain = open_vault_bytes(cipher, &ver_bytes).map_err(|_| ())?;
        constant_time_eq(&plain, VERIFICATION_MARKER)
            .then_some(())
            .ok_or(())
    }

    fn create_initial_config(&self) -> Result<VaultConfiguration, VnCoreError> {
        let mut salt = [0u8; 32];
        fill_random(&mut salt)?;
        let mut random = Zeroizing::new([0u8; 32]);
        fill_random(&mut *random)?;
        let pepper_b64 = Zeroizing::new(BASE64_STANDARD.encode(*random));
        let protected = self.protector.protect(pepper_b64.as_bytes())?;
        Ok(VaultConfiguration {
            version: 1,
            salt: BASE64_STANDARD.encode(salt),
            pepper: format!("enc:{}", BASE64_STANDARD.encode(protected)),
            verification: String::new(),
            lockout: None,
        })
    }

    fn decode_pepper(&self, pepper: &str) -> Result<Zeroizing<Vec<u8>>, VnCoreError> {
        let Some(rest) = pepper.strip_prefix("enc:") else {
            return Err(VnCoreError::Unauthorized("unrecognized pepper format"));
        };
        let raw = BASE64_STANDARD
            .decode(rest)
            .map_err(|_| VnCoreError::Unauthorized("invalid base64 pepper"))?;
        let plain = self.protector.unprotect(&raw)?;
        Ok(Zeroizing::new(plain))
    }

    /// Locks the vault, zeroizing the in-memory key and bumping the epoch.
    pub fn lock(&mut self) {
        let next_epoch = self.epoch().wrapping_add(1);
        if let VaultState::Unlocked { .. } = self.state {
            self.state = VaultState::Locked {
                failed_attempts: 0,
                retry_after_utc_ticks: 0,
                epoch: next_epoch,
            };
        }
    }

    /// Locks and deletes `personal-key.json` + resets rate-limit state.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if the key file cannot be removed.
    pub fn reset(&mut self) -> Result<(), VnCoreError> {
        self.lock();
        if let Err(err) = fs::remove_file(&self.config_path)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            return Err(VnCoreError::Failure(format!(
                "remove personal vault key: {err}"
            )));
        }
        self.state = VaultState::Locked {
            failed_attempts: 0,
            retry_after_utc_ticks: 0,
            epoch: self.epoch().wrapping_add(1),
        };
        Ok(())
    }

    /// Seals plaintext into `[nonce(12) | tag(16) | ciphertext]`.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Unauthorized`] if locked or [`VnCoreError::Failure`] on AEAD error.
    pub fn seal(&self, data: &[u8]) -> Result<Vec<u8>, VnCoreError> {
        let cipher = self.cipher()?;
        seal_vault_bytes(cipher, data)
    }

    /// Opens `[nonce(12) | tag(16) | ciphertext]` sealed by [`Self::seal`].
    ///
    /// # Errors
    /// Returns [`VnCoreError::Unauthorized`] if locked or authentication fails.
    pub fn open(&self, data: &[u8]) -> Result<Zeroizing<Vec<u8>>, VnCoreError> {
        let cipher = self.cipher()?;
        open_vault_bytes(cipher, data)
    }

    /// Clones the unlocked cipher for thread-safe read-only attachment opening.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Unauthorized`] if locked.
    pub fn clone_cipher(&self) -> Result<Aes256Gcm, VnCoreError> {
        let key = self.key_bytes()?;
        Aes256Gcm::new_from_slice(key.as_slice())
            .map_err(|_| VnCoreError::Failure("invalid AES-256 vault key".to_owned()))
    }

    /// Encrypts or decrypts a `VNC1` file atomically.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if locked, I/O fails, or authentication fails.
    pub fn transform_file(
        &self,
        source: &Path,
        destination: &Path,
        encrypt: bool,
    ) -> Result<(), VnCoreError> {
        let cipher = self.cipher()?;
        let mut input =
            File::open(source).map_err(|e| VnCoreError::Failure(format!("open source: {e}")))?;
        let total_len = input
            .metadata()
            .map_err(|e| VnCoreError::Failure(format!("stat source: {e}")))?
            .len();
        let mut writer = create_temp_file_near(destination)?;
        let res = (|| -> Result<(), VnCoreError> {
            let file = writer.file_mut()?;
            if encrypt {
                write_vnc1_stream(cipher, &mut input, total_len, file)?;
            } else {
                decrypt_vnc1_stream(cipher, &mut input, total_len, file)?;
            }
            file.sync_data()
                .map_err(|e| VnCoreError::Failure(format!("sync transform file: {e}")))?;
            Ok(())
        })();
        if let Err(err) = res {
            writer.cleanup();
            return Err(err);
        }
        writer.commit(destination)
    }

    /// Encrypts unknown-length streaming output into `VNC1` by spooling ciphertext under an
    /// ephemeral memory-only AES-256-GCM key, then re-encrypting into `destination`.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if locked or on I/O / AEAD failure.
    pub fn write_encrypted_file<F>(
        &self,
        destination: &Path,
        write_fn: F,
    ) -> Result<(), VnCoreError>
    where
        F: FnOnce(&mut dyn Write) -> Result<u64, VnCoreError>,
    {
        let vault_cipher = self.cipher()?;
        let mut spool_key = Zeroizing::new([0u8; 32]);
        fill_random(&mut *spool_key)?;
        let spool_cipher = Aes256Gcm::new_from_slice(&*spool_key)
            .map_err(|_| VnCoreError::Failure("invalid spool key".to_owned()))?;
        let mut spool_path_nonce = [0u8; 8];
        fill_random(&mut spool_path_nonce)?;
        let spool_path = destination.with_extension(format!(
            "staging.{}.enc",
            super::blob::hex_8(spool_path_nonce)
        ));
        let res = write_spooled_vnc1(
            (destination, &spool_path),
            (&spool_cipher, vault_cipher),
            write_fn,
        );
        let _ = fs::remove_file(&spool_path);
        res
    }

    /// Opens an authenticated random-access reader over a `VNC1` attachment.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if locked or authentication fails.
    pub fn open_attachment_read(&self, path: &Path) -> Result<Vnc1FileReader, VnCoreError> {
        let cipher = self.clone_cipher()?;
        Vnc1FileReader::open(path, cipher)
    }

    /// Atomically encrypts `plain` bytes into a `VNC1` chunked stream at `destination`.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if locked or I/O / AEAD encryption fails.
    pub fn write_encrypted_bytes(
        &self,
        destination: &Path,
        plain: &[u8],
    ) -> Result<(), VnCoreError> {
        let cipher = self.cipher()?;
        let mut writer = create_temp_file_near(destination)?;
        let res = (|| -> Result<(), VnCoreError> {
            let file = writer.file_mut()?;
            write_vnc1_stream(
                cipher,
                &mut io::Cursor::new(plain),
                plain.len() as u64,
                file,
            )?;
            file.sync_data()
                .map_err(|e| VnCoreError::Failure(format!("sync VNC1 file: {e}")))?;
            Ok(())
        })();
        if let Err(err) = res {
            writer.cleanup();
            return Err(err);
        }
        writer.commit(destination)
    }

    /// Reads and authenticates either a `VNC1` chunked stream or a sealed `[nonce|tag|ct]` vault file.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if locked, I/O fails, or AEAD authentication fails.
    pub fn read_encrypted_bytes(&self, source: &Path) -> Result<Zeroizing<Vec<u8>>, VnCoreError> {
        let cipher = self.cipher()?;
        let mut file = File::open(source)
            .map_err(|e| VnCoreError::Failure(format!("open encrypted vault file: {e}")))?;
        let file_len = file
            .metadata()
            .map_err(|e| VnCoreError::Failure(format!("stat encrypted vault file: {e}")))?
            .len();
        if file_len >= 44 {
            let mut magic = [0u8; 4];
            if io::Read::read_exact(&mut file, &mut magic).is_ok() && is_vault_stream_magic(&magic)
            {
                file.seek(SeekFrom::Start(0))
                    .map_err(|e| VnCoreError::Failure(format!("seek VNC1 file: {e}")))?;
                let mut out = Zeroizing::new(Vec::new());
                decrypt_vnc1_stream(cipher, &mut file, file_len, &mut *out)?;
                return Ok(out);
            }
        }
        read_sealed_vault_file(cipher, &mut file, file_len)
    }

    fn cipher(&self) -> Result<&Aes256Gcm, VnCoreError> {
        match &self.state {
            VaultState::Unlocked { cipher, .. } => Ok(cipher),
            VaultState::Locked { .. } => Err(VnCoreError::Unauthorized("Personal vault is locked")),
        }
    }

    fn key_bytes(&self) -> Result<&Zeroizing<[u8; 32]>, VnCoreError> {
        match &self.state {
            VaultState::Unlocked { key, .. } => Ok(key),
            VaultState::Locked { .. } => Err(VnCoreError::Unauthorized("Personal vault is locked")),
        }
    }
}

struct DerivedUnlockKey {
    key: Zeroizing<[u8; 32]>,
    new_config_json: Option<Vec<u8>>,
}

fn read_sealed_vault_file(
    cipher: &Aes256Gcm,
    file: &mut File,
    file_len: u64,
) -> Result<Zeroizing<Vec<u8>>, VnCoreError> {
    const MAX_SEALED_VAULT_BYTES: usize = 64 * 1024 * 1024;

    if file_len > MAX_SEALED_VAULT_BYTES as u64 {
        return Err(VnCoreError::LimitExceeded(
            "sealed vault file exceeds limit",
        ));
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|e| VnCoreError::Failure(format!("seek sealed vault file: {e}")))?;
    let mut sealed = Zeroizing::new(Vec::new());
    file.take((MAX_SEALED_VAULT_BYTES as u64).saturating_add(1))
        .read_to_end(&mut sealed)
        .map_err(|e| VnCoreError::Failure(format!("read sealed vault file: {e}")))?;
    if sealed.len() > MAX_SEALED_VAULT_BYTES {
        return Err(VnCoreError::LimitExceeded(
            "sealed vault file exceeds limit",
        ));
    }
    open_vault_bytes(cipher, &sealed)
}

fn derive_with_digits_from_paths(
    snapshot: &UnlockSnapshot,
    digits: &[u8],
    configured: bool,
) -> Result<DerivedUnlockKey, ()> {
    let protector = &*snapshot.protector;
    let mut config = if configured {
        serde_json::from_str::<VaultConfiguration>(
            &fs::read_to_string(&snapshot.config_path).map_err(|_| ())?,
        )
        .map_err(|_| ())?
    } else {
        create_initial_config_with(protector).map_err(|_| ())?
    };
    let salt = BASE64_STANDARD.decode(&config.salt).map_err(|_| ())?;
    if config.version != 1 || salt.len() != 32 || config.pepper.trim().is_empty() {
        return Err(());
    }
    let pepper = decode_pepper_with(protector, &config.pepper).map_err(|_| ())?;
    let mut password = Zeroizing::new(Vec::with_capacity(digits.len() + pepper.len()));
    password.extend_from_slice(digits);
    password.extend_from_slice(&pepper);
    let mut candidate = Zeroizing::new([0u8; 32]);
    pbkdf2::<Hmac<Sha256>>(&password, &salt, snapshot.iterations, &mut *candidate)
        .map_err(|_| ())?;
    let cipher = Aes256Gcm::new_from_slice(candidate.as_slice()).map_err(|_| ())?;
    if configured {
        verify_config_marker(&cipher, &config.verification)?;
        return Ok(DerivedUnlockKey {
            key: candidate,
            new_config_json: None,
        });
    }
    let sealed = seal_vault_bytes(&cipher, VERIFICATION_MARKER).map_err(|_| ())?;
    config.verification = BASE64_STANDARD.encode(&sealed);
    let json = serde_json::to_vec(&config).map_err(|_| ())?;
    Ok(DerivedUnlockKey {
        key: candidate,
        new_config_json: Some(json),
    })
}

fn verify_config_marker(cipher: &Aes256Gcm, verification: &str) -> Result<(), ()> {
    let ver_bytes = BASE64_STANDARD.decode(verification).map_err(|_| ())?;
    if ver_bytes.len() < 28 {
        return Err(());
    }
    let plain = open_vault_bytes(cipher, &ver_bytes).map_err(|_| ())?;
    constant_time_eq(&plain, VERIFICATION_MARKER)
        .then_some(())
        .ok_or(())
}

fn create_initial_config_with(
    protector: &dyn SecretProtector,
) -> Result<VaultConfiguration, VnCoreError> {
    let mut salt = [0u8; 32];
    fill_random(&mut salt)?;
    let mut random = Zeroizing::new([0u8; 32]);
    fill_random(&mut *random)?;
    let pepper_b64 = Zeroizing::new(BASE64_STANDARD.encode(*random));
    let protected = protector.protect(pepper_b64.as_bytes())?;
    Ok(VaultConfiguration {
        version: 1,
        salt: BASE64_STANDARD.encode(salt),
        pepper: format!("enc:{}", BASE64_STANDARD.encode(protected)),
        verification: String::new(),
        lockout: None,
    })
}

fn load_persisted_lockout(
    config_path: &Path,
    protector: &dyn SecretProtector,
) -> PersistedLockoutState {
    let Ok(raw) = fs::read_to_string(config_path) else {
        return PersistedLockoutState::default();
    };
    let Ok(config) = serde_json::from_str::<VaultConfiguration>(&raw) else {
        return PersistedLockoutState::default();
    };
    let Some(token) = config.lockout.as_deref() else {
        return PersistedLockoutState::default();
    };
    let Some(b64) = token.strip_prefix("enc:") else {
        return PersistedLockoutState::default();
    };
    let Ok(protected) = BASE64_STANDARD.decode(b64) else {
        return PersistedLockoutState::default();
    };
    let Ok(plain) = protector.unprotect(&protected) else {
        return PersistedLockoutState::default();
    };
    serde_json::from_slice::<PersistedLockoutState>(&plain).unwrap_or_default()
}

fn persist_lockout_state(
    config_path: &Path,
    protector: &dyn SecretProtector,
    state: PersistedLockoutState,
) {
    let Ok(raw) = fs::read_to_string(config_path) else {
        return;
    };
    let Ok(mut config) = serde_json::from_str::<VaultConfiguration>(&raw) else {
        return;
    };
    let Ok(plain) = serde_json::to_vec(&state) else {
        return;
    };
    let Ok(protected) = protector.protect(&plain) else {
        return;
    };
    config.lockout = Some(format!("enc:{}", BASE64_STANDARD.encode(protected)));
    if let Ok(json) = serde_json::to_vec(&config) {
        let _ = atomic_write_bytes(config_path, &json);
    }
}

fn clear_persisted_lockout(config_path: &Path) {
    let Ok(raw) = fs::read_to_string(config_path) else {
        return;
    };
    let Ok(mut config) = serde_json::from_str::<VaultConfiguration>(&raw) else {
        return;
    };
    if config.lockout.is_none() {
        return;
    }
    config.lockout = None;
    if let Ok(json) = serde_json::to_vec(&config) {
        let _ = atomic_write_bytes(config_path, &json);
    }
}

fn decode_pepper_with(
    protector: &dyn SecretProtector,
    pepper: &str,
) -> Result<Zeroizing<Vec<u8>>, VnCoreError> {
    let Some(rest) = pepper.strip_prefix("enc:") else {
        return Err(VnCoreError::Unauthorized("unrecognized pepper format"));
    };
    let raw = BASE64_STANDARD
        .decode(rest)
        .map_err(|_| VnCoreError::Unauthorized("invalid base64 pepper"))?;
    let plain = protector.unprotect(&raw)?;
    Ok(Zeroizing::new(plain))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

const SPOOL_MAGIC: [u8; 8] = *b"VNCSPL1\0";
const SPOOL_HEADER_SIZE: usize = 16;

fn build_spool_chunk_aad(
    header: &[u8; SPOOL_HEADER_SIZE],
    chunk_idx: u64,
    plain_len: u32,
    is_final: u8,
) -> [u8; 29] {
    let mut aad = [0u8; 29];
    aad[..SPOOL_HEADER_SIZE].copy_from_slice(header);
    aad[16..24].copy_from_slice(&chunk_idx.to_le_bytes());
    aad[24..28].copy_from_slice(&plain_len.to_le_bytes());
    aad[28] = is_final;
    aad
}

struct ChunkedSpoolWriter<'a> {
    file: File,
    cipher: &'a Aes256Gcm,
    header: [u8; SPOOL_HEADER_SIZE],
    buf: Zeroizing<Vec<u8>>,
    chunk_idx: u64,
    total_written: u64,
}

impl<'a> ChunkedSpoolWriter<'a> {
    fn create(spool_path: &Path, cipher: &'a Aes256Gcm) -> Result<Self, VnCoreError> {
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(spool_path)
            .map_err(|e| VnCoreError::Failure(format!("create spool: {e}")))?;
        let mut header = [0u8; SPOOL_HEADER_SIZE];
        header[..8].copy_from_slice(&SPOOL_MAGIC);
        fill_random(&mut header[8..16])?;
        file.write_all(&header)
            .map_err(|e| VnCoreError::Failure(format!("write spool header: {e}")))?;
        Ok(Self {
            file,
            cipher,
            header,
            buf: Zeroizing::new(Vec::with_capacity(VAULT_CHUNK_SIZE)),
            chunk_idx: 0,
            total_written: 0,
        })
    }

    fn flush_chunk(&mut self, is_final: bool) -> Result<(), VnCoreError> {
        let plain_len = u32::try_from(self.buf.len())
            .map_err(|_| VnCoreError::Failure("spool chunk overflow".to_owned()))?;
        let final_flag = u8::from(is_final);
        let aad = build_spool_chunk_aad(&self.header, self.chunk_idx, plain_len, final_flag);
        let mut nonce_bytes = [0u8; AES_GCM_NONCE_SIZE];
        fill_random(&mut nonce_bytes)?;
        let nonce = Nonce::try_from(nonce_bytes.as_slice())
            .map_err(|_| VnCoreError::Failure("invalid spool nonce".to_owned()))?;
        let tag = self
            .cipher
            .encrypt_inout_detached(&nonce, &aad, InOutBuf::from(self.buf.as_mut_slice()))
            .map_err(|_| VnCoreError::Failure("spool encrypt failed".to_owned()))?;
        self.file
            .write_all(&plain_len.to_le_bytes())
            .and_then(|()| self.file.write_all(&[final_flag]))
            .and_then(|()| self.file.write_all(&nonce_bytes))
            .and_then(|()| self.file.write_all(&tag))
            .and_then(|()| {
                if self.buf.is_empty() {
                    Ok(())
                } else {
                    self.file.write_all(&self.buf)
                }
            })
            .map_err(|e| VnCoreError::Failure(format!("write spool chunk: {e}")))?;
        self.buf.zeroize();
        self.buf.clear();
        self.chunk_idx = self.chunk_idx.saturating_add(1);
        Ok(())
    }

    fn finish(mut self) -> Result<(File, [u8; SPOOL_HEADER_SIZE], u64), VnCoreError> {
        self.flush_chunk(true)?;
        self.file
            .sync_data()
            .map_err(|e| VnCoreError::Failure(format!("sync spool: {e}")))?;
        self.file
            .seek(SeekFrom::Start(SPOOL_HEADER_SIZE as u64))
            .map_err(|e| VnCoreError::Failure(format!("seek spool: {e}")))?;
        Ok((self.file, self.header, self.total_written))
    }
}

impl Write for ChunkedSpoolWriter<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut rem = data;
        while !rem.is_empty() {
            let room = VAULT_CHUNK_SIZE.saturating_sub(self.buf.len());
            if room == 0 {
                self.flush_chunk(false).map_err(io::Error::other)?;
                continue;
            }
            let take = rem.len().min(room);
            self.buf.extend_from_slice(&rem[..take]);
            self.total_written = self.total_written.saturating_add(take as u64);
            rem = &rem[take..];
            if self.buf.len() == VAULT_CHUNK_SIZE {
                self.flush_chunk(false).map_err(io::Error::other)?;
            }
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

struct ChunkedSpoolReader<'a> {
    file: File,
    cipher: &'a Aes256Gcm,
    header: [u8; SPOOL_HEADER_SIZE],
    buf: Zeroizing<Vec<u8>>,
    pos: usize,
    chunk_idx: u64,
    seen_final: bool,
}

impl<'a> ChunkedSpoolReader<'a> {
    fn new(file: File, cipher: &'a Aes256Gcm, header: [u8; SPOOL_HEADER_SIZE]) -> Self {
        Self {
            file,
            cipher,
            header,
            buf: Zeroizing::new(Vec::new()),
            pos: 0,
            chunk_idx: 0,
            seen_final: false,
        }
    }

    fn read_next_chunk(&mut self) -> io::Result<bool> {
        if self.seen_final {
            return Ok(false);
        }
        let mut meta = [0u8; 4 + 1 + AES_GCM_NONCE_SIZE + AES_GCM_TAG_SIZE];
        self.file.read_exact(&mut meta)?;
        let (plain_len, len_usize, final_flag) = parse_spool_chunk_meta(&meta)?;
        let aad = build_spool_chunk_aad(&self.header, self.chunk_idx, plain_len, final_flag);
        self.buf.zeroize();
        self.buf.resize(len_usize, 0);
        if len_usize > 0 {
            self.file.read_exact(&mut self.buf)?;
        }
        let nonce = Nonce::try_from(&meta[5..5 + AES_GCM_NONCE_SIZE])
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid spool nonce"))?;
        let tag =
            Tag::try_from(&meta[5 + AES_GCM_NONCE_SIZE..5 + AES_GCM_NONCE_SIZE + AES_GCM_TAG_SIZE])
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid spool tag"))?;
        self.cipher
            .decrypt_inout_detached(&nonce, &aad, InOutBuf::from(self.buf.as_mut_slice()), &tag)
            .map_err(|_| {
                self.buf.zeroize();
                io::Error::new(io::ErrorKind::InvalidData, "spool auth failed")
            })?;
        self.pos = 0;
        self.chunk_idx = self.chunk_idx.saturating_add(1);
        self.seen_final = final_flag == 1;
        Ok(true)
    }
}

fn parse_spool_chunk_meta(
    meta: &[u8; 4 + 1 + AES_GCM_NONCE_SIZE + AES_GCM_TAG_SIZE],
) -> io::Result<(u32, usize, u8)> {
    let plain_len = u32::from_le_bytes([meta[0], meta[1], meta[2], meta[3]]);
    let len_usize = usize::try_from(plain_len)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid spool chunk length"))?;
    if len_usize > VAULT_CHUNK_SIZE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "spool chunk exceeds limit",
        ));
    }
    let final_flag = meta[4];
    if final_flag > 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid spool final flag",
        ));
    }
    Ok((plain_len, len_usize, final_flag))
}

impl Read for ChunkedSpoolReader<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        while self.pos >= self.buf.len() {
            if !self.read_next_chunk()? {
                return Ok(0);
            }
        }
        let avail = &self.buf[self.pos..];
        let take = avail.len().min(out.len());
        out[..take].copy_from_slice(&avail[..take]);
        self.pos += take;
        Ok(take)
    }
}

fn write_spooled_vnc1<F>(
    paths: (&Path, &Path),
    ciphers: (&Aes256Gcm, &Aes256Gcm),
    write_fn: F,
) -> Result<(), VnCoreError>
where
    F: FnOnce(&mut dyn Write) -> Result<u64, VnCoreError>,
{
    let (destination, spool_path) = paths;
    let (spool_cipher, vault_cipher) = ciphers;
    let (spool_file, header, plain_len) =
        spool_plaintext_to_chunks(spool_path, spool_cipher, write_fn)?;
    let mut reader = ChunkedSpoolReader::new(spool_file, spool_cipher, header);
    let mut writer = create_temp_file_near(destination)?;
    let enc_res = (|| -> Result<(), VnCoreError> {
        let file = writer.file_mut()?;
        write_vnc1_stream(vault_cipher, &mut reader, plain_len, file)?;
        file.sync_data()
            .map_err(|e| VnCoreError::Failure(format!("sync vnc1 dest: {e}")))?;
        Ok(())
    })();
    if let Err(err) = enc_res {
        writer.cleanup();
        return Err(err);
    }
    writer.commit(destination)
}

fn spool_plaintext_to_chunks<F>(
    spool_path: &Path,
    spool_cipher: &Aes256Gcm,
    write_fn: F,
) -> Result<(File, [u8; SPOOL_HEADER_SIZE], u64), VnCoreError>
where
    F: FnOnce(&mut dyn Write) -> Result<u64, VnCoreError>,
{
    let mut spool_writer = ChunkedSpoolWriter::create(spool_path, spool_cipher)?;
    let _ = write_fn(&mut spool_writer)?;
    spool_writer.finish()
}

pub(crate) fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> Result<(), VnCoreError> {
    let mut writer = create_temp_file_near(path)?;
    let res = (|| -> Result<(), VnCoreError> {
        let file = writer.file_mut()?;
        file.write_all(bytes)
            .map_err(|e| VnCoreError::Failure(format!("atomic write: {e}")))?;
        file.sync_data()
            .map_err(|e| VnCoreError::Failure(format!("atomic write: {e}")))?;
        Ok(())
    })();
    if let Err(err) = res {
        writer.cleanup();
        return Err(err);
    }
    writer.commit(path)
}

/// Decodes a `VNC1` stream from a seekable file into `dest` (`transform_file` helper).
///
/// # Errors
/// Returns [`VnCoreError`] on I/O or authentication failure.
pub fn read_vnc1_to_vec(
    cipher: &Aes256Gcm,
    path: &Path,
) -> Result<Zeroizing<Vec<u8>>, VnCoreError> {
    let mut file = File::open(path).map_err(|e| VnCoreError::Failure(format!("open VNC1: {e}")))?;
    let stream_len = file
        .metadata()
        .map_err(|e| VnCoreError::Failure(format!("stat VNC1: {e}")))?
        .len();
    file.seek(SeekFrom::Start(0))
        .map_err(|e| VnCoreError::Failure(format!("seek VNC1: {e}")))?;
    let mut out = Zeroizing::new(Vec::new());
    decrypt_vnc1_stream(cipher, &mut file, stream_len, &mut *out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicI64, Ordering};

    use super::*;

    struct FakeClock(AtomicI64);
    impl Clock for FakeClock {
        fn monotonic_ms(&self) -> u64 {
            0
        }
        fn utc_ticks(&self) -> i64 {
            self.0.load(Ordering::Relaxed)
        }
    }

    struct FakeProtector;
    impl SecretProtector for FakeProtector {
        fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
            Ok(plaintext.iter().map(|b| b ^ 0x5A).collect())
        }
        fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
            Ok(ciphertext.iter().map(|b| b ^ 0x5A).collect())
        }
    }

    #[test]
    fn passcode_digit_validation() {
        let mut digits = [0u8; 6];
        assert!(try_copy_passcode_digits("246810", &mut digits));
        assert_eq!(&digits, b"246810");
        assert!(!try_copy_passcode_digits("12345a", &mut digits));
        assert_eq!(digits, [0u8; 6]);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn vault_lifecycle_seal_and_backoff() {
        let mut nonce = [0u8; 8];
        fill_random(&mut nonce).unwrap();
        let root = std::env::temp_dir().join(format!(
            "vnotch-vault-test-{}",
            super::super::blob::hex_8(nonce)
        ));
        fs::create_dir_all(&root).unwrap();
        let clock = Arc::new(FakeClock(AtomicI64::new(1_000_000_000_000)));
        let mut vault =
            ClipboardVault::with_iterations(&root, clock.clone(), Arc::new(FakeProtector), 100);
        assert!(!vault.is_configured());
        assert!(!vault.unlock("246810", false).succeeded());
        assert!(vault.unlock("246810", true).succeeded());
        assert!(vault.is_configured() && vault.is_unlocked());
        let sealed = vault.seal(b"secret payload").unwrap();
        assert_eq!(vault.open(&sealed).unwrap().as_slice(), b"secret payload");
        let mut tampered = sealed;
        *tampered.last_mut().unwrap() ^= 1;
        assert!(vault.open(&tampered).is_err());
        vault.lock();
        assert!(!vault.is_unlocked());
        let bad = vault.unlock("111111", false);
        assert_eq!(bad.status, ClipboardUnlockStatus::InvalidPin);
        assert_eq!(bad.retry_after_utc.0, 1_000_000_000_000 + TICKS_PER_SECOND);
        assert_eq!(
            vault.unlock("246810", false).status,
            ClipboardUnlockStatus::RateLimited
        );
        clock.0.fetch_add(2 * TICKS_PER_SECOND, Ordering::Relaxed);
        assert!(vault.unlock("246810", false).succeeded());
        assert!(vault.reset().is_ok());
        assert!(!vault.is_configured());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn reset_reports_key_removal_failure() {
        let root =
            std::env::temp_dir().join(format!("vnotch-vault-reset-error-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("personal-key.json")).unwrap();
        let clock = Arc::new(FakeClock(AtomicI64::new(1_000_000_000_000)));
        let mut vault = ClipboardVault::with_iterations(&root, clock, Arc::new(FakeProtector), 100);

        assert!(vault.reset().is_err());
        assert!(root.join("personal-key.json").is_dir());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn concurrent_stale_epoch_unlock_keeps_vault_unlocked() {
        let mut nonce = [0u8; 8];
        fill_random(&mut nonce).unwrap();
        let root = std::env::temp_dir().join(format!(
            "vnotch-vault-conc-{}",
            super::super::blob::hex_8(nonce)
        ));
        fs::create_dir_all(&root).unwrap();
        let clock = Arc::new(FakeClock(AtomicI64::new(1_000_000_000_000)));
        let mut vault = ClipboardVault::with_iterations(&root, clock, Arc::new(FakeProtector), 100);
        assert!(vault.unlock("246810", true).succeeded());
        vault.lock();
        let snap1 = vault.snapshot_unlock_inputs();
        let snap2 = vault.snapshot_unlock_inputs();
        let snap_bad = vault.snapshot_unlock_inputs();
        let p1 = ClipboardVault::derive_unlock_off_lock(&snap1, "246810", false).unwrap();
        let p2 = ClipboardVault::derive_unlock_off_lock(&snap2, "246810", false).unwrap();
        let p_bad = ClipboardVault::derive_unlock_off_lock(&snap_bad, "111111", false).unwrap();
        assert!(vault.commit_prepared_unlock(p1).succeeded());
        assert!(vault.commit_prepared_unlock(p2).succeeded() && vault.is_unlocked());
        let wrong = vault.commit_prepared_unlock(p_bad);
        assert_eq!(wrong.status, ClipboardUnlockStatus::InvalidPin);
        assert!(vault.is_unlocked());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn malformed_pin_skips_lockout_on_both_unlock_paths() {
        let mut nonce = [0u8; 8];
        fill_random(&mut nonce).unwrap();
        let root = std::env::temp_dir().join(format!(
            "vnotch-vault-pin-{}",
            super::super::blob::hex_8(nonce)
        ));
        fs::create_dir_all(&root).unwrap();
        let clock = Arc::new(FakeClock(AtomicI64::new(1_000_000_000_000)));
        let mut vault = ClipboardVault::with_iterations(&root, clock, Arc::new(FakeProtector), 100);
        assert!(vault.unlock("246810", true).succeeded());
        vault.lock();

        assert_eq!(
            vault.unlock("bad", false).status,
            ClipboardUnlockStatus::InvalidPin
        );
        let snap = vault.snapshot_unlock_inputs();
        let prep = ClipboardVault::derive_unlock_off_lock(&snap, "bad!", false).unwrap();
        assert_eq!(
            vault.commit_prepared_unlock(prep).status,
            ClipboardUnlockStatus::InvalidPin
        );
        assert!(vault.unlock("246810", false).succeeded());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn chunked_spool_streams_multi_megabyte_files() {
        let mut nonce = [0u8; 8];
        fill_random(&mut nonce).unwrap();
        let root = std::env::temp_dir().join(format!(
            "vnotch-vault-stream-{}",
            super::super::blob::hex_8(nonce)
        ));
        fs::create_dir_all(&root).unwrap();
        let clock = Arc::new(FakeClock(AtomicI64::new(1_000_000_000_000)));
        let mut vault = ClipboardVault::with_iterations(&root, clock, Arc::new(FakeProtector), 100);
        assert!(vault.unlock("246810", true).succeeded());

        let payload_len = 2 * VAULT_CHUNK_SIZE + 4321;
        let dest = root.join("multi.enc");
        vault
            .write_encrypted_file(&dest, |w| {
                let block = vec![0x5Cu8; 65_536];
                let mut rem = payload_len;
                while rem > 0 {
                    let n = rem.min(block.len());
                    w.write_all(&block[..n])
                        .map_err(|e| VnCoreError::Failure(e.to_string()))?;
                    rem -= n;
                }
                Ok(payload_len as u64)
            })
            .unwrap();
        let mut reader = vault.open_attachment_read(&dest).unwrap();
        let mut roundtrip = Vec::new();
        std::io::Read::read_to_end(&mut reader, &mut roundtrip).unwrap();
        assert_eq!(roundtrip.len(), payload_len);
        assert!(roundtrip.iter().all(|&b| b == 0x5C));
        let _ = fs::remove_dir_all(&root);
    }

    fn temp_vault_root(tag: &str) -> PathBuf {
        let mut nonce = [0u8; 8];
        fill_random(&mut nonce).unwrap();
        let root = std::env::temp_dir().join(format!(
            "vnotch-vault-{tag}-{}",
            super::super::blob::hex_8(nonce)
        ));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn pin_lockout_persists_across_vault_restart() {
        let root = temp_vault_root("lockout");
        let clock = Arc::new(FakeClock(AtomicI64::new(1_000_000_000_000)));
        let protector: Arc<dyn SecretProtector> = Arc::new(FakeProtector);

        let mut v1 = ClipboardVault::with_iterations(&root, clock.clone(), protector.clone(), 100);
        assert!(v1.unlock("246810", true).succeeded());
        v1.lock();
        assert_eq!(
            v1.unlock("111111", false).status,
            ClipboardUnlockStatus::InvalidPin
        );
        clock.0.fetch_add(2 * TICKS_PER_SECOND, Ordering::Relaxed);
        let second_bad = v1.unlock("111111", false);
        assert_eq!(second_bad.status, ClipboardUnlockStatus::InvalidPin);
        assert_eq!(
            second_bad.retry_after_utc.0,
            clock.utc_ticks() + 2 * TICKS_PER_SECOND
        );
        drop(v1);

        let mut v2 = ClipboardVault::with_iterations(&root, clock.clone(), protector, 100);
        assert_eq!(
            v2.unlock("246810", false).status,
            ClipboardUnlockStatus::RateLimited
        );
        clock.0.fetch_add(3 * TICKS_PER_SECOND, Ordering::Relaxed);
        let third_bad = v2.unlock("111111", false);
        assert_eq!(third_bad.status, ClipboardUnlockStatus::InvalidPin);
        assert_eq!(
            third_bad.retry_after_utc.0,
            clock.utc_ticks() + 4 * TICKS_PER_SECOND
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn pin_lockout_clears_after_unlock_and_legacy_config_loads() {
        let root = temp_vault_root("lockout-clear");
        let clock = Arc::new(FakeClock(AtomicI64::new(1_000_000_000_000)));
        let protector: Arc<dyn SecretProtector> = Arc::new(FakeProtector);

        let mut v1 = ClipboardVault::with_iterations(&root, clock.clone(), protector.clone(), 100);
        assert!(v1.unlock("246810", true).succeeded());
        v1.lock();
        assert_eq!(
            v1.unlock("111111", false).status,
            ClipboardUnlockStatus::InvalidPin
        );
        clock.0.fetch_add(2 * TICKS_PER_SECOND, Ordering::Relaxed);
        assert!(v1.unlock("246810", false).succeeded());
        drop(v1);

        let mut v2 = ClipboardVault::with_iterations(&root, clock, protector, 100);
        assert!(v2.unlock("246810", false).succeeded());
        let raw = fs::read_to_string(root.join("personal-key.json")).unwrap();
        assert!(!raw.contains("Lockout"));
        let _ = fs::remove_dir_all(&root);
    }
}
