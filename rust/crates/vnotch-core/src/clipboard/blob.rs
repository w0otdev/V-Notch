//! Streaming AES-256-GCM formats (`VNPBLOB1` 64 KiB, `VNC1` 1 MiB), nonce/AAD geometry, and bounded copy.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

use aes_gcm::aead::inout::InOutBuf;
use aes_gcm::{AeadInOut, Aes256Gcm, Nonce, Tag};
use zeroize::{Zeroize, Zeroizing};

use crate::error::VnCoreError;
use crate::seam::SecretProtector;

/// Magic header for public clipboard blob attachments (`VNPBLOB1`).
pub const PUBLIC_BLOB_MAGIC: [u8; 8] = *b"VNPBLOB1";
/// DPAPI optional entropy for `.public-blob-key.dpapi`.
pub const PUBLIC_BLOB_ENTROPY: &[u8] = b"VNotch.PublicBlob.v1";
/// Public blob header byte length (`8` magic + `12` stream id).
pub const PUBLIC_BLOB_HEADER_SIZE: usize = 20;
/// Public blob plaintext chunk size (`64 KiB`).
pub const PUBLIC_BLOB_CHUNK_SIZE: usize = 64 * 1024;
/// AES-GCM authentication tag size (`16` bytes).
pub const AES_GCM_TAG_SIZE: usize = 16;
/// AES-GCM nonce size (`12` bytes).
pub const AES_GCM_NONCE_SIZE: usize = 12;
const PUBLIC_BLOB_DISK_CHUNK_SIZE: usize = PUBLIC_BLOB_CHUNK_SIZE + AES_GCM_TAG_SIZE;

/// Magic prefix for Personal vault streaming attachments (`VNC1` and legacy `VCF1`).
pub const VAULT_STREAM_MAGIC: [u8; 4] = *b"VNC1";
/// Legacy vault stream magic (`VCF1`).
pub const VAULT_STREAM_LEGACY_MAGIC: [u8; 4] = *b"VCF1";
/// Vault chunk plaintext size (`1 MiB`).
pub const VAULT_CHUNK_SIZE: usize = 1024 * 1024;
const VAULT_HEADER_SIZE: usize = 16;

/// Computed geometry of a `VNPBLOB1` file (`vn_clipboard_blob_compute_geometry`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PublicBlobGeometry {
    /// Total number of encrypted chunks.
    pub total_chunks: i64,
    /// Plaintext byte length of the final chunk.
    pub last_plain_len: i32,
    /// Total plaintext length across all chunks.
    pub plain_length: i64,
    /// `0 = ok`, `1 = truncated`, `2 = corrupt length`.
    pub error_kind: i32,
}

/// Builds the 12-byte GCM nonce and 33-byte AAD for a `VNPBLOB1` chunk.
#[must_use]
pub fn build_public_blob_nonce_aad(
    stream_id: &[u8; 12],
    chunk_index: u64,
    plain_len: i32,
    is_final: bool,
) -> ([u8; 12], [u8; 33]) {
    let mut nonce = *stream_id;
    let low = u64::from_le_bytes([
        nonce[4], nonce[5], nonce[6], nonce[7], nonce[8], nonce[9], nonce[10], nonce[11],
    ]);
    nonce[4..12].copy_from_slice(&(low ^ chunk_index).to_le_bytes());

    let mut aad = [0u8; 33];
    aad[..8].copy_from_slice(&PUBLIC_BLOB_MAGIC);
    aad[8..20].copy_from_slice(stream_id);
    aad[20..28].copy_from_slice(&chunk_index.to_le_bytes());
    aad[28..32].copy_from_slice(&plain_len.to_le_bytes());
    aad[32] = u8::from(is_final);
    (nonce, aad)
}

const fn empty_blob_geom(error_kind: i32, total_chunks: i64) -> PublicBlobGeometry {
    PublicBlobGeometry {
        total_chunks,
        last_plain_len: 0,
        plain_length: 0,
        error_kind,
    }
}

/// Computes `VNPBLOB1` chunk geometry from on-disk byte length.
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    reason = "last_plain_len <= 65536 fits in i32"
)]
pub const fn compute_public_blob_geometry(file_len: i64) -> PublicBlobGeometry {
    const HEADER: i64 = 20;
    const CHUNK: i64 = 65_536;
    const TAG: i64 = 16;
    const DISK_CHUNK: i64 = CHUNK + TAG;
    if file_len < HEADER + TAG {
        return empty_blob_geom(1, 0);
    }
    let body_len = file_len - HEADER;
    if body_len == TAG {
        return empty_blob_geom(0, 1);
    }
    let rem = body_len % DISK_CHUNK;
    if rem > 0 && rem <= TAG {
        return empty_blob_geom(2, 0);
    }
    let (total_chunks, last_plain_len) = if rem == 0 {
        (body_len / DISK_CHUNK, 65_536)
    } else {
        (body_len / DISK_CHUNK + 1, (rem - TAG) as i32)
    };
    let plain_length = (total_chunks - 1) * CHUNK + (last_plain_len as i64);
    PublicBlobGeometry {
        total_chunks,
        last_plain_len,
        plain_length,
        error_kind: 0,
    }
}

/// Checks whether a 4+ byte header starts with `VNC1` or legacy `VCF1`.
#[must_use]
pub const fn is_vault_stream_magic(magic: &[u8]) -> bool {
    magic.len() >= 4
        && ((magic[0] == b'V' && magic[1] == b'N' && magic[2] == b'C' && magic[3] == b'1')
            || (magic[0] == b'V' && magic[1] == b'C' && magic[2] == b'F' && magic[3] == b'1'))
}

/// Validates `VNC1` encrypted attachment stream length against `plain_length` and `chunk_size`.
#[must_use]
pub const fn validate_encrypted_attachment_length(
    plain_length: i64,
    stream_length: i64,
    chunk_size: i32,
) -> bool {
    if chunk_size <= 0
        || plain_length < 0
        || stream_length < 44
        || plain_length > stream_length - 44
    {
        return false;
    }
    let cs = chunk_size as i64;
    let chunks = if plain_length == 0 {
        1
    } else {
        (plain_length - 1) / cs + 1
    };
    let max_tag_bytes = stream_length - 16 - plain_length;
    if chunks > max_tag_bytes / 28 {
        return false;
    }
    let expected = 16 + plain_length + chunks * 28;
    stream_length == expected
}

