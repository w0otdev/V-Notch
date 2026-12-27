//! `VNCLOG1` 4 KiB page-aligned dual-commit AEAD record log (`ClipboardRecordLog.cpp` parity).

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use aes_gcm::aead::inout::InOutBuf;
use aes_gcm::{AeadInOut, Aes256Gcm, KeyInit, Nonce, Tag};
use parking_lot::RwLock;
use zeroize::{Zeroize, Zeroizing};

use crate::error::VnCoreError;
use crate::seam::{FileReplacer, SecretProtector};

use super::blob::{create_temp_file_near, fill_random, hex_8};

/// Page alignment (`4096` bytes).
pub const RECORD_PAGE_SIZE: usize = 4096;
/// Header size (`3 * 4096 = 12288` bytes: page 0 header, pages 1–2 alternating commit slots).
pub const RECORD_HEADER_SIZE: usize = 3 * RECORD_PAGE_SIZE;
/// Maximum payload bytes per record (`256 MiB`).
pub const RECORD_MAX_PAYLOAD: usize = 256 * 1024 * 1024;
const MAX_LOG_SIZE: u64 = (RECORD_MAX_PAYLOAD as u64) * 4 + (RECORD_HEADER_SIZE as u64);
const MAGIC: [u8; 8] = *b"VNCLOG1\0";
const RECORD_MAGIC: u32 = 0x3152_4E56;
const HISTORY_KEY_ENTROPY: &[u8] = b"VNotch.History.1";
const RECORD_HEADER_BYTES: usize = 48;
const COMMIT_BYTES: usize = 32;
const COMPACT_MIN_SIZE: u64 = 256 * 1024;

/// Outcome of reading a `VNCLOG1` record (`entry.json` / `content.json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordReadStatus {
    /// Record not found on disk (legacy status `2`).
    NotFound,
    /// Unmigrated legacy plaintext JSON found (legacy status `1` when `migrate_legacy == false`).
    LegacyPlaintext,
    /// Authenticated plaintext bytes returned.
    Authenticated(Vec<u8>),
}

/// Persistent `VNCLOG1` record log context caching the expanded `Aes256Gcm` schedule and scratch.
pub struct RecordLog {
    root: PathBuf,
    abs_root: Option<PathBuf>,
    protector: Arc<dyn SecretProtector>,
    replacer: Option<Arc<dyn FileReplacer>>,
    cipher: RwLock<Option<Aes256Gcm>>,
    encrypted_seen: bool,
    scratch: Zeroizing<Vec<u8>>,
}

impl RecordLog {
    /// Creates a new [`RecordLog`] rooted at `root`.
    #[must_use]
    pub fn new(
        root: PathBuf,
        protector: Arc<dyn SecretProtector>,
        replacer: Option<Arc<dyn FileReplacer>>,
    ) -> Self {
        let abs_root = normalize_lexical_path(&root).ok();
        Self {
            root,
            abs_root,
            protector,
            replacer,
            cipher: RwLock::new(None),
            encrypted_seen: false,
            scratch: Zeroizing::new(Vec::with_capacity(8192)),
        }
    }

    /// Returns the canonical root directory path.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Validates that `path` resolves strictly inside `root`.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] if `path` escapes `root` or is invalid.
    pub fn validate_child_path(&self, path: &Path) -> Result<PathBuf, VnCoreError> {
        let owned_root;
        let abs_root = if let Some(ref cached) = self.abs_root {
            cached
        } else {
            owned_root = normalize_lexical_path(&self.root)?;
            &owned_root
        };
        let abs_target = if path.is_absolute() {
            normalize_lexical_path(path)?
        } else {
            normalize_lexical_path(&abs_root.join(path))?
        };
        let root_str = abs_root.to_string_lossy();
        let target_str = abs_target.to_string_lossy();
        let root_bytes = root_str.as_bytes();
        let target_bytes = target_str.as_bytes();
        if target_bytes.len() <= root_bytes.len()
            || !target_bytes[..root_bytes.len()].eq_ignore_ascii_case(root_bytes)
        {
            return Err(VnCoreError::InvalidArg("record path escapes store root"));
        }
        let next = target_bytes[root_bytes.len()];
        if !root_str.ends_with(['\\', '/']) && next != b'\\' && next != b'/' {
            return Err(VnCoreError::InvalidArg("record path escapes store root"));
        }
        Ok(abs_target)
    }

    /// Preloads `.history-key.dpapi` if present so concurrent `read_shared` calls avoid DPAPI unprotect.
    pub fn warm_cipher_if_present(&mut self) {
        if self.cipher.get_mut().is_none() && self.root.join(".history-key.dpapi").exists() {
            let _ = self.ensure_cipher(false);
        }
    }

