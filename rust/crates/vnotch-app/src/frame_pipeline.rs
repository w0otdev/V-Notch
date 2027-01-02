use super::{
    CursorKind, DeferredStartup, Frame, HIT_AREA, Instant, MainView, NotchView, POINT, Preview,
    Result, SetWindowLongPtrW, Startup, WINDOW_INPUT, desktop_layer, notification_win32,
    power_win32, round_to_i32_ties_even, spotlight,
};

struct FramePose {
    resting: POINT,
    center: POINT,
    desktop_alpha: f64,
    visibility_alpha: f64,
}

impl FramePose {
    fn resting_center(frame: &Frame, anchor: POINT, offset: f64, scale: f64) -> POINT {
        let mut resting = match frame.notification {
            Some(pose) => notification_win32::position(anchor, pose.offset, scale),
            None => anchor,
        };
        resting.x += round_to_i32_ties_even(offset * scale);
        resting
    }

    fn sample(
        resting: POINT,
        (height, scale, island): (f64, f64, bool),
        (desktop_alpha, slide): (f64, f64),
        (visibility_alpha, visibility_slide): (f64, f64),
    ) -> Self {
        let mut center = resting;
        let distance = height + if island { 24.0 } else { 16.0 };
        center.y -= round_to_i32_ties_even((height + 10.) * scale * slide);
        center.y -= round_to_i32_ties_even(distance * scale * visibility_slide);
        Self {
            resting,
            center,
            desktop_alpha,
            visibility_alpha,
        }
    }

    fn opacity(&self, view: &MainView, startup: bool, now: f64) -> f64 {
        let alpha = if startup { Startup::alpha(now) } else { 1.0 };
        let base = if view.camera.image().is_some() {
            1.0
        } else {
            view.settings.opacity.clamp(0.5, 1.0)
        };
        base * alpha * self.desktop_alpha * self.visibility_alpha
    }
}

fn sync_monitor(window: &mut Preview) -> Result<()> {
    let enabled = !window.probe || window.trace_active();
    window
        .workers
        .battery
        .configure(&mut window.view, window.hwnd, enabled)?;
    if !window.view.settings.show_bluetooth_indicator {
        power_win32::StatusMenu::Bluetooth.close(&mut window.status_menus());
    }
    let wireless = window.view.settings.show_bluetooth_indicator
        && (!window.probe || window.trace_active())
        && !window.visibility.hidden()
        && !matches!(
            window.view.target(),
            NotchView::Compact | NotchView::Secondary
        );
    window.status.bluetooth.sync(window.hwnd, wireless)?;
    let trace_active = window.trace_active();
    window.status_menus().sync_network(trace_active)?;
    window
        .workers
        .sync_system(&window.view, window.visibility.hidden())
}

fn sync_glass(window: &mut Preview, frame: &Frame, center: POINT, now: f64) {
    if window.probe
        || window.panels.notch.in_spotlight()
        || !window.surface.renderer.live_glass()
        || !window.visibility.visible_on_screen()
        || !window
            .view
            .settings
            .notch_style
            .eq_ignore_ascii_case("liquidglass")
    {
        window.workers.glass.pause(&mut window.surface.renderer);
        return;
    }
    let result = window
        .workers
        .glass
        .request(
            (&window.view, &window.clock),
            (window.surface.scale, frame),
            (center, now),
        )
        .and_then(|request| {
            let renderer = &mut window.surface.renderer;
            let mut returning = window
                .panels
                .spotlight
                .as_mut()
                .and_then(|host| host.take_return_glass(renderer.dpi));
            if let Some(plate) = returning.as_mut() {
                plate.prepare_notch()?;
            }
            window
                .workers
                .glass
                .update((window.hwnd, renderer), &request, returning)
        });
    if let Err(error) = result {
        crate::media::report(format_args!("Glass configuration: {error}"));
        window.workers.glass.pause(&mut window.surface.renderer);
    }
}

fn draw_surface(window: &mut Preview, frame: &Frame, now: f64) -> Result<()> {
    if let Some(startup) = &mut window.startup.animation
        && startup.blocked(now)
    {
        window.surface.renderer.materialize_glass()?;
        window
            .surface
            .renderer
            .draw_greeting(frame, startup, now, &window.view.settings)?;
        let dirty = window.surface.renderer.dirty;
        window
            .surface
            .upload_main((frame, &window.view), dirty, true)?;
    } else {
        let _ = window.workers.weather.sync_loading(&mut window.surface);
        let time = window.clock.widget_time(frame, &window.view);
        window.surface.draw_with_overlays(
            (frame, &window.view),
            (&time, &mut window.workers.session_unlock),
            (window.startup.active(), now),
        )?;
    }
    Ok(())
}