/// Loads or creates `.public-blob-key.dpapi` via [`SecretProtector`].
///
/// # Errors
/// Returns [`VnCoreError`] on I/O, DPAPI, or missing-key error.
pub fn load_or_create_public_blob_key(
    root: &Path,
    protector: &dyn SecretProtector,
    allow_create: bool,
) -> Result<Zeroizing<[u8; 32]>, VnCoreError> {
    let key_path = root.join(".public-blob-key.dpapi");
    if key_path.exists() {
        let existing =
            fs::read(&key_path).map_err(|e| VnCoreError::Failure(format!("read blob key: {e}")))?;
        if !existing.is_empty() {
            return unprotect_32_byte_key(protector, &existing, PUBLIC_BLOB_ENTROPY);
        }
        if !allow_create {
            return Err(VnCoreError::Failure("public blob key is empty".to_owned()));
        }
        let _ = fs::remove_file(&key_path);
    }
    if !allow_create {
        return Err(VnCoreError::Failure("missing public blob key".to_owned()));
    }
    fs::create_dir_all(root).map_err(|e| VnCoreError::Failure(format!("create root dir: {e}")))?;
    let mut created = Zeroizing::new([0u8; 32]);
    fill_random(&mut *created)?;
    let protected = protector.protect_with_entropy(&*created, Some(PUBLIC_BLOB_ENTROPY))?;
    atomic_write_new_key(&key_path, &protected, protector, created)
}

fn unprotect_32_byte_key(
    protector: &dyn SecretProtector,
    protected: &[u8],
    entropy: &[u8],
) -> Result<Zeroizing<[u8; 32]>, VnCoreError> {
    let plain = Zeroizing::new(protector.unprotect_with_entropy(protected, Some(entropy))?);
    if plain.len() != 32 {
        return Err(VnCoreError::Unauthorized("invalid 32-byte key length"));
    }
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&plain);
    Ok(out)
}

fn atomic_write_new_key(
    key_path: &Path,
    protected: &[u8],
    protector: &dyn SecretProtector,
    created: Zeroizing<[u8; 32]>,
) -> Result<Zeroizing<[u8; 32]>, VnCoreError> {
    let mut nonce = [0u8; 8];
    fill_random(&mut nonce)?;
    let temp = key_path.with_extension(format!("dpapi.{}.tmp", hex_8(nonce)));
    let write_res = (|| -> io::Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        f.write_all(protected)?;
        f.sync_data()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&temp);
        return Err(VnCoreError::Failure(format!("write temp blob key: {err}")));
    }
    if let Err(err) = fs::hard_link(&temp, key_path) {
        let _ = fs::remove_file(&temp);
        if key_path.exists() {
            let winner = fs::read(key_path)
                .map_err(|e| VnCoreError::Failure(format!("read winner blob key: {e}")))?;
            return unprotect_32_byte_key(protector, &winner, PUBLIC_BLOB_ENTROPY);
        }
        return Err(VnCoreError::Failure(format!("publish blob key: {err}")));
    }
    let _ = fs::remove_file(&temp);
    Ok(created)
}

/// Seals `plain` into `[nonce(12) | tag(16) | ciphertext]` using `cipher`.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] on CSPRNG or AEAD failure.
pub fn seal_vault_bytes(cipher: &Aes256Gcm, plain: &[u8]) -> Result<Vec<u8>, VnCoreError> {
    let mut out = vec![0u8; AES_GCM_NONCE_SIZE + AES_GCM_TAG_SIZE + plain.len()];
    fill_random(&mut out[..AES_GCM_NONCE_SIZE])?;
    let (nonce_bytes, rest) = out.split_at_mut(AES_GCM_NONCE_SIZE);
    let (tag_bytes, ct_bytes) = rest.split_at_mut(AES_GCM_TAG_SIZE);
    ct_bytes.copy_from_slice(plain);
    let nonce = Nonce::try_from(&*nonce_bytes)
        .map_err(|_| VnCoreError::Failure("invalid nonce size".to_owned()))?;
    let tag = cipher
        .encrypt_inout_detached(&nonce, &[], InOutBuf::from(ct_bytes))
        .map_err(|_| VnCoreError::Failure("AES-GCM seal failed".to_owned()))?;
    tag_bytes.copy_from_slice(&tag);
    Ok(out)
}

/// Opens `[nonce(12) | tag(16) | ciphertext]` using `cipher`.
///
/// # Errors
/// Returns [`VnCoreError::Unauthorized`] if length is `< 28` or authentication fails.
pub fn open_vault_bytes(
    cipher: &Aes256Gcm,
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>, VnCoreError> {
    if sealed.len() < AES_GCM_NONCE_SIZE + AES_GCM_TAG_SIZE {
        return Err(VnCoreError::Unauthorized("sealed payload too short"));
    }
    let nonce = Nonce::try_from(&sealed[..AES_GCM_NONCE_SIZE])
        .map_err(|_| VnCoreError::Unauthorized("invalid nonce"))?;
    let tag = Tag::try_from(&sealed[AES_GCM_NONCE_SIZE..AES_GCM_NONCE_SIZE + AES_GCM_TAG_SIZE])
        .map_err(|_| VnCoreError::Unauthorized("invalid tag"))?;
    let mut plain = Zeroizing::new(sealed[AES_GCM_NONCE_SIZE + AES_GCM_TAG_SIZE..].to_vec());
    cipher
        .decrypt_inout_detached(&nonce, &[], InOutBuf::from(plain.as_mut_slice()), &tag)
        .map_err(|_| {
            plain.zeroize();
            VnCoreError::Unauthorized("AES-GCM authentication failed")
        })?;
    Ok(plain)
}

/// Writes `plain` as an encrypted `VNPBLOB1` file atomically to `destination`.
///
/// # Errors
/// Returns [`VnCoreError`] on I/O or AEAD failure.
pub fn write_public_blob_bytes(
    destination: &Path,
    cipher: &Aes256Gcm,
    plain: &[u8],
) -> Result<(), VnCoreError> {
    write_public_blob_with(destination, cipher, |w| {
        w.write_all(plain)
            .map_err(|e| VnCoreError::Failure(format!("write public blob: {e}")))?;
        Ok(plain.len() as u64)
    })
    .map(|_| ())
}

/// Atomically writes unknown-length plaintext produced by `write_fn` into a `VNPBLOB1` file.
///
/// # Errors
/// Returns [`VnCoreError`] on CSPRNG, AEAD, closure, or I/O failure.
pub fn write_public_blob_with<F>(
    destination: &Path,
    cipher: &Aes256Gcm,
    write_fn: F,
) -> Result<u64, VnCoreError>
where
    F: FnOnce(&mut dyn Write) -> Result<u64, VnCoreError>,
{
    let mut writer = create_temp_file_near(destination)?;
    let write_res = (|| -> Result<u64, VnCoreError> {
        let mut pb = PublicBlobWriter::new(writer.file_mut()?, cipher)?;
        let written = write_fn(&mut pb)?;
        pb.finish()?;
        writer
            .file_mut()?
            .sync_data()
            .map_err(|e| VnCoreError::Failure(format!("sync public blob: {e}")))?;
        Ok(written)
    })();
    match write_res {
        Ok(written) => {
            writer.commit(destination)?;
            Ok(written)
        }
        Err(err) => {
            writer.cleanup();
            Err(err)
        }
    }
}

/// Copies plaintext from `source` to `destination` encrypted as a `VNPBLOB1` file.
///
/// # Errors
/// Returns [`VnCoreError`] on I/O or AEAD failure.
pub fn copy_file_to_public_blob(
    source: &Path,
    destination: &Path,
    cipher: &Aes256Gcm,
) -> Result<u64, VnCoreError> {
    let mut input =
        File::open(source).map_err(|e| VnCoreError::Failure(format!("open source blob: {e}")))?;
    write_public_blob_with(destination, cipher, |out| {
        let mut buf = Zeroizing::new(vec![0u8; PUBLIC_BLOB_CHUNK_SIZE]);
        let mut total = 0u64;
        loop {
            let n = input
                .read(&mut buf)
                .map_err(|e| VnCoreError::Failure(format!("read source blob: {e}")))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])
                .map_err(|e| VnCoreError::Failure(format!("write public blob: {e}")))?;
            total = total.saturating_add(n as u64);
        }
        Ok(total)
    })
}