    /// Reads and authenticates a record using `&self` so callers can run under a shared read lock.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on path violation, missing key, corrupt log, or auth failure.
    pub fn read_shared(&self, path: &Path) -> Result<RecordReadStatus, VnCoreError> {
        let full = self.validate_child_path(path)?;
        let mut file = match OpenOptions::new().read(true).open(&full) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(RecordReadStatus::NotFound),
            Err(e) => return Err(VnCoreError::Failure(format!("open record: {e}"))),
        };
        let size = file
            .metadata()
            .map_err(|e| VnCoreError::Failure(format!("stat record: {e}")))
            .map(|m| m.len())?;
        if size == 0 {
            return Err(VnCoreError::Failure("record file is empty".to_owned()));
        }
        let prefix_len = usize::try_from(size.min(RECORD_HEADER_SIZE as u64)).unwrap_or(0);
        let mut scratch = Zeroizing::new(vec![0u8; RECORD_HEADER_SIZE]);
        file.read_exact(&mut scratch[..prefix_len])
            .map_err(|e| VnCoreError::Failure(format!("read record header: {e}")))?;
        if is_legacy_bytes(&scratch[..prefix_len])? {
            return Ok(RecordReadStatus::LegacyPlaintext);
        }
        self.read_encrypted_shared(&mut file, &mut scratch, (prefix_len, size))
    }

    fn read_encrypted_shared(
        &self,
        file: &mut File,
        scratch: &mut Zeroizing<Vec<u8>>,
        prefix_and_size: (usize, u64),
    ) -> Result<RecordReadStatus, VnCoreError> {
        let (prefix_len, size) = prefix_and_size;
        let header = parse_header(&scratch[..prefix_len], size)?;
        let candidates = ordered_commits(&header, size)?;
        if let Some(cipher) = self.cipher.read().as_ref() {
            return read_first_valid_commit(file, scratch, cipher, (&header, candidates));
        }
        let mut guard = self.cipher.write();
        let cipher = if let Some(c) = guard.as_ref() {
            c
        } else {
            let secret =
                self.load_or_create_key_bytes(&self.root.join(".history-key.dpapi"), false)?;
            let c = Aes256Gcm::new_from_slice(&*secret)
                .map_err(|_| VnCoreError::Failure("invalid AES-256 history key".to_owned()))?;
            guard.insert(c)
        };
        read_first_valid_commit(file, scratch, cipher, (&header, candidates))
    }

    /// Reads and authenticates a record into `out_plain` (reusing caller buffer).
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on path violation, missing key, corrupt log, or auth failure.
    pub fn read(
        &mut self,
        path: &Path,
        migrate_legacy: bool,
    ) -> Result<RecordReadStatus, VnCoreError> {
        let full = self.validate_child_path(path)?;
        let mut file = match OpenOptions::new().read(true).open(&full) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(RecordReadStatus::NotFound),
            Err(e) => return Err(VnCoreError::Failure(format!("open record: {e}"))),
        };
        let size = file
            .metadata()
            .map_err(|e| VnCoreError::Failure(format!("stat record: {e}")))?
            .len();
        if size == 0 {
            return Err(VnCoreError::Failure("record file is empty".to_owned()));
        }
        let prefix_len = usize::try_from(size.min(RECORD_HEADER_SIZE as u64)).unwrap_or(0);
        if self.scratch.len() < RECORD_HEADER_SIZE {
            self.scratch.resize(RECORD_HEADER_SIZE, 0);
        }
        file.read_exact(&mut self.scratch[..prefix_len])
            .map_err(|e| VnCoreError::Failure(format!("read record header: {e}")))?;

        if is_legacy_bytes(&self.scratch[..prefix_len])? {
            return if migrate_legacy {
                self.read_legacy_record(file, &full, size)
            } else {
                Ok(RecordReadStatus::LegacyPlaintext)
            };
        }
        self.read_encrypted_record(file, (prefix_len, size))
    }

    fn read_legacy_record(
        &mut self,
        mut file: File,
        full: &Path,
        size: u64,
    ) -> Result<RecordReadStatus, VnCoreError> {
        let payload_len = usize::try_from(size)
            .map_err(|_| VnCoreError::LimitExceeded("legacy record too large"))?;
        if payload_len > RECORD_MAX_PAYLOAD {
            return Err(VnCoreError::LimitExceeded("legacy record exceeds max"));
        }
        let mut legacy = Zeroizing::new(vec![0u8; payload_len]);
        file.seek(SeekFrom::Start(0))
            .and_then(|_| file.read_exact(&mut legacy))
            .map_err(|e| VnCoreError::Failure(format!("read legacy record: {e}")))?;
        drop(file);
        self.ensure_cipher(true)?;
        self.replace_file(full, &legacy)?;
        Ok(RecordReadStatus::Authenticated(legacy.to_vec()))
    }

    fn read_encrypted_record(
        &mut self,
        mut file: File,
        prefix_and_size: (usize, u64),
    ) -> Result<RecordReadStatus, VnCoreError> {
        let (prefix_len, size) = prefix_and_size;
        self.encrypted_seen = true;
        let header = parse_header(&self.scratch[..prefix_len], size)?;
        let candidates = ordered_commits(&header, size)?;
        self.ensure_cipher(false)?;
        let cipher = self
            .cipher
            .get_mut()
            .as_ref()
            .ok_or_else(|| VnCoreError::Failure("cipher uninitialized".to_owned()))?;
        read_first_valid_commit(&mut file, &mut self.scratch, cipher, (&header, candidates))
    }

    /// Appends or replaces an encrypted `VNCLOG1` record with `plain`.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on invalid size, key error, or I/O failure.
    pub fn append(&mut self, path: &Path, plain: &[u8]) -> Result<(), VnCoreError> {
        if plain.is_empty() || plain.len() > RECORD_MAX_PAYLOAD {
            return Err(VnCoreError::InvalidArg("record payload length invalid"));
        }
        let full = self.validate_child_path(path)?;
        let open_res = OpenOptions::new().read(true).write(true).open(&full);
        let mut file = match open_res {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.ensure_cipher(true)?;
                return self.replace_file(&full, plain);
            }
            Err(e) => return Err(VnCoreError::Failure(format!("open record for append: {e}"))),
        };
        let size = file
            .metadata()
            .map_err(|e| VnCoreError::Failure(format!("stat record: {e}")))?
            .len();
        if size == 0 || size > MAX_LOG_SIZE {
            return Err(VnCoreError::Failure("invalid record file size".to_owned()));
        }
        let read_len = usize::try_from(size.min(RECORD_HEADER_SIZE as u64)).unwrap_or(0);
        if self.scratch.len() < RECORD_HEADER_SIZE {
            self.scratch.resize(RECORD_HEADER_SIZE, 0);
        }
        file.read_exact(&mut self.scratch[..read_len])
            .map_err(|e| VnCoreError::Failure(format!("read record prefix: {e}")))?;
        let prefix_len = read_len.min(64);
        if is_legacy_bytes(&self.scratch[..prefix_len])? {
            drop(file);
            self.ensure_cipher(true)?;
            return self.replace_file(&full, plain);
        }

        self.append_existing_encrypted(file, (&full, size), plain)
    }

    fn append_existing_encrypted(
        &mut self,
        mut file: File,
        path_and_size: (&Path, u64),
        plain: &[u8],
    ) -> Result<(), VnCoreError> {
        let (full, size) = path_and_size;
        self.encrypted_seen = true;
        self.ensure_cipher(false)?;
        if size < RECORD_HEADER_SIZE as u64 {
            return Err(VnCoreError::Failure(
                "corrupt VNCLOG1 header size".to_owned(),
            ));
        }
        let header = parse_header(&self.scratch[..RECORD_HEADER_SIZE], size)?;
        let commit = latest_commit(&header, size)?;
        self.verify_existing_commit(&mut file, &header, &commit)?;

        let compact_limit =
            COMPACT_MIN_SIZE.max((plain.len() as u64) * 4 + (RECORD_HEADER_SIZE as u64));
        if size > compact_limit {
            drop(file);
            return self.replace_file(full, plain);
        }
        self.append_commit_to_file(&mut file, (&header, &commit), plain)
    }

    /// Migrates a legacy plaintext JSON record to `VNCLOG1` in place if needed.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on corrupt non-JSON data or I/O failure.
    pub fn migrate(&mut self, path: &Path) -> Result<(), VnCoreError> {
        let full = self.validate_child_path(path)?;
        let mut file = OpenOptions::new()
            .read(true)
            .open(&full)
            .map_err(|e| VnCoreError::Failure(format!("open migrate record: {e}")))?;
        let size = file
            .metadata()
            .map_err(|e| VnCoreError::Failure(format!("stat migrate record: {e}")))?
            .len();
        if size == 0 || size > RECORD_MAX_PAYLOAD as u64 {
            return Err(VnCoreError::Failure("invalid migrate file size".to_owned()));
        }
        let prefix_len = usize::try_from(size.min(64)).unwrap_or(0);
        let mut prefix = [0u8; 64];
        file.read_exact(&mut prefix[..prefix_len])
            .map_err(|e| VnCoreError::Failure(format!("read migrate prefix: {e}")))?;
        if !is_legacy_bytes(&prefix[..prefix_len])? {
            self.encrypted_seen = true;
            return Ok(());
        }
        let len = usize::try_from(size)
            .map_err(|_| VnCoreError::LimitExceeded("migrate payload too large"))?;
        let mut plain = Zeroizing::new(vec![0u8; len]);
        file.seek(SeekFrom::Start(0))
            .and_then(|_| file.read_exact(&mut plain))
            .map_err(|e| VnCoreError::Failure(format!("read legacy payload: {e}")))?;
        drop(file);
        self.ensure_cipher(true)?;
        self.replace_file(&full, &plain)
    }

    fn verify_existing_commit(
        &mut self,
        file: &mut File,
        header: &Header,
        commit: &Commit,
    ) -> Result<(), VnCoreError> {
        let commit_size = usize::try_from(commit.size)
            .map_err(|_| VnCoreError::LimitExceeded("commit size overflow"))?;
        if commit_size <= RECORD_HEADER_BYTES
            || commit_size - RECORD_HEADER_BYTES > RECORD_MAX_PAYLOAD
        {
            return Err(VnCoreError::Failure(
                "invalid commit payload size".to_owned(),
            ));
        }
        if self.scratch.len() < commit_size {
            self.scratch.resize(commit_size, 0);
        }
        file.seek(SeekFrom::Start(commit.offset))
            .and_then(|_| file.read_exact(&mut self.scratch[..commit_size]))
            .map_err(|e| VnCoreError::Failure(format!("read existing commit: {e}")))?;
        let cipher = self
            .cipher
            .get_mut()
            .as_ref()
            .ok_or_else(|| VnCoreError::Failure("cipher uninitialized".to_owned()))?;
        let res = decrypt_record_slice(cipher, header, commit, &mut self.scratch[..commit_size]);
        self.maybe_shrink_scratch();
        let _ = res?;
        Ok(())
    }

    fn maybe_shrink_scratch(&mut self) {
        if self.scratch.capacity() > 65_536 {
            self.scratch.zeroize();
            self.scratch.clear();
            self.scratch.shrink_to(65_536);
        }
    }

    fn replace_file(&mut self, full: &Path, plain: &[u8]) -> Result<(), VnCoreError> {
        let mut writer = create_temp_file_near(full)?;
        let res = (|| -> Result<(), VnCoreError> {
            let mut file_id = [0u8; 16];
            fill_random(&mut file_id)?;
            let header = Header {
                file_id,
                commits: [Commit::default(), Commit::default()],
            };
            self.append_commit_to_file(writer.file_mut()?, (&header, &Commit::default()), plain)?;
            Ok(())
        })();
        if let Err(err) = res {
            writer.cleanup();
            return Err(err);
        }
        if let Some(replacer) = &self.replacer {
            let mut nonce = [0u8; 8];
            fill_random(&mut nonce)?;
            let file_name = full.file_name().and_then(|n| n.to_str()).unwrap_or("tmp");
            let temp_name = full.with_file_name(format!("{file_name}.{}.rep", hex_8(nonce)));
            writer.commit(&temp_name)?;
            let r = replacer.replace_file(&temp_name.to_string_lossy(), &full.to_string_lossy());
            if r.is_err() {
                let _ = fs::remove_file(&temp_name);
            }
            r
        } else {
            writer.commit(full)
        }
    }

    fn append_commit_to_file(
        &mut self,
        file: &mut File,
        meta: (&Header, &Commit),
        plain: &[u8],
    ) -> Result<(), VnCoreError> {
        let (header, previous) = meta;
        if previous.generation == u64::MAX {
            return Err(VnCoreError::LimitExceeded("record generation exhausted"));
        }
        let page_mask = (RECORD_PAGE_SIZE as u64) - 1;
        let offset = if previous.generation == 0 {
            RECORD_HEADER_SIZE as u64
        } else {
            (previous.offset + u64::from(previous.size) + page_mask) & !page_mask
        };
        let total_rec_len = RECORD_HEADER_BYTES + plain.len();
        let end = offset + (total_rec_len as u64);
        let padded_size = (end + page_mask) & !page_mask;
        if padded_size > MAX_LOG_SIZE {
            return Err(VnCoreError::LimitExceeded("VNCLOG1 max size exceeded"));
        }
        let next_gen = previous.generation + 1;
        self.encrypt_record_into_scratch(header, next_gen, plain)?;
        if previous.generation == 0 {
            write_initial_header_pages(file, &header.file_id)?;
        }
        let res = write_record_and_commit(
            file,
            &mut self.scratch[..total_rec_len],
            &CommitWriteSpec {
                offset,
                end,
                padded_size,
                next_gen,
            },
        );
        self.maybe_shrink_scratch();
        res
    }

    fn encrypt_record_into_scratch(
        &mut self,
        header: &Header,
        next_gen: u64,
        plain: &[u8],
    ) -> Result<(), VnCoreError> {
        let total_rec_len = RECORD_HEADER_BYTES + plain.len();
        let plain_len_u32 = u32::try_from(plain.len())
            .map_err(|_| VnCoreError::LimitExceeded("record payload exceeds u32"))?;
        let mut nonce_bytes = [0u8; 12];
        fill_random(&mut nonce_bytes)?;
        if self.scratch.len() < total_rec_len {
            self.scratch.resize(total_rec_len, 0);
        }
        self.scratch[RECORD_HEADER_BYTES..total_rec_len].copy_from_slice(plain);
        let aad = build_record_aad(&header.file_id, RECORD_MAGIC, plain_len_u32, next_gen);
        let cipher = self
            .cipher
            .get_mut()
            .as_ref()
            .ok_or_else(|| VnCoreError::Failure("cipher uninitialized".to_owned()))?;
        let nonce = Nonce::try_from(nonce_bytes.as_slice())
            .map_err(|_| VnCoreError::Failure("invalid nonce".to_owned()))?;
        let tag = cipher
            .encrypt_inout_detached(
                &nonce,
                &aad,
                InOutBuf::from(&mut self.scratch[RECORD_HEADER_BYTES..total_rec_len]),
            )
            .map_err(|_| VnCoreError::Failure("VNCLOG1 encrypt failed".to_owned()))?;
        encode_record_header(
            &mut self.scratch[..RECORD_HEADER_BYTES],
            &RecordHeaderFields {
                length: plain_len_u32,
                generation: next_gen,
                nonce: &nonce_bytes,
                tag: &tag,
            },
        );
        Ok(())
    }

    fn ensure_cipher(&mut self, allow_create: bool) -> Result<(), VnCoreError> {
        if self.cipher.get_mut().is_some() {
            return Ok(());
        }
        let key_path = self.root.join(".history-key.dpapi");
        let secret = self.load_or_create_key_bytes(&key_path, allow_create)?;
        let cipher = Aes256Gcm::new_from_slice(&*secret)
            .map_err(|_| VnCoreError::Failure("invalid AES-256 history key".to_owned()))?;
        *self.cipher.get_mut() = Some(cipher);
        Ok(())
    }

    fn load_or_create_key_bytes(
        &self,
        key_path: &Path,
        allow_create: bool,
    ) -> Result<Zeroizing<[u8; 32]>, VnCoreError> {
        if key_path.exists() {
            let bytes = fs::read(key_path)
                .map_err(|e| VnCoreError::Failure(format!("read history key: {e}")))?;
            if !bytes.is_empty() {
                return self.unprotect_history_key(&bytes);
            }
            if !allow_create || self.encrypted_seen || self.has_encrypted_records() {
                return Err(VnCoreError::Failure("empty history key".to_owned()));
            }
            let _ = fs::remove_file(key_path);
        }
        if !allow_create || self.encrypted_seen || self.has_encrypted_records() {
            return Err(VnCoreError::Failure("missing history key".to_owned()));
        }
        self.create_history_key_file(key_path)
    }

    fn unprotect_history_key(&self, bytes: &[u8]) -> Result<Zeroizing<[u8; 32]>, VnCoreError> {
        let plain = Zeroizing::new(
            self.protector
                .unprotect_with_entropy(bytes, Some(HISTORY_KEY_ENTROPY))?,
        );
        if plain.len() != 32 {
            return Err(VnCoreError::Unauthorized("invalid history key length"));
        }
        let mut out = Zeroizing::new([0u8; 32]);
        out.copy_from_slice(&plain);
        Ok(out)
    }

    fn create_history_key_file(&self, key_path: &Path) -> Result<Zeroizing<[u8; 32]>, VnCoreError> {
        fs::create_dir_all(&self.root)
            .map_err(|e| VnCoreError::Failure(format!("create history dir: {e}")))?;
        let mut created = Zeroizing::new([0u8; 32]);
        fill_random(&mut *created)?;
        let protected = self
            .protector
            .protect_with_entropy(&*created, Some(HISTORY_KEY_ENTROPY))?;
        let mut writer = create_temp_file_near(key_path)?;
        let write_res = (|| -> Result<(), VnCoreError> {
            let file = writer.file_mut()?;
            file.write_all(&protected)
                .map_err(|e| VnCoreError::Failure(format!("write history key: {e}")))?;
            file.sync_data()
                .map_err(|e| VnCoreError::Failure(format!("write history key: {e}")))?;
            Ok(())
        })();
        if let Err(err) = write_res {
            writer.cleanup();
            return Err(err);
        }
        writer.commit(key_path)?;
        Ok(created)
    }

    fn has_encrypted_records(&self) -> bool {
        for sub in ["items", "staging"] {
            let dir = self.root.join(sub);
            if dir_has_vnclog(&dir) {
                return true;
            }
        }
        false
    }
}

