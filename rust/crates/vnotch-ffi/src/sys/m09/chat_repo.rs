//! Single-writer serial encrypted chat repository actor (`tokio::sync::mpsc(128)` + `ChatSaveQueue(64)`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use parking_lot::Mutex;
use tokio::sync::{mpsc, oneshot};
use vnotch_core::VnCoreError;
use vnotch_core::spotlight::{
    ChatPage, ChatSaveQueue, ChatSummary, EncryptedChatStore, SpotlightSavedChat,
    parse_legacy_spotlight_chats_payload, validate_guid_n,
};
use zeroize::Zeroizing;

use crate::events::EventQueue;
use crate::sys::m03::{Win32FileReplacer, Win32SecretProtector};

use super::events::SpotlightEvent;

const ACTOR_CHANNEL_CAP: usize = 128;
const SHUTDOWN_WAIT_SECS: u64 = 5;

enum ActorCmd {
    Save {
        chat: SpotlightSavedChat,
        reply: oneshot::Sender<Result<(), VnCoreError>>,
    },
    DrainSaves,
    List {
        offset: i32,
        count: i32,
        reply: oneshot::Sender<Result<ChatPage, VnCoreError>>,
    },
    Load {
        id: String,
        before: usize,
        count: usize,
        reply: oneshot::Sender<Result<Option<SpotlightSavedChat>, VnCoreError>>,
    },
    Latest {
        provider: String,
        model: String,
        reply: oneshot::Sender<Result<Option<ChatSummary>, VnCoreError>>,
    },
    Delete {
        id: String,
        reply: oneshot::Sender<Result<(), VnCoreError>>,
    },
    Flush {
        reply: oneshot::Sender<Result<(), VnCoreError>>,
    },
    Shutdown {
        reply: oneshot::Sender<()>,
    },
}

/// Persistent single-writer encrypted chat repository handle.
pub struct ChatRepoActor {
    save_queue: Arc<Mutex<ChatSaveQueue>>,
    tx: mpsc::Sender<ActorCmd>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl ChatRepoActor {
    /// Initializes an [`EncryptedChatStore`] at `store_dir` (migrating optional `legacy_path`) and spawns its serial actor.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] or [`VnCoreError::Failure`] if initialization fails.
    pub fn open(
        queue: &Arc<EventQueue<SpotlightEvent>>,
        store_dir: &str,
        legacy_path: Option<&str>,
    ) -> Result<Self, VnCoreError> {
        if store_dir.trim().is_empty() {
            return Err(VnCoreError::InvalidArg("store_dir is empty"));
        }
        let root = PathBuf::from(store_dir);
        let legacy_chats = load_legacy_chats(&root, legacy_path, &Win32SecretProtector)?;
        let mut store = EncryptedChatStore::new(root, Win32SecretProtector, Win32FileReplacer);
        store.ensure_initialized(&legacy_chats)?;

        let save_queue = Arc::new(Mutex::new(ChatSaveQueue::new()));
        let (tx, rx) = mpsc::channel(ACTOR_CHANNEL_CAP);
        let worker_queue = Arc::clone(&save_queue);
        let worker_events = Arc::clone(queue);

        let handle = thread::Builder::new()
            .name("vn-chat-actor".to_owned())
            .stack_size(512 * 1024)
            .spawn(move || actor_loop(store, &worker_queue, worker_events.as_ref(), rx))
            .map_err(|e| VnCoreError::Failure(format!("chat actor spawn failed: {e}")))?;

        Ok(Self {
            save_queue,
            tx,
            thread: Mutex::new(Some(handle)),
        })
    }

    /// Lists a page of conversation summaries serialized via `postcard`.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] or [`VnCoreError::Failure`].
    pub fn list_postcard(&self, offset: i32, count: i32) -> Result<Vec<u8>, VnCoreError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.send_cmd(ActorCmd::List {
            offset,
            count,
            reply: reply_tx,
        })?;
        let page = await_reply(reply_rx)??;
        postcard::to_allocvec(&page)
            .map_err(|e| VnCoreError::Failure(format!("postcard encode failed: {e}")))
    }

