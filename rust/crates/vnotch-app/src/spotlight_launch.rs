use super::super::clipboard_win32;
use super::LaunchActions;
use super::SearchReplies;
use super::SearchSession;
use super::search::Action;
use super::view::Model;
use super::win32::WAKE;
use super::worker::{Command, Reply, Worker};
use super::{Event, Prefs, Spotlight, preferences, search, solid_icons, view};
use crate::Result;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use vnotch_core::spotlight::{
    SearchCompleteness, SpotlightResultKind as Kind, SpotlightSearchItem as Item,
};
use windows_sys::Win32::Foundation::HWND;

#[derive(Default)]
pub(super) struct LaunchState {
    pub(super) profile: PathBuf,
    pub(super) prefs: Prefs,
    pub(super) worker: Option<Worker>,
    pub(super) launching: Option<String>,
    pub(super) confirm: Option<(Item, String)>,
    pub(super) dialog: bool,
    pub(super) prefs_loaded: bool,
    pub(super) restore: Option<(String, f64)>,
    pub(super) history_clears: VecDeque<bool>,
    pub(super) clearing_history: bool,
}

impl LaunchState {
    pub(super) fn new(profile: PathBuf) -> Self {
        Self {
            profile,
            ..Self::default()
        }
    }

    pub(super) fn cancel_search(&mut self, model: &mut Model) {
        model.search.cancel();
        if let Some(worker) = &self.worker
            && worker.send(Command::Cancel).is_err()
        {
            self.worker = None;
        }
    }

    fn unavailable(&mut self, model: &mut Model) {
        if self.clearing_history {
            self.finish_history_clear(false);
        }
        self.worker = None;
        model.search.searching = false;
        model.search.completeness = Some(SearchCompleteness::Unavailable);
        self.launching = None;
    }

    pub(super) fn hydrate_prefs(&mut self) {
        if self.prefs_loaded {
            return;
        }
        let path = self.profile.join("spotlight-usage.preferences.json");
        if let Ok(json) = std::fs::read_to_string(path)
            && let Ok(model) =
                vnotch_core::spotlight::SpotlightPreferencesModel::from_json_str(&json, |name| {
                    std::env::var(name).ok()
                })
        {
            self.prefs = model.state().clone();
            self.prefs_loaded = true;
        }
    }

    pub(super) fn take_query(&mut self, now: f64) -> String {
        self.restore
            .take()
            .filter(|(_, t)| now - *t < 60000.)
            .map_or_default(|(q, _)| q)
    }

    fn close_preferences(&mut self) -> bool {
        if self.dialog && self.confirm.is_none() {
            self.dialog = false;
            return true;
        }
        false
    }

    fn take_confirmation(&mut self) -> Option<(Item, String)> {
        let pending = self.confirm.take()?;
        self.dialog = false;
        Some(pending)
    }

    fn begin_history_clear(&mut self) {
        self.clearing_history = true;
        self.restore = None;
    }

    fn finish_history_clear(&mut self, ok: bool) {
        self.clearing_history = false;
        self.history_clears.push_back(ok);
    }
}

impl Model {
    fn begin_query(&mut self, text: &str, now: f64) -> u64 {
        if text.trim().is_empty() && !self.search.query.trim().is_empty() {
            self.collapse = self.search.snapshot(now, self.partial_hint());
        } else if !text.trim().is_empty() {
            self.collapse = None;
        }
        let generation = self.search.begin(text.to_owned(), now);
        self.sync_esc_badge(now);
        generation
    }

    fn publish_rows(
        &mut self,
        (g, items): (u64, Vec<Item>),
        (completion, hydrate): (Option<SearchCompleteness>, Option<impl FnMut(String)>),
        now: f64,
    ) -> Option<Action> {
        let pending = self.search.pending;
        if !self.search.publish((g, items), completion, now) {
            return None;
        }
        self.sync_esc_badge(now);
        let rows = &self.search.rows;
        self.icons.retain(|key, _| {
            rows.iter()
                .any(|row| solid_icons::icon_request_key(row).as_deref() == Some(key.as_str()))
        });
        if let Some(mut hydrate) = hydrate {
            for key in rows.iter().filter_map(solid_icons::icon_request_key) {
                if !self.icons.contains_key(&key) {
                    hydrate(key);
                }
            }
        }
        if pending && (!rows.is_empty() || completion.is_some()) {
            self.search.pending = false;
            return Some(Action::Open);
        }
        None
    }