fn dir_has_vnclog(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if dir_has_vnclog(&path) {
                return true;
            }
            continue;
        }
        let name = entry.file_name();
        if (name == "entry.json" || name == "content.json")
            && let Ok(mut f) = File::open(&path)
        {
            let mut magic = [0u8; 8];
            if f.read_exact(&mut magic).is_ok() && magic == MAGIC {
                return true;
            }
        }
    }
    false
}

#[derive(Debug, Clone, Copy, Default)]
struct Commit {
    generation: u64,
    offset: u64,
    size: u32,
    reserved: u32,
    checksum: u32,
    padding: u32,
}

impl Commit {
    fn from_bytes(b: &[u8]) -> Self {
        Self {
            generation: u64::from_le_bytes(b[0..8].try_into().unwrap_or([0; 8])),
            offset: u64::from_le_bytes(b[8..16].try_into().unwrap_or([0; 8])),
            size: u32::from_le_bytes(b[16..20].try_into().unwrap_or([0; 4])),
            reserved: u32::from_le_bytes(b[20..24].try_into().unwrap_or([0; 4])),
            checksum: u32::from_le_bytes(b[24..28].try_into().unwrap_or([0; 4])),
            padding: u32::from_le_bytes(b[28..32].try_into().unwrap_or([0; 4])),
        }
    }