fn present(window: &mut Preview, frame: &Frame, pose: &FramePose, now: f64) -> Result<()> {
    let started = Instant::now();
    window.workers.glass.presented();
    draw_surface(window, frame, now)?;
    let opacity = pose.opacity(&window.view, window.startup.active(), now);
    if let Err(error) = window
        .surface
        .present(window.hwnd, pose.center, opacity, frame)
    {
        if !window.surface.renderer.has_composed_glass() {
            return Err(error);
        }
        crate::media::report(format_args!("Present notch glass: {error}"));
        window.surface.renderer.materialize_glass()?;
        draw_surface(window, frame, now)?;
        window
            .surface
            .present(window.hwnd, pose.center, opacity, frame)?;
    }
    let frame_elapsed = started.elapsed();
    window.finish_visibility_hide(now);
    if window.desktop_layer.presented(window.hwnd, now) {
        window
            .z_order()
            .ensure_topmost(true, desktop_layer::millis_i64(now));
    }
    window.panels.inspector_frame(frame_elapsed);
    publish_probe_page(window);
    Ok(())
}

fn publish_probe_page(window: &Preview) {
    if window.probe {
        // SAFETY: Only the public view number is shared. Reserve zero for startup.
        unsafe {
            SetWindowLongPtrW(
                window.hwnd,
                windows_sys::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                window.view.target() as isize + 1,
            )
        };
    }
}

fn paint_popups(window: &mut Preview, frame: &Frame, now: f64) -> Result<()> {
    let _ = window
        .panels
        .advance_settings_dialog(&mut window.view, now)?;
    let pending = window.panels.settings_write_pending();
    if let Some(menu) = window.panels.system_menu.as_mut()
        && menu.finished_after_paint(
            now,
            (&window.view.settings, window.reduced_motion, pending),
            window.surface.renderer.live_glass(),
            &mut window.clicks.popup,
        )?
    {
        window.close_system_menu();
    }
    window.status_menus().paint_power(frame, now)?;
    window.status_menus().paint_bluetooth(frame, now)?;
    window.with_status_menu(now, |menus| menus.paint_display(frame, now))?;
    let start = window.clock.frame_start;
    window.status_menus().paint_network(frame, now, start)
}

fn apply_frame_overlays(window: &mut Preview, frame: &mut Frame, now: f64) {
    window
        .updates
        .apply_overlay(frame, now, window.reduced_motion);
    window.panels.notch.apply_handoff(frame, now);
    if let Some(item) = window.page_input.keyboard_focus {
        frame.focus_ring = window.keyboard_ring(item, frame, now);
    }
}

pub(super) fn prepare_frame(window: &mut Preview, now: f64) -> Result<Frame> {
    window.view.notes.poll(now);
    if window.view.target() == NotchView::Notes {
        window
            .surface
            .renderer
            .sync_notes(&mut window.view.notes, now)?;
    }
    window.startup.finish(now, window.reduced_motion);
    window.updates.sync_exit(
        &mut window.view.update,
        &window.view.settings.expanded_widget,
        (now, window.reduced_motion),
    );
    let mut frame = window.view.frame(now);
    let greeting = window.startup.animation.as_ref().is_some_and(|startup| {
        startup.apply(&mut frame, (&window.view.settings, window.view.island), now)
    });
    if !greeting
        && (window.present_quotas(now)?
            || window.present_note_reminder(now)?
            || window.present_deferred_notification(now)?)
    {
        frame = window.view.frame(now);
    }
    apply_frame_overlays(window, &mut frame, now);
    Ok(frame)
}

