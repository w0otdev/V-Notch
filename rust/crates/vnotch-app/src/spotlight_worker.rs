//! The M09 engine serializes immediate provider work. Only run it off the window thread.
use super::search::{Action, LIMIT, capabilities};
use crate::Result;
use crossbeam_channel::{Receiver, Sender, bounded};
use image::RgbaImage;
use parking_lot::Mutex;
use serde_json::json;
use std::collections::{HashSet, VecDeque};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use vnotch_core::spotlight::{
    SearchCompleteness as Status, SpotlightPreferencesState as Prefs, SpotlightResultKind as Kind,
    SpotlightSearchItem as Item,
};
use vnotch_rust::{
    events::EventQueue,
    sys::m09::{engine::SpotlightSearchEngine as Engine, events::SpotlightEvent},
};

pub enum Command {
    Query(u64, String),
    Cancel,
    History(bool),
    ClearHistory,
    Launch(u64, Item, String, Action, bool),
    Save(u64, Option<(Item, bool, String)>, Vec<String>),
    Pin(u64, Item, bool, String),
    Exclude(u64, String),
}

pub enum Reply {
    Batch(u64, Vec<Item>, bool, Status),
    Preferences(Prefs),
    HistoryCleared(bool),
    Refresh(u64),
    Pinned(u64, String, bool),
    Error(u64, &'static str),
    Launch(u64, bool, bool, String),
    Icon(u64, String, RgbaImage),
    Unavailable,
}
fn queue_command(inbox: &mut VecDeque<Command>, command: Command) -> Result<()> {
    if matches!(command, Command::Query(..) | Command::Cancel) {
        inbox.retain(|cmd| !matches!(cmd, Command::Query(..) | Command::Cancel));
    } else if inbox.len() >= 128 {
        return Err("Spotlight command queue full".into());
    }
    inbox.push_back(command);
    Ok(())
}

pub struct Worker {
    tx: Sender<()>,
    inbox: Arc<Mutex<VecDeque<Command>>>,
    pending_icons: Arc<Mutex<HashSet<(u64, String)>>>,
    latest: Arc<AtomicU64>,
    pub replies: Arc<EventQueue<Reply>>,
    icons: Sender<(u64, String)>,
}
impl Worker {
    #[expect(
        clippy::too_many_lines,
        reason = "Keep thread startup with channel ownership"
    )]
    pub fn start(profile: PathBuf, hwnd: isize, wake: u32) -> Result<Self> {
        let (tx, rx) = bounded(1);
        let inbox = Arc::new(Mutex::new(VecDeque::new()));
        let commands = inbox.clone();
        let (icons, requests) = bounded::<(u64, String)>(128);
        let pending_icons = Arc::new(Mutex::new(HashSet::new()));
        let pending = pending_icons.clone();
        let latest = Arc::new(AtomicU64::new(0));
        let replies = Arc::new(EventQueue::new(256, hwnd, wake));
        let epoch = latest.clone();
        let queue = replies.clone();
        std::thread::Builder::new()
            .name("Spotlight icons".into())
            .stack_size(384 * 1024)
            .spawn(move || {
                while let Ok(request) = requests.recv() {
                    let (generation, path) = &request;
                    if epoch.load(Ordering::Acquire) == *generation
                        && let Some(image) = icon(path)
                        && epoch.load(Ordering::Acquire) == *generation
                    {
                        let _ = queue.push(Reply::Icon(*generation, path.clone(), image));
                    }
                    pending.lock().remove(&request);
                }
            })?;
        let epoch = latest.clone();
        let out = replies.clone();
        std::thread::Builder::new()
            .name("Spotlight search".into())
            .stack_size(384 * 1024)
            .spawn(move || {
                if run(&profile, &rx, &commands, &epoch, &out).is_err() {
                    let _ = out.push(Reply::Unavailable);
                }
            })?;
        Ok(Self {
            tx,
            inbox,
            pending_icons,
            latest,
            replies,
            icons,
        })
    }
    pub fn hydrate(&self, g: u64, path: String) {
        let request = (g, path);
        let mut pending = self.pending_icons.lock();
        if self.latest.load(Ordering::Acquire) == g
            && pending.insert(request.clone())
            && let Err(err) = self.icons.try_send(request)
        {
            pending.remove(&err.into_inner());
        }
    }
    pub fn send(&self, cmd: Command) -> Result<()> {
        let mut inbox = self.inbox.lock();
        let epoch = match &cmd {
            Command::Query(g, _) => Some(*g),
            Command::Cancel => Some(0),
            _ => None,
        };
        queue_command(&mut inbox, cmd)?;
        if let Some(generation) = epoch {
            self.latest.store(generation, Ordering::Release);
        }
        if let Err(crossbeam_channel::TrySendError::Disconnected(())) = self.tx.try_send(()) {
            inbox.clear();
            return Err("Spotlight worker stopped".into());
        }
        Ok(())
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.replies.set_target_hwnd(0);
        self.latest.store(0, Ordering::Release);
    }
}
fn apps_folder_icon(key: &str) -> Option<RgbaImage> {
    let (w, h, mut data) =
        vnotch_rust::sys::m04::shell_icons::extract_icon_or_thumbnail_bgra8(key, 3, 48, 4).ok()?;
    for px in data.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    RgbaImage::from_raw(w.try_into().ok()?, h.try_into().ok()?, data)
}