    fn compute_checksum(raw_prefix_24: &[u8]) -> u32 {
        let mut hash = 2_166_136_261_u32;
        for &byte in &raw_prefix_24[..24] {
            hash = (hash ^ u32::from(byte)).wrapping_mul(16_777_619_u32);
        }
        hash
    }

    fn encode_with_checksum(&mut self) -> [u8; COMMIT_BYTES] {
        let mut out = [0u8; COMMIT_BYTES];
        out[0..8].copy_from_slice(&self.generation.to_le_bytes());
        out[8..16].copy_from_slice(&self.offset.to_le_bytes());
        out[16..20].copy_from_slice(&self.size.to_le_bytes());
        out[20..24].copy_from_slice(&self.reserved.to_le_bytes());
        self.checksum = Self::compute_checksum(&out);
        out[24..28].copy_from_slice(&self.checksum.to_le_bytes());
        out[28..32].copy_from_slice(&self.padding.to_le_bytes());
        out
    }
}

struct Header {
    file_id: [u8; 16],
    commits: [Commit; 2],
}

const fn commit_page_offset(slot: u64) -> u64 {
    (RECORD_PAGE_SIZE as u64) * (1 + slot)
}

fn is_legacy_bytes(bytes: &[u8]) -> Result<bool, VnCoreError> {
    if bytes.len() >= MAGIC.len() && bytes[..MAGIC.len()] == MAGIC {
        return Ok(false);
    }
    let start = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        3
    } else {
        0
    };
    let mut i = start;
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\r' | b'\n' | b'\t') {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'{' {
        Ok(true)
    } else {
        Err(VnCoreError::Failure(
            "corrupt clipboard record header".to_owned(),
        ))
    }
}