/// Decrypts a `VNPBLOB1` (or legacy plaintext) file to a new plaintext file at `destination`.
///
/// # Errors
/// Returns [`VnCoreError`] on missing key, I/O, or AEAD failure.
pub fn copy_public_blob_to_plain_file(
    source: &Path,
    destination: &Path,
    key: Option<&[u8; 32]>,
) -> Result<u64, VnCoreError> {
    let mut reader = PublicBlobReader::open(source, key)?;
    let mut writer = create_temp_file_near(destination)?;
    let res = (|| -> Result<u64, VnCoreError> {
        let mut buf = Zeroizing::new(vec![0u8; PUBLIC_BLOB_CHUNK_SIZE]);
        let mut total = 0u64;
        let out = writer.file_mut()?;
        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| VnCoreError::Failure(format!("read public blob: {e}")))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])
                .map_err(|e| VnCoreError::Failure(format!("write plain export: {e}")))?;
            total = total.saturating_add(n as u64);
        }
        out.sync_data()
            .map_err(|e| VnCoreError::Failure(format!("sync plain export: {e}")))?;
        Ok(total)
    })();
    match res {
        Ok(total) => {
            writer.commit(destination)?;
            Ok(total)
        }
        Err(err) => {
            writer.cleanup();
            Err(err)
        }
    }
}

/// Reads an entire `VNPBLOB1` (or legacy plaintext) file into a `Zeroizing<Vec<u8>>`.
///
/// # Errors
/// Returns [`VnCoreError`] on missing key, I/O, or AEAD failure.
pub fn read_public_blob_to_vec(
    source: &Path,
    key: Option<&[u8; 32]>,
) -> Result<Zeroizing<Vec<u8>>, VnCoreError> {
    let mut reader = PublicBlobReader::open(source, key)?;
    let mut out = Zeroizing::new(Vec::with_capacity(
        usize::try_from(reader.plain_length().min(16 * 1024 * 1024)).unwrap_or(0),
    ));
    reader
        .read_to_end(&mut out)
        .map_err(|e| VnCoreError::Failure(format!("read public blob: {e}")))?;
    Ok(out)
}

/// Streaming encrypted `VNPBLOB1` writer using reusable 64 KiB `Zeroizing` buffers.
pub struct PublicBlobWriter<'a, W: Write> {
    output: &'a mut W,
    cipher: &'a Aes256Gcm,
    stream_id: [u8; 12],
    plain_buf: Zeroizing<Vec<u8>>,
    buffered: usize,
    chunk_index: u64,
    completed: bool,
}

impl<'a, W: Write> PublicBlobWriter<'a, W> {
    /// Initializes a `VNPBLOB1` stream and writes the 20-byte header.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on CSPRNG or write failure.
    pub fn new(output: &'a mut W, cipher: &'a Aes256Gcm) -> Result<Self, VnCoreError> {
        let mut stream_id = [0u8; 12];
        fill_random(&mut stream_id)?;
        let mut header = [0u8; PUBLIC_BLOB_HEADER_SIZE];
        header[..8].copy_from_slice(&PUBLIC_BLOB_MAGIC);
        header[8..20].copy_from_slice(&stream_id);
        output
            .write_all(&header)
            .map_err(|e| VnCoreError::Failure(format!("write VNPBLOB1 header: {e}")))?;
        Ok(Self {
            output,
            cipher,
            stream_id,
            plain_buf: Zeroizing::new(vec![0u8; PUBLIC_BLOB_CHUNK_SIZE]),
            buffered: 0,
            chunk_index: 0,
            completed: false,
        })
    }

    /// Finalizes the stream, flushing the final chunk (even if 0 bytes).
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on AEAD or write failure.
    pub fn finish(&mut self) -> Result<(), VnCoreError> {
        if self.completed {
            return Ok(());
        }
        self.flush_chunk(true)?;
        self.completed = true;
        Ok(())
    }

    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "buffered <= PUBLIC_BLOB_CHUNK_SIZE (65536)"
    )]
    fn flush_chunk(&mut self, is_final: bool) -> Result<(), VnCoreError> {
        let len = self.buffered;
        let (nonce_bytes, aad) =
            build_public_blob_nonce_aad(&self.stream_id, self.chunk_index, len as i32, is_final);
        self.chunk_index += 1;
        let nonce = Nonce::try_from(nonce_bytes.as_slice())
            .map_err(|_| VnCoreError::Failure("invalid nonce".to_owned()))?;
        let tag = self
            .cipher
            .encrypt_inout_detached(&nonce, &aad, InOutBuf::from(&mut self.plain_buf[..len]))
            .map_err(|_| VnCoreError::Failure("VNPBLOB1 encrypt failed".to_owned()))?;
        self.output
            .write_all(&tag)
            .and_then(|()| {
                if len > 0 {
                    self.output.write_all(&self.plain_buf[..len])
                } else {
                    Ok(())
                }
            })
            .map_err(|e| VnCoreError::Failure(format!("VNPBLOB1 write chunk: {e}")))?;
        self.plain_buf[..len].zeroize();
        self.buffered = 0;
        Ok(())
    }
}

