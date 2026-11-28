//! Personal vault (`personal-key.json`, PBKDF2-HMAC-SHA256 600k, DPAPI pepper, rate limit, VNC1).

use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aes_gcm::{Aes256Gcm, KeyInit};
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
    Vnc1FileReader, create_temp_file_near, decrypt_vnc1_stream, fill_random, open_vault_bytes,
    seal_vault_bytes, write_vnc1_stream,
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
        Self {
            config_path: root.join("personal-key.json"),
            clock,
            protector,
            iterations: iterations.max(1),
            state: VaultState::Locked {
                failed_attempts: 0,
                retry_after_utc_ticks: 0,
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

    /// Attempts to unlock (or create when `create_if_missing == true`) the vault with a 6-digit PIN.
    pub fn unlock(&mut self, pin: &str, create_if_missing: bool) -> ClipboardUnlockResult {
        let now_ticks = self.clock.utc_ticks();
        if let VaultState::Locked {
            retry_after_utc_ticks,
            ..
        } = self.state
            && now_ticks < retry_after_utc_ticks
        {
            return ClipboardUnlockResult {
                status: ClipboardUnlockStatus::RateLimited,
                retry_after_utc: UtcTicks(retry_after_utc_ticks),
            };
        }

        let mut digits = Zeroizing::new([0u8; PASSCODE_LENGTH]);
        if !try_copy_passcode_digits(pin, &mut *digits) {
            return ClipboardUnlockResult {
                status: ClipboardUnlockStatus::InvalidPin,
                retry_after_utc: UtcTicks(0),
            };
        }
        if !self.is_configured() && !create_if_missing {
            return ClipboardUnlockResult {
                status: ClipboardUnlockStatus::InvalidPin,
                retry_after_utc: UtcTicks(0),
            };
        }
        match self.unlock_with_digits(&*digits) {
            Ok(key) => self.publish_unlocked(key),
            Err(()) => self.record_failed_attempt(now_ticks),
        }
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
    pub fn reset(&mut self) {
        self.lock();
        let _ = fs::remove_file(&self.config_path);
        self.state = VaultState::Locked {
            failed_attempts: 0,
            retry_after_utc_ticks: 0,
            epoch: self.epoch().wrapping_add(1),
        };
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

    /// Decrypts a sealed `image.png.enc` file into memory (`Zeroizing<Vec<u8>>`).
    ///
    /// # Errors
    /// Returns [`VnCoreError`] if locked, I/O fails, or authentication fails.
    pub fn read_sealed_image(&self, path: &Path) -> Result<Zeroizing<Vec<u8>>, VnCoreError> {
        let cipher = self.cipher()?;
        let sealed =
            fs::read(path).map_err(|e| VnCoreError::Failure(format!("read sealed image: {e}")))?;
        open_vault_bytes(cipher, &sealed)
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
    let plain_len = spool_plaintext_to_vnc1(spool_path, spool_cipher, write_fn)?;
    let mut reader = Vnc1FileReader::open(spool_path, spool_cipher.clone())?;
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

fn spool_plaintext_to_vnc1<F>(
    spool_path: &Path,
    spool_cipher: &Aes256Gcm,
    write_fn: F,
) -> Result<u64, VnCoreError>
where
    F: FnOnce(&mut dyn Write) -> Result<u64, VnCoreError>,
{
    let mut spool_file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(spool_path)
        .map_err(|e| VnCoreError::Failure(format!("create spool: {e}")))?;
    let mut buf = Zeroizing::new(Vec::new());
    let written = write_fn(&mut *buf)?;
    let expected_len = if written > 0 {
        written
    } else {
        buf.len() as u64
    };
    write_vnc1_stream(
        spool_cipher,
        &mut io::Cursor::new(&*buf),
        expected_len,
        &mut spool_file,
    )?;
    spool_file
        .sync_data()
        .map_err(|e| VnCoreError::Failure(format!("sync spool: {e}")))?;
    Ok(expected_len)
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
        vault.reset();
        assert!(!vault.is_configured());
        let _ = fs::remove_dir_all(&root);
    }
}