fn parse_header(pages: &[u8], file_size: u64) -> Result<Header, VnCoreError> {
    if pages.len() < RECORD_HEADER_SIZE
        || file_size < RECORD_HEADER_SIZE as u64
        || file_size > MAX_LOG_SIZE
    {
        return Err(VnCoreError::Failure("invalid VNCLOG1 file size".to_owned()));
    }
    if pages[..8] != MAGIC {
        return Err(VnCoreError::Failure("invalid VNCLOG1 magic".to_owned()));
    }
    let version = u32::from_le_bytes(pages[8..12].try_into().unwrap_or([0; 4]));
    let size = u32::from_le_bytes(pages[12..16].try_into().unwrap_or([0; 4]));
    if version != 1 || size as usize != RECORD_HEADER_SIZE {
        return Err(VnCoreError::Failure(
            "unsupported VNCLOG1 version".to_owned(),
        ));
    }
    let mut file_id = [0u8; 16];
    file_id.copy_from_slice(&pages[16..32]);
    let c0_off = RECORD_PAGE_SIZE;
    let c1_off = 2 * RECORD_PAGE_SIZE;
    let mut commits = [Commit::default(), Commit::default()];
    for (dst, off) in commits.iter_mut().zip([c0_off, c1_off]) {
        let slice = &pages[off..off + COMMIT_BYTES];
        let parsed = Commit::from_bytes(slice);
        if parsed.generation > 0 && parsed.checksum == Commit::compute_checksum(slice) {
            *dst = parsed;
        }
    }
    Ok(Header { file_id, commits })
}