impl<W: Write> Write for PublicBlobWriter<'_, W> {
    fn write(&mut self, mut buf: &[u8]) -> io::Result<usize> {
        if self.completed {
            return Err(io::Error::other("VNPBLOB1 stream already completed"));
        }
        let total = buf.len();
        while !buf.is_empty() {
            if self.buffered == PUBLIC_BLOB_CHUNK_SIZE {
                self.flush_chunk(false).map_err(io::Error::other)?;
            }
            let take = (PUBLIC_BLOB_CHUNK_SIZE - self.buffered).min(buf.len());
            self.plain_buf[self.buffered..self.buffered + take].copy_from_slice(&buf[..take]);
            self.buffered += take;
            buf = &buf[take..];
        }
        Ok(total)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

/// Authenticated random-access reader for `VNPBLOB1` files (with legacy plaintext fallback).
pub struct PublicBlobReader {
    inner: PublicBlobReaderInner,
}

enum PublicBlobReaderInner {
    Plain { file: File, len: u64 },
    Encrypted(Box<PublicBlobEncryptedState>),
}

struct PublicBlobEncryptedState {
    file: File,
    cipher: Aes256Gcm,
    stream_id: [u8; 12],
    total_chunks: i64,
    last_plain_len: usize,
    plain_length: u64,
    cached_chunk_index: i64,
    cached_plain_len: usize,
    plain_chunk: Zeroizing<Vec<u8>>,
    position: u64,
}

impl PublicBlobReader {
    /// Opens `path` as `VNPBLOB1` (when header matches) or plain file fallback.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on I/O, missing key, or corrupt `VNPBLOB1` length/auth failure.
    pub fn open(path: &Path, key: Option<&[u8; 32]>) -> Result<Self, VnCoreError> {
        let mut file =
            File::open(path).map_err(|e| VnCoreError::Failure(format!("open blob: {e}")))?;
        let file_len = file
            .metadata()
            .map_err(|e| VnCoreError::Failure(format!("stat blob: {e}")))?
            .len();
        if file_len >= 8 {
            let mut magic = [0u8; 8];
            file.read_exact(&mut magic)
                .map_err(|e| VnCoreError::Failure(format!("read blob magic: {e}")))?;
            if magic == PUBLIC_BLOB_MAGIC {
                return Self::open_encrypted(file, file_len, key);
            }
        }
        file.seek(SeekFrom::Start(0))
            .map_err(|e| VnCoreError::Failure(format!("rewind plain blob: {e}")))?;
        Ok(Self {
            inner: PublicBlobReaderInner::Plain {
                file,
                len: file_len,
            },
        })
    }

    fn open_encrypted(
        mut file: File,
        file_len: u64,
        key: Option<&[u8; 32]>,
    ) -> Result<Self, VnCoreError> {
        use aes_gcm::KeyInit as _;
        let key_bytes = key.ok_or_else(|| {
            VnCoreError::Failure("missing public blob key for VNPBLOB1".to_owned())
        })?;
        let cipher = Aes256Gcm::new_from_slice(key_bytes)
            .map_err(|_| VnCoreError::Failure("invalid AES-256 key".to_owned()))?;
        let geom = compute_public_blob_geometry(
            i64::try_from(file_len).map_err(|_| VnCoreError::LimitExceeded("blob too large"))?,
        );
        if geom.error_kind != 0 {
            return Err(VnCoreError::Failure(
                "corrupt or truncated VNPBLOB1 attachment".to_owned(),
            ));
        }
        let mut stream_id = [0u8; 12];
        file.read_exact(&mut stream_id)
            .map_err(|e| VnCoreError::Failure(format!("read stream id: {e}")))?;
        let mut state = Box::new(PublicBlobEncryptedState {
            file,
            cipher,
            stream_id,
            total_chunks: geom.total_chunks,
            last_plain_len: usize::try_from(geom.last_plain_len).unwrap_or(0),
            plain_length: u64::try_from(geom.plain_length).unwrap_or(0),
            cached_chunk_index: -1,
            cached_plain_len: 0,
            plain_chunk: Zeroizing::new(vec![0u8; PUBLIC_BLOB_CHUNK_SIZE]),
            position: 0,
        });
        if geom.plain_length == 0 {
            state.load_chunk(0)?;
        }
        Ok(Self {
            inner: PublicBlobReaderInner::Encrypted(state),
        })
    }

    /// Returns total plaintext byte length.
    #[must_use]
    pub fn plain_length(&self) -> u64 {
        match &self.inner {
            PublicBlobReaderInner::Plain { len, .. } => *len,
            PublicBlobReaderInner::Encrypted(st) => st.plain_length,
        }
    }
}

impl PublicBlobEncryptedState {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "plain_len <= PUBLIC_BLOB_CHUNK_SIZE (65536)"
    )]
    fn load_chunk(&mut self, chunk_index: i64) -> Result<(), VnCoreError> {
        let is_final = chunk_index == self.total_chunks - 1;
        let plain_len = if is_final {
            self.last_plain_len
        } else {
            PUBLIC_BLOB_CHUNK_SIZE
        };
        let tag_bytes = self.read_chunk_raw(chunk_index, plain_len)?;
        let (nonce_bytes, aad) = build_public_blob_nonce_aad(
            &self.stream_id,
            u64::try_from(chunk_index).unwrap_or(0),
            plain_len as i32,
            is_final,
        );
        decrypt_vnc1_chunk_compat(
            &self.cipher,
            (&nonce_bytes, &tag_bytes),
            &aad,
            &mut self.plain_chunk[..plain_len],
        )
        .inspect_err(|_| {
            self.plain_chunk.zeroize();
            self.cached_chunk_index = -1;
        })?;
        self.cached_chunk_index = chunk_index;
        self.cached_plain_len = plain_len;
        Ok(())
    }

    fn read_chunk_raw(
        &mut self,
        chunk_index: i64,
        plain_len: usize,
    ) -> Result<[u8; AES_GCM_TAG_SIZE], VnCoreError> {
        let offset = (PUBLIC_BLOB_HEADER_SIZE as u64)
            + u64::try_from(chunk_index).unwrap_or(0) * (PUBLIC_BLOB_DISK_CHUNK_SIZE as u64);
        self.file
            .seek(SeekFrom::Start(offset))
            .map_err(|e| VnCoreError::Failure(format!("seek chunk: {e}")))?;
        let mut tag_bytes = [0u8; AES_GCM_TAG_SIZE];
        self.file
            .read_exact(&mut tag_bytes)
            .map_err(|e| VnCoreError::Failure(format!("read tag: {e}")))?;
        if plain_len > 0 {
            self.file
                .read_exact(&mut self.plain_chunk[..plain_len])
                .map_err(|e| VnCoreError::Failure(format!("read chunk: {e}")))?;
        }
        Ok(tag_bytes)
    }

    fn read_slice(&mut self, mut buf: &mut [u8]) -> io::Result<usize> {
        let mut total_read = 0usize;
        while !buf.is_empty() && self.position < self.plain_length {
            let chunk_idx = i64::try_from(self.position / (PUBLIC_BLOB_CHUNK_SIZE as u64))
                .map_err(io::Error::other)?;
            let chunk_off = usize::try_from(self.position % (PUBLIC_BLOB_CHUNK_SIZE as u64))
                .map_err(io::Error::other)?;
            if self.cached_chunk_index != chunk_idx {
                self.load_chunk(chunk_idx).map_err(io::Error::other)?;
            }
            let avail = self.cached_plain_len.saturating_sub(chunk_off);
            let take = buf.len().min(avail);
            if take == 0 {
                break;
            }
            buf[..take].copy_from_slice(&self.plain_chunk[chunk_off..chunk_off + take]);
            self.position += take as u64;
            total_read += take;
            buf = &mut buf[take..];
        }
        Ok(total_read)
    }
}

