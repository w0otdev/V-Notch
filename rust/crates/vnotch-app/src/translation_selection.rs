use super::super::clipboard_win32;
use super::Translation;
use super::TranslationOutput;
use crate::Result;
use crate::translation_models::backend::Input;
use crate::translation_models::view::Panel;
use std::io;
use std::sync::Arc;
use vnotch_core::i18n::LocaleService;
use vnotch_core::platform::FullscreenType;
use vnotch_core::settings::NotchSettings;
use vnotch_core::translation as tr;
use vnotch_core::translation::policy;
use vnotch_rust::sys::m04::{desktop_probe as desktop, process_startup, win32_misc as win};
use vnotch_rust::sys::m11::selection::{LEGACY_SELECTIONS, SelectionReaderHandle};
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;

pub(super) struct Watch {
    reader: Arc<SelectionReaderHandle>,
}

fn policy(hwnd: HWND, automatic: bool) -> String {
    serde_json::json!({"limit":tr::MAX_INPUT_CHARACTERS,"targetHwnd":hwnd as isize,
        "automaticWatching":automatic,"enableShiftHook":true,"allowSelf":false})
    .to_string()
}

impl Watch {
    pub(super) fn start(hwnd: HWND, automatic: bool) -> Result<Self> {
        let reader = Arc::new(SelectionReaderHandle::create(&policy(hwnd, automatic))?);
        Ok(Self { reader })
    }
}

fn blocked(hwnd: isize, data: &NotchSettings) -> bool {
    if hwnd == 0 || win::get_foreground_window() != hwnd as i64 {
        return true;
    }
    if data.translation_ignore_fullscreen
        && desktop::fullscreen_detect_type(hwnd, 0, desktop::fullscreen_get_window_monitor(hwnd))
            != FullscreenType::None
    {
        return true;
    }
    let (_, pid) = win::get_window_thread_process_id(hwnd as i64);
    let Some((process, _)) = process_startup::resolve_process_name_and_exec_utf8(pid) else {
        return true;
    };
    let name = policy::normalize_app_name(&process);
    let excluded = policy::parse_apps_joined(&data.translation_excluded_apps);
    ["LogonUI", "CredentialUIBroker", "LockApp"]
        .into_iter()
        .chain(excluded.lines())
        .any(|x| name.eq_ignore_ascii_case(x))
}

#[derive(Default)]
pub(super) struct SelectionState {
    pub(super) watch: Option<Watch>,
    pub(super) id: i64,
    pub(super) foreground: isize,
    pub(super) manual: bool,
}

