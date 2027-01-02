use super::{
    DEFERRED_STARTUP, NotchSettings, Preview, Result, Startup, UsageRefresh, apply_priority,
    apply_visibility, reduce_motion,
};
use super::{
    DestroyWindow, HWND, Layout, MainView, WINDOW_INPUT, WindowInput, create_preview,
    create_window, message_loop::pump_messages,
};
use std::io;
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_SHOWNOACTIVATE, ShowWindow};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum DeferredStartup {
    Shell = 0,
    Media = 1,
    Content = 2,
    Desktop = 3,
    Ready = 4,
}

impl DeferredStartup {
    fn expected_stage(self, wparam: usize) -> Option<Self> {
        (self != Self::Ready && wparam == self as usize).then_some(self)
    }

    fn run(self, host: &mut Preview, settings: &NotchSettings) -> Result<Self> {
        match self {
            Self::Shell => start_shell(host, settings)?,
            Self::Media => start_media(host, settings),
            Self::Content => start_content(host, settings),
            Self::Desktop if !host.probe => start_desktop(host, settings)?,
            Self::Desktop | Self::Ready => {}
        }
        Ok(self.next())
    }

    const fn next(self) -> Self {
        match self {
            Self::Shell => Self::Media,
            Self::Media => Self::Content,
            Self::Content => Self::Desktop,
            Self::Desktop | Self::Ready => Self::Ready,
        }
    }

    fn run_remaining(mut self, host: &mut Preview, settings: &NotchSettings) -> Result<()> {
        while self != Self::Ready {
            self = self.run(host, settings)?;
        }
        host.deferred_startup = Self::Ready;
        Ok(())
    }

    fn schedule(self, host: &mut Preview) -> Result<()> {
        host.deferred_startup = self;
        if self != Self::Ready
            // SAFETY: The window message carries scalar values only and borrows no stack storage.
            && unsafe { PostMessageW(host.hwnd, DEFERRED_STARTUP, self as usize, 0) } == 0
        {
            let settings = host.view.settings.clone_clean();
            self.run_remaining(host, &settings)?;
        }
        Ok(())
    }

    pub(super) fn handle(host: &mut Preview, wparam: usize) -> Result<bool> {
        let Some(stage) = host.deferred_startup.expected_stage(wparam) else {
            return Ok(false);
        };
        let settings = host.view.settings.clone_clean();
        stage.run(host, &settings)?.schedule(host)?;
        Ok(host.deferred_startup == Self::Ready)
    }
}

fn finish_desktop_startup(host: &mut Preview) {
    host.workers.start_cleanup();
    if let Err(error) = host.preferences.record_version(&mut host.view.settings) {
        crate::media::report(format_args!("Recording preview version: {error}"));
    }
    host.trim.schedule_after_startup();
}

fn start_shell(host: &mut Preview, settings: &NotchSettings) -> Result<()> {
    crate::shell_icon_cache::apply_window_icon(host.hwnd.cast());
    host.view.timer.load_preferences()?;
    host.panels
        .sync_icon(host.hwnd, (settings.invisible_mode, host.probe));
    host.invisible_shortcut
        .configure_invisible((!host.probe).then_some(host.hwnd as i64));
    if !host.probe {
        host.workers.start_session_and_logs(host.hwnd, settings);
    }
    Ok(())
}

fn start_media(host: &mut Preview, settings: &NotchSettings) {
    let live = host.live_media();
    host.workers.start_media(&mut host.view, host.hwnd, live);
    host.configure_privacy(settings.enable_privacy_indicators, host.panels.last_now);
    host.banner_session()
        .configure_notifications(settings.show_system_notifications);
}

fn start_content(host: &mut Preview, settings: &NotchSettings) {
    host.clipboard.configure(host.hwnd, settings, host.probe);
    host.shortcuts
        .configure((!host.probe).then_some(host.hwnd as i64), settings);
    host.tray_session().register_ole_drop();
    host.workers.weather.configure(
        (host.hwnd, host.probe),
        (&mut host.view, &mut host.surface),
        settings,
    );
    UsageRefresh::register_preview(&mut host.view, host.hwnd, host.probe);
}

fn start_desktop(host: &mut Preview, settings: &NotchSettings) -> Result<()> {
    host.desktop_layer.start_watchdog(host.hwnd);
    host.clicks.start(host.hwnd as isize);
    host.panels
        .configure_translation(host.hwnd, settings, (host.probe, host.reduced_motion));
    host.panels
        .configure_spotlight(host.hwnd, settings, (host.probe, host.reduced_motion));
    let now = host.panels.last_now;
    host.update_host().configure_updates(now, true)?;
    host.sync_inspector();
    finish_desktop_startup(host);
    Ok(())
}

fn prepare_first_frame(host: &mut Preview, settings: &NotchSettings) {
    host.sync_display();
    if host.view.settings.invisible_mode {
        apply_visibility(host.hwnd, true);
        host.panels.tooltip.apply_invisible(true);
        host.updates.apply_invisible(true);
    }
    if vnotch_core::platform::is_high_process_priority(&host.view.settings.process_priority) {
        apply_priority(&host.view.settings.process_priority);
    }
    host.surface.renderer.configure(&host.view.settings);
    host.view.mixer.configure(&host.view.settings);
    if !host.probe {
        host.view.enable_live_shimmer(true);
        if settings.personalization_pending || !reduce_motion(&host.view) {
            match Startup::new(settings) {
                Ok(startup) => host.startup.animation = Some(startup),
                Err(error) => crate::media::report(format_args!("Startup animation: {error}")),
            }
        }
    }
}