    fn apply_pin(&mut self, (target, pinned): (String, bool), session: u64, now: f64) -> bool {
        for row in &mut self.search.rows {
            if row.target.eq_ignore_ascii_case(&target) {
                row.is_pinned = pinned;
            }
        }
        if self.reduced {
            self.pin_feedback = None;
            return true;
        }
        self.pin_feedback = Some(view::PinFeedback {
            target,
            pinned,
            started: now,
            duration: if pinned { 240. } else { 160. },
            generation: self.search.generation,
            session,
        });
        false
    }
}

impl Spotlight {
    pub fn clear_history(&mut self) -> Result<()> {
        if self.launch.clearing_history {
            return Ok(());
        }
        self.session().search_session().clear_history()?;
        self.session().draw()
    }
    pub fn next_history_clear(&mut self) -> Option<bool> {
        self.launch.history_clears.pop_front()
    }

    fn resolve_item_title(loc: &vnotch_core::i18n::LocaleService, title: &str) -> String {
        if title.starts_with("spotlight.system.") {
            let localized = loc.get(title);
            if !vnotch_core::spotlight::should_use_fallback(&localized, title) {
                return localized;
            }
        }
        title.to_owned()
    }

    pub fn confirm(&mut self, session: u64, yes: bool) -> Result<()> {
        self.session().search_session().confirm(session, yes)
    }
}

impl LaunchState {
    pub(super) fn ensure_worker(&mut self, hwnd: HWND, history: bool) -> Result<&Worker> {
        if self.worker.is_none() {
            let worker = Worker::start(self.profile.clone(), hwnd as isize, WAKE)?;
            worker.send(Command::History(history))?;
            self.worker = Some(worker);
        }
        self.worker
            .as_ref()
            .ok_or_else(|| "Spotlight unavailable".into())
    }
}

impl LaunchActions<'_> {
    pub(super) fn ensure_worker(&mut self) -> Result<&Worker> {
        self.launch
            .ensure_worker(self.host.hwnd, self.settings.enable_spotlight_history)
    }

    pub(super) fn finish_history_clear(&mut self, ok: bool) {
        self.launch.finish_history_clear(ok);
        if !self.visibility.open {
            self.launch.worker = None;
        }
    }

    pub(super) fn pin(&mut self, item: Item, g: u64) -> Result<()> {
        self.launch.hydrate_prefs();
        let alias = self
            .launch
            .prefs
            .apps
            .iter()
            .find(|a| a.target.eq_ignore_ascii_case(&item.target))
            .map_or_default(|a| a.alias.clone());
        let pin = !item.is_pinned;
        self.ensure_worker()?
            .send(Command::Pin(g, item, pin, alias))?;
        Ok(())
    }

    pub(super) fn exclude(&mut self, item: &Item, g: u64) -> Result<()> {
        let path = Path::new(&item.target);
        if let Some(folder) = if item.kind == Kind::Folder {
            Some(path)
        } else {
            path.parent()
        } {
            self.ensure_worker()?
                .send(Command::Exclude(g, folder.to_string_lossy().into_owned()))?;
        }
        Ok(())
    }

    pub(super) fn confirm_item(&mut self, item: Item, query: String) {
        if let Some(v) = &self.frame.surface {
            let display_title = Spotlight::resolve_item_title(&v.renderer.loc, &item.title);
            self.launch.dialog = true;
            self.events.push_back(Event::Confirm {
                session: self.visibility.id,
                title: display_title.clone(),
                message: v
                    .renderer
                    .loc
                    .get("spotlight.system.confirmMessage")
                    .replace("{0}", &display_title),
            });
            self.launch.confirm = Some((item, query));
        }
    }

    pub(super) fn launch_item(&mut self, item: Item, query: String, action: Action) -> Result<()> {
        let session = self.visibility.id;
        let target = item.target.clone();
        self.ensure_worker()?
            .send(Command::Launch(session, item, query, action, false))?;
        self.launch.launching = Some(target);
        Ok(())
    }
}

