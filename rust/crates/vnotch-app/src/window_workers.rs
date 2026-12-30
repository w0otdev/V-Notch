use super::{
    HWND, MainView, NotchSettings, NotchView, QUOTA_MESSAGE, Result, Surface, bluetooth_win32,
    cleanup_worker::CleanupWorker, glass_win32::GlassSession, inspector, mixer_win32,
    notification_win32, session_unlock, session_win32,
};
use crate::media::Player;
use crate::widgets;
use vnotch_rust::sys::m05::weather::{WeatherEngineHost, WeatherHostSettings};

#[derive(Default)]
pub(super) struct UsageRefresh {
    worker: Option<std::thread::JoinHandle<()>>,
    last_minute: Option<i64>,
}

impl UsageRefresh {
    pub(super) fn stop(&mut self, view: &mut MainView) {
        if let Some(host) = view.usage.take() {
            host.events().set_target_hwnd(0);
            host.shutdown();
        }
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            crate::media::report(format_args!("Usage refresh worker stopped unexpectedly"));
        }
    }

    pub(super) fn register_preview(view: &mut MainView, hwnd: HWND, probe: bool) {
        view.sync_usage(probe, hwnd as isize);
        if !probe && QUOTA_MESSAGE.get().is_none() {
            QUOTA_MESSAGE
                .set(vnotch_rust::sys::m05::ai_usage::register_ai_preview_hwnd_v2(hwnd as isize));
            if QUOTA_MESSAGE.get().is_none() {
                crate::media::report(format_args!("AI quota preview registration failed"));
            }
        }
    }

    pub(super) fn visible(view: &MainView) -> bool {
        view.usage.is_some()
            && (view.target() == NotchView::AiUsage
                || view.target() == NotchView::Media && view.settings.expanded_widget == "aiusage")
    }

    pub(super) fn sync_busy(
        &mut self,
        view: &mut MainView,
        now: f64,
        reduced_motion: bool,
    ) -> bool {
        let active = self.busy();
        let reduced = crate::usage_view::motion_reduced(reduced_motion, &view.settings);
        view.usage_motion.set_busy(active, (now, reduced))
    }

    pub(super) fn refresh_motion(
        &mut self,
        view: &mut MainView,
        quotas: &mut notification_win32::Quotas,
        (now, reduced_motion): (f64, bool),
    ) -> bool {
        let usage = quotas.receive_usage(view);
        let busy = self.sync_busy(view, now, reduced_motion);
        let reduced = crate::usage_view::motion_reduced(reduced_motion, &view.settings);
        if usage
            && let Some(host) = &view.usage
            && let Err(error) =
                view.usage_motion
                    .sync_quotas(&host.snapshot(), &view.settings, (now, reduced))
        {
            crate::media::report(format_args!("AI usage bar tween: {error}"));
        }
        usage || busy
    }

    pub(super) fn request(
        &mut self,
        view: &mut MainView,
        now: f64,
        reduced_motion: bool,
    ) -> Result<()> {
        if self.start(view)? {
            let reduced = crate::usage_view::motion_reduced(reduced_motion, &view.settings);
            view.usage_motion.set_busy(true, (now, reduced));
        }
        Ok(())
    }

    fn start(&mut self, view: &MainView) -> Result<bool> {
        let Some(host) = view.usage.clone() else {
            return Ok(false);
        };
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
        {
            return Ok(false);
        }
        let worker = std::thread::Builder::new()
            .name("usage-refresh".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                if let Err(error) = host.refresh(true) {
                    crate::media::report(format_args!("Refreshing AI limits: {error}"));
                }
            })?;
        self.worker = Some(worker);
        Ok(true)
    }

    fn busy(&mut self) -> bool {
        if let Some(worker) = &self.worker {
            if worker.is_finished() {
                if let Some(done) = self.worker.take()
                    && done.join().is_err()
                {
                    crate::media::report(format_args!("Usage refresh thread failed"));
                }
                false
            } else {
                true
            }
        } else {
            false
        }
    }

    pub(super) fn trim_idle(&mut self) {
        if self
            .worker
            .as_ref()
            .is_some_and(std::thread::JoinHandle::is_finished)
            && let Some(worker) = self.worker.take()
        {
            let _ = worker.join();
        }
    }

    fn minute_tick(&mut self, visible: bool, now: f64) -> bool {
        if !visible {
            self.last_minute = None;
            return false;
        }
        #[allow(
            clippy::cast_possible_truncation,
            reason = "Monotonic elapsed minutes over process lifetime fit in i64"
        )]
        let minute = (now / 60_000.0).floor() as i64;
        self.last_minute.replace(minute) != Some(minute)
    }
}