    /// Loads a page of messages for `chat_id` serialized via `postcard` (`empty` if missing).
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] or [`VnCoreError::Failure`].
    pub fn load_postcard(
        &self,
        chat_id: &str,
        before: i32,
        count: i32,
    ) -> Result<Vec<u8>, VnCoreError> {
        let opt = self.load(chat_id, before, count)?;
        let Some(chat) = opt else {
            return Ok(Vec::new());
        };
        postcard::to_allocvec(&chat)
            .map_err(|e| VnCoreError::Failure(format!("postcard encode failed: {e}")))
    }

    /// Loads messages without restricting provider-specific JSON fields.
    ///
    /// # Errors
    /// Returns a validation, actor, or storage error.
    pub fn load(
        &self,
        chat_id: &str,
        before: i32,
        count: i32,
    ) -> Result<Option<SpotlightSavedChat>, VnCoreError> {
        validate_guid_n(chat_id)?;
        let before_u = usize::try_from(before.max(0)).unwrap_or(0);
        let count_u =
            usize::try_from(count).map_err(|_| VnCoreError::InvalidArg("invalid count"))?;
        let (reply_tx, reply_rx) = oneshot::channel();
        self.send_cmd(ActorCmd::Load {
            id: chat_id.to_owned(),
            before: before_u,
            count: count_u,
            reply: reply_tx,
        })?;
        await_reply(reply_rx)?
    }

    /// Returns JSON [`ChatSummary`] for the latest non-empty chat matching `(provider, model)` (`""` if none).
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if actor communication or serialization fails.
    pub fn latest_json(&self, provider: &str, model: &str) -> Result<String, VnCoreError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.send_cmd(ActorCmd::Latest {
            provider: provider.to_owned(),
            model: model.to_owned(),
            reply: reply_tx,
        })?;
        let summary = await_reply(reply_rx)??;
        let Some(item) = summary else {
            return Ok(String::new());
        };
        serde_json::to_string(&item)
            .map_err(|e| VnCoreError::Failure(format!("latest serialize failed: {e}")))
    }

    /// Persists this exact snapshot and returns its disk result directly to the caller.
    ///
    /// # Errors
    /// Returns a validation, actor, or storage error.
    pub fn save_json(&self, json: &str) -> Result<(), VnCoreError> {
        let chat: SpotlightSavedChat = serde_json::from_str(json)
            .map_err(|_| VnCoreError::InvalidArg("malformed SpotlightSavedChat JSON"))?;
        validate_guid_n(&chat.id)?;
        let (reply, rx) = oneshot::channel();
        self.send_cmd(ActorCmd::Save { chat, reply })?;
        await_reply(rx)?
    }

    /// Enqueues a chat snapshot into the `64`-slot coalescing queue and wakes the serial writer.
    ///
    /// Returns `true` if accepted cleanly.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] on invalid JSON/GUID or [`VnCoreError::LimitExceeded`] when queue is full.
    pub fn enqueue_save_json(&self, chat_json: &str) -> Result<bool, VnCoreError> {
        let chat: SpotlightSavedChat = serde_json::from_str(chat_json)
            .map_err(|_| VnCoreError::InvalidArg("malformed SpotlightSavedChat JSON"))?;
        validate_guid_n(&chat.id)?;
        self.save_queue.lock().enqueue(chat)?;
        let _ = self.tx.try_send(ActorCmd::DrainSaves);
        Ok(true)
    }

    /// Deletes a conversation atomically on the serial actor.
    ///
    /// # Errors
    /// Returns [`VnCoreError::InvalidArg`] or [`VnCoreError::Failure`].
    pub fn delete(&self, chat_id: &str) -> Result<(), VnCoreError> {
        validate_guid_n(chat_id)?;
        let (reply_tx, reply_rx) = oneshot::channel();
        self.send_cmd(ActorCmd::Delete {
            id: chat_id.to_owned(),
            reply: reply_tx,
        })?;
        await_reply(reply_rx)?
    }

    /// Drains all queued/failed saves and flushes `catalog.enc` cleanly.
    ///
    /// # Errors
    /// Returns [`VnCoreError::Failure`] if any save or catalog flush fails.
    pub fn flush(&self) -> Result<(), VnCoreError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.send_cmd(ActorCmd::Flush { reply: reply_tx })?;
        await_reply(reply_rx)?
    }

    fn send_cmd(&self, cmd: ActorCmd) -> Result<(), VnCoreError> {
        self.tx
            .blocking_send(cmd)
            .map_err(|_| VnCoreError::Failure("chat actor closed".to_owned()))
    }
}

impl Drop for ChatRepoActor {
    fn drop(&mut self) {
        let (reply_tx, reply_rx) = oneshot::channel();
        if self
            .tx
            .try_send(ActorCmd::Shutdown { reply: reply_tx })
            .is_ok()
        {
            let _ = wait_shutdown(reply_rx);
        }
        if let Some(handle) = self.thread.lock().take() {
            let _ = handle.join();
        }
    }
}

fn await_reply<T>(rx: oneshot::Receiver<T>) -> Result<T, VnCoreError> {
    rx.blocking_recv()
        .map_err(|_| VnCoreError::Failure("chat actor dropped reply".to_owned()))
}