fn is_valid_commit_bounds(c: &Commit, file_size: u64) -> bool {
    c.generation > 0
        && c.offset >= RECORD_HEADER_SIZE as u64
        && (c.size as usize) > RECORD_HEADER_BYTES
        && (c.size as usize) - RECORD_HEADER_BYTES <= RECORD_MAX_PAYLOAD
        && c.offset <= file_size
        && u64::from(c.size) <= file_size - c.offset
}

fn ordered_commits(header: &Header, file_size: u64) -> Result<[Option<Commit>; 2], VnCoreError> {
    let mut list = header.commits;
    if list[1].generation > list[0].generation {
        list.swap(0, 1);
    }
    let first = is_valid_commit_bounds(&list[0], file_size).then_some(list[0]);
    let second = is_valid_commit_bounds(&list[1], file_size).then_some(list[1]);
    if first.is_none() && second.is_none() {
        return Err(VnCoreError::Failure(
            "no valid VNCLOG1 commit slot".to_owned(),
        ));
    }
    Ok([first, second])
}

fn latest_commit(header: &Header, file_size: u64) -> Result<Commit, VnCoreError> {
    let [first, second] = ordered_commits(header, file_size)?;
    first
        .or(second)
        .ok_or_else(|| VnCoreError::Failure("no valid VNCLOG1 commit slot".to_owned()))
}

fn read_first_valid_commit(
    file: &mut File,
    scratch: &mut Zeroizing<Vec<u8>>,
    cipher: &Aes256Gcm,
    (header, candidates): (&Header, [Option<Commit>; 2]),
) -> Result<RecordReadStatus, VnCoreError> {
    let commit = candidates
        .into_iter()
        .flatten()
        .next()
        .ok_or_else(|| VnCoreError::Failure("no valid VNCLOG1 commit slot".to_owned()))?;
    let commit_size = commit.size as usize;
    if scratch.len() < commit_size {
        scratch.resize(commit_size, 0);
    }
    file.seek(SeekFrom::Start(commit.offset))
        .and_then(|_| file.read_exact(&mut scratch[..commit_size]))
        .map_err(|e| VnCoreError::Failure(format!("read record commit: {e}")))?;
    Ok(RecordReadStatus::Authenticated(decrypt_record_slice(
        cipher,
        header,
        &commit,
        &mut scratch[..commit_size],
    )?))
}