#[derive(Default)]
pub(super) struct WeatherSession {
    active: Option<(String, WeatherEngineHost)>,
}

impl WeatherSession {
    pub(super) fn stop(&mut self) {
        if let Some((_, host)) = self.active.take() {
            host.events().set_target_hwnd(0);
        }
    }

    pub(super) fn request_refresh(&self) {
        if let Some((_, host)) = &self.active {
            host.request_refresh();
        }
    }

    pub(super) fn sync_loading(&self, surface: &mut Surface) -> bool {
        let loading = self
            .active
            .as_ref()
            .is_some_and(|(_, host)| host.is_fetching());
        surface
            .renderer
            .widgets_mut()
            .is_some_and(|w| w.set_weather_loading(loading))
    }

    pub(super) fn configure(
        &mut self,
        (hwnd, probe): (HWND, bool),
        (view, surface): (&mut MainView, &mut Surface),
        data: &NotchSettings,
    ) {
        let enabled = widgets::weather_enabled(data, probe);
        let city = data.manual_city.trim();
        if enabled
            && self
                .active
                .as_ref()
                .is_some_and(|(name, _)| name.eq_ignore_ascii_case(city))
        {
            self.sync_loading(surface);
            return;
        }
        self.stop();
        view.forecast = None;
        if !enabled {
            self.sync_loading(surface);
            return;
        }
        let host = WeatherEngineHost::new();
        host.events().set_target_hwnd(hwnd as isize);
        host.apply_settings(WeatherHostSettings {
            enable_weather: data.enable_weather,
            local_only: data.enable_local_only_mode,
            allow_online: data.allow_online_weather,
            city: data.manual_city.clone(),
            ..Default::default()
        });
        self.active = Some((city.to_owned(), host));
        self.sync_loading(surface);
    }

    pub(super) fn refresh(&self, view: &mut MainView, surface: &mut Surface) -> bool {
        let Some((_, host)) = &self.active else {
            return self.sync_loading(surface);
        };
        let mut events = Vec::new();
        if host.events().drain_into(&mut events, usize::MAX) == 0 {
            return false;
        }
        let next = host.snapshot();
        let loading_changed = self.sync_loading(surface);
        if view.forecast == next {
            return loading_changed && view.target() == NotchView::Media;
        }
        view.forecast = next;
        matches!(view.target(), NotchView::Compact | NotchView::Media)
    }
}

pub(super) struct BatteryUpdate {
    pub(super) indicator_visible: bool,
    pub(super) charge: Option<crate::battery::Charge>,
}

#[derive(Default)]
pub(super) struct BatterySession {
    worker: Option<crate::battery::Worker>,
}

impl BatterySession {
    pub(super) fn configure(
        &mut self,
        view: &mut MainView,
        hwnd: HWND,
        enabled: bool,
    ) -> Result<()> {
        let settings = &view.settings;
        let source = &settings.battery_device_id;
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| &worker.source != source)
        {
            self.worker = None;
            view.battery = crate::battery::Indicator::default();
            if view.device.as_ref().is_some_and(|notice| {
                matches!(notice.content, crate::device_notice::Content::Charging(_))
            }) {
                view.device = None;
            }
        }
        if self.worker.is_none() && enabled {
            self.worker = Some(crate::battery::Worker::start(source, hwnd as isize)?);
        }
        Ok(())
    }

    pub(super) fn request_refresh(&self) {
        if let Some(worker) = &self.worker {
            worker.refresh();
        }
    }

    fn device_changed(&self) {
        if let Some(worker) = &self.worker
            && !worker.source.is_empty()
        {
            worker.refresh();
        }
    }

    pub(super) fn poll(&self, view: &mut MainView, now: f64) -> Option<BatteryUpdate> {
        let value = self.worker.as_ref()?.receive()?;
        Some(BatteryUpdate {
            indicator_visible: view.target() != NotchView::Compact
                && view.settings.show_battery_indicator,
            charge: view.battery.update(value, now),
        })
    }
}