fn initialize(host: &mut Preview) -> Result<()> {
    let settings = host.view.settings.clone_clean();
    prepare_first_frame(host, &settings);
    if host.probe {
        host.deferred_startup = DeferredStartup::Ready;
        DeferredStartup::Shell.run_remaining(host, &settings)?;
    }
    super::frame_pipeline::paint(host, 0.0)?;
    // SAFETY: This thread owns the initialized window and its message queue.
    unsafe { ShowWindow(host.hwnd, SW_SHOWNOACTIVATE) };
    host.check_visibility(0)?;
    host.z_order().activate_zorder_watchdog();
    if !host.probe {
        DeferredStartup::Shell.schedule(host)?;
        if host.deferred_startup == DeferredStartup::Ready {
            let now = host.panels.last_now;
            super::scheduler::schedule(host, now);
        }
    }
    Ok(())
}

fn migrate_legacy_local_data_if_present() {
    use vnotch_core::security::paths::{LEGACY_DIRECTORY_NAME, migrate_legacy_local_data};
    use vnotch_rust::sys::fs::Win32ReparseInspector;
    let local = vnotch_rust::sys::setup_fs::query_known_setup_folders().local_app_data;
    if local.trim().is_empty() {
        return;
    }
    let base = std::path::Path::new(&local);
    if !base.join(LEGACY_DIRECTORY_NAME).exists() {
        return;
    }
    if let Err(error) = migrate_legacy_local_data(base, &Win32ReparseInspector) {
        crate::media::report(format_args!("Legacy data migration: {error}"));
    }
}

pub fn run(layout: Layout) -> Result<()> {
    if std::env::var_os("VNOTCH_MAINVIEW_PROBE").is_none() {
        migrate_legacy_local_data_if_present();
    }
    let (preferences, settings) = crate::settings::Preferences::open()?;
    let mut settings = settings;
    settings.enable_dynamic_island_mode |= layout.island;
    if !layout.widget {
        "none".clone_into(&mut settings.expanded_widget);
    }
    let mut view = MainView::new(Layout {
        island: layout.island || settings.enable_dynamic_island_mode,
        widget: layout.widget && !settings.expanded_widget.eq_ignore_ascii_case("none"),
    })?;
    view.load_settings(&settings);
    let hwnd = create_window()?;
    let result = message_loop(hwnd, view, preferences);
    crate::sounds::stop();
    // SAFETY: The pump has returned and all HWND-bound registrations have dropped.
    // An external destroy may already have removed the owner.
    unsafe {
        if windows_sys::Win32::UI::WindowsAndMessaging::IsWindow(hwnd) != 0
            && DestroyWindow(hwnd) == 0
        {
            return Err(io::Error::last_os_error().into());
        }
    }
    if result? {
        std::process::Command::new(std::env::current_exe()?)
            .args(std::env::args_os().skip(1).filter(|arg| arg != "--restart"))
            .arg("--restart")
            .spawn()?;
    }
    Ok(())
}

fn shutdown_preview(preview: &mut Preview) {
    preview.deferred_startup = DeferredStartup::Ready;
    preview.trim.cancel();
    WINDOW_INPUT.with(WindowInput::reset);
    preview.panels.tooltip.hide_now();
    preview.workers.stop_session_and_logs(preview.probe);
    preview.visibility.stop(preview.hwnd);
    preview.tray_session().revoke_ole_drop();
    preview.desktop_layer.stop_watchdog(preview.hwnd);
    preview.gesture_input().cancel_gesture();
    preview.placement.cancel_drag(preview.hwnd);
    preview.close_system_menu();
    preview.status_menus().close_status_menus();
    preview.view.camera.reset();
    preview
        .workers
        .stop_view_workers(&mut preview.view, &mut preview.surface);
    if let Some(host) = preview.panels.spotlight.take()
        && let Err(error) = host.shutdown()
    {
        crate::media::report(format_args!("Spotlight shutdown: {error}"));
    }
}

fn message_loop(
    hwnd: HWND,
    view: MainView,
    preferences: crate::settings::Preferences,
) -> Result<bool> {
    WINDOW_INPUT.with(|input| input.composing.set(false));
    let probe = std::env::var_os("VNOTCH_MAINVIEW_PROBE").is_some();
    let mut preview = create_preview(hwnd, view, preferences, probe)?;
    if !probe {
        preview.view.notes.start();
    }
    preview.refresh_motion();
    let result = initialize(&mut preview).and_then(|()| pump_messages(&mut preview));
    shutdown_preview(&mut preview);
    result?;
    #[cfg(any(test, feature = "frame-compare"))]
    if let Some(trace) = preview.trace {
        trace.save()?;
    }
    Ok(preview.panels.restart_requested)
}

#[cfg(test)]
mod tests {
    use super::DeferredStartup;

    #[test]
    fn deferred_startup_stages_advance_sequentially_and_ignore_stale_messages() {
        use DeferredStartup::{Content, Desktop, Media, Ready, Shell};
        let mut state = Shell;
        for (expected, stage) in [Shell, Media, Content, Desktop].into_iter().enumerate() {
            assert_eq!(state.expected_stage(expected), Some(stage));
            assert_eq!(state.expected_stage(expected + 1), None);
            assert_eq!(state.expected_stage(expected.wrapping_sub(1)), None);
            state = state.next();
        }
        assert_eq!(state, Ready);
        assert_eq!(state.expected_stage(0), None);
        assert_eq!(state.expected_stage(4), None);
    }
}
