//! Encrypted chunked chat repository, context pruning (`21` msg / `64k`), and 64-slot coalescing save queue.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::error::VnCoreError;
use crate::seam::{FileReplacer, SecretProtector};
use crate::settings::{protect_string, unprotect_string};

/// Number of messages stored per encrypted chunk file (`EncryptedChatRepository.ChunkSize`).
pub const CHAT_CHUNK_SIZE: usize = 32;
/// Maximum messages retained in AI request context (`ChatSession.RequestContext`).
pub const MAX_CONTEXT_MESSAGES: usize = 21;
/// Maximum total characters retained in AI request context (`64,000`).
pub const MAX_CONTEXT_CHARS: usize = 64_000;
/// Maximum distinct pending/failed conversations in [`ChatSaveQueue`].
pub const MAX_CHAT_SAVE_QUEUE: usize = 64;

/// Single conversation message (`SpotlightAiMessage`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SpotlightAiMessage {
    /// `"user"` or `"assistant"`.
    pub role: String,
    /// Message text content.
    pub content: String,
    /// Optional raw Gemini `parts` preserved for thought signatures.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gemini_parts: Option<Vec<Value>>,
    /// True if assistant response was interrupted before completion.
    #[serde(default)]
    pub is_incomplete: bool,
}

impl SpotlightAiMessage {
    /// Creates a complete message without Gemini parts.
    #[must_use]
    pub fn new(role: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            content: content.into(),
            gemini_parts: None,
            is_incomplete: false,
        }
    }
}

/// Full or paged conversation payload (`SpotlightSavedChat`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SpotlightSavedChat {
    /// 32-char lowercase/uppercase hex GUID (`N` format).
    pub id: String,
    /// AI provider name (`OpenAI`, `Gemini`, `Claude`, `DeepSeek`).
    #[serde(default)]
    pub provider: String,
    /// Configured model ID.
    #[serde(default)]
    pub model: String,
    /// Unsent draft input text.
    #[serde(default)]
    pub draft: String,
    /// Last updated UTC timestamp in .NET `DateTime.Ticks`.
    #[serde(default)]
    pub updated_utc_ticks: i64,
    /// Messages in this page or tail append.
    #[serde(default)]
    pub messages: Vec<SpotlightAiMessage>,
    /// Starting message index of `messages` within the full conversation.
    #[serde(default)]
    pub message_offset: usize,
    /// Total message count across the entire stored conversation.
    #[serde(default)]
    pub total_messages: usize,
}

impl SpotlightSavedChat {
    /// Derives display title matching `SpotlightSavedChat.Title` (`ChatModels.cs:21-31`).
    #[must_use]
    pub fn title(&self) -> String {
        spotlight_saved_chat_title(&self.messages)
    }
}

/// Derives conversation title from the first `"user"` message (capped at 64 UTF-16 units without splitting surrogates).
#[must_use]
pub fn spotlight_saved_chat_title(messages: &[SpotlightAiMessage]) -> String {
    let Some(first_user) = messages.iter().find(|m| m.role == "user") else {
        return "…".to_owned();
    };
    let line = first_user.content.split(['\r', '\n']).next().unwrap_or("");
    let mut utf16_len = 0usize;
    let mut end_byte = 0usize;
    for (idx, ch) in line.char_indices() {
        let step = ch.len_utf16();
        if utf16_len + step > 64 {
            break;
        }
        utf16_len += step;
        end_byte = idx + ch.len_utf8();
    }
    line[..end_byte].to_owned()
}

/// Prunes conversation history for an AI API request (`ChatSession.RequestContext`).
#[must_use]
pub fn prune_chat_request_context(messages: &[SpotlightAiMessage]) -> Vec<SpotlightAiMessage> {
    let mut kept_indices = [0usize; MAX_CONTEXT_MESSAGES];
    let mut kept_len = 0usize;
    let mut characters = 0usize;
    let mut i = messages.len();
    while i > 0 {
        i -= 1;
        let msg = &messages[i];
        if msg.is_incomplete {
            if i > 0 && messages[i - 1].role == "user" {
                i -= 1;
            }
            continue;
        }
        let msg_chars = if msg.content.is_ascii() {
            msg.content.len()
        } else {
            msg.content.encode_utf16().count()
        };
        if kept_len >= MAX_CONTEXT_MESSAGES
            || (kept_len > 1 && characters + msg_chars > MAX_CONTEXT_CHARS)
        {
            break;
        }
        kept_indices[kept_len] = i;
        kept_len += 1;
        characters += msg_chars;
    }
    while kept_len > 0 && messages[kept_indices[kept_len - 1]].role != "user" {
        kept_len -= 1;
    }
    let mut history = Vec::with_capacity(kept_len);
    for &idx in kept_indices[..kept_len].iter().rev() {
        history.push(messages[idx].clone());
    }
    history
}

/// Conversation summary entry (`ChatSummary`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ChatSummary {
    /// Conversation GUID (`N` format).
    pub id: String,
    /// Provider name.
    pub provider: String,
    /// Model ID.
    pub model: String,
    /// Derived title.
    pub title: String,
    /// Last message preview (`<= 160` UTF-16 units).
    pub preview: String,
    /// Last update UTC timestamp in .NET `DateTime.Ticks`.
    pub updated_utc_ticks: i64,
    /// Total message count.
    pub message_count: usize,
}

/// Recovery diagnostic recorded when `index.enc` needed `.bak` recovery or remained corrupt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ChatRecoveryIssue {
    /// Conversation ID.
    pub chat_id: String,
    /// `true` if restored from `index.enc.bak`; `false` if both generations were unreadable.
    pub recovered_from_backup: bool,
}