#[derive(Default)]
pub(super) struct MediaSession {
    player: Option<Player>,
}

impl MediaSession {
    fn start_player(&mut self, view: &mut MainView, hwnd: HWND, live: bool) {
        if self.player.is_some() {
            return;
        }
        if !live {
            match std::env::var("VNOTCH_PROBE_MEDIA").as_deref() {
                Ok("idle") => return,
                Ok("playing") => {
                    view.playback.update(vnotch_rust::sys::m10::MediaSnapshot {
                        track: "Sample".into(),
                        is_playing: true,
                        ..Default::default()
                    });
                    view.music.update(&view.playback.snapshot, 0.0);
                    return;
                }
                _ => {}
            }
        }
        let settings = live.then_some(&view.settings);
        match Player::start(hwnd as isize, settings, &mut view.playback) {
            Ok(player) => self.player = Some(player),
            Err(error) => crate::media::report(format_args!("Media startup: {error}")),
        }
    }

    pub(super) fn sync_lyrics(
        &self,
        view: &mut MainView,
        now: f64,
        (hidden, live, reduced): (bool, bool, bool),
    ) {
        if let Some(player) = &self.player
            && live
        {
            view.playback.set_now(now);
            let expanded = view.target() == NotchView::Media && !hidden;
            player.sync_lyrics(
                &mut view.playback,
                crate::lyrics::Presentation { expanded, reduced },
            );
        }
    }

    pub(super) fn refresh_player(
        &mut self,
        view: &mut MainView,
        now: f64,
        (live, reduced): (bool, bool),
    ) -> bool {
        let Some(player) = &mut self.player else {
            return false;
        };
        let playback = &mut view.playback;
        let had_art = playback.artwork.current.is_some();
        let before = (playback.key(), playback.artwork.revision);
        player.refresh(playback, &mut view.volume, (now, reduced));
        if before == (playback.key(), playback.artwork.revision) {
            return false;
        }
        if !had_art && playback.artwork.current.is_some() {
            view.music.trigger_thumbnail_reveal(now, reduced);
        }
        view.music.update(&playback.snapshot, now);
        if view.target() == NotchView::Media {
            player.tick(&mut view.playback);
        } else if live {
            player.sync_lyrics(
                &mut view.playback,
                crate::lyrics::Presentation {
                    expanded: false,
                    reduced,
                },
            );
        }
        matches!(view.target(), NotchView::Media | NotchView::Compact)
    }

    pub(super) fn tick(&mut self, view: &mut MainView, now: f64) {
        if view.target() == NotchView::Media
            && let Some(player) = &self.player
        {
            view.playback.set_now(now);
            player.tick(&mut view.playback);
        }
    }
    pub(super) fn pause_lyrics(&self, view: &mut MainView, (probe, reduced): (bool, bool)) {
        if let Some(player) = &self.player
            && !probe
        {
            player.sync_lyrics(
                &mut view.playback,
                crate::lyrics::Presentation {
                    expanded: false,
                    reduced,
                },
            );
        }
    }

    pub(super) fn configure(
        &mut self,
        playback: &mut crate::media::Playback,
        settings: &NotchSettings,
        (committed, probe): (bool, bool),
    ) {
        if let Some(player) = &mut self.player
            && !probe
        {
            player.configure(playback, settings, committed);
        }
    }
}

pub(super) struct MediaInput<'a> {
    hwnd: HWND,
    surface: &'a Surface,
    view: &'a mut MainView,
    player: Option<&'a Player>,
    reduced: bool,
}

