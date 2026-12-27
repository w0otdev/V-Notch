//! Prefetch every 15 seconds while the wireless control is visible. A worker serializes
//! radio writes with subsequent reads, including after a quick close and reopen.
use crate::bluetooth::{Action, Device, Menu};
use crate::media::report;
use crossbeam_channel::{Receiver, RecvError, RecvTimeoutError, Sender, TryRecvError, unbounded};
use std::sync::Arc;
use std::time::Duration;
use vnotch_rust::events::{EventQueue, WM_VNOTCH_WAKE};
use vnotch_rust::sys::m05::{PowerBtMonitorHost, bluetooth_menu, wireless_battery};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watcher_ignores_initial_enumeration_and_coalesces_to_the_last_change() {
        let watcher = Watcher(PowerBtMonitorHost::default());
        watcher.0.watcher_command(2, "", "");
        watcher.0.watcher_command(4, "initial", "Speaker");
        watcher.0.watcher_command(3, "", "");
        assert!(watcher.latest().is_none());
        watcher.0.watcher_command(4, "second", "Keyboard");
        watcher.0.watcher_command(5, "second", "");
        let event = watcher.latest().unwrap();
        assert_eq!(event.name, "Keyboard");
        assert!(!event.connected);
        assert!(watcher.latest().is_none());
    }

    #[test]
    fn refresh_preserves_interaction_until_rows_or_capabilities_change() {
        let (tx, _rx) = unbounded();
        let worker = Worker {
            tx,
            revision: 3,
            events: Arc::new(EventQueue::new(8, 0, WM_VNOTCH_WAKE)),
        };
        let mut menu = Menu::sample("Devices7");
        menu.scroll(30.0);
        menu.focus = Some(Action::Device(1));
        worker
            .events
            .push((3, Some(Arc::new(Menu::sample("Devices7")))))
            .unwrap();
        assert!(!worker.receive(&mut menu));
        assert_eq!(menu.focus, Some(Action::Device(1)));
        worker
            .events
            .push((3, Some(Arc::new(Menu::sample("Devices3")))))
            .unwrap();
        assert!(worker.receive(&mut menu));
        assert_eq!(menu.offset, 0.0);
        assert_eq!(menu.focus, Some(Action::Device(1)));
        menu.focus = Some(Action::Radio);
        worker
            .events
            .push((3, Some(Arc::new(Menu::sample("Error")))))
            .unwrap();
        assert!(worker.receive(&mut menu));
        assert_eq!(menu.focus, None);
    }

    #[test]
    fn closing_while_a_read_is_busy_cancels_the_queued_radio_change() {
        let (tx, rx) = unbounded();
        tx.send(Request::Set(1, true)).unwrap();
        tx.send(Request::Select(2, None)).unwrap();
        assert!(matches!(
            latest(&rx, false),
            Ok(Some(Request::Select(2, None)))
        ));
        drop(tx);
        assert!(latest(&rx, true).is_err());
    }

    #[test]
    fn a_stale_radio_result_cannot_replace_the_wireless_page() {
        let (tx, _rx) = unbounded();
        let mut worker = Worker {
            tx,
            revision: 0,
            events: Arc::new(EventQueue::new(8, 0, WM_VNOTCH_WAKE)),
        };
        worker.select(Some(false));
        let stale = worker.revision;
        worker.select(None);
        worker.select(Some(true));
        worker
            .events
            .push((stale, Some(Arc::new(Menu::sample("Devices7")))))
            .unwrap();
        let mut menu = Menu::sample("Wireless3");
        assert!(!worker.receive(&mut menu));
        assert!(menu.wireless);
        assert_eq!(menu.devices.len(), 3);
    }

    #[test]
    fn periodic_loading_keeps_radio_and_devices_until_the_read_completes() {
        let (tx, _rx) = unbounded();
        let worker = Worker {
            tx,
            revision: 3,
            events: Arc::new(EventQueue::new(8, 0, WM_VNOTCH_WAKE)),
        };
        let mut menu = Menu::sample("Devices7");
        menu.scroll(20.0);
        worker.events.push((3, None)).unwrap();
        assert_eq!(worker.receive_status(&mut menu), (false, true));
        assert!(menu.loading && menu.available && menu.radio);
        assert_eq!(menu.devices.len(), 7);
        assert_eq!(menu.offset, 20.0);
        worker
            .events
            .push((3, Some(Arc::new(Menu::sample("Devices7")))))
            .unwrap();
        assert_eq!(worker.receive_status(&mut menu), (true, true));
        assert!(!menu.loading);
    }

    #[test]
    fn failed_enumeration_keeps_the_last_rows_until_a_successful_empty_result() {
        let (tx, _rx) = unbounded();
        let worker = Worker {
            tx,
            revision: 1,
            events: Arc::new(EventQueue::new(8, 0, WM_VNOTCH_WAKE)),
        };
        let mut menu = Menu::sample("Devices3");
        menu.loading = true;
        let failed = Menu {
            error: Some("battery.wireless.unavailable"),
            ..Menu::default()
        };
        worker.events.push((1, Some(Arc::new(failed)))).unwrap();
        assert!(worker.receive(&mut menu));
        assert_eq!(menu.devices.len(), 3);
        assert_eq!(menu.error, Some("battery.wireless.unavailable"));
        assert!(!menu.loading);

        worker
            .events
            .push((1, Some(Arc::new(Menu::default()))))
            .unwrap();
        assert!(worker.receive(&mut menu));
        assert!(menu.devices.is_empty());
        assert!(menu.error.is_none());
    }

    #[test]
    fn matching_unchanged_reply_reports_completion_without_redraw() {
        let (tx, _rx) = unbounded();
        let worker = Worker {
            tx,
            revision: 4,
            events: Arc::new(EventQueue::new(8, 0, WM_VNOTCH_WAKE)),
        };
        let mut menu = Menu::sample("Devices3");
        worker
            .events
            .push((4, Some(Arc::new(Menu::sample("Devices3")))))
            .unwrap();
        assert_eq!(worker.receive_status(&mut menu), (true, false));
        assert_eq!(worker.receive_status(&mut menu), (false, false));
        worker
            .events
            .push((4, Some(Arc::new(Menu::sample("Error")))))
            .unwrap();
        assert_eq!(worker.receive_status(&mut menu), (true, true));
    }

    #[test]
    fn periodic_refresh_skips_loading_marker_and_identical_snapshots() {
        let events = EventQueue::new(8, 0, WM_VNOTCH_WAKE);
        let mut last_sent = None;
        let sample = Menu::sample("Devices3");
        poll_active(&events, &mut last_sent, (1, false, None), || sample.clone());
        let mut replies = Vec::new();
        events.drain_into(&mut replies, usize::MAX);
        assert_eq!(replies.len(), 2);
        assert!(replies[0].1.is_none());
        let first_ptr = Arc::as_ptr(replies[1].1.as_ref().unwrap());
        let cached_ptr = Arc::as_ptr(&last_sent.as_ref().unwrap().1);
        assert_eq!(first_ptr, cached_ptr);
        assert!(replies[1].1.as_deref() == Some(&sample));

        // Periodic refresh with identical menu emits neither loading nor a duplicate snapshot.
        poll_active(&events, &mut last_sent, (1, false, None), || sample.clone());
        replies.clear();
        events.drain_into(&mut replies, usize::MAX);
        assert!(replies.is_empty());

        // Periodic refresh with a changed menu pushes the update without a loading marker.
        let updated = Menu::sample("Devices7");
        poll_active(&events, &mut last_sent, (1, false, None), || {
            updated.clone()
        });
        events.drain_into(&mut replies, usize::MAX);
        assert_eq!(replies.len(), 1);
        assert!(replies[0].1.as_deref() == Some(&updated));
    }
}

