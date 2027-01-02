//! Last-request-wins adapter. Model verification, loading and shutdown run off the HWND thread.
use super::{Operation, Signal, execute, manifest, selected};
use crate::Result;
use crossbeam_channel::{Receiver, Sender, bounded};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use vnotch_core::settings::NotchSettings;
use vnotch_core::translation::{self as tr, TranslationOptions};
use vnotch_rust::sys::m11::engine::TranslationEngine;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_superseded_result_and_preview_are_both_inert() {
        let (tx, rx) = bounded(2);
        let request = Ticket {
            id: 1,
            current: Arc::new(AtomicU64::new(2)),
            tx,
            deadline: Instant::now() + Duration::from_secs(2),
        };
        request.emit(Update::Preview("stale".into()));
        request.emit(Update::Error("translation.failed".into()));
        assert!(rx.is_empty());
    }

    #[test]
    fn same_language_and_icons_work_without_model_or_inference() -> Result<()> {
        let worker = Backend::new(std::env::temp_dir())?;
        let mut settings = NotchSettings::default();
        "vi".clone_into(&mut settings.translation_source_language);
        for value in ["Xin chào Việt Nam", "🌍🚲"] {
            let id = worker.submit(&settings, Input::text(value))?;
            let result = worker.events.recv_timeout(Duration::from_secs(3))?;
            assert_eq!(result.0, id);
            assert!(matches!(result.1,Update::Done(ref r) if r.text==value && r.safe()));
        }
        Ok(())
    }

    #[test]
    fn unsafe_or_truncated_results_never_replace_input() {
        let mut result = Answer::new("example".into(), "en", "vi");
        assert!(result.safe());
        result.truncated = true;
        assert!(!result.safe());
        result.truncated = false;
        result.preserved.dates = false;
        assert!(!result.safe());
        result.preserved.dates = true;
        result.preserved.literals = false;
        assert!(!result.safe());
    }

    #[test]
    fn local_currency_and_missing_model_report_terminal_events() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("VNotch-Translation-{}", std::process::id()));
        let worker = Backend::new(dir)?;
        let mut data = NotchSettings {
            enable_local_only_mode: true,
            enable_currency_conversion: true,
            translation_source_language: "en".into(),
            translation_target_language: "vi".into(),
            translation_model_id: super::super::LITE.id.into(),
            translation_target_currency: "USD".into(),
            ..Default::default()
        };
        let terminal = |input: Input, data: &NotchSettings| -> Result<Update> {
            let id = worker.submit(data, input)?;
            loop {
                let (job, event) = worker.events.recv_timeout(Duration::from_secs(3))?;
                if job == id && matches!(event, Update::Done(_) | Update::Error(_)) {
                    return Ok(event);
                }
            }
        };
        assert!(
            matches!(terminal(Input::text("15 USD"),&data)?, Update::Done(a) if a.conversion.as_ref().is_some_and(|p|p.target=="USD" && p.rate.is_none()))
        );
        worker.request_unload().wait(Duration::from_secs(1))?;
        data.enable_currency_conversion = false;
        assert!(worker.prepare(&data, true).is_err());
        assert!(
            matches!(terminal(Input::text("Hello, world!"),&data)?,Update::Error(s) if s=="translation.modelMissing")
        );
        let summary = Input {
            summary: Some(Answer::new("Hello".into(), "en", "vi")),
            ..Default::default()
        };
        assert!(
            matches!(terminal(summary,&data)?,Update::Error(s) if s=="translation.summaryModelRequired")
        );
        Ok(())
    }

    #[test]
    fn utf16_limit_never_splits_a_surrogate_pair() {
        let prefix = "a".repeat(tr::MAX_INPUT_CHARACTERS - 1);
        let input = Input::text(&format!("{prefix}🌍"));
        assert!(input.truncated);
        assert_eq!(input.text, prefix);
    }

    #[test]
    fn cached_cpu_fallback_is_suppressed_and_idle_release_settles() -> Result<()> {
        let cached = json!({
            "translatedText": "Xin chào",
            "weekdaysPreserved": true,
            "literalsPreserved": true,
            "usedCpuFallback": true,
            "fromCache": true
        });
        let fresh = json!({
            "translatedText": "Xin chào",
            "weekdaysPreserved": false,
            "literalsPreserved": true,
            "usedCpuFallback": true,
            "fromCache": false
        });
        let a = Session::translated(Answer::new("Hi".into(), "en", "vi"), &cached, None)?;
        let b = Session::translated(Answer::new("Hi".into(), "en", "vi"), &fresh, None)?;
        assert!(!a.fallback && b.fallback && !b.preserved.dates);
        let mut session = Session::default();
        assert!(session.release_idle());
        let worker = Backend::new(std::env::temp_dir())?;
        assert!(!worker.is_worker_started());
        worker.release_idle();
        assert!(worker.take_idle_released());
        assert!(!worker.is_worker_started());
        let id = worker.submit(&NotchSettings::default(), Input::text("🌍"))?;
        assert!(worker.is_worker_started());
        let result = worker.events.recv_timeout(Duration::from_secs(3))?;
        assert_eq!(result.0, id);
        worker.release_idle();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !worker.take_idle_released() || worker.is_worker_started() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!worker.is_worker_started());
        // A subsequent submit transparently restarts the lazy dispatch worker.
        let id2 = worker.submit(&NotchSettings::default(), Input::text("🌍"))?;
        assert!(worker.is_worker_started());
        let result2 = worker.events.recv_timeout(Duration::from_secs(3))?;
        assert_eq!(result2.0, id2);
        Ok(())
    }

    #[test]
    fn auto_translation_writes_detected_language_into_answer_source() -> Result<()> {
        let with_detected = json!({
            "translatedText": "Xin chào",
            "weekdaysPreserved": true,
            "literalsPreserved": true,
            "detectedLanguage": "EN"
        });
        let a = Session::translated(
            Answer::new("Hello".into(), "auto", "vi"),
            &with_detected,
            Some("fr"),
        )?;
        assert_eq!(a.source, "en");

        let without_detected = json!({
            "translatedText": "Xin chào",
            "weekdaysPreserved": true,
            "literalsPreserved": true,
            "detectedLanguage": "not-a-lang"
        });
        let b = Session::translated(
            Answer::new("Bonjour".into(), "auto", "vi"),
            &without_detected,
            Some("fr"),
        )?;
        assert_eq!(b.source, "fr");

        let explicit = Session::translated(
            Answer::new("Hello".into(), "de", "vi"),
            &with_detected,
            Some("fr"),
        )?;
        assert_eq!(explicit.source, "de");
        Ok(())
    }

    #[test]
    fn removal_requires_acknowledgement_and_excludes_new_work() -> Result<()> {
        let worker = Backend::new(std::env::temp_dir())?;
        // Simulate a dispatch thread still inside a native call.
        worker.worker_started.store(true, Ordering::Release);
        let pending = worker.request_unload();
        assert!(pending.wait(Duration::ZERO).is_err());
        worker.unload_completed.store(1, Ordering::Release);
        pending.wait(Duration::ZERO)?;
        assert!(worker.prepare(&NotchSettings::default(), false).is_err());
        drop(pending);
        worker.worker_started.store(false, Ordering::Release);
        Ok(())
    }

    #[test]
    fn vulkan_runtime_dir_targets_writable_profile_subdir_and_unload_waits() -> Result<()> {
        let profile = std::env::temp_dir().join(format!("VNotch-VkDir-{}", std::process::id()));
        assert_eq!(
            vulkan_runtime_dir(&profile),
            profile.join("runtime").join("vulkan")
        );
        let worker = Backend::new(profile)?;
        worker.request_unload().wait(Duration::from_millis(100))?;
        let id = worker.submit(&NotchSettings::default(), Input::text("🌍"))?;
        let (job, _) = worker.events.recv_timeout(Duration::from_secs(3))?;
        assert_eq!(job, id);
        worker.request_unload().wait(Duration::from_secs(2))?;
        assert!(worker.take_idle_released());
        Ok(())
    }

    #[test]
    fn offline_currency_surfaces_unavailable_and_empty_target_override_requests_choice()
    -> Result<()> {
        let dir = std::env::temp_dir().join(format!("VNotch-CurOffline-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let worker = Backend::new(dir.clone())?;
        let data = NotchSettings {
            enable_local_only_mode: true,
            enable_currency_conversion: true,
            translation_source_language: "en".into(),
            translation_target_language: "vi".into(),
            translation_target_currency: "VND".into(),
            ..Default::default()
        };
        let terminal = |input: Input| -> Result<Update> {
            let id = worker.submit(&data, input)?;
            loop {
                let (job, event) = worker.events.recv_timeout(Duration::from_secs(3))?;
                if job == id && matches!(event, Update::Done(_) | Update::Error(_)) {
                    return Ok(event);
                }
            }
        };
        assert!(matches!(
            terminal(Input::text("15 EUR"))?,
            Update::Error(ref s) if s == "translation.currencyUnavailable"
        ));
        let mut empty_target = Input::text("15 EUR");
        empty_target.currencies = Some(("EUR".into(), String::new()));
        assert!(matches!(
            terminal(empty_target)?,
            Update::Error(ref s) if s == "translation.currencyChoose"
        ));
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}

#[derive(Clone, Default)]
pub struct Input {
    pub text: String,
    pub truncated: bool,
    pub summary: Option<Answer>,
    pub currencies: Option<(String, String)>,
}

impl Input {
    pub fn text(value: &str) -> Self {
        let prefix = tr::prefix_within_utf16_limit(value, tr::MAX_INPUT_CHARACTERS);
        Self {
            text: prefix.into(),
            truncated: prefix.len() != value.len(),
            ..Self::default()
        }
    }
}

#[derive(Clone)]
pub struct Preservation {
    pub literals: bool,
    pub dates: bool,
}

#[derive(Clone)]
pub struct Answer {
    pub text: String,
    pub source: String,
    pub target: String,
    pub preserved: Preservation,
    pub fallback: bool,
    pub truncated: bool,
    pub summary: bool,
    pub conversion: Option<super::rates::Conversion>,
}

impl Answer {
    pub fn new(text: String, source: &str, target: &str) -> Self {
        Self {
            text,
            source: source.into(),
            target: target.into(),
            preserved: Preservation {
                literals: true,
                dates: true,
            },
            fallback: false,
            truncated: false,
            summary: false,
            conversion: None,
        }
    }
    pub fn safe(&self) -> bool {
        !self.truncated && self.preserved.literals && self.preserved.dates
    }
}

pub enum Update {
    Ready,
    RuntimeProgress(u8),
    Stage(&'static str),
    Currencies(String, String),
    Preview(String),
    Done(Box<Answer>),
    Error(String),
}

pub(super) struct Ticket {
    id: u64,
    current: Arc<AtomicU64>,
    tx: Sender<(u64, Update)>,
    deadline: Instant,
}

impl Ticket {
    pub(super) fn active(&self) -> bool {
        self.current.load(Ordering::Acquire) == self.id && Instant::now() < self.deadline
    }
    pub(super) fn emit(&self, event: Update) {
        if self.current.load(Ordering::Acquire) == self.id {
            // Terminal events must survive a burst of previews.
            if matches!(event, Update::Done(_) | Update::Error(_) | Update::Ready) {
                let _ = self.tx.send((self.id, event));
            } else {
                let _ = self.tx.try_send((self.id, event));
            }
        }
    }
}

pub(super) struct Work {
    pub settings: Box<NotchSettings>,
    pub input: Input,
    pub ticket: Ticket,
    preparation: Option<bool>,
}

#[cfg(test)]
impl Work {
    pub(super) fn for_test(
        settings: NotchSettings,
        input: Input,
        tx: Sender<(u64, Update)>,
    ) -> Self {
        Self {
            settings: Box::new(settings),
            input,
            ticket: Ticket {
                id: 1,
                current: Arc::new(AtomicU64::new(1)),
                tx,
                deadline: Instant::now() + Duration::from_secs(5),
            },
            preparation: None,
        }
    }
}

const IDLE_WORKER_EXIT: Duration = Duration::from_secs(2);

/// Held through the filesystem operation so a new inference cannot reopen the model.
pub struct Unload {
    target: u64,
    completed: Arc<AtomicU64>,
    _reservation: Arc<()>,
}

impl Unload {
    pub(super) fn wait(&self, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        while self.completed.load(Ordering::Acquire) < self.target {
            if Instant::now() >= deadline {
                return Err(vnotch_core::VnCoreError::TimedOut("model unload").into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }
}

pub struct Backend {
    profile: PathBuf,
    queue: Sender<Option<Work>>,
    pending: Receiver<Option<Work>>,
    current: Arc<AtomicU64>,
    unload_requested: Arc<AtomicU64>,
    unload_completed: Arc<AtomicU64>,
    unload_reservation: Arc<()>,
    idle_requested: Arc<std::sync::atomic::AtomicBool>,
    idle_released: Arc<std::sync::atomic::AtomicBool>,
    worker_started: Arc<std::sync::atomic::AtomicBool>,
    worker_lock: Arc<parking_lot::Mutex<()>>,
    tx: Sender<(u64, Update)>,
    pub events: Receiver<(u64, Update)>,
}

struct DispatchFlags {
    reset: Arc<AtomicU64>,
    reset_done: Arc<AtomicU64>,
    idle: Arc<std::sync::atomic::AtomicBool>,
    released: Arc<std::sync::atomic::AtomicBool>,
    started: Arc<std::sync::atomic::AtomicBool>,
    lock: Arc<parking_lot::Mutex<()>>,
}

enum DispatchCommand {
    Control,
    Work(Box<Work>),
}

impl Backend {
    fn try_exit_idle(
        rx: &Receiver<Option<Work>>,
        session: &Session,
        flags: &DispatchFlags,
        reset_seen: u64,
    ) -> bool {
        if session.engine.is_some() {
            return false;
        }
        let _guard = flags.lock.lock();
        if rx.is_empty()
            && !flags.idle.load(Ordering::Acquire)
            && flags.reset.load(Ordering::Acquire) == reset_seen
        {
            flags.started.store(false, Ordering::Release);
            return true;
        }
        false
    }

    fn recv_command(
        rx: &Receiver<Option<Work>>,
        session: &Session,
        flags: &DispatchFlags,
        reset_seen: u64,
    ) -> Option<DispatchCommand> {
        let wrap = |cmd: Option<Work>| {
            cmd.map_or(DispatchCommand::Control, |work| {
                DispatchCommand::Work(Box::new(work))
            })
        };
        if session.engine.is_some() {
            return rx.recv().ok().map(wrap);
        }
        loop {
            match rx.recv_timeout(IDLE_WORKER_EXIT) {
                Ok(cmd) => return Some(wrap(cmd)),
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                    if Self::try_exit_idle(rx, session, flags, reset_seen) {
                        return None;
                    }
                }
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return None,
            }
        }
    }

    fn apply_control_flags(
        session: &mut Session,
        flags: &DispatchFlags,
        reset_seen: &mut u64,
    ) -> bool {
        let mut released_now = false;
        let target_reset = flags.reset.load(Ordering::Acquire);
        if target_reset != *reset_seen {
            *session = Session::default();
            *reset_seen = target_reset;
            flags.reset_done.store(target_reset, Ordering::Release);
            flags.released.store(true, Ordering::Release);
            released_now = true;
        }
        if flags.idle.swap(false, Ordering::AcqRel) && session.release_idle() {
            flags.released.store(true, Ordering::Release);
            released_now = true;
        }
        released_now
    }

    fn run_dispatch(rx: &Receiver<Option<Work>>, profile: &Path, flags: &DispatchFlags) {
        let mut session = Session::default();
        let mut reset_seen = flags.reset_done.load(Ordering::Acquire);
        while let Some(command) = Self::recv_command(rx, &session, flags, reset_seen) {
            // A newer submit may replace the wake-up in the single pending slot.
            let released_now = Self::apply_control_flags(&mut session, flags, &mut reset_seen);
            match command {
                DispatchCommand::Work(work) => Self::process(&mut session, profile, &work),
                DispatchCommand::Control
                    if released_now && Self::try_exit_idle(rx, &session, flags, reset_seen) =>
                {
                    return;
                }
                DispatchCommand::Control => {}
            }
        }
        // try_exit_idle already handed ownership to a possible new dispatcher.
    }

    fn process(session: &mut Session, profile: &Path, work: &Work) {
        if !work.ticket.active() {
            work.ticket
                .emit(Update::Error("translation.timedOut".into()));
            return;
        }
        let result = if let Some(ensure_vulkan) = work.preparation {
            session
                .prepare(profile, work, ensure_vulkan)
                .map(|()| Update::Ready)
        } else {
            session.run(profile, work).map(Box::new).map(Update::Done)
        };
        if !work.ticket.active() {
            work.ticket
                .emit(Update::Error("translation.timedOut".into()));
            return;
        }
        work.ticket.emit(match result {
            Ok(update) => update,
            Err(err) => {
                let message = err.to_string();
                let key = tr::errors::classify(false, "", &message)
                    .key
                    .unwrap_or_else(|| "translation.failed".into());
                Update::Error(key)
            }
        });
    }

    #[allow(
        clippy::unnecessary_wraps,
        reason = "Preserves Backend::new Result signature while deferring worker thread spawn"
    )]
    pub fn new(profile: PathBuf) -> Result<Self> {
        let (queue, pending) = bounded::<Option<Work>>(1);
        let (tx, events) = bounded(16);
        Ok(Self {
            profile,
            queue,
            pending,
            current: Arc::new(AtomicU64::new(0)),
            unload_requested: Arc::new(AtomicU64::new(0)),
            unload_completed: Arc::new(AtomicU64::new(0)),
            unload_reservation: Arc::new(()),
            idle_requested: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            idle_released: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            worker_started: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            worker_lock: Arc::new(parking_lot::Mutex::new(())),
            tx,
            events,
        })
    }

    #[cfg(test)]
    fn is_worker_started(&self) -> bool {
        self.worker_started.load(Ordering::Acquire)
    }

    fn ensure_worker_locked(&self) -> Result<()> {
        if self.worker_started.load(Ordering::Acquire) {
            return Ok(());
        }
        let rx = self.pending.clone();
        let profile = self.profile.clone();
        let flags = DispatchFlags {
            reset: self.unload_requested.clone(),
            reset_done: self.unload_completed.clone(),
            idle: self.idle_requested.clone(),
            released: self.idle_released.clone(),
            started: self.worker_started.clone(),
            lock: self.worker_lock.clone(),
        };
        std::thread::Builder::new()
            .name("translation-dispatch".into())
            .stack_size(384 * 1024)
            .spawn(move || Self::run_dispatch(&rx, &profile, &flags))?;
        self.worker_started.store(true, Ordering::Release);
        Ok(())
    }

    pub fn cancel(&self) {
        self.current.fetch_add(1, Ordering::AcqRel);
        // A queued control wake must survive ordinary UI cancellation.
        while self.events.try_recv().is_ok() {}
    }

    pub fn request_unload(&self) -> Unload {
        let _guard = self.worker_lock.lock();
        self.cancel();
        let target = if self.worker_started.load(Ordering::Acquire) {
            let target = self.unload_requested.fetch_add(1, Ordering::AcqRel) + 1;
            // An existing queued work item also wakes the dispatcher and observes reset.
            let _ = self.queue.try_send(None);
            target
        } else {
            self.idle_released.store(true, Ordering::Release);
            self.unload_completed.load(Ordering::Acquire)
        };
        Unload {
            target,
            completed: self.unload_completed.clone(),
            _reservation: self.unload_reservation.clone(),
        }
    }

    pub fn release_idle(&self) {
        let _guard = self.worker_lock.lock();
        if !self.worker_started.load(Ordering::Acquire) {
            self.idle_released.store(true, Ordering::Release);
            return;
        }
        self.idle_requested.store(true, Ordering::Release);
        let _ = self.queue.try_send(None);
    }

    pub fn take_idle_released(&self) -> bool {
        self.idle_released.swap(false, Ordering::AcqRel)
    }

    pub fn submit(&self, data: &NotchSettings, input: Input) -> Result<u64> {
        self.enqueue(data, input, None)
    }

    /// Set `ensure_vulkan` only for an explicitly authorized model installation.
    pub fn prepare(&self, data: &NotchSettings, ensure_vulkan: bool) -> Result<u64> {
        if ensure_vulkan && data.enable_local_only_mode {
            return Err("translation.downloadBlocked".into());
        }
        self.enqueue(data, Input::default(), Some(ensure_vulkan))
    }

    fn enqueue(
        &self,
        data: &NotchSettings,
        input: Input,
        preparation: Option<bool>,
    ) -> Result<u64> {
        let _guard = self.worker_lock.lock();
        if Arc::strong_count(&self.unload_reservation) > 1 {
            return Err("translation.modelBusy".into());
        }
        self.ensure_worker_locked()?;
        self.cancel();
        let _ = self.pending.try_recv();
        let id = self.current.load(Ordering::Acquire);
        let timeout = Duration::from_secs(u64::from(
            data.translation_timeout_seconds
                .clamp(1, 600)
                .unsigned_abs(),
        ));
        let ticket = Ticket {
            id,
            current: self.current.clone(),
            tx: self.tx.clone(),
            deadline: Instant::now() + timeout,
        };
        self.queue
            .try_send(Some(Work {
                settings: Box::new(data.clone()),
                preparation,
                input,
                ticket,
            }))
            .map_err(|_| "translation.failed")?;
        Ok(id)
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub fn options(s: &NotchSettings) -> TranslationOptions {
    TranslationOptions {
        model_idle_minutes: s.translation_model_idle_minutes,
        cache_minutes: s.translation_cache_minutes,
        cache_entries: s.translation_cache_entries,
        gpu_layers: s.translation_gpu_layers,
        threads: s.translation_threads,
        batch_threads: s.translation_batch_threads,
        context_size: s.translation_context_size,
        batch_size: s.translation_batch_size,
        output_tokens: s.translation_output_tokens,
        temperature_percent: s.translation_temperature_percent,
        top_p_percent: s.translation_top_p_percent,
        top_k: s.translation_top_k,
        timeout_seconds: s.translation_timeout_seconds,
        enable_humanizer: s.enable_translation_humanizer,
    }
}

pub(super) fn vulkan_runtime_dir(profile: &Path) -> PathBuf {
    profile.join("runtime").join("vulkan")
}

fn valid_detected_language(code: Option<&str>) -> Option<&'static str> {
    let trimmed = code?.trim();
    tr::SUPPORTED_LANGUAGE_CODES
        .iter()
        .copied()
        .find(|supported| supported.eq_ignore_ascii_case(trimmed))
}

#[derive(Default)]
struct Session {
    engine: Option<(String, TranslationOptions, TranslationEngine)>,
    rates: super::rates::Rates,
}

impl Session {
    fn release_idle(&mut self) -> bool {
        let Some((_, _, engine)) = &self.engine else {
            return true;
        };
        if engine.release_idle().unwrap_or(true) {
            self.engine = None;
            return true;
        }
        false
    }

    fn prepare(&mut self, profile: &Path, work: &Work, ensure_vulkan: bool) -> Result<()> {
        let engine = self.verified_engine(profile, work)?;
        let model = &work.settings.translation_model_id;
        if ensure_vulkan && model != super::LITE.id && work.ticket.active() {
            let available = engine
                .ensure_vulkan_runtime()
                .map_err(Into::into)
                .and_then(|job| await_job(engine, job, &work.ticket));
            if available.is_err() && work.ticket.active() {
                crate::media::report(format_args!(
                    "Translation: GPU runtime unavailable, preparing CPU fallback"
                ));
            }
        }
        if !work.ticket.active() {
            return Err("translation.cancelled".into());
        }
        let id = engine.prepare(model)?;
        await_job(engine, id, &work.ticket)?;
        Ok(())
    }

    fn verify_model(models: &Path, work: &Work) -> Result<()> {
        let data = &work.settings;
        let id = &data.translation_model_id;
        let spec = if let Some(model) = selected(data) {
            manifest(models, model)?
        } else {
            super::custom_spec(models, id)?
        };
        work.ticket
            .emit(Update::Stage("translation.checkingElapsed"));
        if !execute(Operation::Check, &spec, &Signal::default())
            .map_err(|err| super::error_key(&*err, Operation::Check))?
        {
            return Err("translation.modelMissing".into());
        }
        if !work.ticket.active() {
            return Err("translation.cancelled".into());
        }
        Ok(())
    }

    fn verified_engine(&mut self, profile: &Path, work: &Work) -> Result<&TranslationEngine> {
        let data = &work.settings;
        let id = &data.translation_model_id;
        let budget = options(data);
        let models = profile.join("Models");
        Self::verify_model(&models, work)?;
        if self
            .engine
            .as_ref()
            .is_none_or(|(name, options, _)| name != id || *options != budget)
        {
            self.engine = None;
            let runtime = vulkan_runtime_dir(profile);
            Self::ensure_model_runtime(work, &runtime)?;
            let config = json!({"modelsRoot":models,"runtimeDir":runtime,"modelId":id,
                "cacheDir":profile.join("currency-rates")});
            let engine = TranslationEngine::create(&config.to_string())?;
            engine.configure(&serde_json::to_string(&budget)?)?;
            self.engine = Some((id.clone(), budget, engine));
        }
        self.engine
            .as_ref()
            .map(|(_, _, engine)| engine)
            .ok_or_else(|| "translation.failed".into())
    }

    fn ensure_model_runtime(work: &Work, runtime: &Path) -> Result<()> {
        use vnotch_rust::sys::m11::runtime_dl::{ensure_cpu_runtime, ensure_lite_runtime};
        let data = &work.settings;
        work.ticket
            .emit(Update::Stage("translation.loadingElapsed"));
        let allowed = !data.enable_local_only_mode;
        let active = || work.ticket.active();
        if data.translation_model_id == super::LITE.id {
            ensure_lite_runtime(allowed, active)
        } else {
            let mut last = None;
            let result = ensure_cpu_runtime(runtime, allowed, active, |done, total| {
                let percent = done
                    .saturating_mul(100)
                    .checked_div(total)
                    .unwrap_or_default()
                    .min(99);
                let percent = u8::try_from(percent).unwrap_or_default();
                if last != Some(percent) && work.preparation.is_none() && work.ticket.tx.is_empty()
                {
                    work.ticket.emit(Update::RuntimeProgress(percent));
                    last = Some(percent);
                }
            });
            if last.is_some() {
                work.ticket
                    .emit(Update::Stage("translation.loadingElapsed"));
            }
            result
        }
        .map_err(|error| {
            crate::media::report(format_args!("Translation runtime: {error}"));
            if data.enable_local_only_mode {
                "translation.downloadBlocked"
            } else {
                "translation.downloadFailed"
            }
        })?;
        Ok(())
    }

    fn summarize(&mut self, profile: &Path, work: &Work, source: &Answer) -> Result<Answer> {
        let data = &work.settings;
        if source.truncated {
            return Err("translation.summaryIncompleteInput".into());
        }
        if source.text.trim().is_empty() {
            return Err("translation.summaryNoSelection".into());
        }
        if selected(data).is_some_and(|model| {
            model.id == super::LITE.id || model.prompt_kind != tr::PromptKind::General
        }) {
            return Err("translation.summaryModelRequired".into());
        }
        let engine = self.verified_engine(profile, work)?;
        let job =
            engine.summarize(&json!({"text":source.text,"language":source.target}).to_string())?;
        let value = await_job(engine, job, &work.ticket)?;
        let mut result = source.clone();
        result.text = value["summary"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or("translation.summaryFailed")?
            .trim()
            .into();
        result.summary = true;
        result.conversion = None;
        if value["usedCpuFallback"] == true {
            result.fallback = true;
        }
        Ok(result)
    }

    fn translated(
        mut answer: Answer,
        output: &Value,
        fallback_detected: Option<&str>,
    ) -> Result<Answer> {
        answer.text = output["translatedText"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("translation.failed")?
            .into();
        answer.preserved.dates = output["weekdaysPreserved"]
            .as_bool()
            .unwrap_or(output["fromCache"] == true);
        answer.preserved.literals = output["literalsPreserved"] == true;
        answer.fallback = output["usedCpuFallback"] == true && output["fromCache"] != true;
        if answer.source == "auto"
            && let Some(code) = valid_detected_language(output["detectedLanguage"].as_str())
                .or_else(|| valid_detected_language(fallback_detected))
        {
            code.clone_into(&mut answer.source);
        }
        Ok(answer)
    }

    fn translate(engine: &TranslationEngine, request: &Value, work: &Work) -> Result<Value> {
        let submitted = engine.translate(&request.to_string())?;
        let output: Value = if let Some(hit) = submitted.cached_json {
            serde_json::from_str(&hit)?
        } else {
            work.ticket
                .emit(Update::Stage("translation.loadingElapsed"));
            await_job(engine, submitted.job_id, &work.ticket)?
        };
        Ok(output)
    }

    fn run_currency(
        &mut self,
        profile: &Path,
        work: &Work,
        answer: &Answer,
    ) -> Result<Option<Answer>> {
        if !work.settings.enable_currency_conversion {
            return Ok(None);
        }
        if let Some(result) = self.rates.convert(profile, work, answer)? {
            return Ok(Some(result));
        }
        if work.input.currencies.is_some() {
            return Err("translation.currencyUnavailable".into());
        }
        Ok(None)
    }

    fn run(&mut self, profile: &Path, work: &Work) -> Result<Answer> {
        let data = &work.settings;
        let input = &work.input;
        if let Some(source) = &input.summary {
            return self.summarize(profile, work, source);
        }
        let text = tr::prepare_input(&input.text)?;
        let source = tr::normalize_language(Some(&data.translation_source_language), true);
        let target = tr::normalize_language(Some(&data.translation_target_language), false);
        let mut answer = Answer::new(text, source, target);
        answer.truncated = input.truncated || answer.text.len() < input.text.len();
        if let Some(result) = self.run_currency(profile, work, &answer)? {
            return Ok(result);
        }
        let language = (source == "auto").then(|| tr::analyze_language(&answer.text));
        let detected_hint = language.as_ref().and_then(|a| a.detected_language);
        let same = source == target
            || language
                .as_ref()
                .is_some_and(|a| a.passthrough_language == Some(target));
        if same || tr::structured::is_only_icons(&answer.text) {
            if same {
                target.clone_into(&mut answer.source);
            }
            return Ok(answer);
        }
        let engine = self.verified_engine(profile, work)?;
        let request = json!({"text":answer.text,"sourceLang":source,"targetLang":target,
            "sourceHint":detected_hint});
        let output = Self::translate(engine, &request, work)?;
        Self::translated(answer, &output, detected_hint)
    }
}

fn await_job(engine: &TranslationEngine, job: u64, ticket: &Ticket) -> Result<Value> {
    while ticket.active() {
        for event in serde_json::from_slice::<Vec<Value>>(&engine.drain_events_json(64)?)? {
            if event["job_id"].as_u64() != Some(job) {
                continue;
            }
            match event["kind"].as_str() {
                Some("preview") => {
                    if let Some(text) = event["text"].as_str() {
                        ticket.emit(Update::Preview(text.into()));
                    }
                }
                Some("completed") => {
                    return Ok(serde_json::from_str(
                        event["output_json"].as_str().ok_or("translation.failed")?,
                    )?);
                }
                Some("failed") => {
                    let code = event["code"].as_str().unwrap_or("translation.failed");
                    return Err(if code == "translation.unsupportedLanguage" {
                        "translation.languageUnsupported"
                    } else {
                        code
                    }
                    .to_owned()
                    .into());
                }
                Some("cancelled") => return Err("translation.cancelled".into()),
                _ => {}
            }
        }
        std::thread::park_timeout(Duration::from_millis(12));
    }
    engine.cancel(job);
    Err("translation.cancelled".into())
}