fn decrypt_record_slice(
    cipher: &Aes256Gcm,
    header: &Header,
    commit: &Commit,
    buf: &mut [u8],
) -> Result<Vec<u8>, VnCoreError> {
    let rec_magic = u32::from_le_bytes(buf[0..4].try_into().unwrap_or([0; 4]));
    let rec_len = u32::from_le_bytes(buf[4..8].try_into().unwrap_or([0; 4]));
    let rec_gen_val = u64::from_le_bytes(buf[8..16].try_into().unwrap_or([0; 8]));
    let payload_len = rec_len as usize;
    if rec_magic != RECORD_MAGIC
        || rec_gen_val != commit.generation
        || payload_len == 0
        || payload_len > RECORD_MAX_PAYLOAD
        || payload_len + RECORD_HEADER_BYTES != commit.size as usize
    {
        return Err(VnCoreError::Failure(
            "corrupt VNCLOG1 record header".to_owned(),
        ));
    }
    let mut nonce_bytes = [0u8; 12];
    let mut tag_bytes = [0u8; 16];
    nonce_bytes.copy_from_slice(&buf[16..28]);
    tag_bytes.copy_from_slice(&buf[28..44]);
    let aad = build_record_aad(&header.file_id, rec_magic, rec_len, rec_gen_val);
    let nonce = Nonce::try_from(nonce_bytes.as_slice())
        .map_err(|_| VnCoreError::Failure("invalid nonce".to_owned()))?;
    let tag = Tag::try_from(tag_bytes.as_slice())
        .map_err(|_| VnCoreError::Failure("invalid tag".to_owned()))?;
    let cipher_slice = &mut buf[RECORD_HEADER_BYTES..RECORD_HEADER_BYTES + payload_len];
    cipher
        .decrypt_inout_detached(&nonce, &aad, InOutBuf::from(&mut *cipher_slice), &tag)
        .map_err(|_| {
            cipher_slice.zeroize();
            VnCoreError::Unauthorized("VNCLOG1 record authentication failed")
        })?;
    let out = cipher_slice.to_vec();
    cipher_slice.zeroize();
    Ok(out)
}

fn build_record_aad(file_id: &[u8; 16], magic: u32, length: u32, generation: u64) -> [u8; 32] {
    let mut aad = [0u8; 32];
    aad[0..16].copy_from_slice(file_id);
    aad[16..20].copy_from_slice(&magic.to_le_bytes());
    aad[20..24].copy_from_slice(&length.to_le_bytes());
    aad[24..32].copy_from_slice(&generation.to_le_bytes());
    aad
}

struct RecordHeaderFields<'a> {
    length: u32,
    generation: u64,
    nonce: &'a [u8; 12],
    tag: &'a [u8],
}

fn write_initial_header_pages(file: &mut File, file_id: &[u8; 16]) -> Result<(), VnCoreError> {
    let mut header_pages = [0u8; RECORD_HEADER_SIZE];
    header_pages[..8].copy_from_slice(&MAGIC);
    header_pages[8..12].copy_from_slice(&1u32.to_le_bytes());
    #[allow(
        clippy::cast_possible_truncation,
        reason = "RECORD_HEADER_SIZE == 12288"
    )]
    let hdr_sz = RECORD_HEADER_SIZE as u32;
    header_pages[12..16].copy_from_slice(&hdr_sz.to_le_bytes());
    header_pages[16..32].copy_from_slice(file_id);
    file.seek(SeekFrom::Start(0))
        .and_then(|_| file.write_all(&header_pages))
        .map_err(|e| VnCoreError::Failure(format!("write VNCLOG1 header: {e}")))
}

struct CommitWriteSpec {
    offset: u64,
    end: u64,
    padded_size: u64,
    next_gen: u64,
}

fn write_record_and_commit(
    file: &mut File,
    rec_slice: &mut [u8],
    spec: &CommitWriteSpec,
) -> Result<(), VnCoreError> {
    let total_rec_len = rec_slice.len();
    file.seek(SeekFrom::Start(spec.offset))
        .and_then(|_| file.write_all(rec_slice))
        .map_err(|e| VnCoreError::Failure(format!("write VNCLOG1 record: {e}")))?;
    rec_slice.zeroize();
    let cur_len = file
        .metadata()
        .map_err(|e| VnCoreError::Failure(format!("stat VNCLOG1: {e}")))?
        .len();
    if spec.end < spec.padded_size && cur_len < spec.padded_size {
        let pad_len = usize::try_from(spec.padded_size - spec.end).unwrap_or(0);
        let zero_pad = [0u8; RECORD_PAGE_SIZE];
        file.seek(SeekFrom::Start(spec.end))
            .and_then(|_| file.write_all(&zero_pad[..pad_len]))
            .map_err(|e| VnCoreError::Failure(format!("write VNCLOG1 pad: {e}")))?;
    }
    file.sync_data()
        .map_err(|e| VnCoreError::Failure(format!("sync VNCLOG1 data: {e}")))?;
    let commit_size_u32 = u32::try_from(total_rec_len)
        .map_err(|_| VnCoreError::LimitExceeded("commit size exceeds u32"))?;
    let mut commit = Commit {
        generation: spec.next_gen,
        offset: spec.offset,
        size: commit_size_u32,
        reserved: 0,
        checksum: 0,
        padding: 0,
    };
    let commit_bytes = commit.encode_with_checksum();
    file.seek(SeekFrom::Start(commit_page_offset(spec.next_gen & 1)))
        .and_then(|_| file.write_all(&commit_bytes))
        .and_then(|()| file.sync_data())
        .map_err(|e| VnCoreError::Failure(format!("commit VNCLOG1 slot: {e}")))
}