fn decrypt_vnc1_chunk_compat(
    cipher: &Aes256Gcm,
    nonce_and_tag: (&[u8; AES_GCM_NONCE_SIZE], &[u8; AES_GCM_TAG_SIZE]),
    aad: &[u8],
    plain_buf: &mut [u8],
) -> Result<(), VnCoreError> {
    let (nonce_bytes, tag_bytes) = nonce_and_tag;
    let nonce = Nonce::try_from(nonce_bytes.as_slice())
        .map_err(|_| VnCoreError::Failure("invalid nonce".to_owned()))?;
    let tag = Tag::try_from(tag_bytes.as_slice())
        .map_err(|_| VnCoreError::Failure("invalid tag".to_owned()))?;
    cipher
        .decrypt_inout_detached(&nonce, aad, InOutBuf::from(plain_buf), &tag)
        .map_err(|_| VnCoreError::Unauthorized("VNPBLOB1 chunk authentication failed"))
}

impl Read for PublicBlobReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match &mut self.inner {
            PublicBlobReaderInner::Plain { file, .. } => file.read(buf),
            PublicBlobReaderInner::Encrypted(st) => st.read_slice(buf),
        }
    }
}

impl Seek for PublicBlobReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match &mut self.inner {
            PublicBlobReaderInner::Plain { file, .. } => file.seek(pos),
            PublicBlobReaderInner::Encrypted(st) => {
                let next = compute_seek_pos(st.position, st.plain_length, pos)?;
                st.position = next;
                Ok(next)
            }
        }
    }
}

/// Encrypts `total_len` bytes from `input` to `output` in `VNC1` 1 MiB authenticated chunks.
///
/// # Errors
/// Returns [`VnCoreError`] on I/O, CSPRNG, or AEAD failure.
pub fn write_vnc1_stream(
    cipher: &Aes256Gcm,
    input: &mut dyn Read,
    total_len: u64,
    output: &mut dyn Write,
) -> Result<(), VnCoreError> {
    let mut header = [0u8; VAULT_HEADER_SIZE];
    header[..4].copy_from_slice(&VAULT_STREAM_MAGIC);
    fill_random(&mut header[4..8])?;
    header[8..16].copy_from_slice(&total_len.to_le_bytes());
    output
        .write_all(&header)
        .map_err(|e| VnCoreError::Failure(format!("write VNC1 header: {e}")))?;
    let cap = usize::try_from(total_len.min(VAULT_CHUNK_SIZE as u64)).unwrap_or(VAULT_CHUNK_SIZE);
    let mut buf = Zeroizing::new(vec![0u8; cap]);
    let mut aad = [0u8; 24];
    aad[..16].copy_from_slice(&header);
    let mut position = 0u64;
    loop {
        let count = usize::try_from((total_len - position).min(VAULT_CHUNK_SIZE as u64))
            .unwrap_or(VAULT_CHUNK_SIZE);
        write_vnc1_chunk(
            cipher,
            (input, output),
            (&mut aad, position),
            &mut buf[..count],
        )?;
        position += count as u64;
        if position >= total_len {
            break;
        }
    }
    output
        .flush()
        .map_err(|e| VnCoreError::Failure(format!("flush VNC1: {e}")))
}

fn write_vnc1_chunk(
    cipher: &Aes256Gcm,
    streams: (&mut dyn Read, &mut dyn Write),
    aad_pos: (&mut [u8; 24], u64),
    buf: &mut [u8],
) -> Result<(), VnCoreError> {
    let (input, output) = streams;
    let (aad, position) = aad_pos;
    aad[16..24].copy_from_slice(&position.to_le_bytes());
    if !buf.is_empty() {
        input
            .read_exact(buf)
            .map_err(|e| VnCoreError::Failure(format!("read VNC1 plaintext: {e}")))?;
    }
    let mut nonce_bytes = [0u8; AES_GCM_NONCE_SIZE];
    fill_random(&mut nonce_bytes)?;
    let nonce = Nonce::try_from(nonce_bytes.as_slice())
        .map_err(|_| VnCoreError::Failure("invalid nonce".to_owned()))?;
    let tag = cipher
        .encrypt_inout_detached(&nonce, aad, InOutBuf::from(&mut *buf))
        .map_err(|_| VnCoreError::Failure("VNC1 encrypt failed".to_owned()))?;
    output
        .write_all(&nonce_bytes)
        .and_then(|()| output.write_all(&tag))
        .and_then(|()| {
            if buf.is_empty() {
                Ok(())
            } else {
                output.write_all(buf)
            }
        })
        .map_err(|e| VnCoreError::Failure(format!("write VNC1 chunk: {e}")))
}