impl SearchSession<'_> {
    pub(super) fn query(&mut self) -> Result<()> {
        let (text, selection) = self.shell.host.read();
        self.model.selection = selection;
        self.model.menu.clear();
        self.model.failure.clear();
        self.model.pin_feedback = None;
        self.model.context_menu = None;
        let now = super::elapsed_ms(self.epoch);
        if text != self.model.search.query {
            self.model.typed = Some(now);
            self.model.blink_at = now;
            self.model.prompt_reveal_at = None;
        }
        if self.model.ai {
            self.ai.draft.clone_from(&text);
            self.ai.restore_latest()?;
            self.launch.cancel_search(self.model);
            self.model.search.query = text;
            return Ok(());
        }
        let generation = self.model.begin_query(&text, now);
        self.launcher()
            .ensure_worker()?
            .send(Command::Query(generation, text))
    }

    pub(super) fn finish_pin_feedback(&mut self, now: f64) -> Result<()> {
        if self
            .model
            .pin_feedback
            .as_ref()
            .is_some_and(|fb| fb.finished(now))
            && let Some(fb) = self.model.pin_feedback.take()
            && fb.session == self.shell.visibility.id
            && fb.generation == self.model.search.generation
            && !self.shell.visibility.closing
        {
            self.query()?;
        }
        Ok(())
    }

    pub(super) fn fail(&mut self, key: &str, title: &str) {
        let now = super::elapsed_ms(self.epoch);
        if let Some(v) = &self.frame.surface {
            let display = Spotlight::resolve_item_title(&v.renderer.loc, title);
            self.model.failure = v.renderer.loc.get(key).replace("{0}", &display);
            self.frame.expires = now + 2800.;
        }
        self.frame.trigger_shake(now, self.model.reduced);
    }

    pub(super) fn no_result(&mut self, action: Action) {
        let s = &mut self.model.search;
        if s.searching && action == Action::Open {
            s.pending = true;
        } else if !s.query.trim().is_empty() {
            let now = super::elapsed_ms(self.epoch);
            self.frame.trigger_shake(now, self.model.reduced);
        }
    }

    pub(super) fn confirm(&mut self, session: u64, yes: bool) -> Result<()> {
        if self.shell.visibility.id != session {
            return Ok(());
        }
        if let Some((item, query)) = self.launch.take_confirmation() {
            if yes {
                let target = item.target.clone();
                self.launcher().ensure_worker()?.send(Command::Launch(
                    session,
                    item,
                    query,
                    Action::Open,
                    true,
                ))?;
                self.launch.launching = Some(target);
            } else {
                self.shell.host.show();
            }
        }
        Ok(())
    }

    pub(super) fn edit_preferences(&mut self, item: Option<Item>) -> Result<()> {
        self.launch.hydrate_prefs();
        let Some(view) = self.frame.surface.as_ref().map(|s| &s.renderer) else {
            return Ok(());
        };
        let icon = item
            .as_ref()
            .and_then(solid_icons::icon_request_key)
            .and_then(|key| self.model.icons.get(&key))
            .cloned();
        self.shell.editor = Some(preferences::Dialog::new(
            self.shell.host.hwnd,
            (self.launch.prefs.clone(), item, icon),
            (&view.loc, view.accent, self.model.liquid_glass()),
            (super::elapsed_ms(self.epoch), self.model.reduced),
        )?);
        self.launch.dialog = true;
        self.shell
            .host
            .configure(self.settings.enable_spotlight.then_some(false))
    }

    pub(super) fn preferences(&mut self, change: Option<preferences::Change>) -> Result<()> {
        self.shell.editor = None;
        self.shell.host.configure(
            self.settings
                .enable_spotlight
                .then_some(!self.shell.host.composing()),
        )?;
        if self.launch.close_preferences() {
            if let Some((app, folders)) = change {
                let g = self.model.search.generation;
                self.launcher()
                    .ensure_worker()?
                    .send(Command::Save(g, app, folders))?;
            }
            self.shell.host.show();
        }
        Ok(())
    }
}