/// Separate M05 session for the compact connection indicator. It stays active
/// even when the battery menu and status bar are closed.
pub struct Watcher(PowerBtMonitorHost);

impl Watcher {
    pub fn start(hwnd: isize) -> Self {
        let host = PowerBtMonitorHost::default();
        host.events().set_target_hwnd(hwnd);
        host.watcher_command(1, "", "");
        Self(host)
    }

    pub fn latest(&self) -> Option<crate::device_notice::Connection> {
        use vnotch_rust::sys::m05::M05Event;
        let mut events = Vec::new();
        self.0.events().drain_into(&mut events, usize::MAX);
        events.into_iter().rev().find_map(|event| {
            let M05Event::BtDeviceConnection {
                connected,
                name,
                device_type,
                ..
            } = event
            else {
                return None;
            };
            Some(crate::device_notice::Connection {
                connected,
                name,
                icon: u32::try_from(device_type)
                    .ok()
                    .filter(|id| *id <= 6)
                    .unwrap_or_default(),
            })
        })
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.0.events().set_target_hwnd(0);
        self.0.watcher_command(0, "", "");
    }
}

enum Request {
    Select(u64, Option<bool>),
    Set(u64, bool),
}

pub struct Worker {
    tx: Sender<Request>,
    events: Arc<EventQueue<(u64, Option<Arc<Menu>>)>>,
    revision: u64,
}

fn snapshot(host: &PowerBtMonitorHost, wireless: bool, change: Option<bool>) -> Menu {
    let mut menu = Menu {
        wireless,
        ..Menu::default()
    };
    if !wireless {
        if let Some(on) = change {
            let result = bluetooth_menu::radio(if on { 2 } else { 1 });
            if !result.is_ok_and(|r| r.supported && r.enabled == on) {
                report(format_args!("Bluetooth radio change was not applied"));
                menu.error = Some("bluetooth.menu.changeFailed");
            }
        }
        match bluetooth_menu::radio(0) {
            Ok(state) => {
                menu.radio = state.enabled;
                menu.available = state.supported && state.can_change;
            }
            Err(error) => report(format_args!("Bluetooth radio query: {error}")),
        }
    }
    let readings = if wireless {
        wireless_battery::snapshot(host)
    } else {
        match wireless_battery::try_snapshot(host) {
            Ok(readings) => readings,
            Err(error) => {
                report(format_args!("Bluetooth device query: {error}"));
                menu.error.get_or_insert("battery.wireless.unavailable");
                return menu;
            }
        }
    };
    menu.devices = readings.into_iter().map(Device::from).collect();
    menu
}

