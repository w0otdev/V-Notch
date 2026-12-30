use super::{Preview, Result};
use crate::device_notice::Content;

fn show_system_notice(window: &mut Preview, content: Content, now: f64) -> bool {
    if !window.view.settings.show_system_notifications
        || window.visibility.hidden()
        || window.panels.notch.in_spotlight()
        || window.startup.blocked(now)
    {
        return false;
    }
    let renderer = &mut window.surface.renderer;
    let (source, result) = match content {
        Content::Charging(charge) => (
            "Charging",
            renderer.show_charge(&mut window.view, charge, now),
        ),
        Content::Bluetooth(device) => (
            "Bluetooth",
            renderer.show_device(&mut window.view, device, now),
        ),
    };
    result.unwrap_or_else(|error| {
        crate::media::report(format_args!("{source} notification: {error}"));
        false
    })
}

fn refresh_battery(window: &mut Preview, now: f64) -> bool {
    let Some(update) = window.workers.battery.poll(&mut window.view, now) else {
        return false;
    };
    let mut changed = update.indicator_visible | window.refresh_motion();
    if let Some(charge) = update.charge {
        changed |= show_system_notice(window, Content::Charging(charge), now);
    }
    changed
}

fn refresh_device_notice(window: &mut Preview, now: f64) -> bool {
    let Some(connection) = window.workers.receive_device(&mut window.status.bluetooth) else {
        return false;
    };
    show_system_notice(window, Content::Bluetooth(connection), now)
}

pub(super) fn refresh(window: &mut Preview, now: f64, ms: i64) -> Result<bool> {
    let indicators = refresh_indicators(window, now);
    let notification = window.refresh_notifications(now, ms)?;
    let device = refresh_device_notice(window, now);
    let privacy = window
        .view
        .privacy
        .receive(window.view.camera.polling(), now)
        && !window.visibility.hidden();
    let live = window.live_media();
    let media =
        window
            .workers
            .media
            .refresh_player(&mut window.view, now, (live, window.reduced_motion));
    let volume = window.volume_controls().refresh_volume(now);
    let foreground = window.refresh_foreground(ms)?;
    let visibility = media && window.check_visibility(ms)?;
    Ok(media
        || volume
        || indicators
        || device
        || notification
        || privacy
        || foreground
        || visibility)
}

fn refresh_indicators(window: &mut Preview, now: f64) -> bool {
    let clipboard = window.tray_session().refresh_clipboard(now);
    let battery = refresh_battery(window, now);
    let weather = window
        .workers
        .weather
        .refresh(&mut window.view, &mut window.surface);
    let usage = window.workers.usage.refresh_motion(
        &mut window.view,
        &mut window.quotas,
        (now, window.reduced_motion),
    );
    let network = window.status_menus().refresh_network(now);
    let bluetooth = window.status.bluetooth.refresh();
    let display = window.status_menus().refresh_display(now);
    clipboard || bluetooth || display || network || weather || usage || battery
}
