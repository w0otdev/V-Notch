//! `SetupWindow`. The caller routes `AppSession` events from the shared UI loop.
use crate::Result;
use crate::dialogs::{ButtonMotion, PointerFlags, ease_out_cubic, step_scalar};
use crate::onboarding::{LANGUAGES, LanguageMotion, LanguagePose, Terms, Transition};
use crate::setup_backend::utility;
use serde_json::json;
use std::path::Path;
use vnotch_core::i18n::LocaleService;
use vnotch_core::setup::install::SetupInstallOptions;
use vnotch_core::setup::uninstall::{SetupWizardMode, SetupWizardModel, build_setup_wizard_model};
use vnotch_rust::sys::app_session::{AppSession, AppSessionEvent};
use vnotch_rust::sys::setup_fs::{
    is_network_drive, is_running_as_administrator, query_known_setup_folders,
};

pub const CANCEL: u8 = 8;
#[path = "setup_view.rs"]
mod view;
pub use view::{SetupView, ThumbState};

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    None,
    Message(String),
    Browse,
    Install(SetupInstallOptions),
    Exit { code: i32, launch: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Close,
    Next,
    Back,
    Cancel,
    Language(usize),
    Terms,
    TermsLink(usize),
    Agree,
    Path,
    Browse,
    Startup,
    Launch,
}

#[derive(Debug, PartialEq, Eq)]
enum Installation {
    Idle,
    Pending,
    Running(u64),
    Failed,
}

const CARET_BLINK: f64 = 0.53;

fn quad_out(t: f64) -> f64 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u
}

#[derive(Clone, Copy)]
struct HoverTween {
    from: f64,
    to: f64,
    elapsed: f64,
}

impl HoverTween {
    const fn rest(value: f64) -> Self {
        Self {
            from: value,
            to: value,
            elapsed: 1.0,
        }
    }

    fn value(self, duration: f64, ease: fn(f64) -> f64) -> f64 {
        let t = crate::motion::progress(self.elapsed, duration);
        crate::motion::mix(self.from, self.to, ease(t))
    }

    fn step(
        &mut self,
        (target, reduced): (f64, bool),
        (duration, dt): (f64, f64),
        ease: fn(f64) -> f64,
    ) {
        if reduced {
            self.from = target;
            self.to = target;
            self.elapsed = duration;
            return;
        }
        if (self.to - target).abs() > f64::EPSILON {
            self.from = self.value(duration, ease);
            self.to = target;
            self.elapsed = 0.0;
        }
        self.elapsed = (self.elapsed + dt.max(0.0)).min(duration);
    }

    fn moving(self, target: f64, duration: f64) -> bool {
        (self.to - target).abs() > f64::EPSILON || self.elapsed < duration
    }
}

struct SetupMotion {
    controls: [ButtonMotion; 9],
    lang_hover: [HoverTween; LANGUAGES.len()],
    language_buttons: crate::motion::ButtonSprings<usize>,
    languages: [LanguageMotion; LANGUAGES.len()],
    path_focus: f64,
    checks: [f64; 3],
    caret_elapsed: f64,
    caret_visible: bool,
}

fn control_slot(control: Control) -> Option<usize> {
    match control {
        Control::Close => Some(0),
        Control::Next => Some(1),
        Control::Back => Some(2),
        Control::Cancel => Some(3),
        Control::Browse => Some(4),
        Control::Path => Some(5),
        Control::Agree => Some(6),
        Control::Startup => Some(7),
        Control::Launch => Some(8),
        Control::Language(_) | Control::Terms | Control::TermsLink(_) => None,
    }
}

fn check_slot(control: Control) -> Option<usize> {
    match control {
        Control::Agree => Some(0),
        Control::Startup => Some(1),
        Control::Launch => Some(2),
        _ => None,
    }
}

const ALL_CONTROLS: [Control; 9] = [
    Control::Close,
    Control::Next,
    Control::Back,
    Control::Cancel,
    Control::Browse,
    Control::Path,
    Control::Agree,
    Control::Startup,
    Control::Launch,
];

impl SetupMotion {
    fn new(language: &str, checks: [bool; 3]) -> Self {
        Self {
            controls: [ButtonMotion::default(); 9],
            lang_hover: [HoverTween::rest(0.0); LANGUAGES.len()],
            language_buttons: Default::default(),
            languages: LANGUAGES.map(|(code, ..)| LanguageMotion::new(code == language)),
            path_focus: 0.0,
            checks: checks.map(|v| if v { 1.0 } else { 0.0 }),
            caret_elapsed: 0.0,
            caret_visible: true,
        }
    }
}

#[derive(Clone, Copy)]
struct WizardFlags(u8);

impl WizardFlags {
    const REVEAL_LANGUAGE: u8 = 1 << 0;
    const CANCEL: u8 = 1 << 1;
    const REDUCED: u8 = 1 << 2;

    fn new(reduced: bool) -> Self {
        let mut bits = Self::REVEAL_LANGUAGE;
        if reduced {
            bits |= Self::REDUCED;
        }
        Self(bits)
    }

    fn has(self, mask: u8) -> bool {
        (self.0 & mask) != 0
    }

    fn set(&mut self, mask: u8, value: bool) {
        if value {
            self.0 |= mask;
        } else {
            self.0 &= !mask;
        }
    }
}

pub struct Wizard {
    pub model: SetupWizardModel,
    pub loc: LocaleService,
    options: SetupInstallOptions,
    pub launch: bool,
    pub terms: Terms,
    pub scroll: f64,
    pub language_scroll: f64,
    pub progress: Option<f64>,
    pub status: String,
    installation: Installation,
    clock: f64,
    fps: f64,
    pub hover: Option<Control>,
    pub pressed: Option<Control>,
    pub focus: Option<Control>,
    space: Option<Control>,
    progress_started: f64,
    motion: SetupMotion,
    caret: usize,
    anchor: usize,
    entered: f64,
    page: u8,
    flags: WizardFlags,
    turn: Option<Transition>,
}

fn initial_installation(auto_update: bool) -> Installation {
    if auto_update {
        Installation::Pending
    } else {
        Installation::Idle
    }
}

fn initial_wizard_setup(
    mut options: SetupInstallOptions,
    mode: SetupWizardMode,
) -> (
    SetupWizardModel,
    LocaleService,
    SetupInstallOptions,
    SetupMotion,
) {
    let model = build_setup_wizard_model(mode);
    let loc = LocaleService::new(&[]);
    loc.set_language(&options.language);
    options.language = loc.current_language();
    let checks = [false, options.start_with_windows, true];
    let motion = SetupMotion::new(&options.language, checks);
    (model, loc, options, motion)
}

fn word_delete_start(prefix: &str) -> usize {
    let trimmed = prefix.trim_end_matches(char::is_whitespace);
    if trimmed.len() < prefix.len() {
        return trimmed.len();
    }
    let sep = |c: char| c.is_whitespace() || matches!(c, '\\' | '/');
    let after_sep = trimmed.trim_end_matches(sep);
    if after_sep.len() < trimmed.len() {
        return after_sep.len();
    }
    after_sep.rfind(sep).map_or(0, |i| {
        i + after_sep[i..].chars().next().map_or(0, char::len_utf8)
    })
}