/// Paged conversation listing (`ChatPage`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ChatPage {
    /// Summaries in the requested page.
    pub items: Vec<ChatSummary>,
    /// Total healthy conversations in repository.
    pub total_count: usize,
    /// Any recovery issues observed during initialization.
    pub recovery_issues: Vec<ChatRecoveryIssue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ChunkMeta {
    file: String,
    hash: String,
    count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ChatManifest {
    summary: ChatSummary,
    draft: String,
    chunks: Vec<ChunkMeta>,
}

/// Coalescing `64`-slot save queue preserving failed snapshots until explicit flush (`ChatSession`).
#[derive(Debug, Default)]
pub struct ChatSaveQueue {
    pending_order: VecDeque<String>,
    pending_saves: HashMap<String, SpotlightSavedChat>,
    failed_saves: HashMap<String, (SpotlightSavedChat, String)>,
}

impl ChatSaveQueue {
    /// Creates an empty 64-slot save queue.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Enqueues or coalesces a conversation snapshot (rejecting new IDs above `64` slots).
    ///
    /// # Errors
    /// Returns `VnCoreError::LimitExceeded` when `pending + failed >= 64` for a new `chat.id`.
    pub fn enqueue(&mut self, chat: SpotlightSavedChat) -> Result<(), VnCoreError> {
        let is_known =
            self.pending_saves.contains_key(&chat.id) || self.failed_saves.contains_key(&chat.id);
        if !is_known && self.pending_saves.len() + self.failed_saves.len() >= MAX_CHAT_SAVE_QUEUE {
            return Err(VnCoreError::LimitExceeded(
                "Chat persistence queue is full; retry saving.",
            ));
        }
        self.failed_saves.remove(&chat.id);
        if !self.pending_saves.contains_key(&chat.id) {
            self.pending_order.push_back(chat.id.clone());
        }
        self.pending_saves.insert(chat.id.clone(), chat);
        Ok(())
    }

    /// Pops the next pending snapshot to persist.
    pub fn pop_next(&mut self) -> Option<SpotlightSavedChat> {
        while let Some(id) = self.pending_order.pop_front() {
            if let Some(chat) = self.pending_saves.remove(&id) {
                return Some(chat);
            }
        }
        None
    }

    /// Records a failed save snapshot unless a newer snapshot for the same ID was queued.
    pub fn record_failure(&mut self, chat: SpotlightSavedChat, err: String) {
        if !self.pending_saves.contains_key(&chat.id) {
            self.failed_saves.insert(chat.id.clone(), (chat, err));
        }
    }

    /// Re-queues all failed snapshots for retry on explicit flush.
    pub fn requeue_failed(&mut self) -> usize {
        let mut count = 0usize;
        for (id, (chat, _)) in self.failed_saves.drain() {
            if !self.pending_saves.contains_key(&id) {
                self.pending_order.push_back(id.clone());
            }
            self.pending_saves.insert(id, chat);
            count += 1;
        }
        count
    }

    /// Returns stored failed error messages if any.
    #[must_use]
    pub fn failed_errors(&self) -> Vec<String> {
        self.failed_saves
            .values()
            .map(|(_, err)| err.clone())
            .collect()
    }
}

/// Encrypted, chunked, backup-recovering chat storage (`EncryptedChatRepository`).
pub struct EncryptedChatStore<P: SecretProtector, R: FileReplacer> {
    root: PathBuf,
    protector: P,
    replacer: R,
    chats: HashMap<String, ChatManifest>,
    recovery_issues: HashMap<String, ChatRecoveryIssue>,
    catalog_dirty: bool,
    initialized: bool,
}

impl<P: SecretProtector, R: FileReplacer> EncryptedChatStore<P, R> {
    /// Creates a new repository rooted at `root`.
    #[must_use]
    pub fn new(root: PathBuf, protector: P, replacer: R) -> Self {
        Self {
            root,
            protector,
            replacer,
            chats: HashMap::new(),
            recovery_issues: HashMap::new(),
            catalog_dirty: false,
            initialized: false,
        }
    }

    /// Initializes in-memory index, recovering damaged `index.enc` files from `.bak` or quarantining corrupt files.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` on fatal directory/filesystem errors or legacy migration I/O outage.
    pub fn ensure_initialized(
        &mut self,
        legacy_chats: &[SpotlightSavedChat],
    ) -> Result<(), VnCoreError> {
        if self.initialized {
            return Ok(());
        }
        fs::create_dir_all(&self.root)
            .map_err(|e| VnCoreError::Failure(format!("failed to create chat root: {e}")))?;
        self.chats.clear();
        self.recovery_issues.clear();

        if self.try_load_fast_catalog()? {
            self.initialized = true;
            return Ok(());
        }

        self.invalidate_catalog()?;
        if !self.root.join("ready").exists() {
            for chat in legacy_chats {
                self.save_core(chat)?;
            }
            let enc_ready = protect_string("1", &self.protector)?;
            self.write_atomic(&self.root.join("ready"), &enc_ready, false)?;
        }

        self.recover_all_directories()?;
        self.initialized = true;
        Ok(())
    }

    fn try_load_fast_catalog(&mut self) -> Result<bool, VnCoreError> {
        let ready = self.root.join("ready");
        let dirty = self.root.join("catalog.dirty");
        let catalog = self.root.join("catalog.enc");
        if !ready.exists() || dirty.exists() || !catalog.exists() {
            return Ok(false);
        }
        let Ok(manifests) = self.read_encrypted_json::<Vec<ChatManifest>>(&catalog) else {
            return Ok(false);
        };
        for manifest in manifests {
            let id = manifest.summary.id.clone();
            if validate_guid_n(&id).is_err()
                || validate_manifest(&manifest, &id).is_err()
                || self.chats.contains_key(&id)
            {
                self.chats.clear();
                return Ok(false);
            }
            let index = self.root.join(&id).join("index.enc");
            if !index
                .try_exists()
                .map_err(|e| VnCoreError::Failure(format!("inspect chat index: {e}")))?
                && !self.restore_catalog_index(&index, &manifest)?
            {
                self.chats.clear();
                return Ok(false);
            }
            self.chats.insert(id, manifest);
        }
        Ok(true)
    }

    fn restore_catalog_index(
        &mut self,
        index: &Path,
        manifest: &ChatManifest,
    ) -> Result<bool, VnCoreError> {
        // A clean catalog holds the latest generation. Fall back to .bak only if
        // the chunks referenced by this generation are unavailable.
        for chunk in &manifest.chunks {
            if self.read_chunk(&manifest.summary.id, chunk).is_err() {
                return Ok(false);
            }
        }
        let json = Zeroizing::new(
            serde_json::to_string(manifest)
                .map_err(|e| VnCoreError::Failure(format!("serialize chat index: {e}")))?,
        );
        let encrypted = protect_string(&json, &self.protector)?;
        self.write_atomic(index, &encrypted, false)?;
        Ok(true)
    }

    fn recover_all_directories(&mut self) -> Result<(), VnCoreError> {
        let entries = fs::read_dir(&self.root)
            .map_err(|e| VnCoreError::Failure(format!("failed to scan chat root: {e}")))?;
        for entry in entries {
            let entry =
                entry.map_err(|e| VnCoreError::Failure(format!("read chat directory: {e}")))?;
            if !entry
                .file_type()
                .map_err(|e| VnCoreError::Failure(format!("inspect chat directory: {e}")))?
                .is_dir()
            {
                continue;
            }
            let id = entry.file_name().to_string_lossy().into_owned();
            if validate_guid_n(&id).is_err() {
                continue;
            }
            let index_path = entry.path().join("index.enc");
            self.load_or_recover_manifest(&id, &index_path)?;
        }
        Ok(())
    }

    fn load_or_recover_manifest(&mut self, id: &str, index_path: &Path) -> Result<(), VnCoreError> {
        if let Ok(manifest) = self.read_encrypted_json::<ChatManifest>(index_path)
            && validate_manifest(&manifest, id).is_ok()
        {
            self.chats.insert(id.to_owned(), manifest);
            return Ok(());
        }
        self.try_recover_from_backup(id, index_path)
    }

    fn try_recover_from_backup(&mut self, id: &str, index_path: &Path) -> Result<(), VnCoreError> {
        let backup_path = index_path.with_extension("enc.bak");
        let Ok(manifest) = self.validate_backup_manifest(id, &backup_path) else {
            self.recovery_issues.insert(
                id.to_owned(),
                ChatRecoveryIssue {
                    chat_id: id.to_owned(),
                    recovered_from_backup: false,
                },
            );
            return Ok(());
        };
        if index_path
            .try_exists()
            .map_err(|e| VnCoreError::Failure(format!("inspect chat index: {e}")))?
        {
            let corrupt_name = format!("index.enc.{}.corrupt", Self::next_hex_token()?);
            fs::copy(index_path, index_path.with_file_name(corrupt_name))
                .map_err(|e| VnCoreError::Failure(format!("preserve damaged chat index: {e}")))?;
        }
        let raw_bak = fs::read_to_string(&backup_path)
            .map_err(|e| VnCoreError::Failure(format!("read chat backup: {e}")))?;
        self.write_atomic(index_path, &raw_bak, false)?;
        self.recovery_issues.insert(
            id.to_owned(),
            ChatRecoveryIssue {
                chat_id: id.to_owned(),
                recovered_from_backup: true,
            },
        );
        self.chats.insert(id.to_owned(), manifest);
        Ok(())
    }

    fn validate_backup_manifest(
        &self,
        id: &str,
        backup_path: &Path,
    ) -> Result<ChatManifest, VnCoreError> {
        let manifest = self.read_encrypted_json::<ChatManifest>(backup_path)?;
        validate_manifest(&manifest, id)?;
        for chunk in &manifest.chunks {
            let _ = self.read_chunk(id, chunk)?;
        }
        Ok(manifest)
    }

    /// Lists a page of conversation summaries sorted by `(updated_utc_ticks DESC, id ASC)`.
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` if `offset < 0` or `count` not in `1..=100`.
    pub fn list(&mut self, offset: i32, count: i32) -> Result<ChatPage, VnCoreError> {
        if offset < 0 || !(1..=100).contains(&count) {
            return Err(VnCoreError::InvalidArg("invalid list offset/count"));
        }
        let mut summaries: Vec<&ChatSummary> = self.chats.values().map(|m| &m.summary).collect();
        summaries.sort_by(|a, b| {
            b.updated_utc_ticks
                .cmp(&a.updated_utc_ticks)
                .then_with(|| a.id.cmp(&b.id))
        });
        let total_count = summaries.len();
        let off = usize::try_from(offset).unwrap_or(0);
        let cnt = usize::try_from(count).unwrap_or(0);
        let items = summaries.into_iter().skip(off).take(cnt).cloned().collect();
        let recovery_issues = self.recovery_issues.values().cloned().collect();
        Ok(ChatPage {
            items,
            total_count,
            recovery_issues,
        })
    }

    /// Returns the most recently updated non-empty summary for `(provider, model)`.
    #[must_use]
    pub fn latest(&self, provider: &str, model: &str) -> Option<ChatSummary> {
        self.chats
            .values()
            .map(|m| &m.summary)
            .filter(|s| s.provider == provider && s.model == model && s.message_count > 0)
            .max_by_key(|s| s.updated_utc_ticks)
            .cloned()
    }

    /// Loads a page of messages (`[start..end)`) before index `before`.
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` on invalid GUID/bounds or `VnCoreError::Failure` if damaged/corrupt.
    pub fn load(
        &self,
        id: &str,
        before: usize,
        count: usize,
    ) -> Result<Option<SpotlightSavedChat>, VnCoreError> {
        validate_guid_n(id)?;
        if !(1..=100).contains(&count) {
            return Err(VnCoreError::InvalidArg("invalid load count"));
        }
        let Some(manifest) = self.chats.get(id) else {
            if self.recovery_issues.contains_key(id) {
                return Err(VnCoreError::Failure(
                    "This conversation is damaged; its files have been preserved for recovery."
                        .to_owned(),
                ));
            }
            return Ok(None);
        };
        let end = before.min(manifest.summary.message_count);
        let start = end.saturating_sub(count);
        let messages = self.read_message_range(id, &manifest.chunks, start..end)?;
        Ok(Some(SpotlightSavedChat {
            id: id.to_owned(),
            provider: manifest.summary.provider.clone(),
            model: manifest.summary.model.clone(),
            draft: manifest.draft.clone(),
            updated_utc_ticks: manifest.summary.updated_utc_ticks,
            messages,
            message_offset: start,
            total_messages: manifest.summary.message_count,
        }))
    }

    fn read_message_range(
        &self,
        id: &str,
        chunks: &[ChunkMeta],
        range: std::ops::Range<usize>,
    ) -> Result<Vec<SpotlightAiMessage>, VnCoreError> {
        let mut messages = Vec::with_capacity(range.end - range.start);
        let mut chunk_idx = range.start / CHAT_CHUNK_SIZE;
        while chunk_idx * CHAT_CHUNK_SIZE < range.end {
            let chunk = &chunks[chunk_idx];
            let batch = self.read_chunk(id, chunk)?;
            let skip_in_chunk = range.start.saturating_sub(chunk_idx * CHAT_CHUNK_SIZE);
            let take_end = (range.end - chunk_idx * CHAT_CHUNK_SIZE).min(batch.len());
            if skip_in_chunk < take_end {
                messages.extend_from_slice(&batch[skip_in_chunk..take_end]);
            }
            chunk_idx += 1;
        }
        Ok(messages)
    }

    /// Saves a full conversation or tail append starting at `chat.message_offset`.
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` on bad GUID/offset, or `VnCoreError::Failure` if damaged or I/O fails.
    pub fn save_chat(&mut self, chat: &SpotlightSavedChat) -> Result<(), VnCoreError> {
        self.save_core(chat)
    }

    fn validate_save_preconditions(&self, chat: &SpotlightSavedChat) -> Result<(), VnCoreError> {
        validate_guid_n(&chat.id)?;
        let unrecovered = self
            .recovery_issues
            .get(&chat.id)
            .is_some_and(|issue| !issue.recovered_from_backup);
        if unrecovered {
            return Err(VnCoreError::Failure(
                "Cannot overwrite a damaged conversation.".to_owned(),
            ));
        }
        let prev_count = self
            .chats
            .get(&chat.id)
            .map_or(0, |m| m.summary.message_count);
        if chat.message_offset > prev_count {
            return Err(VnCoreError::InvalidArg(
                "chat tail does not follow stored conversation",
            ));
        }
        Ok(())
    }

    fn save_core(&mut self, chat: &SpotlightSavedChat) -> Result<(), VnCoreError> {
        self.validate_save_preconditions(chat)?;
        let previous = self.chats.get(&chat.id).cloned();
        self.invalidate_catalog()?;
        let dir = self.root.join(&chat.id);
        fs::create_dir_all(&dir)
            .map_err(|e| VnCoreError::Failure(format!("failed to create chat dir: {e}")))?;

        let (mut chunks, tail) = self.build_tail_messages(chat, previous.as_ref())?;
        let prev_chunks = previous.as_ref().map(|p| p.chunks.as_slice());
        for slice in tail.chunks(CHAT_CHUNK_SIZE) {
            let old = prev_chunks.and_then(|c| c.get(chunks.len()));
            chunks.push(self.persist_tail_chunk(&dir, old, slice)?);
        }
        let manifest = build_saved_manifest(chat, previous.as_ref(), chunks.clone());
        let manifest_json = Zeroizing::new(
            serde_json::to_string(&manifest)
                .map_err(|e| VnCoreError::Failure(format!("manifest serialize failed: {e}")))?,
        );
        let enc_manifest = protect_string(&manifest_json, &self.protector)?;
        self.write_atomic(&dir.join("index.enc"), &enc_manifest, true)?;
        self.chats.insert(chat.id.clone(), manifest);
        cleanup_unreferenced_chunks(&dir, &chunks, previous.as_ref());
        Ok(())
    }

    fn build_tail_messages(
        &self,
        chat: &SpotlightSavedChat,
        previous: Option<&ChatManifest>,
    ) -> Result<(Vec<ChunkMeta>, Vec<SpotlightAiMessage>), VnCoreError> {
        let keep_chunks = chat.message_offset / CHAT_CHUNK_SIZE;
        let chunks: Vec<ChunkMeta> =
            previous.map_or_default(|p| p.chunks.iter().take(keep_chunks).cloned().collect());
        let mut tail = Vec::new();
        let rem = chat.message_offset % CHAT_CHUNK_SIZE;
        if rem != 0
            && let Some(prev) = previous
            && let Some(old_chunk) = prev.chunks.get(chunks.len())
        {
            let loaded = self.read_chunk(&chat.id, old_chunk)?;
            tail.extend(loaded.into_iter().take(rem));
        }
        tail.extend(chat.messages.iter().cloned());
        Ok((chunks, tail))
    }

    fn persist_tail_chunk(
        &mut self,
        dir: &Path,
        prev_chunk: Option<&ChunkMeta>,
        slice: &[SpotlightAiMessage],
    ) -> Result<ChunkMeta, VnCoreError> {
        let json_str = Zeroizing::new(
            serde_json::to_string(slice)
                .map_err(|e| VnCoreError::Failure(format!("chunk serialize failed: {e}")))?,
        );
        let hash = sha256_upper_hex(json_str.as_bytes());
        if let Some(old) = prev_chunk
            && old.hash == hash
        {
            return Ok(old.clone());
        }
        let encrypted = protect_string(&json_str, &self.protector)?;
        let file_name = format!("{}.enc", Self::next_hex_token()?);
        self.write_atomic(&dir.join(&file_name), &encrypted, false)?;
        Ok(ChunkMeta {
            file: file_name,
            hash,
            count: slice.len(),
        })
    }

    /// Deletes a conversation using tombstone rename + best-effort recursive delete.
    ///
    /// # Errors
    /// Returns `VnCoreError::InvalidArg` on invalid GUID or `VnCoreError::Failure` if rename fails.
    pub fn delete(&mut self, id: &str) -> Result<(), VnCoreError> {
        validate_guid_n(id)?;
        self.invalidate_catalog()?;
        let dir = self.root.join(id);
        if dir.exists() {
            let token = Self::next_hex_token()?;
            let tombstone = self.root.join(format!("{id}.{token}.deleted"));
            fs::rename(&dir, &tombstone)
                .map_err(|e| VnCoreError::Failure(format!("delete rename failed: {e}")))?;
            let _ = fs::remove_dir_all(&tombstone);
        }
        self.chats.remove(id);
        self.recovery_issues.remove(id);
        Ok(())
    }

    /// Flushes the encrypted `catalog.enc` summary index and clears `catalog.dirty`.
    ///
    /// # Errors
    /// Returns `VnCoreError::Failure` if writing `catalog.enc` fails.
    pub fn flush(&mut self) -> Result<(), VnCoreError> {
        if !self.catalog_dirty {
            return Ok(());
        }
        if self
            .recovery_issues
            .values()
            .any(|issue| !issue.recovered_from_backup)
        {
            return Ok(());
        }
        let all: Vec<&ChatManifest> = self.chats.values().collect();
        let json = Zeroizing::new(
            serde_json::to_string(&all)
                .map_err(|e| VnCoreError::Failure(format!("catalog serialize failed: {e}")))?,
        );
        let enc = protect_string(&json, &self.protector)?;
        self.write_atomic(&self.root.join("catalog.enc"), &enc, true)?;
        let _ = fs::remove_file(self.root.join("catalog.dirty"));
        self.catalog_dirty = false;
        Ok(())
    }

    fn invalidate_catalog(&mut self) -> Result<(), VnCoreError> {
        if self.catalog_dirty {
            return Ok(());
        }
        self.write_atomic(&self.root.join("catalog.dirty"), "1", false)?;
        self.catalog_dirty = true;
        Ok(())
    }

    fn read_encrypted_json<T: for<'de> Deserialize<'de>>(
        &self,
        path: &Path,
    ) -> Result<T, VnCoreError> {
        let raw = fs::read_to_string(path)
            .map_err(|e| VnCoreError::Failure(format!("failed to read encrypted record: {e}")))?;
        let plain = unprotect_string(&raw, &self.protector)?;
        serde_json::from_str(&plain)
            .map_err(|e| VnCoreError::Failure(format!("failed to parse encrypted JSON: {e}")))
    }

    fn read_chunk(
        &self,
        id: &str,
        chunk: &ChunkMeta,
    ) -> Result<Vec<SpotlightAiMessage>, VnCoreError> {
        let raw = fs::read_to_string(self.root.join(id).join(&chunk.file))
            .map_err(|e| VnCoreError::Failure(format!("failed to read chunk: {e}")))?;
        let plain = unprotect_string(&raw, &self.protector)?;
        let bytes = Zeroizing::new(plain.as_bytes().to_vec());
        if sha256_upper_hex(&bytes) != chunk.hash {
            return Err(VnCoreError::Failure(
                "Chat chunk does not match its committed manifest.".to_owned(),
            ));
        }
        let batch: Vec<SpotlightAiMessage> = serde_json::from_slice(&bytes)
            .map_err(|e| VnCoreError::Failure(format!("invalid chat chunk JSON: {e}")))?;
        if batch.len() != chunk.count {
            return Err(VnCoreError::Failure(
                "Invalid chat message count in chunk.".to_owned(),
            ));
        }
        Ok(batch)
    }

    fn write_atomic(
        &mut self,
        path: &Path,
        content: &str,
        keep_backup: bool,
    ) -> Result<(), VnCoreError> {
        let tmp = path.with_file_name(format!(
            "{}.{}.tmp",
            path.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
            Self::next_hex_token()?
        ));
        let write_res = (|| {
            fs::write(&tmp, content.as_bytes())
                .map_err(|e| VnCoreError::Failure(format!("temp write failed: {e}")))?;
            if keep_backup && path.exists() {
                let bak = path.with_extension("enc.bak");
                let tmp_str = tmp.to_string_lossy();
                let dst_str = path.to_string_lossy();
                let bak_str = bak.to_string_lossy();
                self.replacer
                    .replace_file_with_backup(&tmp_str, &dst_str, Some(&bak_str))?;
            } else {
                fs::rename(&tmp, path)
                    .map_err(|e| VnCoreError::Failure(format!("atomic rename failed: {e}")))?;
            }
            Ok(())
        })();
        if write_res.is_err() && tmp.exists() {
            let _ = fs::remove_file(&tmp);
        }
        write_res
    }

    fn next_hex_token() -> Result<String, VnCoreError> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes)
            .map_err(|e| VnCoreError::Failure(format!("random token failed: {e}")))?;
        Ok(crate::encode_hex_lower(&bytes))
    }
}

fn build_saved_manifest(
    chat: &SpotlightSavedChat,
    previous: Option<&ChatManifest>,
    chunks: Vec<ChunkMeta>,
) -> ChatManifest {
    let total = chat.message_offset.saturating_add(chat.messages.len());
    let preview = build_preview_text(chat, previous);
    let title = if chat.message_offset == 0 {
        chat.title()
    } else {
        previous.map_or_else(|| chat.title(), |p| p.summary.title.clone())
    };
    ChatManifest {
        summary: ChatSummary {
            id: chat.id.clone(),
            provider: chat.provider.clone(),
            model: chat.model.clone(),
            title,
            preview,
            updated_utc_ticks: chat.updated_utc_ticks,
            message_count: total,
        },
        draft: chat.draft.clone(),
        chunks,
    }
}

fn build_preview_text(chat: &SpotlightSavedChat, previous: Option<&ChatManifest>) -> String {
    let raw = chat
        .messages
        .last()
        .map(|m| m.content.as_str())
        .or_else(|| previous.map(|p| p.summary.preview.as_str()))
        .unwrap_or("");
    let capped = super::wsearch::clamp_utf16_units(raw, 160);
    capped.replace("\r\n", " ").replace(['\r', '\n'], " ")
}

fn cleanup_unreferenced_chunks(dir: &Path, chunks: &[ChunkMeta], previous: Option<&ChatManifest>) {
    let mut retained: HashSet<&str> = chunks.iter().map(|c| c.file.as_str()).collect();
    if let Some(prev) = previous {
        retained.extend(prev.chunks.iter().map(|c| c.file.as_str()));
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if name_str == "index.enc"
            || !Path::new(name_str)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("enc"))
            || retained.contains(name_str)
        {
            continue;
        }
        let _ = fs::remove_file(entry.path());
    }
}

/// Validates a 32-character hexadecimal GUID string (`Guid.TryParseExact(id, "N")`).
///
/// # Errors
/// Returns `VnCoreError::InvalidArg` if `id` is not 32 ASCII hex digits.
pub fn validate_guid_n(id: &str) -> Result<(), VnCoreError> {
    if id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(VnCoreError::InvalidArg("Invalid conversation identifier."))
    }
}

fn validate_manifest(manifest: &ChatManifest, expected_id: &str) -> Result<(), VnCoreError> {
    if manifest.summary.id != expected_id {
        return Err(VnCoreError::Failure("manifest ID mismatch".to_owned()));
    }
    let mut total = 0usize;
    for (idx, chunk) in manifest.chunks.iter().enumerate() {
        if !(1..=CHAT_CHUNK_SIZE).contains(&chunk.count)
            || chunk.hash.len() != 64
            || !Path::new(&chunk.file)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("enc"))
        {
            return Err(VnCoreError::Failure("invalid chunk metadata".to_owned()));
        }
        let stem = &chunk.file[..chunk.file.len() - 4];
        validate_guid_n(stem)?;
        if idx + 1 < manifest.chunks.len() && chunk.count != CHAT_CHUNK_SIZE {
            return Err(VnCoreError::Failure(
                "non-final chunk is partial".to_owned(),
            ));
        }
        total = total.saturating_add(chunk.count);
    }
    if total != manifest.summary.message_count {
        return Err(VnCoreError::Failure("chunk count sum mismatch".to_owned()));
    }
    Ok(())
}

/// Computes uppercase SHA-256 hex digest of `bytes` (`Convert.ToHexString(SHA256.HashData(bytes))`).
#[must_use]
pub fn sha256_upper_hex(bytes: &[u8]) -> String {
    const HEX_UPPER: &[u8; 16] = b"0123456789ABCDEF";
    let digest = Sha256::digest(bytes);
    let mut buf = [0u8; 64];
    for (i, &b) in digest.iter().enumerate() {
        buf[i * 2] = HEX_UPPER[(b >> 4) as usize];
        buf[i * 2 + 1] = HEX_UPPER[(b & 0x0F) as usize];
    }
    std::str::from_utf8(&buf).unwrap_or_default().to_owned()
}

const DOTNET_UNIX_EPOCH_TICKS: i64 = 621_355_968_000_000_000;
const TICKS_PER_SECOND: i64 = 10_000_000;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LegacySavedChatDto {
    id: String,
    #[serde(default)]
    provider: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    draft: String,
    #[serde(default)]
    updated_utc_ticks: i64,
    #[serde(default)]
    updated_utc: Option<String>,
    messages: Option<Vec<Option<SpotlightAiMessage>>>,
    #[serde(default)]
    message_offset: usize,
    #[serde(default)]
    total_messages: usize,
}

/// Parses an ISO-8601 UTC/offset timestamp string (`ChatModels.cs:17`) into .NET `DateTime.Ticks`.
#[must_use]
pub fn parse_iso8601_utc_to_dotnet_ticks(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.len() < 19 || !s.is_ascii() || !has_iso8601_delimiters(s.as_bytes()) {
        return None;
    }
    let (y, m, d) = (
        s[0..4].parse::<i64>().ok()?,
        s[5..7].parse::<i64>().ok()?,
        s[8..10].parse::<i64>().ok()?,
    );
    let (hh, mm, ss) = (
        s[11..13].parse::<i64>().ok()?,
        s[14..16].parse::<i64>().ok()?,
        s[17..19].parse::<i64>().ok()?,
    );
    if !(1..=12).contains(&m) || d < 1 || d > max_month_days(y, m) || hh > 23 || mm > 59 || ss > 59
    {
        return None;
    }
    let (frac_ticks, tz_secs) = parse_iso_fraction_and_tz(&s[19..])?;
    let unix_secs = days_from_civil(y, m, d)
        .checked_mul(86_400)?
        .checked_add(hh * 3600 + mm * 60 + ss)?
        .checked_sub(tz_secs)?;
    DOTNET_UNIX_EPOCH_TICKS
        .checked_add(unix_secs.checked_mul(TICKS_PER_SECOND)?)?
        .checked_add(frac_ticks)
}

const fn has_iso8601_delimiters(b: &[u8]) -> bool {
    matches!(b[10], b'T' | b't' | b' ')
        && b[4] == b'-'
        && b[7] == b'-'
        && b[13] == b':'
        && b[16] == b':'
}

fn parse_iso_fraction_and_tz(tail: &str) -> Option<(i64, i64)> {
    let (frac_ticks, tz_tail) = if let Some(rest) = tail.strip_prefix('.') {
        let digits_end = rest
            .bytes()
            .position(|b| !b.is_ascii_digit())
            .unwrap_or(rest.len());
        if digits_end == 0 {
            return None;
        }
        (
            scale_fraction_to_ticks(&rest[..digits_end]),
            &rest[digits_end..],
        )
    } else {
        (0, tail)
    };
    let tz_secs = parse_iso_tz_offset_secs(tz_tail)?;
    Some((frac_ticks, tz_secs))
}

fn scale_fraction_to_ticks(digits: &str) -> i64 {
    let mut ticks = 0i64;
    let mut weight = 1_000_000i64;
    for b in digits.bytes().take(7) {
        ticks += i64::from(b - b'0') * weight;
        weight /= 10;
    }
    ticks
}

fn parse_iso_tz_offset_secs(tz: &str) -> Option<i64> {
    if tz.is_empty() || tz.eq_ignore_ascii_case("Z") {
        return Some(0);
    }
    let sign = match tz.as_bytes()[0] {
        b'+' => 1i64,
        b'-' => -1i64,
        _ => return None,
    };
    let rest = &tz[1..];
    let (hh, mm) = if let Some((h_s, m_s)) = rest.split_once(':') {
        (h_s.parse::<i64>().ok()?, m_s.parse::<i64>().ok()?)
    } else if rest.len() == 4 {
        (
            rest[..2].parse::<i64>().ok()?,
            rest[2..].parse::<i64>().ok()?,
        )
    } else if rest.len() == 2 {
        (rest.parse::<i64>().ok()?, 0)
    } else {
        return None;
    };
    if !(0..=23).contains(&hh) || !(0..=59).contains(&mm) {
        return None;
    }
    Some(sign * (hh * 3600 + mm * 60))
}

const fn max_month_days(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

const fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m_adj = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * m_adj + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Decrypts and parses a legacy DPAPI `"enc:..."` `spotlight-chats.enc` payload into [`SpotlightSavedChat`] entries.
///
/// # Errors
/// Returns [`VnCoreError::Failure`] or [`VnCoreError::Unauthorized`] if decryption, JSON structure, or timestamps fail validation.
pub fn parse_legacy_spotlight_chats_payload(
    raw_text: &str,
    protector: &impl SecretProtector,
) -> Result<Vec<SpotlightSavedChat>, VnCoreError> {
    let trimmed = raw_text.trim();
    if trimmed.is_empty() {
        return Err(VnCoreError::Failure(
            "legacy chat payload is empty".to_owned(),
        ));
    }
    let plain = Zeroizing::new(unprotect_string(trimmed, protector)?);
    let dtos: Vec<LegacySavedChatDto> = serde_json::from_str(&plain)
        .map_err(|e| VnCoreError::Failure(format!("invalid legacy chat JSON: {e}")))?;
    dtos.into_iter().map(convert_legacy_chat_dto).collect()
}

fn convert_legacy_chat_dto(dto: LegacySavedChatDto) -> Result<SpotlightSavedChat, VnCoreError> {
    let raw_msgs = dto
        .messages
        .ok_or_else(|| VnCoreError::Failure("legacy chat missing Messages list".to_owned()))?;
    let mut messages = Vec::with_capacity(raw_msgs.len());
    for opt in raw_msgs {
        messages.push(
            opt.ok_or_else(|| {
                VnCoreError::Failure("legacy chat contains null message".to_owned())
            })?,
        );
    }
    let updated_utc_ticks = if dto.updated_utc_ticks > 0 {
        dto.updated_utc_ticks
    } else if let Some(iso) = dto.updated_utc.as_deref() {
        parse_iso8601_utc_to_dotnet_ticks(iso)
            .ok_or_else(|| VnCoreError::Failure("invalid legacy chat UpdatedUtc".to_owned()))?
    } else {
        0
    };
    Ok(SpotlightSavedChat {
        id: dto.id,
        provider: dto.provider,
        model: dto.model,
        draft: dto.draft,
        updated_utc_ticks,
        messages,
        message_offset: dto.message_offset,
        total_messages: dto.total_messages,
    })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    struct TestProtector;
    impl SecretProtector for TestProtector {
        fn protect(&self, plaintext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
            Ok(plaintext.iter().map(|b| b ^ 0x5A).collect())
        }
        fn unprotect(&self, ciphertext: &[u8]) -> Result<Vec<u8>, VnCoreError> {
            Ok(ciphertext.iter().map(|b| b ^ 0x5A).collect())
        }
    }

    struct TestReplacer;
    impl FileReplacer for TestReplacer {
        fn replace_file(&self, temp_source: &str, destination: &str) -> Result<(), VnCoreError> {
            self.replace_file_with_backup(temp_source, destination, None)
        }

        fn replace_file_with_backup(
            &self,
            temp_source: &str,
            destination: &str,
            backup_destination: Option<&str>,
        ) -> Result<(), VnCoreError> {
            let dst = Path::new(destination);
            if let Some(bak) = backup_destination
                && dst.exists()
            {
                let _ = fs::copy(dst, bak);
            }
            fs::rename(temp_source, destination).map_err(|e| VnCoreError::Failure(e.to_string()))
        }
    }

    #[test]
    fn title_and_request_context_pruning_match_baseline() {
        let prefix63 = "a".repeat(63);
        let msg = SpotlightAiMessage::new("user", format!("{prefix63}\u{1F680}rest"));
        assert_eq!(spotlight_saved_chat_title(&[msg]), prefix63);

        let msgs = vec![
            SpotlightAiMessage::new("user", "u1"),
            SpotlightAiMessage::new("assistant", "a1"),
            SpotlightAiMessage::new("user", "u2"),
            SpotlightAiMessage {
                role: "assistant".to_owned(),
                content: "partial".to_owned(),
                gemini_parts: None,
                is_incomplete: true,
            },
        ];
        let pruned = prune_chat_request_context(&msgs);
        assert_eq!(pruned.len(), 2);
        assert_eq!(pruned[0].content, "u1");
        assert_eq!(pruned[1].content, "a1");
    }

    fn make_sample_chat(
        chat_id: &str,
        range: std::ops::Range<usize>,
        offset: usize,
    ) -> SpotlightSavedChat {
        SpotlightSavedChat {
            id: chat_id.to_owned(),
            provider: "OpenAI".to_owned(),
            model: "gpt-4o".to_owned(),
            draft: "d1".to_owned(),
            updated_utc_ticks: 100 + i64::try_from(offset).unwrap_or(0),
            messages: range
                .map(|i| {
                    SpotlightAiMessage::new(
                        if i % 2 == 0 { "user" } else { "assistant" },
                        format!("msg-{i}"),
                    )
                })
                .collect(),
            message_offset: offset,
            total_messages: 0,
        }
    }

    #[test]
    fn legacy_payload_decrypt_and_iso8601_timestamps() {
        let ticks_epoch = parse_iso8601_utc_to_dotnet_ticks("1970-01-01T00:00:00Z").unwrap();
        assert_eq!(ticks_epoch, DOTNET_UNIX_EPOCH_TICKS);
        let ticks_offset =
            parse_iso8601_utc_to_dotnet_ticks("2026-11-28T10:30:00.5+02:00").unwrap();
        let ticks_utc = parse_iso8601_utc_to_dotnet_ticks("2026-11-28T08:30:00.5000000Z").unwrap();
        assert_eq!(ticks_offset, ticks_utc);

        let chat_id = "abcdef0123456789abcdef0123456789";
        let raw_json = format!(
            r#"[{{"Id":"{chat_id}","Provider":"OpenAI","Model":"gpt-4o","Draft":"hi","UpdatedUtc":"2026-11-28T08:30:00.5000000Z","Messages":[{{"Role":"user","Content":"hello"}}]}}]"#
        );
        let sealed = protect_string(&raw_json, &TestProtector).unwrap();
        let parsed = parse_legacy_spotlight_chats_payload(&sealed, &TestProtector).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].id, chat_id);
        assert_eq!(parsed[0].updated_utc_ticks, ticks_utc);
        assert_eq!(parsed[0].messages[0].content, "hello");

        assert!(parse_legacy_spotlight_chats_payload(&raw_json, &TestProtector).is_err());
        assert!(parse_legacy_spotlight_chats_payload("enc:!!!bad", &TestProtector).is_err());
    }

    #[test]
    #[cfg_attr(miri, ignore)] // Host filesystem temp_dir / CreateFileW not available under Miri isolation.
    fn encrypted_chat_store_chunks_recovers_bak_and_blocks_corrupt_overwrite() {
        let root = std::env::temp_dir().join(format!("vnotch-chat-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mut store = EncryptedChatStore::new(root.clone(), TestProtector, TestReplacer);
        store.ensure_initialized(&[]).unwrap();
        let chat_id = "0123456789abcdef0123456789abcdef";
        store
            .save_chat(&make_sample_chat(chat_id, 0..70, 0))
            .unwrap();
        store
            .save_chat(&make_sample_chat(chat_id, 70..75, 70))
            .unwrap();
        store.flush().unwrap();

        let page = store.load(chat_id, 40, 10).unwrap().unwrap();
        assert_eq!(page.total_messages, 75);
        assert_eq!(page.message_offset, 30);
        assert_eq!(page.messages[0].content, "msg-30");

        fs::write(root.join(chat_id).join("index.enc"), "BAD").unwrap();
        fs::write(root.join("catalog.enc"), "BAD").unwrap();
        let mut store2 = EncryptedChatStore::new(root.clone(), TestProtector, TestReplacer);
        store2.ensure_initialized(&[]).unwrap();
        let list = store2.list(0, 10).unwrap();
        assert_eq!(list.total_count, 1);
        assert!(list.recovery_issues[0].recovered_from_backup);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn clean_catalog_restores_missing_index_without_losing_newest_turn() {
        let root = std::env::temp_dir().join(format!("vn-chat-index-clean-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let id = "0123456789abcdef0123456789abcdef";
        let mut store = EncryptedChatStore::new(root.clone(), TestProtector, TestReplacer);
        store.ensure_initialized(&[]).unwrap();
        store.save_chat(&make_sample_chat(id, 0..4, 0)).unwrap();
        store.save_chat(&make_sample_chat(id, 4..6, 4)).unwrap();
        store.flush().unwrap();
        let index = root.join(id).join("index.enc");
        fs::remove_file(&index).unwrap();
        let mut reopened = EncryptedChatStore::new(root.clone(), TestProtector, TestReplacer);
        reopened.ensure_initialized(&[]).unwrap();
        assert!(index.is_file());
        assert_eq!(reopened.load(id, 6, 6).unwrap().unwrap().messages.len(), 6);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn missing_index_recovers_backup_before_catalog_rebuild() {
        let root = std::env::temp_dir().join(format!("vn-missing-index-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let id = "0123456789abcdef0123456789abcdef";
        let mut store = EncryptedChatStore::new(root.clone(), TestProtector, TestReplacer);
        store.ensure_initialized(&[]).unwrap();
        store.save_chat(&make_sample_chat(id, 0..4, 0)).unwrap();
        store.save_chat(&make_sample_chat(id, 4..6, 4)).unwrap();
        let index = root.join(id).join("index.enc");
        fs::remove_file(&index).unwrap();
        let mut reopened = EncryptedChatStore::new(root.clone(), TestProtector, TestReplacer);
        reopened.ensure_initialized(&[]).unwrap();
        assert_eq!(reopened.load(id, 4, 4).unwrap().unwrap().messages.len(), 4);
        assert!(index.is_file());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn encrypted_chat_store_restart_preserves_chunk0() {
        let root = std::env::temp_dir().join(format!("vnotch-chat-restart-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let chat_id = "fedcba9876543210fedcba9876543210";
        let mut s1 = EncryptedChatStore::new(root.clone(), TestProtector, TestReplacer);
        s1.ensure_initialized(&[]).unwrap();
        s1.save_chat(&make_sample_chat(chat_id, 0..32, 0)).unwrap();
        drop(s1);

        let mut s2 = EncryptedChatStore::new(root.clone(), TestProtector, TestReplacer);
        s2.ensure_initialized(&[]).unwrap();
        s2.save_chat(&make_sample_chat(chat_id, 32..35, 32))
            .unwrap();
        let page = s2.load(chat_id, 35, 40).unwrap().unwrap();
        assert_eq!(page.total_messages, 35);
        assert_eq!(page.messages[0].content, "msg-0");
        assert_eq!(page.messages[34].content, "msg-34");
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(miri)]
    const CHAT_VEC_CAP: usize = 6;
    #[cfg(not(miri))]
    const CHAT_VEC_CAP: usize = 30;

    proptest! {
        #![proptest_config(super::super::miri_safe_proptest_config())]
        #[test]
        fn title_and_prune_respect_caps(
            contents in proptest::collection::vec(super::super::arb_unicode_string(100), 0..CHAT_VEC_CAP)
        ) {
            let msgs: Vec<SpotlightAiMessage> = contents
                .into_iter()
                .enumerate()
                .map(|(i, c)| SpotlightAiMessage::new(if i % 2 == 0 { "user" } else { "assistant" }, c))
                .collect();
            let title = spotlight_saved_chat_title(&msgs);
            prop_assert!(title.encode_utf16().count() <= 64);
            let pruned = prune_chat_request_context(&msgs);
            prop_assert!(pruned.len() <= MAX_CONTEXT_MESSAGES);
            if let Some(first) = pruned.first() {
                prop_assert_eq!(&first.role, "user");
            }
        }
    }
}
