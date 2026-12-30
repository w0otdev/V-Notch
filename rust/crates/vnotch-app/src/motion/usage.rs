use super::{Curve, ValueTween};
use vnotch_core::settings::NotchSettings;
use vnotch_rust::sys::m05::ai_usage::{AiUsageMonitorHost, AiUsageMonitorSettings};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum UsageMode {
    #[default]
    LocalOnly,
    Online,
}

#[derive(Default)]
pub(super) struct UsageHeight {
    tween: Option<ValueTween>,
    pub(super) moving: bool,
}

impl UsageHeight {
    pub(super) fn sample(&mut self, target: f64, duration: f64, now: f64) -> f64 {
        let tween = self
            .tween
            .get_or_insert_with(|| ValueTween::snap(target, Curve::ExpOut6));
        tween.set(target, now, duration);
        let height = tween.value(now);
        self.moving = tween.animating(now);
        height
    }
}

impl UsageMode {
    pub(super) fn sync(
        &mut self,
        (monitor, hwnd): (
            &mut Option<std::sync::Arc<AiUsageMonitorHost>>,
            Option<isize>,
        ),
        online: bool,
        settings: &NotchSettings,
    ) {
        if let Some(old) = monitor.take() {
            old.events().set_target_hwnd(0);
            old.shutdown();
        }
        *self = if online {
            Self::Online
        } else {
            Self::LocalOnly
        };
        *monitor = self.start_monitor(hwnd, settings);
    }

    fn start_monitor(
        self,
        hwnd: Option<isize>,
        settings: &NotchSettings,
    ) -> Option<std::sync::Arc<AiUsageMonitorHost>> {
        let enable_codex = settings.enable_ai_usage_monitoring
            && settings.track_codex_usage
            && self == Self::Online;
        let enable_claude = settings.enable_ai_usage_monitoring && settings.track_claude_usage;
        if let Some(target_hwnd) = hwnd
            && (enable_codex || enable_claude)
        {
            let host = AiUsageMonitorHost::new();
            host.events().set_target_hwnd(target_hwnd);
            host.apply_settings(AiUsageMonitorSettings {
                enable_codex,
                enable_claude,
                codex_exe_override: (!settings.codex_usage_executable.is_empty())
                    .then(|| settings.codex_usage_executable.clone()),
            });
            Some(std::sync::Arc::new(host))
        } else {
            None
        }
    }
}

pub(super) fn elapsed(elapsed: f64, reduced: bool, settings: &NotchSettings) -> f64 {
    if crate::usage_view::motion_reduced(reduced, settings) {
        10_000.0
    } else {
        elapsed
    }
}