/// Decrypts an entire `VNC1` stream (verifying header, length, and every chunk) into `output`.
///
/// # Errors
/// Returns [`VnCoreError`] on I/O, invalid header/length, or AEAD failure.
pub fn decrypt_vnc1_stream(
    cipher: &Aes256Gcm,
    input: &mut dyn Read,
    stream_len: u64,
    output: &mut dyn Write,
) -> Result<u64, VnCoreError> {
    let mut reader = Vnc1StreamReader::new(cipher, input, stream_len)?;
    let total = reader.plain_length();
    let cap = usize::try_from(total.min(VAULT_CHUNK_SIZE as u64)).unwrap_or(VAULT_CHUNK_SIZE);
    let mut buf = Zeroizing::new(vec![0u8; cap.max(1)]);
    while let Some(n) = reader.next_chunk(&mut buf)? {
        if n > 0 {
            output
                .write_all(&buf[..n])
                .map_err(|e| VnCoreError::Failure(format!("write VNC1 plaintext: {e}")))?;
        }
    }
    output
        .flush()
        .map_err(|e| VnCoreError::Failure(format!("flush VNC1 plaintext: {e}")))?;
    Ok(total)
}

/// Decrypts an entire `VNC1` stream using a raw 256-bit AES-GCM key.
///
/// # Errors
/// Returns [`VnCoreError`] on invalid key, I/O, corrupt header/length, or AEAD failure.
pub fn decrypt_vnc1_stream_with_key(
    key: &[u8; 32],
    input: &mut dyn Read,
    stream_len: u64,
    output: &mut dyn Write,
) -> Result<u64, VnCoreError> {
    let cipher = <Aes256Gcm as aes_gcm::KeyInit>::new_from_slice(key)
        .map_err(|_| VnCoreError::InvalidArg("invalid VNC1 AES-256 key"))?;
    decrypt_vnc1_stream(&cipher, input, stream_len, output)
}

/// Decrypts either a `VNC1` chunked stream or a legacy AES-256-GCM `[nonce12|tag16|ct]` image file.
///
/// # Errors
/// Returns [`VnCoreError`] on invalid length, key, I/O error, or AEAD verification failure.
pub fn decrypt_vault_image_bytes(
    key: &[u8; 32],
    input: &mut (impl Read + Seek),
    stream_len: u64,
) -> Result<Zeroizing<Vec<u8>>, VnCoreError> {
    let min_envelope = (AES_GCM_NONCE_SIZE + AES_GCM_TAG_SIZE) as u64;
    if stream_len < min_envelope || stream_len > i32::MAX as u64 {
        return Err(VnCoreError::Unauthorized("invalid vault image length"));
    }
    let cipher = <Aes256Gcm as aes_gcm::KeyInit>::new_from_slice(key)
        .map_err(|_| VnCoreError::InvalidArg("invalid vault AES-256 key"))?;
    if stream_len >= VAULT_HEADER_SIZE as u64 {
        let mut magic = [0u8; 4];
        input
            .read_exact(&mut magic)
            .map_err(|e| VnCoreError::Failure(format!("read vault image magic: {e}")))?;
        input
            .seek(SeekFrom::Start(0))
            .map_err(|e| VnCoreError::Failure(format!("rewind vault image: {e}")))?;
        if magic == VAULT_STREAM_MAGIC {
            let mut plain = Zeroizing::new(Vec::new());
            decrypt_vnc1_stream(&cipher, input, stream_len, &mut *plain)?;
            return Ok(plain);
        }
    }
    let len = usize::try_from(stream_len)
        .map_err(|_| VnCoreError::LimitExceeded("vault image exceeds usize"))?;
    let mut sealed = Zeroizing::new(vec![0u8; len]);
    input
        .read_exact(&mut sealed)
        .map_err(|e| VnCoreError::Failure(format!("read vault image bytes: {e}")))?;
    open_vault_bytes(&cipher, &sealed)
}

struct Vnc1StreamReader<'a> {
    cipher: &'a Aes256Gcm,
    input: &'a mut dyn Read,
    aad: [u8; 24],
    total_len: u64,
    position: u64,
    done_zero: bool,
}

impl<'a> Vnc1StreamReader<'a> {
    fn new(
        cipher: &'a Aes256Gcm,
        input: &'a mut dyn Read,
        stream_len: u64,
    ) -> Result<Self, VnCoreError> {
        let mut header = [0u8; VAULT_HEADER_SIZE];
        input
            .read_exact(&mut header)
            .map_err(|e| VnCoreError::Failure(format!("read VNC1 header: {e}")))?;
        if header[..4] != VAULT_STREAM_MAGIC {
            return Err(VnCoreError::Unauthorized("invalid VNC1 header magic"));
        }
        let plain_i64 = i64::from_le_bytes(header[8..16].try_into().unwrap_or([0; 8]));
        let stream_i64 =
            i64::try_from(stream_len).map_err(|_| VnCoreError::LimitExceeded("VNC1 too large"))?;
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_possible_wrap,
            reason = "VAULT_CHUNK_SIZE fits in i32"
        )]
        let valid =
            validate_encrypted_attachment_length(plain_i64, stream_i64, VAULT_CHUNK_SIZE as i32);
        if !valid {
            return Err(VnCoreError::Unauthorized("invalid VNC1 attachment length"));
        }
        let mut aad = [0u8; 24];
        aad[..16].copy_from_slice(&header);
        Ok(Self {
            cipher,
            input,
            aad,
            total_len: u64::try_from(plain_i64).unwrap_or(0),
            position: 0,
            done_zero: false,
        })
    }

    const fn plain_length(&self) -> u64 {
        self.total_len
    }

    fn next_chunk(&mut self, buf: &mut [u8]) -> Result<Option<usize>, VnCoreError> {
        if self.position >= self.total_len && (self.total_len > 0 || self.done_zero) {
            return Ok(None);
        }
        self.done_zero = true;
        let count = usize::try_from((self.total_len - self.position).min(VAULT_CHUNK_SIZE as u64))
            .unwrap_or(VAULT_CHUNK_SIZE);
        self.aad[16..24].copy_from_slice(&self.position.to_le_bytes());
        let mut nonce_bytes = [0u8; AES_GCM_NONCE_SIZE];
        let mut tag_bytes = [0u8; AES_GCM_TAG_SIZE];
        self.input
            .read_exact(&mut nonce_bytes)
            .and_then(|()| self.input.read_exact(&mut tag_bytes))
            .and_then(|()| {
                if count > 0 {
                    self.input.read_exact(&mut buf[..count])
                } else {
                    Ok(())
                }
            })
            .map_err(|e| VnCoreError::Failure(format!("read VNC1 chunk: {e}")))?;
        let nonce = Nonce::try_from(nonce_bytes.as_slice())
            .map_err(|_| VnCoreError::Unauthorized("invalid nonce"))?;
        let tag = Tag::try_from(tag_bytes.as_slice())
            .map_err(|_| VnCoreError::Unauthorized("invalid tag"))?;
        self.cipher
            .decrypt_inout_detached(&nonce, &self.aad, InOutBuf::from(&mut buf[..count]), &tag)
            .map_err(|_| {
                buf[..count].zeroize();
                VnCoreError::Unauthorized("VNC1 chunk authentication failed")
            })?;
        self.position += count as u64;
        Ok(Some(count))
    }
}