fn is_icon_resource(key: &str) -> bool {
    let trimmed = key.trim_start_matches('@');
    trimmed
        .rsplit_once(',')
        .is_some_and(|(path, idx)| !path.trim().is_empty() && idx.trim().parse::<i32>().is_ok())
}

fn is_app_icon_ext(ext: &str) -> bool {
    ext.eq_ignore_ascii_case(".exe")
        || ext.eq_ignore_ascii_case(".lnk")
        || ext.eq_ignore_ascii_case(".msc")
        || ext.eq_ignore_ascii_case(".cpl")
}

fn icon(key: &str) -> Option<RgbaImage> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return None;
    }
    if vnotch_core::spotlight::is_apps_folder_target(trimmed) {
        return apps_folder_icon(trimmed);
    }
    let ext = vnotch_core::spotlight::get_extension(trimmed);
    if is_icon_resource(trimmed) || is_app_icon_ext(ext) {
        return crate::shell_icon_cache::extract_app_icon_rgba(trimmed, false);
    }
    crate::shell_icon_cache::extract_file_or_ext_icon_rgba(trimmed, ext, false)
}
fn prefs(engine: &Engine) -> Result<Prefs> {
    Ok(serde_json::from_str(&engine.prefs_command(0, "{}")?)?)
}
fn locale() -> serde_json::Value {
    use windows_sys::Win32::Globalization::{
        GetLocaleInfoEx, LOCALE_SDECIMAL, LOCALE_SNEGATIVESIGN,
    };
    let value = |field, default: &str| {
        let mut buffer = [0u16; 32];
        // SAFETY: A null locale selects the user's current regional settings.
        // Windows writes at most the supplied buffer length, including NUL.
        let len = unsafe { GetLocaleInfoEx(std::ptr::null(), field, buffer.as_mut_ptr(), 32) };
        if len > 1 {
            String::from_utf16_lossy(&buffer[..len.unsigned_abs() as usize - 1])
        } else {
            default.to_owned()
        }
    };
    json!({"decimalSeparator":value(LOCALE_SDECIMAL,"."),"negativeSign":value(LOCALE_SNEGATIVESIGN,"-")})
}
fn pinned(state: Prefs) -> Vec<Item> {
    state
        .apps
        .into_iter()
        .filter(|a| a.pinned && !a.target.trim().is_empty())
        .take(LIMIT)
        .map(|a| {
            let mut item = Item::new(a.id, Kind::Application, a.title, a.target)
                .with_subtitle("spotlight.kind.application");
            item.icon_path = a.icon_path;
            item.is_pinned = true;
            item
        })
        .collect()
}
struct SearchSession<'a> {
    engine: Arc<Engine>,
    events: Arc<EventQueue<SpotlightEvent>>,
    latest: &'a AtomicU64,
    replies: &'a EventQueue<Reply>,
    active: Option<(u64, u64)>,
    buffer: Vec<SpotlightEvent>,
    warmed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_session<'a>(
        latest: &'a AtomicU64,
        replies: &'a EventQueue<Reply>,
        active: Option<(u64, u64)>,
    ) -> Result<SearchSession<'a>> {
        let events = Arc::new(EventQueue::new(8, 0, 0));
        Ok(SearchSession {
            engine: Arc::new(Engine::new(events.clone(), "{}")?),
            events,
            latest,
            replies,
            active,
            buffer: Vec::new(),
            warmed: false,
        })
    }

    #[test]
    fn query_storm_preserves_control_order_and_only_latest_text() -> Result<()> {
        let mut inbox = std::collections::VecDeque::new();
        queue_command(&mut inbox, Command::Query(1, "first".into()))?;
        queue_command(&mut inbox, Command::ClearHistory)?;
        for i in 2..=1000 {
            queue_command(&mut inbox, Command::Query(i, i.to_string()))?;
        }
        assert!(matches!(inbox.pop_front(), Some(Command::ClearHistory)));
        assert!(matches!(inbox.pop_front(), Some(Command::Query(1000, _))));
        assert!(inbox.is_empty());
        Ok(())
    }

    #[test]
    fn a_superseded_search_cannot_publish_a_late_batch() -> Result<()> {
        let latest = AtomicU64::new(8);
        let replies = EventQueue::new(8, 0, 0);
        let mut search = test_session(&latest, &replies, Some((7, 42)))?;
        for generation in [7, 8] {
            search.events.push(SpotlightEvent::SpotlightUpdate {
                generation: 42,
                items: Vec::new(),
                is_final: true,
            })?;
            search.poll(generation, 42)?;
        }
        let mut batches = Vec::new();
        replies.drain_into(&mut batches, 8);
        assert!(matches!(batches.as_slice(), [Reply::Batch(8, _, true, _)]));
        assert!(search.active.is_none());
        Ok(())
    }

    #[test]
    fn pin_command_emits_pinned_reply_and_enforces_pin_limit() -> Result<()> {
        let latest = AtomicU64::new(1);
        let replies = EventQueue::new(32, 0, 0);
        let session = test_session(&latest, &replies, None)?;
        for i in 0..10 {
            let item = Item::new(
                format!("app-{i}"),
                Kind::Application,
                format!("App {i}"),
                format!(r"C:\Fixture\App{i}.exe"),
            );
            session.pin_app(1, (&item, true, ""))?;
        }
        let mut drained = Vec::new();
        replies.drain_into(&mut drained, 32);
        let pinned = drained
            .iter()
            .filter(|r| matches!(r, Reply::Pinned(1, _, true)))
            .count();
        assert_eq!(pinned, 10);
        let extra = Item::new("app-10", Kind::Application, "App 10", r"C:\Fixture\A10.exe");
        session.pin_app(1, (&extra, true, ""))?;
        drained.clear();
        replies.drain_into(&mut drained, 8);
        assert!(matches!(
            drained.as_slice(),
            [Reply::Error(1, "spotlight.pinLimit")]
        ));
        Ok(())
    }

    #[test]
    fn live_icon_extraction_decodes_explorer_exe_with_color_pixels() {
        assert!(icon("").is_none());
        assert!(is_icon_resource(r"C:\Windows\System32\imageres.dll,-109"));
        assert!(!is_icon_resource(r"C:\Docs\notes,2026.txt"));
        let img = icon(r"C:\Windows\explorer.exe").unwrap();
        assert!(img.width() >= 16 && img.height() >= 16);
        assert!(
            img.pixels()
                .any(|px| px[3] > 128 && (px[0] != px[1] || px[1] != px[2]))
        );
    }

    #[test]
    fn alias_save_preserves_existing_excluded_folders() -> Result<()> {
        let latest = AtomicU64::new(1);
        let replies = EventQueue::new(16, 0, 0);
        let session = test_session(&latest, &replies, None)?;
        let folder = r"C:\Users\Public";
        session.save(1, None, &[folder.to_owned()])?;
        let item = Item::new(
            "app-1",
            Kind::Application,
            "Sample App",
            r"C:\Fixture\Sample.exe",
        );
        // Pass an empty folder list as a stale caller would during alias editing.
        session.save(2, Some((item, true, "smp".to_owned())), &[])?;
        let state = prefs(&session.engine)?;
        assert_eq!(state.excluded_folders, vec![folder.to_owned()]);
        assert!(state.apps.iter().any(|a| a.alias == "smp" && a.pinned));
        Ok(())
    }

    #[test]
    fn batch_status_reports_partial_when_indexes_unavailable_with_items() -> Result<()> {
        let latest = AtomicU64::new(1);
        let replies = EventQueue::new(8, 0, 0);
        let session = test_session(&latest, &replies, None)?;
        let item = Item::new("file-1", Kind::File, "notes.txt", r"C:\Docs\notes.txt");
        if session.engine.availability_status() == (false, false) {
            assert_eq!(
                SearchSession::batch_status(&session.engine, 1, true, &[]),
                Status::Unavailable
            );
            assert_eq!(
                SearchSession::batch_status(&session.engine, 1, true, &[item]),
                Status::Partial
            );
        }
        assert_eq!(
            SearchSession::batch_status(&session.engine, 1, false, &[]),
            Status::Complete
        );
        Ok(())
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Borrow worker endpoints independently for the thread lifetime"
)]
fn run(
    profile: &std::path::Path,
    rx: &Receiver<()>,
    inbox: &Mutex<VecDeque<Command>>,
    latest: &AtomicU64,
    replies: &EventQueue<Reply>,
) -> Result<()> {
    std::fs::create_dir_all(profile)?;
    let events = Arc::new(EventQueue::new(256, 0, 0));
    let mut config = locale();
    config["usagePath"] = json!(profile.join("spotlight-usage.json"));
    config["prefsPath"] = json!(profile.join("spotlight-usage.preferences.json"));
    config["loadPersistedState"] = json!(true);
    let engine = Arc::new(Engine::new(events.clone(), &config.to_string())?);
    replies.push(Reply::Preferences(prefs(&engine)?))?;
    let mut search = SearchSession {
        engine,
        events,
        latest,
        replies,
        active: None,
        buffer: Vec::new(),
        warmed: false,
    };
    while let Some(command) = search.receive(rx, inbox)? {
        search.handle(command)?;
    }
    Ok(())
}