impl super::Preview {
    pub(super) fn media_input(&mut self) -> MediaInput<'_> {
        MediaInput {
            hwnd: self.hwnd,
            surface: &self.surface,
            view: &mut self.view,
            player: self.workers.media.player.as_ref().filter(|_| !self.probe),
            reduced: self.reduced_motion,
        }
    }
}

impl MediaInput<'_> {
    pub(super) fn activate_source(&self) {
        if self.view.playback.active()
            && let Some(player) = self.player
        {
            player.activate(&self.view.playback.snapshot.session_key);
        }
    }

    pub(super) fn toggle_pin(&mut self, now: f64) {
        let key = &self.view.playback.snapshot.session_key;
        if !key.is_empty()
            && let Some(player) = self.player
        {
            let pinned =
                player.toggle_pin(key, self.view.settings.keep_media_pinned_on_track_change);
            self.view
                .playback
                .set_pin(pinned, (!self.reduced).then_some(now));
        }
    }

    pub(super) fn activate_slot(&mut self, slot: usize, now: f64) -> bool {
        let Some(action) = super::media_action_for_slot(slot) else {
            return false;
        };
        if let Some(player) = self.player
            && let Some(command) = self
                .view
                .playback
                .activate_button(action, now, self.reduced)
        {
            Self::send_transport(player, self.view, command);
            return true;
        }
        false
    }

    pub(super) fn press(&mut self, param: super::LPARAM, now: f64) -> bool {
        let point = self.surface.media_point(self.view, param, now);
        if !self.view.playback.press_at(point, now, self.reduced) {
            return false;
        }
        if self.view.playback.held.is_some() {
            // SAFETY: The event runs on the UI thread that owns this live capture window.
            unsafe { super::SetCapture(self.hwnd) };
        }
        true
    }

    pub(super) fn release(&mut self, msg: &super::MSG, now: f64) {
        if msg.message != super::WM_LBUTTONUP {
            self.view.playback.cancel_press(now);
            return;
        }
        let point = self.surface.media_point(self.view, msg.lParam, now);
        if let Some(command) = self.view.playback.release_at(point, now, self.reduced) {
            self.send(command);
        }
    }

    pub(super) fn send(&self, command: crate::media::Command) {
        if let Some(player) = self.player {
            Self::send_transport(player, self.view, command);
        }
    }

    fn send_transport(player: &Player, view: &MainView, command: crate::media::Command) {
        crate::sounds::play(
            &view.settings,
            vnotch_core::audio::InteractionCue::Transport,
        );
        player.send(command, &view.playback.snapshot.session_key);
    }
}

#[derive(Default)]
pub(super) struct Workers {
    pub(super) usage: UsageRefresh,
    device_watcher: Option<crate::bluetooth_worker::Watcher>,
    pub(super) battery: BatterySession,
    pub(super) media: MediaSession,
    pub(super) spectrum: crate::visualizer::Spectrum,
    system: Option<crate::system_monitor::Worker>,
    pub(super) weather: WeatherSession,
    pub(super) mixer: mixer_win32::Session,
    pub(super) session_unlock: session_unlock::Feedback,
    session_watch: Option<session_win32::Registration>,
    cleanup: Option<CleanupWorker>,
    pub(super) glass: GlassSession,
}

fn should_run_system_monitor(view: &MainView, hidden: bool) -> bool {
    !hidden
        && view.target() == NotchView::Media
        && view.visible_widget() == "sysmon"
        && !view.playback.lyrics.active()
}

pub(super) fn sync_system_worker<T, F>(
    slot: &mut Option<T>,
    view: &MainView,
    hidden: bool,
    start: F,
) -> Result<()>
where
    F: FnOnce() -> Result<T>,
{
    if !should_run_system_monitor(view, hidden) {
        *slot = None;
    } else if slot.is_none() {
        *slot = Some(start()?);
    }
    Ok(())
}

impl Workers {
    pub(super) fn start_cleanup(&mut self) {
        self.cleanup = CleanupWorker::start();
    }

    pub(super) fn monitoring_system(&self) -> bool {
        self.system.is_some()
    }