fn finish_paint(window: &mut Preview, frame: &Frame, now: f64) -> Result<()> {
    sync_spotlight_bounds(window, frame);
    if !window.probe {
        let invisible = window.view.settings.invisible_mode;
        window.panels.tooltip.apply_invisible(invisible);
        window.updates.apply_invisible(invisible);
        window.panels.tooltip.tick(
            now,
            (
                window.surface.renderer.dpi,
                window.surface.scale,
                window.reduced_motion,
            ),
        );
    }
    paint_popups(window, frame, now)?;
    window
        .workers
        .sync_page_workers(&window.view, window.visibility.hidden())?;
    if window.trim.on_frame(
        &window.view,
        (
            window.startup.active(),
            window.deferred_startup == DeferredStartup::Ready,
            window.probe,
        ),
    ) {
        window.debug_trim_memory();
    }
    if window.view.navigation.dragging() || window.view.controls.dragging() {
        WINDOW_INPUT.with(|input| input.cursor.set(CursorKind::SizeWe));
    }
    super::scheduler::schedule(window, now);
    Ok(())
}

fn sync_spotlight_bounds(window: &mut Preview, frame: &Frame) {
    if let Some(host) = &mut window.panels.spotlight {
        let island_t = frame
            .island_morph
            .unwrap_or_else(|| f64::from(window.view.island));
        host.set_notch((!window.visibility.hidden()).then(|| spotlight::Notch {
            bounds: HIT_AREA.get(),
            top: frame.radius * island_t,
            bottom: frame.radius,
        }));
    }
}

fn update_frame(window: &mut Preview, now: f64) -> Result<Frame> {
    window.view.playback.receive_canvas(now);
    window.panels.last_now = now;
    sync_monitor(window)?;
    window.workers.media.tick(&mut window.view, now);
    let live = window.live_media();
    window.workers.media.sync_lyrics(
        &mut window.view,
        window.panels.last_now,
        (window.visibility.hidden(), live, window.reduced_motion),
    );
    prepare_frame(window, now)
}

pub(super) fn paint(window: &mut Preview, now: f64) -> Result<()> {
    let mut frame = update_frame(window, now)?;
    window
        .placement
        .fit_anchor(&frame, &window.view, window.surface.scale)?;
    let offset = window.gestures.apply(&mut frame, now);
    let visible = frame.music.is_some() && !window.visibility.hidden();
    let live = window.live_media();
    let fresh_audio = window
        .workers
        .advance_spectrum(&mut window.view, (visible, live), now);
    if frame.notification.is_none() {
        window.banner_session().clear_banner();
    }
    let pose = sample_pose(window, &frame, offset, now);
    window.receive_glass();
    sync_glass(window, &frame, pose.center, now);
    let blocked = window.panels.notch.returning(now);
    WINDOW_INPUT.with(|input| input.handoff_blocked.set(blocked));
    if window.visibility.visible_on_screen() && !window.panels.notch.in_spotlight() {
        present(window, &frame, &pose, now)?;
        #[cfg(any(test, feature = "frame-compare"))]
        if let Some(trace) = &mut window.trace {
            trace.record(&window.view, fresh_audio);
        }
        #[cfg(not(any(test, feature = "frame-compare")))]
        let _ = fresh_audio;
    }
    window
        .surface
        .set_hit_area(pose.resting, &frame, window.view.island);
    finish_paint(window, &frame, now)
}

fn sample_pose(window: &mut Preview, frame: &Frame, offset: f64, now: f64) -> FramePose {
    let scale = window.surface.scale;
    let mut resting = FramePose::resting_center(frame, window.placement.center, offset, scale);
    let progress = window
        .startup
        .animation
        .as_ref()
        .map_or(0.0, |startup| startup.panel_progress(now));
    if progress > 0.0
        && let Some(display) = &window.placement.display
    {
        let size = windows_sys::Win32::Foundation::SIZE {
            cx: round_to_i32_ties_even(frame.width * scale),
            cy: round_to_i32_ties_even(frame.height * scale),
        };
        let origin = super::settings_win32::placement(display.work, size, None);
        let interpolate = |start: i32, end: i32| {
            round_to_i32_ties_even(crate::motion::mix(
                f64::from(start),
                f64::from(end),
                progress,
            ))
        };
        resting.x = interpolate(resting.x, origin.x + size.cx / 2);
        let inset = round_to_i32_ties_even(crate::settings_view::entrance::INSET * scale);
        resting.y = interpolate(resting.y - inset, origin.y);
    }
    FramePose::sample(
        resting,
        (frame.height, window.surface.scale, window.view.island),
        window.desktop_layer.pose(now),
        window.visibility.pose(now),
    )
}