// Coalesce selections made while Windows was enumerating devices. In particular,
// never start an outstanding radio write after its page has already been closed.
fn latest(rx: &Receiver<Request>, active: bool) -> Result<Option<Request>, RecvError> {
    let mut request = if active {
        match rx.recv_timeout(Duration::from_secs(15)) {
            Ok(request) => Some(request),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Err(RecvError),
        }
    } else {
        Some(rx.recv()?)
    };
    loop {
        match rx.try_recv() {
            Ok(next) => request = Some(next),
            Err(TryRecvError::Empty) => return Ok(request),
            Err(TryRecvError::Disconnected) => return Err(RecvError),
        }
    }
}

fn poll_active(
    events: &EventQueue<(u64, Option<Arc<Menu>>)>,
    last_sent: &mut Option<(u64, Arc<Menu>)>,
    (revision, wireless, change): (u64, bool, Option<bool>),
    read_menu: impl FnOnce() -> Menu,
) {
    let is_new_revision = last_sent.as_ref().is_none_or(|(rev, _)| *rev != revision);
    if !wireless
        && change.is_none()
        && is_new_revision
        && let Err(error) = events.push((revision, None))
    {
        report(format_args!("Bluetooth loading notification: {error}"));
    }
    let menu = read_menu();
    if !is_new_revision
        && change.is_none()
        && last_sent.as_ref().is_some_and(|(_, prev)| **prev == menu)
    {
        return;
    }
    let shared = Arc::new(menu);
    *last_sent = Some((revision, Arc::clone(&shared)));
    if let Err(error) = events.push((revision, Some(shared))) {
        report(format_args!("Bluetooth wake: {error}"));
    }
}

fn run(rx: &Receiver<Request>, events: &EventQueue<(u64, Option<Arc<Menu>>)>) {
    let host = PowerBtMonitorHost::default();
    let mut active = None;
    let mut last_sent = None;
    while let Ok(request) = latest(rx, active.is_some()) {
        let mut change = None;
        match request {
            Some(Request::Select(id, page)) => active = page.map(|wireless| (id, wireless)),
            Some(Request::Set(id, on)) => {
                active = Some((id, false));
                change = Some(on);
            }
            None => {}
        }
        if let Some((revision, wireless)) = active {
            poll_active(events, &mut last_sent, (revision, wireless, change), || {
                snapshot(&host, wireless, change)
            });
        } else {
            last_sent = None;
        }
    }
}

fn preserve_focus(menu: &Menu, next: &Menu) -> Option<Action> {
    menu.focus.filter(|action| match *action {
        Action::Device(index) => menu
            .devices
            .get(index)
            .zip(next.devices.get(index))
            .is_some_and(|(old, new)| old.same_source(new)),
        Action::Radio => next.available && !next.wireless,
        Action::Open => next.wireless,
        Action::Settings => true,
    })
}

impl Worker {
    pub fn start(hwnd: isize) -> std::io::Result<Self> {
        let (tx, rx) = unbounded();
        let events = Arc::new(EventQueue::new(8, hwnd, WM_VNOTCH_WAKE));
        let output = Arc::clone(&events);
        std::thread::Builder::new()
            .name("preview-bluetooth".into())
            .stack_size(512 * 1024)
            .spawn(move || run(&rx, &output))?;
        Ok(Self {
            tx,
            events,
            revision: 0,
        })
    }
    pub fn select(&mut self, page: Option<bool>) -> bool {
        self.revision = self.revision.wrapping_add(1);
        if self.tx.send(Request::Select(self.revision, page)).is_err() {
            report(format_args!("Bluetooth worker stopped"));
            return false;
        }
        true
    }
    pub fn toggle(&mut self, on: bool) -> bool {
        self.revision = self.revision.wrapping_add(1);
        self.tx.send(Request::Set(self.revision, on)).is_ok()
    }
    pub fn receive(&self, menu: &mut Menu) -> bool {
        self.receive_status(menu).1
    }

    pub fn receive_status(&self, menu: &mut Menu) -> (bool, bool) {
        let mut replies = Vec::new();
        self.events.drain_into(&mut replies, usize::MAX);
        let mut loading = false;
        let mut update = None;
        for (_, reply) in replies.into_iter().filter(|(rev, _)| *rev == self.revision) {
            loading = reply.is_none();
            if reply.is_some() {
                update = reply;
            }
        }
        let Some(next) = update else {
            let changed = loading && !menu.wireless && !menu.loading;
            menu.loading |= changed;
            return (false, changed);
        };
        let mut next = Arc::unwrap_or_clone(next);
        next.loading = loading;
        if next.error == Some("battery.wireless.unavailable") && !menu.wireless {
            next.devices.clone_from(&menu.devices);
        }
        next.scroll(menu.offset);
        next.focus = preserve_focus(menu, &next);
        if *menu == next {
            return (true, false);
        }
        *menu = next;
        (true, true)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.events.set_target_hwnd(0);
    }
}