    pub(super) fn sync_system(&mut self, view: &MainView, hidden: bool) -> Result<()> {
        sync_system_worker(
            &mut self.system,
            view,
            hidden,
            crate::system_monitor::Worker::start,
        )
    }

    pub(super) fn start_media(&mut self, view: &mut MainView, hwnd: HWND, live: bool) {
        self.media.start_player(view, hwnd, live);
        if live && self.device_watcher.is_none() {
            self.device_watcher = Some(crate::bluetooth_worker::Watcher::start(hwnd as isize));
        }
    }

    pub(super) fn receive_device(
        &self,
        bluetooth: &mut bluetooth_win32::Session,
    ) -> Option<crate::device_notice::Connection> {
        let connection = self
            .device_watcher
            .as_ref()
            .and_then(crate::bluetooth_worker::Watcher::latest)?;
        bluetooth.device_changed();
        self.battery.device_changed();
        Some(connection)
    }

    pub(super) fn poll_widgets(
        &mut self,
        view: &mut MainView,
        now: f64,
        reduced_motion: bool,
    ) -> bool {
        let mut changed = self.usage.sync_busy(view, now, reduced_motion);
        if let Some(reading) = self
            .system
            .as_ref()
            .and_then(crate::system_monitor::Worker::receive)
        {
            view.system.apply_sample(reading, now, reduced_motion);
            changed = true;
        }
        let visible = UsageRefresh::visible(view);
        changed | self.usage.minute_tick(visible, now)
    }

    pub(super) fn stop_view_workers(&mut self, view: &mut MainView, surface: &mut Surface) {
        self.spectrum.stop();
        self.glass.pause(&mut surface.renderer);
        self.glass.release_worker();
        self.usage.stop(view);
        self.weather.stop();
    }

    pub(super) fn stop_session_and_logs(&mut self, probe: bool) {
        self.cleanup = None;
        self.session_watch = None;
        if !probe {
            inspector::log_service(
                vnotch_core::perf::PerfHealthLevel::Nominal,
                "SYSTEM",
                "Application exit",
            );
            inspector::shutdown_runtime_log();
        }
    }

    pub(super) fn advance_spectrum(
        &mut self,
        view: &mut MainView,
        (visible, live): (bool, bool),
        now: f64,
    ) -> bool {
        let playing = view.playback.snapshot.is_playing;
        view.music
            .bars
            .set_buffering(view.playback.is_seek_dragging());
        let levels = if live && visible && playing {
            self.spectrum.sample_for_state(
                Some(view.settings.visualizer_audio_device_id.as_str()),
                false,
                now,
            )
        } else {
            vnotch_rust::sys::m07::seqlock::AudioLevelsSnapshot::default()
        };
        if visible {
            view.music.bars.advance(now, playing, levels);
        }
        if !live {
            self.spectrum.stop();
        } else if !(visible && playing) {
            let idle_settled = !visible || view.music.bars.settled;
            let _ = self.spectrum.sample_for_state(None, idle_settled, now);
        }
        levels.has_fresh_audio != 0
    }

    pub(super) fn sync_page_workers(&mut self, view: &MainView, hidden: bool) -> Result<()> {
        self.mixer.sync(view)?;
        self.sync_system(view, hidden)
    }

    pub(super) fn start_session_and_logs(&mut self, hwnd: HWND, settings: &NotchSettings) {
        if self.session_watch.is_some() {
            return;
        }
        self.session_watch = session_win32::Registration::register(hwnd);
        if self.session_watch.is_none() {
            crate::media::report(format_args!("Session notification registration failed"));
        }
        let roaming = vnotch_rust::sys::setup_fs::query_known_setup_folders().roaming_app_data;
        if !roaming.trim().is_empty() {
            let log_path = std::path::Path::new(&roaming)
                .join(vnotch_core::security::paths::DIRECTORY_NAME)
                .join("logs")
                .join("vnotch-debug.log");
            inspector::start_runtime_log(&log_path, settings.enable_diagnostic_logging);
        }
        inspector::log_service(
            vnotch_core::perf::PerfHealthLevel::Nominal,
            "SYSTEM",
            "Application startup",
        );
    }
}