fn wait_shutdown(mut rx: oneshot::Receiver<()>) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_secs(SHUTDOWN_WAIT_SECS);
    loop {
        match rx.try_recv() {
            Ok(()) => return true,
            Err(oneshot::error::TryRecvError::Closed) => return false,
            Err(oneshot::error::TryRecvError::Empty) => {
                if std::time::Instant::now() >= deadline {
                    return false;
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

fn load_legacy_chats(
    store_dir: &Path,
    legacy_path: Option<&str>,
    protector: &impl vnotch_core::seam::SecretProtector,
) -> Result<Vec<SpotlightSavedChat>, VnCoreError> {
    if store_dir.join("ready").exists() {
        return Ok(Vec::new());
    }
    let Some(raw) = legacy_path.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(Vec::new());
    };
    let path = Path::new(raw);
    let bytes = match std::fs::read(path) {
        Ok(b) => Zeroizing::new(b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(VnCoreError::Failure(format!(
                "failed to read legacy chats file: {e}"
            )));
        }
    };
    let parsed = std::str::from_utf8(&bytes)
        .map_err(|_| VnCoreError::Failure("legacy chats file is not valid UTF-8".to_owned()))
        .and_then(|text| parse_legacy_spotlight_chats_payload(text, protector));
    if let Ok(chats) = parsed {
        return Ok(chats);
    }
    quarantine_legacy(path)?;
    Ok(Vec::new())
}

fn quarantine_legacy(path: &Path) -> Result<(), VnCoreError> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let quarantine = path.with_file_name(format!(
        "{}.{stamp}.corrupt",
        path.file_name().unwrap_or_default().to_string_lossy()
    ));
    std::fs::rename(path, quarantine)
        .map_err(|e| VnCoreError::Failure(format!("quarantine corrupt legacy chats: {e}")))
}

fn actor_loop(
    mut store: EncryptedChatStore<Win32SecretProtector, Win32FileReplacer>,
    save_queue: &Mutex<ChatSaveQueue>,
    events: &EventQueue<SpotlightEvent>,
    mut rx: mpsc::Receiver<ActorCmd>,
) {
    while let Some(cmd) = rx.blocking_recv() {
        if !handle_actor_cmd(&mut store, save_queue, events, cmd) {
            break;
        }
    }
}

fn handle_actor_cmd(
    store: &mut EncryptedChatStore<Win32SecretProtector, Win32FileReplacer>,
    save_queue: &Mutex<ChatSaveQueue>,
    events: &EventQueue<SpotlightEvent>,
    cmd: ActorCmd,
) -> bool {
    match cmd {
        ActorCmd::Save { chat, reply } => {
            let _ = reply.send(store.save_chat(&chat));
        }
        ActorCmd::DrainSaves => drain_save_queue(store, save_queue, events),
        ActorCmd::Delete { id, reply } => {
            let _ = reply.send(store.delete(&id));
        }
        ActorCmd::Flush { reply } => {
            let _ = reply.send(flush_actor_store(store, save_queue, events));
        }
        ActorCmd::Shutdown { reply } => {
            let _ = flush_actor_store(store, save_queue, events);
            let _ = reply.send(());
            return false;
        }
        other => handle_query_cmd(store, other),
    }
    true
}

fn handle_query_cmd(
    store: &mut EncryptedChatStore<Win32SecretProtector, Win32FileReplacer>,
    cmd: ActorCmd,
) {
    match cmd {
        ActorCmd::List {
            offset,
            count,
            reply,
        } => {
            let _ = reply.send(store.list(offset, count));
        }
        ActorCmd::Load {
            id,
            before,
            count,
            reply,
        } => {
            let _ = reply.send(store.load(&id, before, count));
        }
        ActorCmd::Latest {
            provider,
            model,
            reply,
        } => {
            let _ = reply.send(Ok(store.latest(&provider, &model)));
        }
        _ => {}
    }
}

fn flush_actor_store(
    store: &mut EncryptedChatStore<Win32SecretProtector, Win32FileReplacer>,
    save_queue: &Mutex<ChatSaveQueue>,
    events: &EventQueue<SpotlightEvent>,
) -> Result<(), VnCoreError> {
    let _ = save_queue.lock().requeue_failed();
    drain_save_queue(store, save_queue, events);
    let errs = save_queue.lock().failed_errors();
    if let Some(first) = errs.first() {
        Err(VnCoreError::Failure(first.clone()))
    } else {
        store.flush()
    }
}

fn drain_save_queue(
    store: &mut EncryptedChatStore<Win32SecretProtector, Win32FileReplacer>,
    save_queue: &Mutex<ChatSaveQueue>,
    events: &EventQueue<SpotlightEvent>,
) {
    loop {
        let next = save_queue.lock().pop_next();
        let Some(chat) = next else { break };
        let chat_id = chat.id.clone();
        match store.save_chat(&chat) {
            Ok(()) => {
                let _ = events.push(SpotlightEvent::ChatSaved {
                    chat_id,
                    ok: true,
                    error: None,
                });
            }
            Err(err) => {
                let msg = err.to_string();
                save_queue.lock().record_failure(chat, msg.clone());
                let _ = events.push(SpotlightEvent::ChatSaved {
                    chat_id,
                    ok: false,
                    error: Some(msg),
                });
            }
        }
    }
}