impl Translation {
    pub fn open_clipboard(&mut self) -> Result<()> {
        if let Ok(text) = clipboard_win32::paste(self.popup.hwnd) {
            self.open_text(&text)
        } else {
            self.open_text("")?;
            self.output
                .panel
                .status(&self.output.locale, "translation.clipboardBusy");
            self.renderer().paint(true)
        }
    }
    pub fn open_text(&mut self, text: &str) -> Result<()> {
        self.session().open_text(text)
    }
}
impl super::PopupSession<'_> {
    fn open_text(&mut self, text: &str) -> Result<()> {
        let mut p = POINT::default();
        // SAFETY: User32 fills a stack-local POINT.
        if unsafe { GetCursorPos(&raw mut p) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        self.show(
            Input::text(text),
            [f64::from(p.x), f64::from(p.y), 1., 1.],
            (0, false, true),
        )
    }

    pub(super) fn handle_empty_selection(&mut self, fg: isize, manual: bool) -> Result<()> {
        if self.selection.manual
            && self.selection.foreground == fg
            && self.popup.view.is_some()
            && self.output.motion.exit.is_none()
        {
            return Ok(());
        }
        if manual {
            self.open_text("")
        } else {
            self.dismiss()
        }
    }

    fn same_selection(&self, fg: isize, rect: [f64; 4], (input, editable): (&Input, bool)) -> bool {
        self.selection.foreground == fg
            && self.popup.view.is_some()
            && self.output.motion.exit.is_none()
            && crate::canvas::same_rect(self.popup.frame.anchor, rect)
            && self.output.panel.input.text == input.text
            && self.output.panel.input.truncated == input.truncated
            && self.output.panel.editable == editable
    }

    fn observe(&mut self, event: &serde_json::Value, fg: isize, manual: bool) -> Result<()> {
        if event["protected_input"] != false || blocked(fg, &self.output.data) {
            self.dismiss()?;
            return Ok(());
        }
        let id = event["selection_id"].as_i64().unwrap_or(0);
        let text = event["text"].as_str().unwrap_or("");
        if id == 0 || text.is_empty() {
            return self.handle_empty_selection(fg, manual);
        }
        if !LEGACY_SELECTIONS
            .acquire(id)
            .is_some_and(|entry| entry.source_window() == fg && entry.text == text)
        {
            return Ok(());
        }
        let rect: [f64; 4] = serde_json::from_value(event["bounds"].clone())?;
        let mut input = Input::text(text);
        input.truncated |= event["truncated"] == true;
        let editable = event["editable"] == true;
        if self.same_selection(fg, rect, (&input, editable)) {
            self.selection.id = id;
            if (manual || self.output.data.auto_live_translation) && self.output.panel.is_compact()
            {
                self.expand_from_chip()?;
            }
            return Ok(());
        }
        self.popup.frame.release();
        self.show(input, rect, (id, editable, manual))
    }

    pub(super) fn on_watch(&mut self) -> Result<()> {
        let Some(watch) = &self.selection.watch else {
            return Ok(());
        };
        let events: Vec<serde_json::Value> =
            serde_json::from_slice(&watch.reader.drain_events_json(256)?)?;
        for event in events {
            let fg = isize::try_from(win::get_foreground_window())?;
            if fg == self.popup.hwnd as isize {
                continue;
            }
            let manual = event["manual_version"].as_u64().is_some();
            match event["kind"].as_str() {
                Some("manualSelectionUnavailable")
                    if event["window_hwnd"].as_i64() == Some(fg as i64)
                        && !blocked(fg, &self.output.data) =>
                {
                    if !self.selection.manual
                        || self.selection.foreground != fg
                        || self.popup.view.is_none()
                    {
                        self.open_text("")?;
                    }
                }
                Some("selectionObserved") => {
                    self.observe(&event, fg, manual)?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

impl SelectionState {
    pub(super) fn sync_watch(&mut self, hwnd: HWND, data: &NotchSettings) -> Result<()> {
        if data.enable_live_translation {
            if let Some(watch) = &self.watch {
                watch
                    .reader
                    .set_options(&policy(hwnd, data.auto_live_translation))?;
            } else {
                self.watch = Some(Watch::start(hwnd, data.auto_live_translation)?);
            }
        } else {
            self.watch = None;
        }
        Ok(())
    }

    pub(super) fn replace(
        &mut self,
        replacing: &mut super::Replacement,
        panel: &mut Panel,
        locale: &LocaleService,
    ) -> Result<()> {
        if panel.can_replace()
            && let (Some(watch), Some(text)) = (&self.watch, panel.copy(false))
        {
            let reader = watch.reader.clone();
            let id = self.id;
            if !LEGACY_SELECTIONS.acquire(id).is_some_and(|entry| {
                entry.source_window() == self.foreground
                    && entry.text == panel.input.text
                    && !entry.truncated
                    && entry.editable
            }) {
                panel.editable = false;
                panel.status(locale, "translation.replaceUnavailable");
                return Ok(());
            }
            let output = text.to_owned();
            let (tx, rx) = crossbeam_channel::bounded(1);
            std::thread::Builder::new()
                .name("translation-replace".into())
                .stack_size(256 * 1024)
                .spawn(move || {
                    let _ = tx.send(reader.request_replace(id, output).unwrap_or(false));
                })?;
            *replacing = Some(rx);
            panel.editable = false;
        }
        Ok(())
    }
}

impl TranslationOutput {
    pub(super) fn copy(&mut self, hwnd: HWND, selection: bool) {
        if let Some(text) = self.panel.copy(selection) {
            let mut payload = crate::tray_store::Payload::default();
            payload.private = true;
            payload.text.push_str(text);
            let key = if clipboard_win32::copy(hwnd, &payload).is_err() {
                "translation.clipboardBusy"
            } else if self.panel.answer.as_ref().is_some_and(|a| a.summary) {
                "translation.summaryCopied"
            } else {
                "translation.copied"
            };
            self.panel.status = self.locale.get(key);
            self.panel.status_key = Some(key.to_owned());
        }
    }
}