impl SearchReplies<'_> {
    pub(super) fn handle_launch_reply(
        &mut self,
        (success, cancelled, title): (bool, bool, String),
        now: f64,
    ) {
        let target = self.search.launch.launching.take();
        if success {
            self.close = true;
        } else if !cancelled {
            if let Some(path) = target {
                self.search.model.search.remove_target(&path, now);
            }
            self.search.fail("spotlight.launchFailed", &title);
        }
    }

    pub(super) fn reply(&mut self, response: Reply, now: f64) -> Result<()> {
        match response {
            Reply::Preferences(p) => {
                self.search.launch.prefs = p;
                self.search.launch.prefs_loaded = true;
            }
            Reply::HistoryCleared(ok) => self.search.launcher().finish_history_clear(ok),
            Reply::Unavailable => self.search.launch.unavailable(self.search.model),
            _ if !self.search.shell.visibility.open || self.search.shell.visibility.closing => {}
            other => self.reply_to_search(other, now)?,
        }
        Ok(())
    }

    fn reply_to_search(&mut self, response: Reply, now: f64) -> Result<()> {
        match response {
            Reply::Refresh(g) if g == self.search.model.search.generation => self.search.query()?,
            Reply::Pinned(g, target, pinned) if g == self.search.model.search.generation => {
                if self.search.model.apply_pin(
                    (target, pinned),
                    self.search.shell.visibility.id,
                    now,
                ) {
                    self.search.query()?;
                }
            }
            Reply::Batch(g, items, done, status) => {
                if let Some(action) = self.search.model.publish_rows(
                    (g, items),
                    (
                        done.then_some(status),
                        self.search
                            .launch
                            .worker
                            .as_ref()
                            .map(|worker| move |key| worker.hydrate(g, key)),
                    ),
                    now,
                ) {
                    self.activate(action)?;
                }
            }
            other => self.handle_result_reply(other, now),
        }
        Ok(())
    }

    fn handle_result_reply(&mut self, response: Reply, now: f64) {
        match response {
            Reply::Icon(g, key, image)
                if g == self.search.model.search.generation
                    && self.search.model.search.rows.iter().any(|row| {
                        solid_icons::icon_request_key(row).as_deref() == Some(key.as_str())
                    }) =>
            {
                self.search.model.icons.insert(key, image);
            }
            Reply::Launch(id, success, cancelled, title)
                if id == self.search.shell.visibility.id =>
            {
                self.handle_launch_reply((success, cancelled, title), now);
            }
            Reply::Error(g, key) if g == self.search.model.search.generation => {
                self.search.fail(key, "");
            }
            _ => {}
        }
    }

    pub(super) fn copy_result(&mut self, item: &Item) {
        if clipboard_win32::copy_text(self.search.shell.host.hwnd, &item.target).is_ok() {
            self.close = true;
        } else {
            self.search.fail("spotlight.launchFailed", &item.title);
        }
    }

    pub(super) fn activate(&mut self, action: Action) -> Result<()> {
        self.search.model.menu.clear();
        if self.search.launch.launching.is_some() || self.search.launch.dialog {
            return Ok(());
        }
        let s = &mut self.search.model.search;
        let Some(item) = s.current().cloned() else {
            self.search.no_result(action);
            return Ok(());
        };
        let flags = search::capabilities(&item);
        let action = action.for_target(flags);
        let g = s.generation;
        let query = s.query.clone();
        match action {
            Action::Alias | Action::Preferences => {
                self.search
                    .edit_preferences((action == Action::Alias).then_some(item))?;
            }
            Action::Pin => self.search.launcher().pin(item, g)?,
            Action::Exclude => self.search.launcher().exclude(&item, g)?,
            Action::Reveal if flags & 2 == 0 => {}
            Action::Copy if flags & 8 == 0 => {}
            _ if action == Action::Copy || item.kind == Kind::Calculation => {
                self.copy_result(&item);
            }
            _ if flags & 16 != 0 => self.search.launcher().confirm_item(item, query),
            _ => self.search.launcher().launch_item(item, query, action)?,
        }
        Ok(())
    }
}

impl super::WindowSession<'_> {
    pub(super) fn replies(&mut self) -> Result<()> {
        self.conversation().drain_chat_replies()?;
        let mut buffer = Vec::new();
        if let Some(w) = &self.launch.worker {
            w.replies.drain_into(&mut buffer, 256);
        }
        let now = super::elapsed_ms(self.epoch);
        for response in buffer {
            let mut replies = self.responses();
            replies.reply(response, now)?;
            if replies.close {
                self.close()?;
            }
        }
        Ok(())
    }
}

impl SearchSession<'_> {
    fn clear_history(&mut self) -> Result<()> {
        self.launcher()
            .ensure_worker()?
            .send(Command::ClearHistory)?;
        self.launch.begin_history_clear();
        self.launch.cancel_search(self.model);
        let draft = self
            .model
            .ai
            .then(|| std::mem::take(&mut self.model.search.query));
        if !self.model.ai {
            self.shell.host.set("", false);
            self.model.selection = (0, 0);
            self.model.failure.clear();
            self.model.hover = None;
            self.model.result_hover.clear();
        }
        self.model.menu.clear();
        self.model.icons.clear();
        self.model.search.reset(draft.unwrap_or_default());
        Ok(())
    }
}
