use super::super::Result;
use super::FilePicker;
use super::ProfileActions;
use super::{CODEX_FILTER, Effect, wide};
use crate::settings::Transfer;
use std::ptr;
use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MESSAGEBOX_STYLE, MessageBoxW};
use windows_sys::core::w;

impl ProfileActions<'_> {
    pub(super) fn files(&self) -> FilePicker<'_> {
        FilePicker {
            hwnd: self.hwnd,
            surface: self.surface,
        }
    }

    pub(super) fn message(&self, body: &str, title: &str, style: MESSAGEBOX_STYLE) -> i32 {
        let locale = &self.surface.renderer.locale;
        let caption = wide(&locale.get(title));
        let message = wide(body);
        // SAFETY: Both zero-terminated buffers are live throughout the synchronous dialog.
        unsafe { MessageBoxW(self.hwnd, message.as_ptr(), caption.as_ptr(), style) }
    }

    pub(super) fn failure(&self, error: &dyn std::fmt::Display) {
        if self.probe {
            crate::media::report(format_args!("Settings save probe: {error}"));
            return;
        }
        let message = self
            .surface
            .renderer
            .locale
            .get("error.settingsSave")
            .replace("{0}", &error.to_string());
        self.message(&message, "error.settingsNotSavedTitle", MB_ICONERROR);
    }

    pub(super) fn browse_codex(&mut self) -> Result<Effect> {
        if !self.probe
            && let Some(path) = self
                .files()
                .pick_file(Transfer::Import, Some(CODEX_FILTER))?
        {
            let changed = self.editor.set_codex_executable(path);
            self.usage_state.usage_checked = false;
            return Ok(if changed {
                Effect::Preview
            } else {
                Effect::Paint
            });
        }
        Ok(Effect::None)
    }
}

impl FilePicker<'_> {
    #[expect(
        clippy::too_many_lines,
        reason = "Keep UTF-16 buffers and flags next to the common dialog call that borrows them"
    )]
    pub(super) fn pick_file(
        &self,
        kind: Transfer,
        model_filter: Option<&str>,
    ) -> Result<Option<String>> {
        use windows_sys::Win32::UI::Controls::Dialogs::{
            CommDlgExtendedError, GetOpenFileNameW, GetSaveFileNameW, OFN_EXPLORER,
            OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT,
            OFN_PATHMUSTEXIST, OPENFILENAMEW,
        };
        let mut buffer = vec![0_u16; 32768];
        let (key, filter, flags) = match kind {
            Transfer::Export => {
                let mut time = windows_sys::Win32::Foundation::SYSTEMTIME::default();
                // SAFETY: The system writes only to the provided stack value.
                unsafe {
                    windows_sys::Win32::System::SystemInformation::GetLocalTime(&raw mut time);
                };
                let name = wide(&format!(
                    "VNotch-Settings-{:04}{:02}{:02}-{:02}{:02}{:02}.vns",
                    time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond
                ));
                buffer[..name.len()].copy_from_slice(&name);
                (
                    "settings.exportSettings",
                    "V-Notch Settings (*.vns)\0*.vns\0",
                    OFN_OVERWRITEPROMPT,
                )
            }
            Transfer::Import if model_filter == Some(CODEX_FILTER) => {
                ("aiUsage.browse", CODEX_FILTER, OFN_FILEMUSTEXIST)
            }
            Transfer::Import if model_filter == Some("GGUF\0*.gguf\0") => (
                "translation.customImport",
                "GGUF\0*.gguf\0",
                OFN_FILEMUSTEXIST,
            ),
            Transfer::Import if model_filter.is_some() => (
                "translation.import",
                model_filter.unwrap_or_default(),
                OFN_FILEMUSTEXIST,
            ),
            Transfer::Import => (
                "settings.importSettings",
                "V-Notch Settings (*.vns;*.json)\0*.vns;*.json\0V-Notch Settings (*.vns)\0*.vns\0JSON (*.json)\0*.json\0",
                OFN_FILEMUSTEXIST,
            ),
        };
        let title = wide(&self.surface.renderer.locale.get(key));
        let filter = wide(&format!("{filter}*.*\0*.*\0"));
        let mut params = OPENFILENAMEW {
            lStructSize: u32::try_from(size_of::<OPENFILENAMEW>())?,
            hwndOwner: self.hwnd,
            lpstrFile: buffer.as_mut_ptr(),
            nMaxFile: u32::try_from(buffer.len())?,
            lpstrTitle: title.as_ptr(),
            lpstrFilter: filter.as_ptr(),
            nFilterIndex: 1,
            lpstrDefExt: if model_filter.is_some() {
                ptr::null()
            } else {
                w!("vns")
            },
            Flags: flags | OFN_HIDEREADONLY | OFN_PATHMUSTEXIST | OFN_EXPLORER | OFN_NOCHANGEDIR,
            ..Default::default()
        };
        // SAFETY: The owner's thread holds the writable file buffer, terminated
        // title, and double-NUL filter list throughout the modal call.
        unsafe {
            let selected = match kind {
                Transfer::Export => GetSaveFileNameW(&raw mut params),
                Transfer::Import => GetOpenFileNameW(&raw mut params),
            };
            if selected == 0 {
                let error = CommDlgExtendedError();
                if error == 0 {
                    return Ok(None);
                }
                return Err(format!("Settings file dialog: {error}").into());
            }
        }
        let end = buffer
            .iter()
            .position(|&unit| unit == 0)
            .ok_or("Invalid dialog result")?;
        Ok(Some(String::from_utf16(&buffer[..end])?))
    }
}
