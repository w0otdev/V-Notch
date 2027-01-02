use super::{
    Duration, GWL_EXSTYLE, GetWindowLongPtrW, HWND, Instant, MSG, NotchView, PM_REMOVE,
    PeekMessageW, Preview, Result, WINDOW_INPUT, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WS_EX_LAYERED, window_router,
};

fn on_page_changed(
    preview: &mut Preview,
    previous_page: NotchView,
    elapsed: Duration,
    now: f64,
) -> Result<()> {
    WINDOW_INPUT.with(|input| input.composing.set(false));
    preview.panels.tooltip.hide();
    super::chrome_win32::release_feedback(preview, None, now);
    preview.page_input.cancel_press(preview.hwnd);
    preview.hover.cancel();
    preview.thumb_hover.cancel(&mut preview.view, now);
    if previous_page == NotchView::Compact {
        preview.hover.expanded(now);
        preview.play_cue(vnotch_core::audio::InteractionCue::ToggleOn);
    } else if preview.view.target() == NotchView::Compact {
        preview.play_cue(vnotch_core::audio::InteractionCue::ToggleOff);
    }
    if preview.view.target() != NotchView::Compact {
        preview
            .z_order()
            .promote_for_interaction(i64::try_from(elapsed.as_millis())?);
    }
    if preview.view.target() == NotchView::AiUsage
        || (preview.view.target() == NotchView::Media && preview.view.visible_widget() == "aiusage")
    {
        let reduced =
            crate::usage_view::motion_reduced(preview.reduced_motion, &preview.view.settings);
        preview
            .view
            .usage_motion
            .trigger_compact_reveal(now, reduced);
    }
    Ok(())
}

fn after_route(
    preview: &mut Preview,
    (editing, previous_page): (bool, NotchView),
    elapsed: Duration,
) -> Result<()> {
    let now = elapsed.as_secs_f64() * 1000.0;
    preview.tray_session().sync_tray(now)?;
    if preview.view.target() != previous_page {
        on_page_changed(preview, previous_page, elapsed, now)?;
    }
    preview.page_input.sync(&preview.view);
    let active = preview
        .clipboard
        .editing(&preview.view, &preview.page_input);
    if editing != active {
        if !active {
            WINDOW_INPUT.with(|input| input.composing.set(false));
        }
        super::WindowInput::focus_editor(preview.hwnd, active)?;
    }
    super::frame_pipeline::paint(preview, now)
}

fn is_layered_window(hwnd: HWND) -> bool {
    if hwnd.is_null() {
        return false;
    }
    // SAFETY: `GetWindowLongPtrW(GWL_EXSTYLE)` safely queries extended style bits of `hwnd`.
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
    (ex_style & isize::try_from(WS_EX_LAYERED).unwrap_or(0)) != 0
}

fn coalesce_mouse_move(hwnd: HWND, msg: &mut MSG) {
    if msg.message != WM_MOUSEMOVE || (msg.hwnd != hwnd && !is_layered_window(msg.hwnd)) {
        return;
    }
    let mut latest = MSG::default();
    // SAFETY: Drains stale queued WM_MOUSEMOVE events for this layered UI-thread HWND.
    while unsafe {
        PeekMessageW(
            &raw mut latest,
            msg.hwnd,
            WM_MOUSEMOVE,
            WM_MOUSEMOVE,
            PM_REMOVE,
        )
    } != 0
    {
        *msg = latest;
    }
}

fn next_message(preview: &mut Preview, msg: &mut MSG) -> Result<bool> {
    let popup = preview
        .panels
        .spotlight
        .as_ref()
        .and_then(super::spotlight::Spotlight::frame_deadline)
        .into_iter()
        .chain(preview.status.network.frame_deadline())
        .min_by_key(|&(_, due)| due);
    preview.clock.next_with_popup(preview.hwnd, msg, popup)
}

pub(super) fn pump_messages(preview: &mut Preview) -> Result<()> {
    let start = Instant::now();
    let mut msg = MSG::default();
    while next_message(preview, &mut msg)? {
        // SAFETY: The owning thread checks the popup handle before destroying its window.
        if unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindow(preview.hwnd) } == 0 {
            break;
        }
        preview.clock.begin_frame();
        let inspector_was_visible = preview.panels.inspector_visible();
        coalesce_mouse_move(preview.hwnd, &mut msg);
        if msg.hwnd == preview.hwnd {
            msg.message = preview.page_input.pointer_message(msg.message);
        }
        let editing = preview
            .clipboard
            .editing(&preview.view, &preview.page_input);
        let previous_page = preview.view.target();
        let elapsed = start.elapsed();
        let mut changed = window_router::route(preview, &msg, elapsed)?;
        track_opening_click(preview, previous_page, &msg);
        if preview.clicks.pending() {
            changed |= window_router::outside_click(preview, elapsed.as_secs_f64() * 1000.0);
        }
        if changed {
            after_route(preview, (editing, previous_page), elapsed)?;
        }
        if inspector_was_visible {
            preview.panels.inspector_turn(preview.clock.frame_elapsed());
        }
    }
    Ok(())
}

fn track_opening_click(preview: &mut Preview, previous_page: NotchView, msg: &MSG) {
    if previous_page == NotchView::Compact && preview.view.target() != NotchView::Compact {
        preview.clicks.opened_at = matches!(
            msg.message,
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK
        )
        .then_some(msg.time);
    }
}