fn word_end(suffix: &str) -> usize {
    let group = |c: char| (c.is_whitespace(), matches!(c, '\\' | '/'));
    let mut chars = suffix.char_indices();
    let Some((_, first)) = chars.next() else {
        return 0;
    };
    chars
        .find(|&(_, c)| group(c) != group(first))
        .map_or(suffix.len(), |(i, _)| i)
}

fn validate(dir: &str, loc: &LocaleService) -> std::result::Result<String, String> {
    use vnotch_core::setup::paths::{requires_admin_for_install_path, validate_install_directory};
    if dir.trim().is_empty() {
        return Err(loc.get("setup.directory.required"));
    }
    let path = validate_install_directory(
        dir,
        &vnotch_rust::sys::fs::Win32ReparseInspector,
        &is_network_drive,
    )
    .map_err(|e| {
        loc.get("setup.directory.invalid")
            .replace("{0}", &e.to_string())
    })?;
    let folders = query_known_setup_folders();
    let protected = [
        folders.windows.as_str(),
        folders.program_files.as_str(),
        folders.program_files_x86.as_str(),
        folders.program_data.as_str(),
    ];
    if requires_admin_for_install_path(&path, &protected) && !is_running_as_administrator() {
        return Err(loc.get("setup.directory.adminRequired"));
    }
    Ok(path)
}

impl Wizard {
    #[cfg(test)]
    pub(crate) fn preview(language: &str, install_directory: String, step: u8) -> Self {
        let options = SetupInstallOptions {
            source_directory: "fixture source".into(),
            install_directory,
            language: language.into(),
            start_with_windows: true,
        };
        let mut wizard = Self::new(options, SetupWizardMode::Fresh, false);
        wizard.page = step;
        wizard.status = wizard.loc.get("setup.install.preparing");
        wizard
    }
    pub fn open(source: String, language: String, (auto, reduced): (bool, bool)) -> Result<Self> {
        let mut directory = vnotch_rust::sys::setup_reg::select_default_install_dir();
        let existing = Path::new(&directory).join("V-Notch.exe").is_file();
        let mut mode = if existing {
            SetupWizardMode::Upgrade
        } else {
            SetupWizardMode::Fresh
        };
        if auto
            && existing
            && let Ok(path) = validate(&directory, &LocaleService::new(&[]))
            && let Ok(full) = std::path::absolute(&source)
            && !vnotch_core::security::paths::paths_overlap(&full.to_string_lossy(), &path)
        {
            directory = path;
            mode = SetupWizardMode::AutoUpdate;
        }
        let start = utility(&json!({"operation":"initialStartup","path":directory}))?
            .as_bool()
            .ok_or("Invalid startup preference")?;
        Ok(Self::new(
            SetupInstallOptions {
                source_directory: source,
                install_directory: directory,
                language,
                start_with_windows: start,
            },
            mode,
            reduced,
        ))
    }

    fn new(options: SetupInstallOptions, mode: SetupWizardMode, reduced: bool) -> Self {
        let (model, loc, options, motion) = initial_wizard_setup(options, mode);
        let end = options.install_directory.len();
        Self {
            page: model.initial_step_index,
            installation: initial_installation(model.is_auto_update),
            motion,
            model,
            loc,
            anchor: end,
            caret: end,
            options,
            entered: 0.0,
            launch: true,
            terms: Terms::default(),
            scroll: 0.0,
            language_scroll: 0.0,
            progress: None,
            status: String::new(),
            clock: 0.0,
            fps: 60.0,
            hover: None,
            pressed: None,
            focus: None,
            space: None,
            progress_started: 0.0,
            flags: WizardFlags::new(reduced),
            turn: None,
        }
    }
    fn set_reveal_language(&mut self, value: bool) {
        self.flags.set(WizardFlags::REVEAL_LANGUAGE, value);
    }
    fn take_reveal_language(&mut self) -> bool {
        let reveal = self.flags.has(WizardFlags::REVEAL_LANGUAGE);
        self.flags.set(WizardFlags::REVEAL_LANGUAGE, false);
        reveal
    }
    pub fn set_fps(&mut self, fps: u32) {
        self.fps = f64::from(fps.clamp(24, 550));
    }

    fn sampled(&self) -> f64 {
        // All clocks within a WPF window share the same desired-frame boundaries.
        (self.clock * self.fps + 1e-9).floor() / self.fps
    }