fn encode_record_header(dst: &mut [u8], fields: &RecordHeaderFields<'_>) {
    dst[0..4].copy_from_slice(&RECORD_MAGIC.to_le_bytes());
    dst[4..8].copy_from_slice(&fields.length.to_le_bytes());
    dst[8..16].copy_from_slice(&fields.generation.to_le_bytes());
    dst[16..28].copy_from_slice(fields.nonce);
    dst[28..44].copy_from_slice(&fields.tag[..16]);
    dst[44..48].copy_from_slice(&0u32.to_le_bytes());
}

fn normalize_lexical_path(path: &Path) -> Result<PathBuf, VnCoreError> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| VnCoreError::Failure(format!("cwd failed: {e}")))?
            .join(path)
    };
    let mut out = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    return Err(VnCoreError::InvalidArg("path escapes root"));
                }
            }
            Component::Normal(seg) => out.push(seg),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestProtector;
    impl SecretProtector for TestProtector {
        fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
            Ok(plaintext.iter().map(|b| b ^ 0xA5).collect())
        }
        fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
            Ok(ciphertext.iter().map(|b| b ^ 0xA5).collect())
        }
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn record_log_append_read_and_tamper() {
        let mut nonce = [0u8; 8];
        fill_random(&mut nonce).unwrap();
        let root = std::env::temp_dir().join(format!("vnotch-rec-test-{}", hex_8(nonce)));
        let item_dir = root.join("items").join("00000000000000000000000000000001");
        fs::create_dir_all(&item_dir).unwrap();
        let rec_path = item_dir.join("entry.json");
        let mut log = RecordLog::new(root.clone(), Arc::new(TestProtector), None);
        assert_eq!(
            log.read(&rec_path, false).unwrap(),
            RecordReadStatus::NotFound
        );
        log.append(&rec_path, br#"{"Id":1}"#).unwrap();
        let big = format!("{{\"Id\":2,\"Pad\":\"{}\"}}", "x".repeat(5000));
        log.append(&rec_path, big.as_bytes()).unwrap();
        assert_eq!(
            log.read(&rec_path, false).unwrap(),
            RecordReadStatus::Authenticated(big.into_bytes())
        );
        let mut raw = fs::read(&rec_path).unwrap();
        let idx = raw.len() - 4048;
        raw[idx] ^= 0xFF;
        fs::write(&rec_path, &raw).unwrap();
        assert!(log.read(&rec_path, false).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn record_log_migrate_and_boundary() {
        let mut nonce = [0u8; 8];
        fill_random(&mut nonce).unwrap();
        let root = std::env::temp_dir().join(format!("vnotch-rec-mig-{}", hex_8(nonce)));
        let item_dir = root.join("items").join("00000000000000000000000000000002");
        fs::create_dir_all(&item_dir).unwrap();
        let legacy_path = item_dir.join("legacy.json");
        let mut log = RecordLog::new(root.clone(), Arc::new(TestProtector), None);
        assert!(
            log.read(&root.join("..").join("outside.json"), false)
                .is_err()
        );
        fs::write(&legacy_path, br#"{"Id":3}"#).unwrap();
        assert_eq!(
            log.read(&legacy_path, false).unwrap(),
            RecordReadStatus::LegacyPlaintext
        );
        log.migrate(&legacy_path).unwrap();
        assert_eq!(
            log.read(&legacy_path, false).unwrap(),
            RecordReadStatus::Authenticated(br#"{"Id":3}"#.to_vec())
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn read_shared_caches_dpapi_cipher_without_repeated_unprotect() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountingProtector(AtomicUsize);
        impl SecretProtector for CountingProtector {
            fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
                Ok(plaintext.iter().map(|b| b ^ 0xA5).collect())
            }
            fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
                self.0.fetch_add(1, Ordering::Relaxed);
                Ok(ciphertext.iter().map(|b| b ^ 0xA5).collect())
            }
        }

        let mut nonce = [0u8; 8];
        fill_random(&mut nonce).unwrap();
        let root = std::env::temp_dir().join(format!("vnotch-rec-cache-{}", hex_8(nonce)));
        let item_dir = root.join("items").join("00000000000000000000000000000003");
        fs::create_dir_all(&item_dir).unwrap();
        let rec_path = item_dir.join("entry.json");
        let protector = Arc::new(CountingProtector(AtomicUsize::new(0)));
        let mut writer = RecordLog::new(root.clone(), protector.clone(), None);
        writer.append(&rec_path, br#"{"Id":4}"#).unwrap();

        let cold_reader = RecordLog::new(root.clone(), protector.clone(), None);
        assert_eq!(
            cold_reader.read_shared(&rec_path).unwrap(),
            RecordReadStatus::Authenticated(br#"{"Id":4}"#.to_vec())
        );
        assert_eq!(
            cold_reader.read_shared(&rec_path).unwrap(),
            RecordReadStatus::Authenticated(br#"{"Id":4}"#.to_vec())
        );
        assert_eq!(protector.0.load(Ordering::Relaxed), 1);
        let _ = fs::remove_dir_all(&root);
    }
}