impl Drop for SearchSession<'_> {
    fn drop(&mut self) {
        self.engine.cancel_query();
    }
}

impl SearchSession<'_> {
    fn receive(
        &mut self,
        rx: &Receiver<()>,
        inbox: &Mutex<VecDeque<Command>>,
    ) -> Result<Option<Command>> {
        loop {
            if let Some(command) = inbox.lock().pop_front() {
                return Ok(Some(command));
            }
            if let Some((generation, request)) = self.active {
                if self.latest.load(Ordering::Acquire) == generation {
                    self.poll(generation, request)?;
                } else {
                    self.engine.cancel_query_generation(request);
                    self.active = None;
                }
            } else if rx.recv().is_err() {
                return Ok(None);
            }
        }
    }

    fn poll(&mut self, generation: u64, request: u64) -> Result<()> {
        if self.events.wait_non_empty(Duration::from_millis(5)) {
            self.events.drain_into(&mut self.buffer, 256);
        }
        for event in self.buffer.drain(..) {
            let SpotlightEvent::SpotlightUpdate {
                generation: id,
                items,
                is_final,
            } = event
            else {
                continue;
            };
            if id != request || self.latest.load(Ordering::Acquire) != generation {
                continue;
            }
            let status = Self::batch_status(&self.engine, id, is_final, &items);
            self.replies
                .push(Reply::Batch(generation, items, is_final, status))?;
            if is_final {
                self.active = None;
            }
        }
        if self.active.is_none() && self.buffer.capacity() > 32 {
            self.buffer.shrink_to(32);
        }
        Ok(())
    }

    fn batch_status(engine: &Engine, request: u64, is_final: bool, items: &[Item]) -> Status {
        if !is_final {
            return Status::Complete;
        }
        if engine.availability_status() == (false, false) {
            return if items.is_empty() {
                Status::Unavailable
            } else {
                Status::Partial
            };
        }
        if engine.is_generation_partial(request) {
            Status::Partial
        } else {
            Status::Complete
        }
    }

    fn query(&mut self, generation: u64, text: &str) -> Result<()> {
        if self.latest.load(Ordering::Acquire) != generation {
            return Ok(());
        }
        let empty = text.trim().is_empty();
        if empty {
            let items = pinned(prefs(&self.engine)?);
            self.replies
                .push(Reply::Batch(generation, items, true, Status::Complete))?;
        }
        if !self.warmed {
            self.engine.warmup();
            self.warmed = true;
        }
        if !empty && self.latest.load(Ordering::Acquire) == generation {
            match self.engine.submit_query(text, i32::try_from(LIMIT)?) {
                Ok(id) => self.active = Some((generation, id)),
                Err(_) => self.replies.push(Reply::Batch(
                    generation,
                    vec![],
                    true,
                    Status::Unavailable,
                ))?,
            }
        }
        Ok(())
    }

    fn handle_launch(
        &self,
        session: u64,
        (item, query): (&Item, &str),
        (action, confirmed): (Action, bool),
    ) -> Result<()> {
        let (success, cancelled) = launch(&self.engine, item, action, confirmed);
        self.replies.push(Reply::Launch(
            session,
            success,
            cancelled,
            item.title.clone(),
        ))?;
        if success && action != Action::Reveal {
            self.engine
                .record_launch(&json!({"item":item,"query":query}).to_string())?;
            self.engine.usage_command(3, true)?;
        }
        Ok(())
    }

    fn handle(&mut self, command: Command) -> Result<()> {
        let engine = &self.engine;
        match command {
            Command::Query(g, text) => self.query(g, &text)?,
            Command::Cancel => {
                engine.cancel_query();
                self.active = None;
            }
            Command::History(enabled) => {
                engine.update_prefs(&locale().to_string())?;
                engine.usage_command(1, enabled)?;
            }
            Command::ClearHistory => {
                let cleared = engine.usage_command(2, false).is_ok();
                self.replies.push(Reply::HistoryCleared(cleared))?;
            }
            Command::Launch(session, item, query, action, confirmed) => {
                self.handle_launch(session, (&item, &query), (action, confirmed))?;
            }
            Command::Save(g, app, folders) => self.save(g, app, &folders)?,
            Command::Pin(g, item, pinned, alias) => self.pin_app(g, (&item, pinned, &alias))?,
            Command::Exclude(g, folder) => {
                engine.prefs_command(3, &json!({"folder":folder}).to_string())?;
                saved(engine, g, self.replies)?;
            }
        }
        Ok(())
    }

    fn save(
        &self,
        generation: u64,
        app: Option<(Item, bool, String)>,
        folders: &[String],
    ) -> Result<()> {
        if let Some((item, pinned, alias)) = app {
            let mut model = vnotch_core::spotlight::SpotlightPreferencesModel::from_json_str(
                &self.engine.prefs_command(0, "{}")?,
                |k| std::env::var(k).ok(),
            )?;
            if !model.set_app(&item, pinned, &alias) {
                self.replies
                    .push(Reply::Error(generation, "spotlight.pinLimit"))?;
                return Ok(());
            }
            let mut config = locale();
            config["preferences"] = json!(model.state());
            self.engine.update_prefs(&config.to_string())?;
        } else {
            self.engine
                .prefs_command(2, &json!({"folders":folders}).to_string())?;
        }
        saved(&self.engine, generation, self.replies)
    }

    fn pin_app(&self, generation: u64, (item, pinned, alias): (&Item, bool, &str)) -> Result<()> {
        let mut model = vnotch_core::spotlight::SpotlightPreferencesModel::from_json_str(
            &self.engine.prefs_command(0, "{}")?,
            |k| std::env::var(k).ok(),
        )?;
        if !model.set_app(item, pinned, alias) {
            self.replies
                .push(Reply::Error(generation, "spotlight.pinLimit"))?;
            return Ok(());
        }
        let mut config = locale();
        config["preferences"] = json!(model.state());
        self.engine.update_prefs(&config.to_string())?;
        self.engine.prefs_command(5, "{}")?;
        self.replies
            .push(Reply::Preferences(prefs(&self.engine)?))?;
        self.replies
            .push(Reply::Pinned(generation, item.target.clone(), pinned))?;
        Ok(())
    }
}

fn saved(engine: &Engine, g: u64, out: &EventQueue<Reply>) -> Result<()> {
    engine.prefs_command(5, "{}")?;
    out.push(Reply::Preferences(prefs(engine)?))?;
    out.push(Reply::Refresh(g))?;
    Ok(())
}
fn launch(engine: &Engine, item: &Item, action: Action, confirmed: bool) -> (bool, bool) {
    let flags = capabilities(item);
    if flags & 1 == 0 || flags & 16 != 0 && !confirmed {
        return (false, false);
    }
    match action {
        Action::Elevate if flags & 4 != 0 => {
            let Ok(length) = u32::try_from(item.target.len()) else {
                return (false, false);
            };
            let mut cancelled = 0;
            let status = vnotch_rust::vn_launcher_elevate(
                item.target.as_ptr(),
                length,
                item.kind as i32,
                &raw mut cancelled,
            );
            (status == 0 && cancelled == 0, cancelled != 0)
        }
        Action::Open => (
            engine.execute_target_path(&item.target, false).is_ok(),
            false,
        ),
        Action::Reveal if flags & 2 != 0 => (
            engine.execute_target_path(&item.target, true).is_ok(),
            false,
        ),
        _ => (false, false),
    }
}