/// Random-access `VNC1` reader over a seekable file (`ClipboardVault.OpenAttachmentRead`).
pub struct Vnc1FileReader {
    file: File,
    cipher: Aes256Gcm,
    aad: [u8; 24],
    total_len: u64,
    cached_chunk: i64,
    cached_len: usize,
    plain_chunk: Zeroizing<Vec<u8>>,
    position: u64,
}

impl Vnc1FileReader {
    /// Opens a `VNC1` file and verifies its header and total stream length.
    ///
    /// # Errors
    /// Returns [`VnCoreError`] on I/O, corrupt header, or chunk authentication failure.
    pub fn open(path: &Path, cipher: Aes256Gcm) -> Result<Self, VnCoreError> {
        let mut file =
            File::open(path).map_err(|e| VnCoreError::Failure(format!("open VNC1: {e}")))?;
        let stream_len = file
            .metadata()
            .map_err(|e| VnCoreError::Failure(format!("stat VNC1: {e}")))?
            .len();
        let header = read_and_validate_vnc1_header(&mut file, stream_len)?;
        let total_len = u64::from_le_bytes(header[8..16].try_into().unwrap_or([0; 8]));
        let mut aad = [0u8; 24];
        aad[..16].copy_from_slice(&header);
        let cap = usize::try_from(total_len.min(VAULT_CHUNK_SIZE as u64)).unwrap_or(0);
        let mut reader = Self {
            file,
            cipher,
            aad,
            total_len,
            cached_chunk: -1,
            cached_len: 0,
            plain_chunk: Zeroizing::new(vec![0u8; cap]),
            position: 0,
        };
        let chunks = if total_len == 0 {
            1
        } else {
            (total_len - 1) / (VAULT_CHUNK_SIZE as u64) + 1
        };
        for c in (0..chunks).rev() {
            reader.load_chunk(i64::try_from(c).unwrap_or(0))?;
        }
        Ok(reader)
    }

    /// Plaintext byte length of the encrypted attachment.
    #[must_use]
    pub const fn plain_length(&self) -> u64 {
        self.total_len
    }

    fn load_chunk(&mut self, chunk_idx: i64) -> Result<(), VnCoreError> {
        let u_idx = u64::try_from(chunk_idx).unwrap_or(0);
        let chunk_start = u_idx * (VAULT_CHUNK_SIZE as u64);
        let count = usize::try_from(
            self.total_len
                .saturating_sub(chunk_start)
                .min(VAULT_CHUNK_SIZE as u64),
        )
        .unwrap_or(0);
        let disk_offset = (VAULT_HEADER_SIZE as u64)
            + u_idx * ((VAULT_CHUNK_SIZE + AES_GCM_NONCE_SIZE + AES_GCM_TAG_SIZE) as u64);
        let (nonce_bytes, tag_bytes) =
            read_vnc1_chunk_bytes(&mut self.file, disk_offset, &mut self.plain_chunk[..count])?;
        self.aad[16..24].copy_from_slice(&chunk_start.to_le_bytes());
        decrypt_vnc1_inplace(
            &self.cipher,
            (&self.aad, &nonce_bytes, &tag_bytes),
            &mut self.plain_chunk[..count],
        )
        .inspect_err(|_| {
            self.plain_chunk.zeroize();
            self.cached_chunk = -1;
        })?;
        self.cached_chunk = chunk_idx;
        self.cached_len = count;
        Ok(())
    }
}

fn read_and_validate_vnc1_header(
    file: &mut File,
    stream_len: u64,
) -> Result<[u8; VAULT_HEADER_SIZE], VnCoreError> {
    let mut header = [0u8; VAULT_HEADER_SIZE];
    file.read_exact(&mut header)
        .map_err(|e| VnCoreError::Failure(format!("read VNC1 header: {e}")))?;
    if header[..4] != VAULT_STREAM_MAGIC {
        return Err(VnCoreError::Unauthorized("invalid VNC1 header"));
    }
    let plain_i64 = i64::from_le_bytes(header[8..16].try_into().unwrap_or([0; 8]));
    let stream_i64 =
        i64::try_from(stream_len).map_err(|_| VnCoreError::LimitExceeded("VNC1 too large"))?;
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        reason = "VAULT_CHUNK_SIZE fits in i32"
    )]
    if !validate_encrypted_attachment_length(plain_i64, stream_i64, VAULT_CHUNK_SIZE as i32) {
        return Err(VnCoreError::Unauthorized("invalid VNC1 length"));
    }
    Ok(header)
}

fn read_vnc1_chunk_bytes(
    file: &mut File,
    disk_offset: u64,
    plain_dst: &mut [u8],
) -> Result<([u8; AES_GCM_NONCE_SIZE], [u8; AES_GCM_TAG_SIZE]), VnCoreError> {
    file.seek(SeekFrom::Start(disk_offset))
        .map_err(|e| VnCoreError::Failure(format!("seek VNC1 chunk: {e}")))?;
    let mut nonce_bytes = [0u8; AES_GCM_NONCE_SIZE];
    let mut tag_bytes = [0u8; AES_GCM_TAG_SIZE];
    file.read_exact(&mut nonce_bytes)
        .and_then(|()| file.read_exact(&mut tag_bytes))
        .and_then(|()| {
            if plain_dst.is_empty() {
                Ok(())
            } else {
                file.read_exact(plain_dst)
            }
        })
        .map_err(|e| VnCoreError::Failure(format!("read VNC1 chunk: {e}")))?;
    Ok((nonce_bytes, tag_bytes))
}

