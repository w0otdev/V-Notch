use super::super::Result;
use super::DialogEvents;
use super::Interaction;
use super::PageActions;
use super::{Effect, USAGE, USAGE_JOB};
use crate::settings_editor::{Action, Editor, Section};
use std::io;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

pub(super) struct UsageOutcome {
    snapshot: Option<vnotch_rust::sys::m05::ai_usage::AiUsageCombinedSnapshot>,
    bridge: vnotch_core::ai_usage::ClaudeBridgeSetupStatus,
    has_codex: bool,
    feedback: Option<&'static str>,
}

type UsageResult = std::result::Result<UsageOutcome, vnotch_core::VnCoreError>;

#[derive(Clone, Copy)]
pub(super) enum UsageJob {
    Inspect,
    Refresh,
    Connect,
    Disconnect,
}

#[derive(Default)]
pub(super) struct UsageState {
    pub(super) watching_usage: bool,
    pub(super) usage_job: Option<crossbeam_channel::Receiver<UsageResult>>,
    pub(super) usage_checked: bool,
    checked_codex_exe: String,
}

impl UsageState {
    pub(super) fn watch_usage(
        &mut self,
        hwnd: HWND,
        probe: bool,
        editor: &mut Editor,
    ) -> Result<()> {
        let codex_changed = self.checked_codex_exe != editor.data.codex_usage_executable;
        if (!self.usage_checked || codex_changed)
            && editor.section == Section::AiUsage
            && !probe
            && self.usage_job.is_none()
        {
            self.usage_checked = true;
            self.checked_codex_exe
                .clone_from(&editor.data.codex_usage_executable);
            self.start_usage((hwnd, probe), editor, (UsageJob::Inspect, None))?;
        }
        let watching = (editor.section == Section::AiUsage || editor.searching())
            && editor.data.enable_ai_usage_monitoring;
        if watching != self.watching_usage {
            // SAFETY: The dialog owns this timer. DestroyWindow removes it on close.
            unsafe {
                if !watching {
                    KillTimer(hwnd, USAGE);
                } else if SetTimer(hwnd, USAGE, 1000, None) == 0 {
                    return Err(io::Error::last_os_error().into());
                }
            }
            self.watching_usage = watching;
        }
        Ok(())
    }

    fn run_usage(
        action: UsageJob,
        host: Option<&vnotch_rust::sys::m05::ai_usage::AiUsageMonitorHost>,
        codex_exe: &str,
    ) -> UsageResult {
        use vnotch_core::ai_usage::ClaudeBridgeSetup;
        use vnotch_rust::sys::m05::ai_usage::{
            find_codex_executable, inspect_claude_bridge, install_claude_bridge,
            uninstall_claude_bridge,
        };
        let feedback = match action {
            UsageJob::Connect => Some(match install_claude_bridge()? {
                ClaudeBridgeSetup::ExistingStatusLine => "aiUsage.setupConflict",
                _ => "aiUsage.setupDone",
            }),
            UsageJob::Disconnect => {
                uninstall_claude_bridge()?;
                Some("aiUsage.removed")
            }
            _ => None,
        };
        let snapshot = host
            .map(|monitor| monitor.refresh(matches!(action, UsageJob::Refresh)))
            .transpose()?;
        Ok(UsageOutcome {
            snapshot,
            bridge: inspect_claude_bridge(),
            has_codex: find_codex_executable(codex_exe).is_some(),
            feedback,
        })
    }

    pub(super) fn start_usage(
        &mut self,
        (hwnd, probe): (HWND, bool),
        editor: &mut Editor,
        (action, host): (
            UsageJob,
            Option<std::sync::Arc<vnotch_rust::sys::m05::ai_usage::AiUsageMonitorHost>>,
        ),
    ) -> Result<()> {
        if probe || self.usage_job.is_some() {
            return Ok(());
        }
        // SAFETY: This timer belongs to the settings HWND and stops with its single reply.
        if unsafe { SetTimer(hwnd, USAGE_JOB, 100, None) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let codex_exe = editor.data.codex_usage_executable.clone();
        self.checked_codex_exe.clone_from(&codex_exe);
        let (tx, rx) = crossbeam_channel::bounded(1);
        std::thread::Builder::new()
            .name("settings-usage".into())
            .spawn(move || {
                let result = Self::run_usage(action, host.as_deref(), &codex_exe);
                let _ = tx.send(result);
            })
            .inspect_err(|_| {
                // SAFETY: No worker will send a reply after spawn failure.
                unsafe { KillTimer(hwnd, USAGE_JOB) };
            })?;
        self.usage_job = Some(rx);
        editor.accounts.usage_busy = true;
        Ok(())
    }

    pub(super) fn poll_usage(&mut self, hwnd: HWND, editor: &mut Editor) -> Effect {
        use crossbeam_channel::TryRecvError;
        let Some(reply) = &self.usage_job else {
            return Effect::None;
        };
        match reply.try_recv() {
            Err(TryRecvError::Empty) => return Effect::None,
            Ok(Ok(outcome)) => {
                if let Some(snapshot) = &outcome.snapshot {
                    editor.update_usage(Some(snapshot));
                }
                editor.accounts.usage_bridge = outcome.bridge;
                editor.accounts.has_codex = outcome.has_codex;
                editor.accounts.usage_feedback = outcome.feedback;
            }
            Ok(Err(_)) | Err(TryRecvError::Disconnected) => {
                editor.accounts.usage_feedback = Some("aiUsage.error");
                crate::media::report(format_args!("AI usage settings operation failed"));
            }
        }
        // SAFETY: The settings HWND owns this timer.
        unsafe { KillTimer(hwnd, USAGE_JOB) };
        self.usage_job = None;
        editor.accounts.usage_busy = false;
        Effect::Paint
    }
}

impl Interaction<'_> {
    pub(super) fn seed_usage(&mut self, view: &super::super::MainView) -> bool {
        let snapshot = view
            .usage
            .as_deref()
            .map(vnotch_rust::sys::m05::ai_usage::AiUsageMonitorHost::snapshot);
        self.editor.update_usage(snapshot.as_ref())
    }
}

impl DialogEvents<'_> {
    pub(super) fn refresh_usage(&mut self, view: &super::super::MainView) -> Result<()> {
        if self.input.seed_usage(view) {
            self.painter().paint(false)?;
        }
        Ok(())
    }
}

impl PageActions<'_> {
    pub(super) fn reanchor_usage_scroll(&mut self, action: Action, before_y: f64) -> Result<()> {
        self.input.ui.surface.renderer.draw(self.input.editor)?;
        let after = self.find_matching_hit_y(action);
        if let Some(after_y) = after {
            let delta = after_y - before_y;
            if delta.abs() > 0.5 {
                self.input
                    .editor
                    .shift_scroll_target(delta, self.input.ui.surface.renderer.max_scroll);
            }
        }
        Ok(())
    }

    pub(super) fn find_matching_hit_y(&self, action: Action) -> Option<f64> {
        let probe = |cand: Action| match (cand, action) {
            (Action::Toggle(a), Action::Toggle(b)) => std::ptr::fn_addr_eq(a, b),
            (Action::Choose(a, av), Action::Choose(b, bv)) => {
                std::ptr::fn_addr_eq(a, b) && av == bv
            }
            (Action::Slider(a), Action::Slider(b)) => a == b,
            (Action::ResetUsage, Action::ResetUsage) => true,
            _ => false,
        };
        self.input
            .ui
            .surface
            .renderer
            .content_rect(probe)
            .map(|rect| rect[1])
    }
}