    pub fn page(&self) -> u8 {
        self.turn.as_ref().map_or_else(
            || {
                if self.flags.has(WizardFlags::CANCEL) {
                    CANCEL
                } else {
                    self.page
                }
            },
            Transition::visible,
        )
    }
    pub fn step(&self) -> u8 {
        self.turn
            .as_ref()
            .map_or(self.page, |turn| turn.step(self.page))
    }
    pub fn directory(&self) -> &str {
        &self.options.install_directory
    }
    pub fn set_directory(&mut self, path: String) {
        if self.page() == 4 && self.turn.is_none() {
            self.caret = path.len();
            self.anchor = self.caret;
            self.options.install_directory = path;
            self.reset_caret_blink();
        }
    }
    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.directory().len();
        self.reset_caret_blink();
    }
    pub fn move_caret(&mut self, key: usize, extend: bool) {
        let path = &self.options.install_directory;
        self.caret = match key {
            37 if !extend && self.anchor != self.caret => self.anchor.min(self.caret),
            39 if !extend && self.anchor != self.caret => self.anchor.max(self.caret),
            36 => 0,
            35 => path.len(),
            37 => path[..self.caret]
                .char_indices()
                .next_back()
                .map_or(0, |(i, _)| i),
            39 => self.caret + path[self.caret..].chars().next().map_or(0, char::len_utf8),
            _ => self.caret,
        };
        if !extend {
            self.anchor = self.caret;
        }
        self.reset_caret_blink();
    }
    pub fn selected_path(&self) -> &str {
        &self.directory()[self.anchor.min(self.caret)..self.anchor.max(self.caret)]
    }

    fn change_path(&mut self, text: &str, delete: bool) {
        let path = &mut self.options.install_directory;
        match text {
            "\u{8}" if self.caret > 0 => {
                let (i, _) = path[..self.caret]
                    .char_indices()
                    .next_back()
                    .unwrap_or_default();
                path.drain(i..self.caret);
                self.caret = i;
            }
            "\u{7f}" if self.caret < path.len() => {
                path.remove(self.caret);
            }
            _ if !delete => {
                path.insert_str(self.caret, text);
                self.caret += text.len();
            }
            _ => {}
        }
        self.anchor = self.caret;
    }

    pub fn move_word(&mut self, (forward, extend): (bool, bool)) {
        if self.page() != 4 || self.turn.is_some() {
            return;
        }
        self.caret = if forward {
            self.caret + word_end(&self.directory()[self.caret..])
        } else {
            word_delete_start(&self.directory()[..self.caret])
        };
        if !extend {
            self.anchor = self.caret;
        }
        self.reset_caret_blink();
    }

    pub fn delete_word_back(&mut self) {
        if self.anchor == self.caret {
            self.move_word((false, true));
        }
        self.edit_path("\u{8}");
    }

    pub fn delete_word_forward(&mut self) {
        if self.anchor == self.caret {
            self.move_word((true, true));
        }
        self.edit_path("\u{7f}");
    }

    pub fn edit_path(&mut self, text: &str) {
        if self.page() != 4 || self.turn.is_some() {
            return;
        }
        let path = &mut self.options.install_directory;
        let delete = matches!(text, "\u{8}" | "\u{7f}");
        let range = self.anchor.min(self.caret)..self.anchor.max(self.caret);
        if !delete
            && (text.is_empty()
                || text.contains(char::is_control)
                || path.len() - range.len() + text.len() > 32767)
        {
            return;
        }
        if !range.is_empty() {
            self.caret = range.start;
            self.anchor = self.caret;
            path.drain(range);
            self.reset_caret_blink();
            if delete {
                return;
            }
        }
        self.change_path(text, delete);
        self.reset_caret_blink();
    }
    pub fn back_visible(&self) -> bool {
        match self.page() {
            0 | 7 => false,
            2 => !self.model.is_upgrade,
            4 => !self.model.is_auto_update,
            6 => self.failed(),
            _ => true,
        }
    }
    pub fn next_enabled(&self) -> bool {
        self.turn.is_none()
            && self.page() != 6
            && (self.page() != 2 || self.terms.read && self.terms.accepted)
    }
    pub fn transitioning(&self) -> bool {
        self.turn.is_some()
    }

    pub fn space_down(&mut self) {
        if self.turn.is_none() && self.pressed.is_none() && !self.path_focused() {
            self.space = self.focus;
        }
    }
    fn close_scale(&self) -> f64 {
        let motion = self.control_motion(Control::Close);
        motion.spring.scale_with_lift(motion.now, 0.90, 0.15)
    }

    pub(crate) fn language_hover(&self, index: usize) -> f64 {
        if self.reduced() {
            f64::from(self.hover == Some(Control::Language(index)))
        } else {
            self.motion.lang_hover[index].value(0.13, quad_out)
        }
    }

    pub fn space_up(&mut self) -> Option<Control> {
        self.space
            .take()
            .filter(|button| Some(*button) == self.focus)
    }

    pub fn cancel_space(&mut self) -> bool {
        self.space.take().is_some()
    }
    pub fn pose(&self, i: u8) -> (f64, f64) {
        self.turn.as_ref().map_or((1.0, 0.0), |t| t.pose(i))
    }
    pub fn buttons(&self) -> (f64, f64) {
        self.turn.as_ref().map_or((1.0, 0.0), Transition::buttons)
    }
    fn control_flags(&self, control: Control) -> PointerFlags {
        let hovered = self.hover == Some(control);
        PointerFlags {
            hovered,
            pressed: hovered && self.pressed == Some(control) || self.space == Some(control),
            reduced: self.reduced(),
        }
    }
    pub(crate) fn control_motion(&self, control: Control) -> ButtonMotion {
        let mut motion = match control_slot(control) {
            Some(i) => self.motion.controls[i],
            None => match control {
                Control::Language(i) if i < LANGUAGES.len() => ButtonMotion {
                    hover: self.language_hover(i),
                    ..ButtonMotion::default()
                },
                _ => ButtonMotion::default(),
            },
        };
        if self.reduced() {
            motion.advance(self.control_flags(control), 0.0);
        }
        motion
    }
    pub(crate) fn language_pose(&self, index: usize) -> LanguagePose {
        self.motion.languages[index].pose()
    }
    fn check_state(&self) -> [bool; 3] {
        [
            self.terms.accepted,
            self.options.start_with_windows,
            self.launch,
        ]
    }
    pub fn checked(&self, control: Control) -> bool {
        check_slot(control).is_some_and(|slot| self.check_state()[slot])
    }

    pub fn announcement(&self) -> String {
        let page = self.page();
        if page == 6 && !self.status.is_empty() && self.focus.is_none() {
            return self.status.clone();
        }
        if let Some(control) = self.focus
            && let Some(text) = self.focus_announcement(page, control)
        {
            return text;
        }
        self.page_announcement(page)
    }

    fn focus_announcement(&self, page: u8, control: Control) -> Option<String> {
        let key = match control {
            Control::Close => "common.close",
            Control::Next if page == CANCEL => "setup.btn.cancelSetup",
            Control::Next if page == 7 => "setup.btn.finish",
            Control::Next => "setup.btn.continue",
            Control::Back if page == CANCEL => "setup.btn.keepSetup",
            Control::Back => "setup.btn.back",
            Control::Cancel => "setup.btn.cancel",
            Control::Language(i) if i < LANGUAGES.len() => return Some(LANGUAGES[i].1.into()),
            Control::Browse => "setup.directory.browse",
            Control::Path => {
                return Some(format!(
                    "{} {}",
                    self.loc.get("setup.directory.headline"),
                    self.directory()
                ));
            }
            Control::Agree | Control::Startup | Control::Launch => {
                return Some(self.checkbox_announcement(control));
            }
            _ => return None,
        };
        Some(self.loc.get(key))
    }

    fn checkbox_announcement(&self, control: Control) -> String {
        let label = match control {
            Control::Agree => "setup.terms.checkbox",
            Control::Startup => "setup.startup.checkbox",
            _ => "setup.finish.launch",
        };
        let state = if self.checked(control) {
            "network.on"
        } else {
            "network.off"
        };
        format!("{} {}", self.loc.get(label), self.loc.get(state))
    }

    fn page_announcement(&self, page: u8) -> String {
        if page == 2 {
            return format!(
                "{} {}",
                self.loc.get("setup.terms.headline"),
                self.terms.hint(&self.loc)
            );
        }
        let key = match page {
            0 => "setup.language.headline",
            1 => "setup.welcome.headline",
            3 => "setup.intro.headline",
            4 => "setup.directory.headline",
            5 => "setup.startup.headline",
            6 => "setup.install.headline",
            7 => "setup.finish.headline",
            _ => "setup.cancel.headline",
        };
        self.loc.get(key)
    }
    pub(crate) fn check_progress(&self, control: Control) -> f64 {
        let Some(slot) = check_slot(control) else {
            return 0.0;
        };
        if self.reduced() {
            return if self.check_state()[slot] { 1.0 } else { 0.0 };
        }
        ease_out_cubic(self.motion.checks[slot])
    }
    pub(crate) fn path_focus_alpha(&self) -> f64 {
        if self.reduced() {
            return if self.path_focused() { 1.0 } else { 0.0 };
        }
        ease_out_cubic(self.motion.path_focus)
    }
    pub fn path_focused(&self) -> bool {
        self.page() == 4 && self.turn.is_none() && self.focus == Some(Control::Path)
    }
    pub(crate) fn caret_visible(&self) -> bool {
        self.path_focused() && (self.reduced() || self.motion.caret_visible)
    }
    pub fn reset_caret_blink(&mut self) {
        self.motion.caret_elapsed = 0.0;
        self.motion.caret_visible = true;
    }
    pub fn caret_blink_period(&self) -> Option<std::time::Duration> {
        if self.reduced() || !self.path_focused() {
            return None;
        }
        let remain = (CARET_BLINK - self.motion.caret_elapsed).clamp(0.016, CARET_BLINK);
        Some(std::time::Duration::from_secs_f64(remain))
    }
    pub fn blur(&mut self) -> bool {
        let mut changed = self.hover.take().is_some();
        changed |= self.pressed.take().is_some();
        changed |= self.cancel_space();
        if self.focus == Some(Control::Path) {
            self.focus = None;
            self.reset_caret_blink();
            changed = true;
        }
        changed
    }
    pub fn drag_button(&mut self, point: (f64, f64)) -> bool {
        let Some(control) = self.pressed else {
            return false;
        };
        if matches!(control, Control::Language(_)) {
            self.sync_language_buttons();
            return self.motion.language_buttons.drag(point);
        }
        let Some(i) = control_slot(control) else {
            return false;
        };
        let flags = self.control_flags(control);
        let motion = &mut self.motion.controls[i];
        motion.advance(flags, 0.0);
        motion.spring.drag(point)
    }
    fn step_button_controls(&mut self, dt: f64) {
        let reduced = self.reduced();
        for (i, control) in ALL_CONTROLS.into_iter().enumerate() {
            let flags = self.control_flags(control);
            let motion = &mut self.motion.controls[i];
            if !reduced
                && matches!(
                    control,
                    Control::Close | Control::Next | Control::Back | Control::Cancel
                )
            {
                motion.advance_timed(flags, dt, [0.15, 0.15, 0.08, 0.15]);
            } else {
                motion.advance(flags, dt);
            }
        }
    }
    fn step_caret_blink(&mut self, focused: bool, dt: f64) {
        if !focused {
            self.reset_caret_blink();
            return;
        }
        self.motion.caret_elapsed += dt;
        if self.motion.caret_elapsed >= CARET_BLINK {
            let flips = (self.motion.caret_elapsed / CARET_BLINK).floor();
            self.motion.caret_elapsed -= flips * CARET_BLINK;
            if flips % 2.0 >= 1.0 {
                self.motion.caret_visible = !self.motion.caret_visible;
            }
        }
    }
    fn step_controls(&mut self, dt: f64) {
        let focused = self.path_focused();
        let checks = self.check_state();
        self.step_button_controls(dt);
        if self.reduced() {
            self.motion.path_focus = if focused { 1.0 } else { 0.0 };
            self.motion.checks = checks.map(|v| if v { 1.0 } else { 0.0 });
            self.reset_caret_blink();
            return;
        }
        step_scalar(&mut self.motion.path_focus, focused, (0.16, 0.20), dt);
        for (slot, checked) in self.motion.checks.iter_mut().zip(checks) {
            step_scalar(slot, checked, (0.16, 0.16), dt);
        }
        self.step_caret_blink(focused, dt);
    }
    fn sync_language_buttons(&mut self) {
        let index = |control| match control {
            Some(Control::Language(i)) => Some(i),
            _ => None,
        };
        let reduced = self.reduced();
        self.motion.language_buttons.sync(
            index(self.hover).as_ref(),
            index(self.pressed.or(self.space)).as_ref(),
            reduced,
        );
    }

    fn step_languages(&mut self, dt: f64) {
        let reduced = self.reduced();
        self.sync_language_buttons();
        self.motion.language_buttons.advance(dt, reduced);
        for i in 0..LANGUAGES.len() {
            let hovered = f64::from(self.hover == Some(Control::Language(i)));
            self.motion.lang_hover[i].step((hovered, reduced), (0.13, dt), quad_out);
            self.motion.languages[i].advance(if reduced { 0.24 } else { dt });
        }
    }
    fn controls_moving(&self) -> bool {
        if self.reduced() {
            return false;
        }
        let buttons = ALL_CONTROLS
            .into_iter()
            .enumerate()
            .any(|(i, c)| self.motion.controls[i].moving(self.control_flags(c)));
        let focus_target = if self.path_focused() { 1.0 } else { 0.0 };
        let focus = (self.motion.path_focus - focus_target).abs() > f64::EPSILON;
        let checks = self
            .motion
            .checks
            .into_iter()
            .zip(self.check_state())
            .any(|(v, on)| (v - if on { 1.0 } else { 0.0 }).abs() > f64::EPSILON);
        let langs = (0..LANGUAGES.len()).any(|i| {
            let hovered = f64::from(self.hover == Some(Control::Language(i)));
            self.motion.lang_hover[i].moving(hovered, 0.13) || self.motion.languages[i].moving()
        });
        buttons || focus || checks || langs || self.motion.language_buttons.moving()
    }
    pub fn moving(&self) -> bool {
        self.turn.is_some()
            || (!self.reduced()
                && (self.sampled() < 0.64
                    || (self.page() == 7 && self.sampled() - self.entered < 0.53)
                    || (self.page() == 6 && !self.failed() && self.progress.is_none())))
            || self.controls_moving()
    }

    pub fn reduced(&self) -> bool {
        self.flags.has(WizardFlags::REDUCED)
    }
    pub fn set_reduced(&mut self, reduced: bool) {
        if reduced == self.reduced() {
            return;
        }
        // Both directions must preserve the final pose of skipped animations.
        self.clock = self.clock.max(1.0);
        self.entered = self.sampled() - 1.0;
        if self.turn.take().is_some() {
            self.scroll = 0.0;
        }
        self.flags.set(WizardFlags::REDUCED, true);
        self.step_controls(0.0);
        self.step_languages(0.0);
        self.flags.set(WizardFlags::REDUCED, reduced);
    }
    fn navigate(&mut self, to: u8, forward: bool) {
        let old = self.page();
        let cancel = to == CANCEL;
        self.flags.set(WizardFlags::CANCEL, cancel);
        if !cancel {
            self.page = to;
        }
        self.focus = None;
        self.hover = None;
        self.pressed = None;
        self.space = None;
        self.set_reveal_language(to == 0);
        self.reset_caret_blink();
        self.caret = self.options.install_directory.len();
        self.anchor = self.caret;
        self.entered = self.sampled();
        if self.reduced() {
            self.scroll = 0.0;
        } else {
            self.turn = Some(Transition::new(old, to, forward));
        }
    }
    pub fn advance(&mut self, dt: f64) -> Action {
        let step = dt.max(0.0);
        let previous = self.sampled();
        self.clock += step;
        self.step_controls(step);
        self.step_languages(step);
        let now = self.sampled();
        if let Some(turn) = &mut self.turn {
            let exiting = turn.exiting();
            turn.time += now - previous;
            if exiting && !turn.exiting() {
                self.scroll = 0.0;
            }
            if !turn.finished() {
                return Action::None;
            }
            // FinishPage starts its check mark in OnPageEntered.
            self.entered = now;
            self.turn = None;
        }
        if self.installation == Installation::Pending {
            self.installation = Installation::Idle;
            self.status = self.loc.get("setup.install.preparing");
            return Action::Install(self.options.clone());
        }
        Action::None
    }
    fn cancel_setup(&mut self, page: u8) -> Action {
        match page {
            6 if !self.failed() => {
                return Action::Message(self.loc.get("setup.install.inProgress"));
            }
            7 | CANCEL => {
                return Action::Exit {
                    code: i32::from(page != 7),
                    launch: false,
                };
            }
            _ => self.navigate(CANCEL, true),
        }
        self.advance(0.0)
    }

    fn next_page(&mut self, page: u8) -> Action {
        if page == CANCEL || page == 7 {
            return Action::Exit {
                code: i32::from(page != 7),
                launch: page == 7 && self.launch,
            };
        }
        if page == 4 || (page == 2 && self.model.is_upgrade) {
            match validate(self.directory(), &self.loc) {
                Ok(path) => self.options.install_directory = path,
                Err(msg) => return Action::Message(msg),
            }
        }
        let to = if self.model.is_upgrade && matches!(page, 2 | 4) {
            6
        } else {
            page + 1
        };
        if to == 6 {
            self.installation = Installation::Pending;
            self.progress = None;
            self.progress_started = self.sampled();
            self.status = self.loc.get("setup.install.copying");
        }
        self.navigate(to, true);
        self.advance(0.0)
    }

    pub fn failed(&self) -> bool {
        self.installation == Installation::Failed
    }

    pub fn installing(&self) -> bool {
        matches!(self.installation, Installation::Running(_))
    }

    fn select_language(&mut self, index: usize) {
        if let Some(&(code, _, _, _)) = crate::onboarding::LANGUAGES.get(index)
            && self.options.language != code
        {
            self.loc.set_language(code);
            self.options.language = self.loc.current_language();
            let reduced = self.reduced();
            for (i, motion) in self.motion.languages.iter_mut().enumerate() {
                motion.select((i == index, reduced));
            }
            self.set_reveal_language(true);
            self.terms = Terms::default();
        }
    }

    pub fn press(&mut self, control: Control) -> Action {
        use Control::{Back, Cancel, Close, Next};
        if self.turn.is_some() {
            return Action::None;
        }
        let page = self.page();
        match control {
            Close | Cancel => return self.cancel_setup(page),
            Back if self.back_visible() => {
                let to = match page {
                    CANCEL => self.page,
                    6 => 4,
                    4 if self.model.is_upgrade => 2,
                    _ => page - 1,
                };
                self.navigate(to, false);
            }
            Next if self.next_enabled() => return self.next_page(page),
            Control::Language(index) if page == 0 => self.select_language(index),
            Control::Agree if page == 2 => self.terms.toggle(),
            Control::Browse if page == 4 => return Action::Browse,
            Control::Startup if page == 5 => {
                self.options.start_with_windows = !self.options.start_with_windows;
            }
            Control::Launch if page == 7 => self.launch = !self.launch,
            _ => {}
        }
        self.advance(0.0)
    }

    pub fn install(&mut self, session: &AppSession, options: SetupInstallOptions) {
        if self.page() != 6
            || self.installation != Installation::Idle
            || self.options != options
            || self.turn.is_some()
        {
            return;
        }
        match session.start_install_job(options) {
            Ok(id) => self.installation = Installation::Running(id),
            Err(e) => self.fail(&e.to_string()),
        }
    }
    fn fail(&mut self, reason: &str) {
        self.installation = Installation::Failed;
        self.progress = Some(0.0);
        self.status = self.loc.get("setup.install.failed").replace("{0}", reason);
    }
    fn apply_install_progress(
        &mut self,
        status_key: &str,
        detail: Option<&str>,
        progress: Option<f64>,
    ) {
        self.status = self
            .loc
            .get(status_key)
            .replace("{0}", detail.unwrap_or_default());
        if progress.is_none() && self.progress.is_some() {
            self.progress_started = self.sampled();
        }
        self.progress = progress;
    }

    fn apply_install_finished(&mut self, succeeded: bool, error: Option<&str>) {
        self.installation = Installation::Idle;
        if succeeded {
            self.progress = Some(1.0);
            self.status = self.loc.get("setup.install.complete");
            self.navigate(7, true);
        } else {
            self.fail(error.unwrap_or_default());
        }
    }

    pub fn event(&mut self, event: &AppSessionEvent) -> bool {
        match event {
            AppSessionEvent::InstallProgress {
                job_id,
                status_key,
                detail,
                current_step,
                total_steps,
                is_indeterminate,
                ..
            } if self.installation == Installation::Running(*job_id) => {
                let progress = (!is_indeterminate).then(|| {
                    (f64::from(*current_step) / f64::from((*total_steps).max(1))).min(1.0)
                });
                self.apply_install_progress(status_key, detail.as_deref(), progress);
            }
            AppSessionEvent::InstallFinished {
                job_id,
                succeeded,
                error,
                ..
            } if self.installation == Installation::Running(*job_id) => {
                self.apply_install_finished(*succeeded, error.as_deref());
            }
            _ => return false,
        }
        true
    }
    pub fn launch_installed(&self) -> Result<()> {
        if self.page() != 7 || !self.launch {
            return Ok(());
        }
        if utility(
            &json!({"operation":"launchInstalled","directory":self.directory(),"mode":"app"}),
        )?
        .as_bool()
            != Some(true)
        {
            return Err("Failed to launch installed app".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(mode: SetupWizardMode) -> Wizard {
        Wizard::new(
            SetupInstallOptions {
                source_directory: "source".into(),
                install_directory: "fixture".into(),
                language: "en".into(),
                start_with_windows: true,
            },
            mode,
            true,
        )
    }
    #[test]
    fn language_focus_visits_unrealized_rows_and_keeps_them_visible() -> Result<()> {
        let mut wizard = fixture(SetupWizardMode::Fresh);
        wizard.press(Control::Language(16));
        let mut view = SetupView::new(96, 520.0, 420.0)?;
        view.draw(&mut wizard)?;
        assert!(wizard.language_scroll > 0.0);
        view.focus_next(&mut wizard, false);
        assert_eq!(wizard.focus, Some(Control::Close));
        for index in 0..LANGUAGES.len() {
            view.focus_next(&mut wizard, false);
            view.draw(&mut wizard)?;
            assert_eq!(wizard.focus, Some(Control::Language(index)));
            assert!(view.focus_visible(&wizard));
        }
        view.focus_next(&mut wizard, false);
        assert_eq!(wizard.focus, Some(Control::Cancel));
        view.focus_next(&mut wizard, true);
        assert_eq!(wizard.focus, Some(Control::Language(16)));
        wizard.page = 2;
        wizard.focus = Some(Control::Back);
        view.draw(&mut wizard)?;
        view.focus_next(&mut wizard, false);
        assert_eq!(wizard.focus, Some(Control::Close));
        wizard.terms.layout(100.0, 200.0);
        view.draw(&mut wizard)?;
        view.focus_next(&mut wizard, false);
        assert_eq!(wizard.focus, Some(Control::Terms));
        wizard.focus = Some(Control::Cancel);
        view.focus_next(&mut wizard, true);
        assert_eq!(wizard.focus, Some(Control::Agree));
        Ok(())
    }

    #[test]
    fn terms_keyboard_focus_can_reach_links_without_advancing_the_wizard() -> Result<()> {
        let mut wizard = fixture(SetupWizardMode::Fresh);
        wizard.page = 2;
        let mut view = SetupView::new(96, 800.0, 620.0)?;
        view.draw(&mut wizard)?;
        wizard.focus = Some(Control::Close);
        view.focus_next(&mut wizard, false);
        assert_eq!(wizard.focus, Some(Control::Terms));
        view.focus_next(&mut wizard, false);
        let link = view.focus_link(&wizard).ok_or("missing terms link")?;
        assert!(link.starts_with("https://"));
        assert_eq!(wizard.page(), 2);
        assert!(!wizard.next_enabled());
        view.focus_next(&mut wizard, true);
        assert!(view.focus_link(&wizard).is_none());
        Ok(())
    }

    #[test]
    fn setup_close_overshoots_and_footer_reaches_hover() {
        let mut w = Wizard::preview("en", String::new(), 0);
        w.hover = Some(Control::Close);
        w.advance(0.075);
        assert!(w.close_scale() > 1.15);
        w.advance(0.1);
        assert_eq!(w.close_scale(), 1.15);
        w.hover = Some(Control::Next);
        w.advance(0.18);
        assert_eq!(w.close_scale(), 1.0);
        assert_eq!(w.control_motion(Control::Next).hover, 1.0);
    }

    #[test]
    fn language_selection_uses_separate_color_check_and_bounce_clocks() {
        let mut w = Wizard::preview("en", String::new(), 0);
        w.advance(1.0);
        w.press(Control::Language(1));
        w.advance(0.08);
        let row = w.language_pose(1);
        assert!((row.scale - 0.97).abs() < 1e-8);
        assert!(row.check > row.selection && row.check < 1.0);
        assert!(w.language_pose(0).selection < 0.5);
        w.press(Control::Language(2));
        assert_eq!(w.language_pose(1).selection, row.selection);
        w.advance(0.21);
        assert!(w.moving());
        w.advance(0.05);
        assert!(!w.moving());
        assert_eq!(w.language_pose(2).scale, 1.0);
        assert_eq!(w.language_pose(1).check, 0.0);
        w.set_reduced(true);
        w.press(Control::Language(0));
        assert_eq!(w.language_pose(0).selection, 1.0);
        assert!(!w.moving());
    }

    #[test]
    fn old_step_stays_highlighted_during_exit_and_reducing_motion_finishes_once() {
        let mut w = Wizard::preview("en", String::new(), 5);
        w.hover = Some(Control::Next);
        w.scroll = 50.0;
        assert_eq!(w.press(Control::Next), Action::None);
        assert_eq!(w.hover, None);
        assert_eq!(w.step(), 5);
        assert_eq!(w.scroll, 50.0);
        w.advance(0.2);
        assert_eq!(w.step(), 6);
        assert_eq!(w.scroll, 0.0);
        assert_eq!(w.status, w.loc.get("setup.install.copying"));
        w.set_reduced(true);
        assert!(matches!(w.advance(0.0), Action::Install(_)));
        assert_eq!(w.advance(0.0), Action::None);
        assert!(!w.moving());
        w.set_reduced(false);
        assert_eq!(SetupView::entrance(&w), (1.0, 1.0));
    }

    #[test]
    fn failure_clears_partial_progress_and_retry_clears_the_previous_error() {
        let mut w = fixture(SetupWizardMode::Fresh);
        w.page = 6;
        w.installation = Installation::Running(4);
        let progress =
            |current_step, total_steps, is_indeterminate| AppSessionEvent::InstallProgress {
                job_id: 4,
                stage_code: 1,
                status_key: "setup.install.copying",
                detail: None,
                current_step,
                total_steps,
                is_indeterminate,
            };
        w.event(&progress(0, 0, false));
        assert_eq!(w.progress, Some(0.0));
        w.event(&progress(0, 0, true));
        assert_eq!(w.progress, None);
        w.event(&progress(3, 4, false));
        w.event(&AppSessionEvent::InstallFinished {
            job_id: 4,
            succeeded: false,
            outcome: None,
            error: Some("fixture".into()),
        });
        assert_eq!(w.progress, Some(0.0));
        assert!(!w.event(&progress(4, 4, false)));
        w.press(Control::Cancel);
        w.press(Control::Back);
        assert!(w.failed() && w.status.contains("fixture"));
        w.page = 5;
        assert!(matches!(w.press(Control::Next), Action::Install(_)));
        assert_eq!(w.status, w.loc.get("setup.install.preparing"));
        assert!(w.progress.is_none());
    }

    #[test]
    fn language_arrows_scroll_without_committing_and_announcement_uses_the_focus() -> Result<()> {
        let mut w = fixture(SetupWizardMode::Fresh);
        let mut view = SetupView::new(96, 520.0, 420.0)?;
        view.draw(&mut w)?;
        w.focus = Some(Control::Language(0));
        assert!(view.language_key(&mut w, 35));
        view.draw(&mut w)?;
        assert!(view.focus_visible(&w));
        assert_eq!(w.loc.current_language(), "en");
        assert_eq!(w.announcement(), LANGUAGES[16].1);
        assert!(view.language_key(&mut w, 38));
        assert_eq!(w.focus, Some(Control::Language(15)));
        assert!(view.language_key(&mut w, 36));
        assert_eq!(w.focus, Some(Control::Language(0)));
        Ok(())
    }

    #[test]
    fn setup_window_zoom_maps_the_pointer_back_to_the_visible_control() -> Result<()> {
        let mut wizard = Wizard::preview("en", String::new(), 0);
        wizard.advance(0.04);
        let mut view = SetupView::new(96, 800.0, 620.0)?;
        view.draw(&mut wizard)?;
        let zoom = SetupView::entrance(&wizard).0;
        let (sx, sy) = crate::motion::liquid_axes(zoom);
        assert!(sx > sy);
        let point = view.content_point((400.0 + 374.0 * sx, 310.0 - 281.0 * sy));
        assert!((point.0 - 774.0).abs() < 1e-8);
        assert!((point.1 - 29.0).abs() < 1e-8);
        assert_eq!(view.hit(point), Some(Control::Close));
        Ok(())
    }

    #[test]
    fn setup_space_is_cancelled_on_blur_or_navigation() {
        let mut w = fixture(SetupWizardMode::Fresh);
        w.focus = Some(Control::Next);
        w.space_down();
        assert_eq!(w.control_motion(Control::Next).press, 1.0);
        assert!(w.blur());
        assert_eq!(w.space_up(), None);
        w.space_down();
        w.press(Control::Next);
        assert_eq!(w.space_up(), None);
        w.focus = Some(Control::Back);
        w.space_down();
        assert_eq!(w.space_up(), Some(Control::Back));
        assert_eq!(w.space_up(), None);
    }

    #[test]
    fn setup_uses_each_windows_own_timeline_across_entrance_and_navigation() {
        let mut combined = Wizard::preview("en", String::new(), 0);
        let mut isolated = Wizard::preview("vi", String::new(), 0);
        combined.set_fps(144);
        isolated.set_fps(550);
        let step = 1.0 / 60.0;
        for frame in 1..=38 {
            for (wizard, hz) in [(&mut combined, 144.0_f64), (&mut isolated, 550.0)] {
                wizard.advance(step);
                let tick = (f64::from(frame) * hz / 60.0).floor() / hz;
                let expected = crate::motion::exponential((tick / 0.6).min(1.0), 6.0);
                assert!((SetupView::entrance(wizard).1 - expected).abs() < 1e-9);
            }
        }
        combined.press(Control::Next);
        combined.advance(step);
        let elapsed = (93.0_f64 - 91.0) / 144.0;
        assert!((combined.pose(0).0 - (1.0 - (elapsed / 0.18).powi(3))).abs() < 1e-9);
        assert_eq!(isolated.pose(0), (1.0, 0.0));
        combined.advance(1.0);
        assert_eq!(combined.page(), 1);
        assert!(!combined.moving());
        combined.advance(50.0);
        combined.press(Control::Back);
        assert_eq!(combined.pose(0), (1.0, 0.0));
        combined.advance(0.17);
        assert_eq!(combined.page(), 0);
    }

    #[test]
    fn directory_control_arrows_and_forward_delete_keep_utf8_boundaries() {
        let mut w = fixture(SetupWizardMode::Fresh);
        w.page = 4;
        w.set_directory(r"D:\Thư mục\東京📁".into());
        w.move_word((false, false));
        w.move_word((true, true));
        assert_eq!(w.selected_path(), "東京📁");
        w.delete_word_forward();
        assert_eq!(w.directory(), r"D:\Thư mục\");
        w.move_caret(36, false);
        w.move_word((true, false));
        w.move_word((true, false));
        w.delete_word_forward();
        assert_eq!(w.directory(), r"D:\ mục\");
    }

    #[test]
    fn returning_to_normal_motion_does_not_replay_skipped_setup_frames() {
        let mut w = fixture(SetupWizardMode::Fresh);
        w.navigate(7, true);
        w.set_reduced(false);
        assert!(!w.moving());
        assert_eq!(SetupView::entrance(&w), (1.0, 1.0));
    }

    #[test]
    fn delete_word_back_respects_separators_and_unicode() {
        let mut w = fixture(SetupWizardMode::Fresh);
        w.page = 4;
        w.set_directory("D:\\Thư mục\\V-Notch".into());
        w.delete_word_back();
        assert_eq!(w.directory(), "D:\\Thư mục\\");
        w.delete_word_back();
        assert_eq!(w.directory(), "D:\\Thư mục");
        w.delete_word_back();
        assert_eq!(w.directory(), "D:\\Thư ");
        w.delete_word_back();
        assert_eq!(w.directory(), "D:\\Thư");
        w.delete_word_back();
        assert_eq!(w.directory(), "D:\\");
        w.set_directory("D:\\abc📁def".into());
        w.move_caret(37, true);
        w.delete_word_back();
        assert_eq!(w.directory(), "D:\\abc📁de");
    }

    #[test]
    fn directory_edits_preserve_unicode() {
        let mut w = fixture(SetupWizardMode::Fresh);
        w.page = 4;
        w.set_directory("D:\\日本📁".into());
        w.move_caret(37, false);
        w.edit_path("\u{8}");
        w.edit_path("ệ");
        assert_eq!(w.directory(), "D:\\日ệ📁");
        w.edit_path("\u{7f}");
        assert_eq!(w.directory(), "D:\\日ệ");
        w.move_caret(37, true);
        assert_eq!(w.selected_path(), "ệ");

        w.edit_path("新");
        assert_eq!(w.directory(), "D:\\日新");
        w.select_all();
        w.edit_path("\u{1}");
        w.edit_path("E:\\path");
        assert_eq!(w.directory(), "E:\\path");
    }
    #[test]
    fn directory_pointer_selection_follows_text_after_horizontal_scroll() -> Result<()> {
        let mut w = fixture(SetupWizardMode::Fresh);
        w.page = 4;
        w.focus = Some(Control::Path);
        let path = "D:\\日本📁".repeat(12);
        w.set_directory(path.clone());
        let mut view = SetupView::new(120, 520.0, 420.0)?;
        view.draw(&mut w)?;
        view.place_path(&mut w, 510.0, false)?;
        assert!(w.selected_path().is_empty());
        view.place_path(&mut w, 228.0, true)?;
        assert!(!w.selected_path().is_empty());
        assert!(path.ends_with(w.selected_path()));
        w.edit_path("新");
        assert!(w.directory().ends_with('新'));
        Ok(())
    }

    #[test]
    fn scrolling_the_thumb_to_the_bottom_unlocks_the_terms() -> Result<()> {
        let mut w = fixture(SetupWizardMode::Fresh);
        let mut view = SetupView::new(120, 800.0, 620.0)?;
        view.draw(&mut w)?;
        assert!(view.grab_scroll((761.0, 180.0)).is_some());
        view.drag_scroll(&mut w, 800.0);
        assert!(w.language_scroll > 0.0);
        w.page = 2;
        view.draw(&mut w)?;
        assert!(!w.next_enabled());
        assert!(view.grab_scroll((747.0, 188.0)).is_some());
        view.drag_scroll(&mut w, 800.0);
        view.draw(&mut w)?;
        assert!(w.next_enabled());
        Ok(())
    }

    #[test]
    fn all_languages_layout_without_installing_or_launching() -> Result<()> {
        for dpi in [96, 120, 144] {
            for (width, height) in [(520.0, 420.0), (800.0, 620.0)] {
                let mut view = SetupView::new(dpi, width, height)?;
                for (index, (lang, _, _, _)) in crate::onboarding::LANGUAGES.iter().enumerate() {
                    let mut w = fixture(SetupWizardMode::Fresh);
                    w.press(Control::Language(index));
                    assert_eq!(&w.loc.current_language(), lang);
                    for page in 0..=CANCEL {
                        w.page = page.min(7);
                        w.flags.set(WizardFlags::CANCEL, page == CANCEL);
                        view.draw(&mut w)?;
                        assert_eq!(view.hit((width - 25.0, 22.0)), Some(Control::Close));
                        if page == 2 {
                            assert!(!w.next_enabled());
                            view.scroll_key(&mut w, 35);
                            view.draw(&mut w)?;
                            assert!(w.next_enabled(), "{lang} at {dpi} dpi");
                            w.press(Control::Agree);
                            assert!(!w.next_enabled());
                        }
                    }
                }
            }
        }
        Ok(())
    }
    #[test]
    fn cancel_resumes_same_step_and_language_change_resets_policy() {
        let mut w = fixture(SetupWizardMode::Fresh);
        for _ in 0..2 {
            w.press(Control::Next);
        }
        assert_eq!(w.page(), 2);
        w.press(Control::Next);
        assert_eq!(w.page(), 2);
        w.terms.layout(100.0, 200.0);
        assert!(w.next_enabled());
        w.press(Control::Close);
        assert_eq!(w.page(), CANCEL);
        w.press(Control::Back);
        assert!(w.terms.accepted && w.page() == 2);
        w.press(Control::Back);
        w.press(Control::Back);
        let vi = crate::onboarding::LANGUAGES
            .iter()
            .position(|l| l.0 == "vi")
            .unwrap();
        w.press(Control::Language(vi));
        assert!(!w.terms.accepted && !w.terms.read);
        assert_eq!(w.options.language, "vi");
    }
    #[test]
    fn auto_update_blocks_close_and_rejects_late_completion() {
        let mut w = fixture(SetupWizardMode::AutoUpdate);
        assert!(matches!(w.advance(0.0), Action::Install(_)));
        w.installation = Installation::Running(17);
        assert!(matches!(w.press(Control::Close), Action::Message(_)));
        let done = |id| AppSessionEvent::InstallFinished {
            job_id: id,
            succeeded: true,
            outcome: None,
            error: None,
        };
        w.event(&done(18));
        assert_eq!(w.page(), 6);
        w.event(&done(17));
        assert_eq!(w.page(), 7);
        w.press(Control::Launch);
        assert_eq!(
            w.press(Control::Next),
            Action::Exit {
                code: 0,
                launch: false
            }
        );
    }
    #[test]
    fn failed_upgrade_goes_through_directory_to_policy() {
        let mut w = fixture(SetupWizardMode::Upgrade);
        assert_eq!(w.page(), 2);
        w.page = 6;
        w.installation = Installation::Running(1);
        w.event(&AppSessionEvent::InstallFinished {
            job_id: 1,
            succeeded: false,
            outcome: None,
            error: Some("fixture".into()),
        });
        w.press(Control::Back);
        assert_eq!(w.page(), 4);
        w.press(Control::Back);
        assert_eq!(w.page(), 2);
        assert!(!w.back_visible());
    }

    #[test]
    fn setup_buttons_and_path_caret_animate_and_settle_to_idle() {
        let mut w = Wizard::preview("en", r"D:\V-Notch".into(), 4);
        w.advance(0.70);
        assert!(!w.moving());
        assert_eq!(w.caret_blink_period(), None);
        w.hover = Some(Control::Next);
        assert!(w.moving());
        w.advance(0.08);
        let hover = w.control_motion(Control::Next).hover_alpha();
        assert!(hover > 0.0 && hover < 1.0);
        w.advance(0.12);
        assert!(!w.moving());
        w.pressed = Some(Control::Next);
        w.advance(0.04);
        assert!(w.control_motion(Control::Next).scale(0.986) < 1.0);
        w.pressed = None;
        w.hover = None;
        w.advance(0.25);
        assert!(!w.moving());
        w.focus = Some(Control::Path);
        w.advance(0.20);
        assert!(!w.moving());
        assert!(w.caret_visible());
        assert!(w.caret_blink_period().is_some());
        w.advance(0.35);
        assert!(!w.caret_visible());
        assert!(w.blur());
        assert_eq!(w.caret_blink_period(), None);
    }

    #[test]
    fn setup_finish_checkmark_and_pills_render_cleanly_at_all_dpis() -> Result<()> {
        for dpi in [96, 120, 144] {
            let mut w = Wizard::preview("en", r"D:\V-Notch".into(), 7);
            w.advance(0.70);
            let mut view = SetupView::new(dpi, 800.0, 620.0)?;
            view.draw(&mut w)?;
            let green = view
                .image
                .pixels()
                .filter(|p| p[1] > 180 && p[0] < 80 && p[2] < 110)
                .count();
            assert!(green > 60, "missing finish checkmark at {dpi}dpi");
            w.hover = Some(Control::Next);
            w.pressed = Some(Control::Next);
            w.advance(0.10);
            view.draw(&mut w)?;
            assert!(
                view.image
                    .pixels()
                    .all(|p| p.0[..3].iter().all(|&c| c <= p[3]))
            );
        }
        Ok(())
    }

    #[test]
    fn focus_rims_scrollbar_tint_and_reduced_progress_work_in_setup() -> Result<()> {
        let mut w = Wizard::preview("en", r"D:\V-Notch".into(), 0);
        w.advance(0.70);
        let mut view = SetupView::new(96, 800.0, 620.0)?;
        view.draw(&mut w)?;
        let unfocused = view.image.clone();
        w.focus = Some(Control::Language(0));
        view.draw(&mut w)?;
        assert_ne!(view.image, unfocused);
        assert!(view.set_thumb_state(ThumbState::Hovered));
        view.draw(&mut w)?;
        let hovered = view.image.clone();
        assert!(view.set_thumb_state(ThumbState::Dragged));
        view.draw(&mut w)?;
        assert_ne!(view.image, hovered);
        let mut install = Wizard::preview("en", r"D:\V-Notch".into(), 6);
        install.flags.set(WizardFlags::REDUCED, true);
        install.advance(0.70);
        assert!(!install.moving());
        view.draw(&mut install)?;
        Ok(())
    }

    #[test]
    fn close_holds_compression_and_rebounds_on_release() {
        let mut w = Wizard::preview("en", String::new(), 0);
        w.hover = Some(Control::Close);
        w.pressed = Some(Control::Close);
        w.advance(0.15);
        assert_eq!(w.close_scale(), 0.90);
        w.pressed = None;
        w.advance(0.075);
        assert!(w.close_scale() > 1.15);
        w.hover = None;
        w.advance(0.18);
        assert!((w.close_scale() - 1.0).abs() < 1e-8);
    }

    #[test]
    fn language_hover_uses_directional_quad_out_on_enter_and_leave() {
        let mut w = Wizard::preview("en", String::new(), 0);
        w.advance(1.0);
        w.hover = Some(Control::Language(0));
        w.advance(0.065);
        assert!((w.language_hover(0) - 0.75).abs() < 1e-8);
        w.advance(0.065);
        assert!((w.language_hover(0) - 1.0).abs() < 1e-8);
        w.hover = None;
        w.advance(0.065);
        assert!((w.language_hover(0) - 0.25).abs() < 1e-8);
        w.advance(0.065);
        assert!(w.language_hover(0).abs() < 1e-8);
    }

    #[test]
    fn language_row_clips_flag_to_circle_and_scales_uniformly() -> Result<()> {
        let mut w = Wizard::preview("en", String::new(), 0);
        w.advance(1.0);
        let mut view = SetupView::new(96, 800.0, 620.0)?;
        view.draw(&mut w)?;
        let rest = view.image.clone();
        let bounds = view
            .hit_rect(Control::Language(0))
            .ok_or("missing language 0")?;
        let corner = view.image.get_pixel(
            crate::dialogs::pixels(bounds[0] + 17.0, 1.0),
            crate::dialogs::pixels(bounds[1] + 18.0, 1.0),
        );
        assert_eq!(corner.0[..3], [30, 30, 38]);
        w.pressed = Some(Control::Language(0));
        w.advance(0.08);
        view.draw(&mut w)?;
        assert!(view.image != rest);
        assert_eq!(view.hit_rect(Control::Language(0)), Some(bounds));
        w.pressed = None;
        w.advance(0.24);
        view.draw(&mut w)?;
        assert!(view.image == rest);
        w.press(Control::Language(1));
        w.advance(0.08);
        assert!((w.language_pose(1).scale - 0.97).abs() < 1e-8);
        view.draw(&mut w)?;
        assert!(view.image != rest);
        Ok(())
    }

    #[test]
    fn install_indeterminate_bar_and_number_flow_status_animate() -> Result<()> {
        let mut w = Wizard::preview("en", r"D:\V-Notch".into(), 5);
        w.advance(1.0);
        w.press(Control::Next);
        w.advance(0.45);
        assert!(w.transitioning() && w.page() == 6);
        let mut view = SetupView::new(96, 800.0, 620.0)?;
        view.draw(&mut w)?;
        let green = view
            .image
            .pixels()
            .filter(|p| p[1] > 140 && p[0] < 80 && p[2] < 110)
            .count();
        assert!(green > 0, "indeterminate bar should animate during entry");
        assert!(!view.status_animating(&w));
        w.advance(0.50);
        w.status = "Copying 48%".into();
        view.draw(&mut w)?;
        assert!(view.status_animating(&w));
        Ok(())
    }

    #[test]
    fn finish_badge_renders_radial_green_glow() -> Result<()> {
        let mut w = Wizard::preview("en", r"D:\V-Notch".into(), 7);
        w.advance(1.0);
        let mut view = SetupView::new(96, 800.0, 620.0)?;
        view.draw(&mut w)?;
        let halo = view.image.get_pixel(228 + 42, 80 + 5);
        assert!(
            halo[1] >= 18 && halo[1] > halo[0] + 5 && halo[1] > halo[2],
            "expected visible green halo pixel, got {:?}",
            halo.0
        );
        Ok(())
    }
}