fn decrypt_vnc1_inplace(
    cipher: &Aes256Gcm,
    auth: (
        &[u8; 24],
        &[u8; AES_GCM_NONCE_SIZE],
        &[u8; AES_GCM_TAG_SIZE],
    ),
    plain_buf: &mut [u8],
) -> Result<(), VnCoreError> {
    let (aad, nonce_bytes, tag_bytes) = auth;
    let nonce = Nonce::try_from(nonce_bytes.as_slice())
        .map_err(|_| VnCoreError::Unauthorized("invalid nonce"))?;
    let tag = Tag::try_from(tag_bytes.as_slice())
        .map_err(|_| VnCoreError::Unauthorized("invalid tag"))?;
    cipher
        .decrypt_inout_detached(&nonce, aad, InOutBuf::from(plain_buf), &tag)
        .map_err(|_| VnCoreError::Unauthorized("VNC1 chunk authentication failed"))
}

impl Read for Vnc1FileReader {
    fn read(&mut self, mut buf: &mut [u8]) -> io::Result<usize> {
        let mut total = 0usize;
        while !buf.is_empty() && self.position < self.total_len {
            let chunk_idx = i64::try_from(self.position / (VAULT_CHUNK_SIZE as u64))
                .map_err(io::Error::other)?;
            let chunk_off = usize::try_from(self.position % (VAULT_CHUNK_SIZE as u64))
                .map_err(io::Error::other)?;
            if self.cached_chunk != chunk_idx {
                self.load_chunk(chunk_idx).map_err(io::Error::other)?;
            }
            let avail = self.cached_len.saturating_sub(chunk_off);
            let take = buf.len().min(avail);
            if take == 0 {
                break;
            }
            buf[..take].copy_from_slice(&self.plain_chunk[chunk_off..chunk_off + take]);
            self.position += take as u64;
            total += take;
            buf = &mut buf[take..];
        }
        Ok(total)
    }
}

impl Seek for Vnc1FileReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let next = compute_seek_pos(self.position, self.total_len, pos)?;
        self.position = next;
        Ok(next)
    }
}

/// Copies at most `maximum` bytes from `src` to `dst` using a 64 KiB `Zeroizing` buffer.
///
/// # Errors
/// Returns [`VnCoreError::LimitExceeded`] if `src` yields more than `maximum` bytes, or
/// [`VnCoreError::Failure`] on I/O failure.
pub fn copy_stream_bounded(
    src: &mut dyn Read,
    dst: &mut dyn Write,
    maximum: u64,
) -> Result<u64, VnCoreError> {
    let mut buf = Zeroizing::new(vec![0u8; PUBLIC_BLOB_CHUNK_SIZE]);
    let mut written = 0u64;
    loop {
        let count = src
            .read(&mut buf)
            .map_err(|e| VnCoreError::Failure(format!("stream copy read: {e}")))?;
        if count == 0 {
            return Ok(written);
        }
        let count_u64 = count as u64;
        if count_u64 > maximum.saturating_sub(written) {
            return Err(VnCoreError::LimitExceeded("stream copy exceeded maximum"));
        }
        dst.write_all(&buf[..count])
            .map_err(|e| VnCoreError::Failure(format!("stream copy write: {e}")))?;
        written += count_u64;
    }
}

fn compute_seek_pos(current: u64, total: u64, pos: SeekFrom) -> io::Result<u64> {
    let next: i128 = match pos {
        SeekFrom::Start(off) => i128::from(off),
        SeekFrom::Current(off) => i128::from(current) + i128::from(off),
        SeekFrom::End(off) => i128::from(total) + i128::from(off),
    };
    if next < 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "attempted to seek before start of stream",
        ));
    }
    u64::try_from(next).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "seek overflow"))
}

pub(crate) fn fill_random(dest: &mut [u8]) -> Result<(), VnCoreError> {
    getrandom::fill(dest).map_err(|err| VnCoreError::Failure(format!("CSPRNG failed: {err}")))
}

pub(crate) fn hex_8(bytes: [u8; 8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(16);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

pub(crate) struct TempFileWriter {
    file: Option<File>,
    temp_path: std::path::PathBuf,
}

impl TempFileWriter {
    pub(crate) fn file_mut(&mut self) -> Result<&mut File, VnCoreError> {
        // Always `Some` until `commit` or `cleanup`.
        self.file
            .as_mut()
            .ok_or_else(|| VnCoreError::Failure("temp file already consumed".to_owned()))
    }

    pub(crate) fn cleanup(mut self) {
        self.file.take();
        let _ = fs::remove_file(&self.temp_path);
    }

    pub(crate) fn commit(mut self, destination: &Path) -> Result<(), VnCoreError> {
        self.file.take();
        if let Err(err) = fs::rename(&self.temp_path, destination) {
            let _ = fs::remove_file(&self.temp_path);
            return Err(VnCoreError::Failure(format!(
                "commit temp file {}: {err}",
                destination.display()
            )));
        }
        Ok(())
    }
}

pub(crate) fn create_temp_file_near(destination: &Path) -> Result<TempFileWriter, VnCoreError> {
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| VnCoreError::Failure(format!("create parent dir: {e}")))?;
    }
    let mut nonce = [0u8; 8];
    fill_random(&mut nonce)?;
    let file_name = destination
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("tmp");
    let temp_path = destination.with_file_name(format!("{file_name}.{}.tmp", hex_8(nonce)));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&temp_path)
        .map_err(|e| VnCoreError::Failure(format!("create temp file: {e}")))?;
    Ok(TempFileWriter {
        file: Some(file),
        temp_path,
    })
}

#[cfg(test)]
mod tests {
    use aes_gcm::KeyInit as _;

    use super::*;

    #[test]
    fn public_blob_nonce_aad_and_geometry_and_roundtrip() {
        let sid = [
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB,
        ];
        let (nonce, aad) = build_public_blob_nonce_aad(&sid, 1, 1234, true);
        assert_eq!(
            nonce,
            [
                0x00, 0x11, 0x22, 0x33, 0x45, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB
            ]
        );
        assert_eq!(&aad[..8], b"VNPBLOB1");
        assert_eq!(compute_public_blob_geometry(65589).plain_length, 65537);
        assert!(validate_encrypted_attachment_length(
            1_048_577, 1_048_649, 1_048_576
        ));

        let cipher = Aes256Gcm::new_from_slice(&[7u8; 32]).unwrap();
        let sealed = seal_vault_bytes(&cipher, b"hello vault").unwrap();
        assert_eq!(
            open_vault_bytes(&cipher, &sealed).unwrap().as_slice(),
            b"hello vault"
        );
        let mut tampered = sealed.clone();
        *tampered.last_mut().unwrap() ^= 0xFF;
        assert!(open_vault_bytes(&cipher, &tampered).is_err());
    }
}
