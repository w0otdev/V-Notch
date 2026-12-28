//! The status worker owns the live state. Each open menu has its own reply
//! queue so closing a menu also revokes clipboard delivery for outstanding work.
use crate::media::report;
use crate::network::{Action, Snapshot};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TryRecvError, unbounded};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
use vnotch_rust::events::{EventQueue, WM_VNOTCH_WAKE};
use vnotch_rust::sys::m05::{display_settings::airplane_mode, network as net};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    CancelMibChangeNotify2, IF_TYPE_SOFTWARE_LOOPBACK, MIB_IPINTERFACE_ROW, MIB_NOTIFICATION_TYPE,
    MIB_UNICASTIPADDRESS_ROW, MibAddInstance, MibDeleteInstance, MibInitialNotification,
    NotifyIpInterfaceChange, NotifyUnicastIpAddressChange,
};
use windows_sys::Win32::Networking::WinSock::AF_UNSPEC;

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::NetworkManagement::IpHelper::MibParameterNotification;

    #[test]
    fn closing_and_reopening_filters_old_snapshots_but_keeps_change_results() {
        let (tx, _rx) = unbounded();
        let events = Arc::new(EventQueue::new(16, 0, WM_VNOTCH_WAKE));
        let mut worker = Worker {
            tx,
            events,
            stopped: Arc::new(AtomicBool::new(false)),
            revision: 0,
        };
        worker.visible(true);
        let old = worker.revision;
        worker.visible(false);
        let compact = worker.revision;
        worker.visible(true);
        for revision in [old, compact, worker.revision] {
            send(&worker.events, Update::Status(revision, Box::default()));
        }
        send(
            &worker.events,
            Update::Completed(old, Action::Airplane(true), false),
        );
        let updates = worker.drain();
        assert!(
            matches!(updates.as_slice(), [Update::Status(current, _), Update::Completed(_, Action::Airplane(true), false)] if *current == worker.revision)
        );
    }

    #[test]
    fn address_and_connectivity_events_wait_for_windows_to_settle() {
        let start = Instant::now();
        let mut refresh = NetworkRefresh::default();
        refresh.schedule(start, NetworkEvent::Address);
        assert_eq!(refresh.next(), Some(start + Duration::from_millis(300)));
        refresh.schedule(start, NetworkEvent::Connectivity);
        assert_eq!(refresh.next(), Some(start + Duration::from_millis(200)));
        refresh.schedule(
            start + Duration::from_millis(10),
            NetworkEvent::Connectivity,
        );
        refresh.queried(start + Duration::from_millis(200));
        assert_eq!(refresh.next(), Some(start + Duration::from_millis(210)));
        refresh.queried(start + Duration::from_millis(210));
        assert_eq!(refresh.next(), Some(start + Duration::from_millis(300)));
        refresh.queried(start + Duration::from_millis(300));
        assert_eq!(refresh.next(), None);
    }

    #[test]
    fn rapid_changes_keep_their_own_completion_and_refresh_deadline() {
        let events = EventQueue::new(16, 0, WM_VNOTCH_WAKE);
        let mut deadlines = Vec::new();
        let start = Instant::now();
        deadlines.push(Refresh {
            at: start + Duration::from_millis(1600),
            completion: None,
        });
        deadlines.push(Refresh {
            at: start + Duration::from_millis(250),
            completion: None,
        });
        assert_eq!(
            refresh_interval(&events, &mut deadlines, start, true),
            Duration::from_millis(250)
        );
        assert_eq!(
            refresh_interval(
                &events,
                &mut deadlines,
                start + Duration::from_millis(250),
                true
            ),
            Duration::from_millis(1350)
        );
        assert_eq!(
            refresh_interval(
                &events,
                &mut deadlines,
                start + Duration::from_millis(1600),
                false
            ),
            Duration::from_secs(15)
        );
    }

    #[test]
    fn airplane_stays_pending_until_a_query_starts_after_the_settle_delay() {
        let events = EventQueue::new(16, 0, WM_VNOTCH_WAKE);
        let start = Instant::now();
        let at = start + Duration::from_millis(450);
        let mut deadlines = vec![Refresh {
            at,
            completion: Some(Update::Completed(2, Action::Airplane(true), true)),
        }];
        let mut replies = Vec::new();
        assert_eq!(
            refresh_interval(&events, &mut deadlines, start, true),
            Duration::from_millis(450)
        );
        events.drain_into(&mut replies, usize::MAX);
        assert!(replies.is_empty());
        assert_eq!(
            refresh_interval(&events, &mut deadlines, at, true),
            Duration::from_secs(4)
        );
        events.drain_into(&mut replies, usize::MAX);
        assert!(matches!(
            replies.as_slice(),
            [Update::Completed(2, Action::Airplane(true), true)]
        ));
    }

    #[test]
    fn header_refresh_preserves_cached_menu_details_for_reopen() {
        let mut data = crate::network::sample();
        let count = data.status.wifi_networks.len();
        let mut header = data.clone();
        header.airplane = None;
        header.status.wifi_networks.clear();
        header.status.signal_bars = 1;
        header.status.kind = vnotch_core::network::NETWORK_KIND_WIFI;
        data.update_header(header);
        assert_eq!(data.status.wifi_networks.len(), count);
        assert_eq!(data.airplane, Some(false));
        assert_eq!(data.status.signal_bars, 1);
    }

    #[test]
    fn header_selects_the_wpf_variant_and_saturates_strong_wifi() {
        let mut data = Snapshot::default();
        assert_eq!(icon(&data), 0);
        data.status.kind = vnotch_core::network::NETWORK_KIND_ETHERNET;
        assert_eq!(icon(&data), 1);
        data.status.has_internet = true;
        assert_eq!(icon(&data), 2);
        data.status.kind = vnotch_core::network::NETWORK_KIND_WIFI;
        for (bars, index) in [(0, 6), (1, 7), (2, 8), (3, 8)] {
            data.status.signal_bars = bars;
            assert_eq!(icon(&data), index);
        }
    }

    #[test]
    fn local_policy_blocks_public_ip_and_external_latency() {
        assert_eq!(lookup(&Action::PublicIp, true), None);
        assert_eq!(
            lookup(&Action::Latency(false), true),
            Some((net::NET_ACTION_PING_TEST, "local_only"))
        );
        assert_eq!(
            lookup(&Action::Latency(true), false),
            Some((net::NET_ACTION_PING_TEST, "local_only"))
        );
    }

    #[test]
    fn connectivity_burst_is_capped_and_does_not_delay_address_deadline() {
        let start = Instant::now();
        let mut refresh = NetworkRefresh::default();
        refresh.schedule(start, NetworkEvent::Address);
        for step in 0..25 {
            refresh.schedule(
                start + Duration::from_millis(step * 50),
                NetworkEvent::Connectivity,
            );
        }
        // Address deadline stays at +300 ms even under a continuous connectivity storm.
        assert_eq!(refresh.next(), Some(start + Duration::from_millis(300)));
        refresh.queried(start + Duration::from_millis(300));
        // Connectivity burst is bounded at first + 1000 ms so it cannot starve forever.
        assert_eq!(
            refresh.next(),
            Some(start + Duration::from_millis(MAX_COALESCE_MS))
        );
        refresh.queried(start + Duration::from_millis(MAX_COALESCE_MS));
        assert_eq!(refresh.next(), None);
    }

    #[test]
    fn interface_tracker_filters_loopback_initial_and_unchanged_parameter_noise() {
        let mut tracker = InterfaceTracker::default();
        let loopback = u64::from(IF_TYPE_SOFTWARE_LOOPBACK) << 48;
        let wifi = 71u64 << 48;
        assert!(
            !tracker.should_refresh(NetworkSignal::Interface(Some(InterfaceNotice {
                luid: loopback,
                family: 2,
                notification: MibAddInstance,
                connected: true,
                disable_default_routes: false,
            })))
        );
        assert!(
            !tracker.should_refresh(NetworkSignal::Interface(Some(InterfaceNotice {
                luid: wifi,
                family: 2,
                notification: MibInitialNotification,
                connected: true,
                disable_default_routes: false,
            })))
        );
        let param = |connected, disable_default_routes| {
            NetworkSignal::Interface(Some(InterfaceNotice {
                luid: wifi,
                family: 2,
                notification: MibParameterNotification,
                connected,
                disable_default_routes,
            }))
        };
        // First observation refreshes; identical parameter spam is suppressed; state flips refresh.
        assert!(tracker.should_refresh(param(true, false)));
        assert!(!tracker.should_refresh(param(true, false)));
        assert!(tracker.should_refresh(param(false, false)));
        assert!(!tracker.should_refresh(param(false, false)));
        assert!(tracker.should_refresh(param(false, true)));
        // Delete clears state so a later parameter notice refreshes again.
        assert!(
            tracker.should_refresh(NetworkSignal::Interface(Some(InterfaceNotice {
                luid: wifi,
                family: 2,
                notification: MibDeleteInstance,
                connected: false,
                disable_default_routes: true,
            })))
        );
        assert!(tracker.should_refresh(param(false, true)));
    }

    #[test]
    fn queued_burst_coalesces_and_stop_exits_without_extra_snapshots_or_changes() {
        let (tx, rx) = unbounded();
        let stopped = AtomicBool::new(false);
        let events = EventQueue::new(16, 0, WM_VNOTCH_WAKE);
        let past = Instant::now() - Duration::from_secs(1);
        for _ in 0..32 {
            tx.send(Command::NetworkChanged(past, NetworkSignal::Address))
                .unwrap();
        }
        tx.send(Command::Change(1, Action::Airplane(true))).unwrap();
        tx.send(Command::Stop).unwrap();
        let mut queries = 0usize;
        let mut changes = 0usize;
        run_with(
            (&rx, &stopped),
            &events,
            |_| {
                queries += 1;
                Snapshot::default()
            },
            |_| {
                changes += 1;
                (true, 450)
            },
        );
        // Only the initial startup query runs; burst + Change queued ahead of Stop exit cleanly.
        assert_eq!(queries, 1);
        assert_eq!(changes, 0);
    }

    #[test]
    fn queued_due_burst_triggers_only_one_coalesced_refresh() {
        let (tx, rx) = unbounded();
        let stopped = AtomicBool::new(false);
        let events = EventQueue::new(16, 0, WM_VNOTCH_WAKE);
        let past = Instant::now() - Duration::from_secs(1);
        for _ in 0..20 {
            tx.send(Command::NetworkChanged(past, NetworkSignal::Address))
                .unwrap();
        }
        let mut queries = 0usize;
        run_with(
            (&rx, &stopped),
            &events,
            |_| {
                queries += 1;
                if queries == 2 {
                    stopped.store(true, Ordering::Release);
                }
                Snapshot::default()
            },
            |_| (true, 0),
        );
        // Initial query + one coalesced refresh for all 20 due events.
        assert_eq!(queries, 2);
    }

    #[test]
    fn cancel_sets_stopped_retains_one_bounded_arc_on_failure_and_late_callbacks_noop() {
        let (tx, rx) = unbounded();
        let stopped = Arc::new(AtomicBool::new(false));
        let ok_ctx = Arc::new(WatchContext {
            stopped: Arc::clone(&stopped),
            sender: tx.clone(),
        });
        let mut ok_handles = vec![
            ("address", std::ptr::without_provenance_mut(1)),
            ("interface", std::ptr::without_provenance_mut(2)),
        ];
        cancel_registrations(&mut ok_handles, &ok_ctx, |_| 0);
        assert!(stopped.load(Ordering::Acquire));
        assert_eq!(Arc::strong_count(&ok_ctx), 1);

        let fail_stopped = Arc::new(AtomicBool::new(false));
        let fail_ctx = Arc::new(WatchContext {
            stopped: Arc::clone(&fail_stopped),
            sender: tx,
        });
        let ptr = Arc::as_ptr(&fail_ctx).cast::<c_void>();
        let mut fail_handles = vec![
            ("address", std::ptr::without_provenance_mut(3)),
            ("interface", std::ptr::without_provenance_mut(4)),
        ];
        cancel_registrations(&mut fail_handles, &fail_ctx, |_| 5);
        assert!(fail_stopped.load(Ordering::Acquire));
        // Both handles failed to cancel, yet only a single Arc clone is retained.
        assert_eq!(Arc::strong_count(&fail_ctx), 2);
        // SAFETY: `fail_ctx` remains alive; late callback must no-op because `stopped` is true.
        unsafe { enqueue_change(ptr, NetworkSignal::Address) };
        assert!(rx.try_recv().is_err());
        // Reclaim the deliberately leaked test refcount so leak detectors stay clean.
        // SAFETY: Matches the single `mem::forget(Arc::clone(&fail_ctx))` above.
        unsafe { Arc::decrement_strong_count(Arc::as_ptr(&fail_ctx)) };
    }

    #[test]
    fn concurrent_non_airplane_changes_emit_all_completions() {
        let (tx, rx) = unbounded();
        let events = EventQueue::new(16, 0, WM_VNOTCH_WAKE);
        let stopped = Arc::new(AtomicBool::new(false));
        let first = Action::Request {
            code: net::NET_ACTION_FLUSH_DNS,
            argument: String::new(),
            delay_ms: 50,
        };
        let second = Action::Request {
            code: net::NET_ACTION_RENEW_DHCP,
            argument: String::new(),
            delay_ms: 50,
        };
        tx.send(Command::Change(1, first.clone())).unwrap();
        tx.send(Command::Change(1, second.clone())).unwrap();
        let mut state = WorkerState::default();
        let step = state.drain_pending((&rx, &stopped), None, &mut |_| (true, 50));
        assert!(matches!(step, Step::Query));
        publish_snapshot(&mut state, &events, Snapshot::default());
        let mut drained = Vec::new();
        events.drain_into(&mut drained, 16);
        let completed: Vec<Action> = drained
            .into_iter()
            .filter_map(|update| match update {
                Update::Completed(1, action, true) => Some(action),
                _ => None,
            })
            .collect();
        assert_eq!(completed, vec![first, second]);
    }
}

pub fn icon(data: &Snapshot) -> u32 {
    let s = &data.status;
    let online = u32::from(s.has_internet);
    match s.kind {
        vnotch_core::network::NETWORK_KIND_ETHERNET => 1 + online,
        vnotch_core::network::NETWORK_KIND_WIFI => 3 + online * 3 + u32::from(s.signal_bars.min(2)),
        _ => 0,
    }
}

const ADDRESS_SETTLE_MS: u64 = 300;
const INTERFACE_SETTLE_MS: u64 = 200;
const MAX_COALESCE_MS: u64 = 1000;
const MAX_TRACKED_INTERFACES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NetworkEvent {
    Address,
    Connectivity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct InterfaceNotice {
    luid: u64,
    family: u16,
    notification: MIB_NOTIFICATION_TYPE,
    connected: bool,
    disable_default_routes: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NetworkSignal {
    Address,
    Interface(Option<InterfaceNotice>),
}

impl NetworkSignal {
    fn event(self) -> NetworkEvent {
        match self {
            Self::Address => NetworkEvent::Address,
            Self::Interface(_) => NetworkEvent::Connectivity,
        }
    }
}

fn luid_if_type(luid: u64) -> u32 {
    u32::try_from(luid >> 48).unwrap_or(0)
}

#[derive(Default)]
struct InterfaceTracker {
    states: HashMap<(u64, u16), (bool, bool)>,
}

impl InterfaceTracker {
    fn should_refresh(&mut self, signal: NetworkSignal) -> bool {
        let NetworkSignal::Interface(Some(notice)) = signal else {
            return true;
        };
        if notice.notification == MibInitialNotification
            || luid_if_type(notice.luid) == IF_TYPE_SOFTWARE_LOOPBACK
        {
            return false;
        }
        let key = (notice.luid, notice.family);
        let state = (notice.connected, notice.disable_default_routes);
        if notice.notification == MibDeleteInstance {
            self.states.remove(&key);
            return true;
        }
        if self.states.len() >= MAX_TRACKED_INTERFACES && !self.states.contains_key(&key) {
            self.states.clear();
        }
        let previous = self.states.insert(key, state);
        if notice.notification == MibAddInstance {
            return true;
        }
        // `MibParameterNotification` fires on RA/DAD/MTU tweaks; refresh on first
        // observation or when connectivity/default-route state actually changes.
        previous.is_none_or(|prev| prev != state)
    }
}

#[derive(Clone, Copy)]
struct KindDeadline {
    first: Instant,
    due: Instant,
}

#[derive(Default)]
struct NetworkRefresh {
    address: Option<KindDeadline>,
    connectivity: Option<KindDeadline>,
}

impl NetworkRefresh {
    fn schedule(&mut self, observed: Instant, event: NetworkEvent) {
        let (slot, delay) = match event {
            NetworkEvent::Address => (&mut self.address, ADDRESS_SETTLE_MS),
            NetworkEvent::Connectivity => (&mut self.connectivity, INTERFACE_SETTLE_MS),
        };
        let deadline = observed + Duration::from_millis(delay);
        *slot = Some(match *slot {
            Some(prev) => {
                let cap = prev.first + Duration::from_millis(MAX_COALESCE_MS);
                KindDeadline {
                    first: prev.first,
                    due: prev.due.max(deadline.min(cap)),
                }
            }
            None => KindDeadline {
                first: observed,
                due: deadline,
            },
        });
    }

    fn next(&self) -> Option<Instant> {
        self.address
            .into_iter()
            .chain(self.connectivity)
            .map(|d| d.due)
            .min()
    }

    fn queried(&mut self, started: Instant) {
        self.address = self.address.filter(|d| d.due > started);
        self.connectivity = self.connectivity.filter(|d| d.due > started);
    }
}

enum Command {
    NetworkChanged(Instant, NetworkSignal),
    Stop,
    Visibility { open: bool, revision: u64 },
    Change(u64, Action),
}

struct WatchContext {
    stopped: Arc<AtomicBool>,
    sender: Sender<Command>,
}

struct NetworkWatch {
    context: Arc<WatchContext>,
    handles: Vec<(&'static str, HANDLE)>,
}

impl NetworkWatch {
    fn record_handle(&mut self, name: &'static str, status: u32, handle: HANDLE) {
        if status == 0 && !handle.is_null() {
            self.handles.push((name, handle));
        } else {
            report(format_args!("Network {name} notifications: {status}"));
        }
    }

    fn subscribe(tx: Sender<Command>, stopped: Arc<AtomicBool>) -> Self {
        let mut watch = Self {
            context: Arc::new(WatchContext {
                stopped,
                sender: tx,
            }),
            handles: Vec::new(),
        };
        let context = Arc::as_ptr(&watch.context).cast::<c_void>();
        let (mut addresses, mut interfaces) = (std::ptr::null_mut(), std::ptr::null_mut());
        // SAFETY: `watch.context` stays at a stable heap address until all callbacks are
        // unregistered (or retained once on cancel failure). Only the worker thread cancels.
        let (addr_status, iface_status) = unsafe {
            (
                NotifyUnicastIpAddressChange(
                    AF_UNSPEC,
                    Some(address_changed),
                    context,
                    false,
                    &raw mut addresses,
                ),
                NotifyIpInterfaceChange(
                    AF_UNSPEC,
                    Some(interface_changed),
                    context,
                    false,
                    &raw mut interfaces,
                ),
            )
        };
        watch.record_handle("address", addr_status, addresses);
        watch.record_handle("interface", iface_status, interfaces);
        watch
    }
}

fn cancel_registrations<F>(
    handles: &mut Vec<(&'static str, HANDLE)>,
    context: &Arc<WatchContext>,
    mut cancel: F,
) where
    F: FnMut(HANDLE) -> u32,
{
    // Mark stopped before cancelling so in-flight or post-failure callbacks no-op immediately.
    context.stopped.store(true, Ordering::Release);
    let mut retain_context = false;
    for (name, handle) in handles.drain(..) {
        let status = cancel(handle);
        if status != 0 {
            retain_context = true;
            report(format_args!(
                "Cancel network {name} notifications failed: {status}"
            ));
        }
    }
    if retain_context {
        // Tradeoff: if Windows fails to unregister a callback, it can still dereference
        // `CallerContext` later. Leaking one `Arc<WatchContext>` per failed watch teardown
        // is strictly bounded (~48 B) and prevents UAF/double-free; `stopped` makes late calls no-op.
        std::mem::forget(Arc::clone(context));
    }
}

impl Drop for NetworkWatch {
    fn drop(&mut self) {
        cancel_registrations(&mut self.handles, &self.context, |handle| {
            // SAFETY: Each handle belongs to one live registration; called on the worker thread.
            unsafe { CancelMibChangeNotify2(handle) }
        });
    }
}

unsafe extern "system" fn address_changed(
    context: *const c_void,
    row: *const MIB_UNICASTIPADDRESS_ROW,
    notification_type: MIB_NOTIFICATION_TYPE,
) {
    if notification_type == MibInitialNotification {
        return;
    }
    if !row.is_null() {
        // SAFETY: IP Helper passes a live `MIB_UNICASTIPADDRESS_ROW` for the callback duration.
        let luid = unsafe { (*row).InterfaceLuid.Value };
        if luid_if_type(luid) == IF_TYPE_SOFTWARE_LOOPBACK {
            return;
        }
    }
    // SAFETY: `NetworkWatch` keeps `WatchContext` valid while this registration can fire.
    unsafe { enqueue_change(context, NetworkSignal::Address) };
}

unsafe extern "system" fn interface_changed(
    context: *const c_void,
    row: *const MIB_IPINTERFACE_ROW,
    notification_type: MIB_NOTIFICATION_TYPE,
) {
    if notification_type == MibInitialNotification {
        return;
    }
    let notice = (!row.is_null()).then(|| {
        // SAFETY: IP Helper passes a live `MIB_IPINTERFACE_ROW` for the callback duration.
        // Read C `BOOLEAN` fields as raw bytes so non-0/1 values cannot trigger Rust bool UB.
        unsafe {
            InterfaceNotice {
                luid: (*row).InterfaceLuid.Value,
                family: (*row).Family,
                notification: notification_type,
                connected: (&raw const (*row).Connected).cast::<u8>().read() != 0,
                disable_default_routes: (&raw const (*row).DisableDefaultRoutes)
                    .cast::<u8>()
                    .read()
                    != 0,
            }
        }
    });
    if notice.is_some_and(|n| luid_if_type(n.luid) == IF_TYPE_SOFTWARE_LOOPBACK) {
        return;
    }
    // SAFETY: `NetworkWatch` keeps `WatchContext` valid while this registration can fire.
    unsafe { enqueue_change(context, NetworkSignal::Interface(notice)) };
}

unsafe fn enqueue_change(context: *const c_void, signal: NetworkSignal) {
    if context.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(|| {
        // SAFETY: `NetworkWatch` owns `WatchContext` until cancellation completes or retains it.
        let watch = unsafe { &*context.cast::<WatchContext>() };
        if watch.stopped.load(Ordering::Acquire) {
            return;
        }
        // A disconnected receiver means the worker is shutting down.
        let _ = watch
            .sender
            .send(Command::NetworkChanged(Instant::now(), signal));
    });
}

pub enum Update {
    Status(u64, Box<Snapshot>),
    Completed(u64, Action, bool),
}

pub struct Worker {
    revision: u64,
    tx: Sender<Command>,
    events: Arc<EventQueue<Update>>,
    stopped: Arc<AtomicBool>,
}

fn send<T>(queue: &EventQueue<T>, value: T) {
    if let Err(e) = queue.push(value) {
        report(format_args!("Network wake: {e}"));
    }
}

fn change(action: &Action) -> (bool, u64) {
    let (result, delay) = match action {
        Action::Request {
            code,
            argument,
            delay_ms,
        } => (net::execute_network_action(*code, argument), *delay_ms),
        Action::Airplane(on) => {
            let result = airplane_mode(if *on { 2 } else { 1 });
            if result.is_ok_and(|enabled| enabled == *on) {
                return (true, 450);
            }
            (
                net::execute_network_action(
                    net::NET_ACTION_OPEN_TARGET,
                    "ms-settings:network-airplanemode",
                ),
                450,
            )
        }
        _ => return (false, 0),
    };
    let success = result.is_ok_and(|s| !matches!(s.as_str(), "failed" | "cancelled" | "noop"));
    if !success {
        report(format_args!("Network change failed or cancelled"));
    }
    (success, delay)
}

fn snapshot(open: bool) -> Snapshot {
    let airplane = if open {
        match airplane_mode(0) {
            Ok(value) => Some(value),
            Err(error) => {
                report(format_args!("Airplane status: {error}"));
                None
            }
        }
    } else {
        None
    };
    Snapshot {
        status: net::query_network_status(open),
        airplane,
    }
}

struct Refresh {
    at: Instant,
    completion: Option<Update>,
}

fn refresh_interval(
    events: &EventQueue<Update>,
    deadlines: &mut Vec<Refresh>,
    started: Instant,
    open: bool,
) -> Duration {
    deadlines.retain_mut(|refresh| {
        if refresh.at > started {
            return true;
        }
        if let Some(update) = refresh.completion.take() {
            send(events, update);
        }
        false
    });
    deadlines
        .iter()
        .map(|refresh| refresh.at)
        .min()
        .map_or_else(
            || Duration::from_secs(if open { 4 } else { 15 }),
            |due| due.saturating_duration_since(started),
        )
}

#[derive(Default)]
struct WorkerState {
    open: bool,
    revision: u64,
    previous: Option<Snapshot>,
    completed: Vec<Update>,
    deadlines: Vec<Refresh>,
    refresh: NetworkRefresh,
    tracker: InterfaceTracker,
}

enum Step {
    Query,
    Wait,
    Stop,
}

impl WorkerState {
    fn apply_command(
        &mut self,
        cmd: Command,
        changes: &mut Vec<(u64, Action)>,
        need_query: &mut bool,
    ) -> bool {
        match cmd {
            Command::Stop => return false,
            Command::NetworkChanged(observed, signal) => {
                if self.tracker.should_refresh(signal) {
                    self.refresh.schedule(observed, signal.event());
                }
            }
            Command::Visibility { open, revision } => {
                self.open = open;
                self.revision = revision;
                self.previous = None;
                *need_query = true;
            }
            Command::Change(owner, action) => {
                changes.push((owner, action));
                *need_query = true;
            }
        }
        true
    }

    fn record_change<C>(&mut self, owner: u64, action: Action, exec_change: &mut C)
    where
        C: FnMut(&Action) -> (bool, u64),
    {
        let (success, delay) = exec_change(&action);
        // Refresh once immediately and once after Windows has settled.
        // A new visibility change or command can interrupt the delay.
        let at = Instant::now() + Duration::from_millis(delay);
        let airplane = matches!(action, Action::Airplane(_));
        let mut completion = Some(Update::Completed(owner, action, success));
        // ToggleAirplaneModeAsync keeps its row disabled for the full 450 ms.
        if !airplane && let Some(done) = completion.take() {
            self.completed.push(done);
        }
        self.deadlines.push(Refresh { at, completion });
    }

    fn drain_pending<C>(
        &mut self,
        (rx, stopped): (&Receiver<Command>, &AtomicBool),
        first: Option<Command>,
        exec_change: &mut C,
    ) -> Step
    where
        C: FnMut(&Action) -> (bool, u64),
    {
        let mut changes = Vec::new();
        let mut need_query = false;
        if let Some(cmd) = first
            && !self.apply_command(cmd, &mut changes, &mut need_query)
        {
            return Step::Stop;
        }
        loop {
            match rx.try_recv() {
                Ok(cmd) => {
                    if !self.apply_command(cmd, &mut changes, &mut need_query) {
                        return Step::Stop;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Step::Stop,
            }
        }
        for (owner, action) in changes {
            if stopped.load(Ordering::Acquire) {
                return Step::Stop;
            }
            self.record_change(owner, action, exec_change);
        }
        if stopped.load(Ordering::Acquire) {
            Step::Stop
        } else if need_query {
            Step::Query
        } else {
            Step::Wait
        }
    }

    fn wait_for_next<C>(
        &mut self,
        channel: (&Receiver<Command>, &AtomicBool),
        poll_at: Instant,
        exec_change: &mut C,
    ) -> bool
    where
        C: FnMut(&Action) -> (bool, u64),
    {
        let (rx, stopped) = channel;
        loop {
            if stopped.load(Ordering::Acquire) {
                return false;
            }
            let due = self.refresh.next().map_or(poll_at, |at| at.min(poll_at));
            let wait = due.saturating_duration_since(Instant::now());
            let first = match rx.recv_timeout(wait) {
                Ok(cmd) => Some(cmd),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return false,
            };
            match self.drain_pending(channel, first, exec_change) {
                Step::Stop => return false,
                Step::Query => return true,
                Step::Wait => {
                    let next_due = self.refresh.next().map_or(poll_at, |at| at.min(poll_at));
                    if Instant::now() >= next_due {
                        return true;
                    }
                }
            }
        }
    }
}

fn publish_snapshot(state: &mut WorkerState, events: &EventQueue<Update>, mut data: Snapshot) {
    if !state.open
        && let Some(cached) = &state.previous
    {
        let mut full = Snapshot::clone(cached);
        full.update_header(data);
        data = full;
    }
    if state.previous.as_ref() != Some(&data) || !state.completed.is_empty() {
        send(
            events,
            Update::Status(state.revision, Box::new(data.clone())),
        );
        state.previous = Some(data);
    }
    for update in state.completed.drain(..) {
        send(events, update);
    }
}

fn run_with<Q, C>(
    channel: (&Receiver<Command>, &AtomicBool),
    events: &EventQueue<Update>,
    mut query_snapshot: Q,
    mut exec_change: C,
) where
    Q: FnMut(bool) -> Snapshot,
    C: FnMut(&Action) -> (bool, u64),
{
    let mut state = WorkerState::default();
    let stopped = channel.1;
    while !stopped.load(Ordering::Acquire) {
        let started = Instant::now();
        state.refresh.queried(started);
        let data = query_snapshot(state.open || state.previous.is_none() && state.revision == 0);
        if stopped.load(Ordering::Acquire) {
            break;
        }
        publish_snapshot(&mut state, events, data);
        let interval = refresh_interval(events, &mut state.deadlines, started, state.open);
        let interval = if state.deadlines.is_empty() {
            interval
        } else {
            interval.saturating_sub(started.elapsed())
        };
        let poll_at = Instant::now() + interval;
        if !state.wait_for_next(channel, poll_at, &mut exec_change) {
            break;
        }
    }
}

fn run(channel: (&Receiver<Command>, &AtomicBool), events: &EventQueue<Update>) {
    run_with(channel, events, snapshot, change);
}

impl Worker {
    pub fn start(hwnd: isize) -> std::io::Result<Self> {
        let events = Arc::new(EventQueue::new(16, hwnd, WM_VNOTCH_WAKE));
        let output = Arc::clone(&events);
        let stopped = Arc::new(AtomicBool::new(false));
        let worker_stopped = Arc::clone(&stopped);
        let (tx, rx) = unbounded();
        let callbacks = tx.clone();
        std::thread::Builder::new()
            .name("preview-network".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                let _watch = NetworkWatch::subscribe(callbacks, Arc::clone(&worker_stopped));
                run((&rx, &worker_stopped), &output);
            })?;
        Ok(Self {
            tx,
            events,
            stopped,
            revision: 0,
        })
    }

    pub fn visible(&mut self, open: bool) {
        let revision = self.revision.wrapping_add(1);
        if self
            .tx
            .send(Command::Visibility { open, revision })
            .is_err()
        {
            report(format_args!("Network status worker stopped"));
        } else {
            self.revision = revision;
        }
    }

    pub fn submit(&self, action: Action) -> bool {
        self.tx.send(Command::Change(self.revision, action)).is_ok()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn drain(&self) -> Vec<Update> {
        let mut updates = Vec::new();
        self.events.drain_into(&mut updates, usize::MAX);
        // A header-only query can finish while a new menu is opening.
        // Acknowledgements, unlike snapshots, belong to the submitted action.
        updates.retain(
            |update| !matches!(update, Update::Status(revision, _) if *revision != self.revision),
        );
        updates
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        self.events.set_target_hwnd(0);
        // The IP Helper subscriptions also hold a sender until the worker exits.
        let _ = self.tx.send(Command::Stop);
    }
}

fn lookup(action: &Action, local: bool) -> Option<(u32, &'static str)> {
    match action {
        Action::Latency(limit) => Some((
            net::NET_ACTION_PING_TEST,
            if *limit || local { "local_only" } else { "" },
        )),
        Action::PublicIp if !local => Some((net::NET_ACTION_FETCH_PUBLIC_IP, "")),
        _ => None,
    }
}

pub struct Reply {
    pub action: Action,
    pub copy: bool,
    pub value: Option<String>,
}

pub struct Lookup(Arc<EventQueue<Reply>>);

impl Lookup {
    pub fn new(hwnd: isize) -> Self {
        Self(Arc::new(EventQueue::new(4, hwnd, WM_VNOTCH_WAKE)))
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "The local-only preference and the explicit copy gesture are independent"
    )]
    pub fn start(&self, action: Action, local: bool, copy: bool) -> std::io::Result<()> {
        let Some((code, arg)) = lookup(&action, local) else {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        };
        let output = Arc::clone(&self.0);
        std::thread::Builder::new()
            .name("preview-network-lookup".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                let value = match net::execute_network_action(code, arg) {
                    Ok(s) if !s.trim().is_empty() && s != "timeout" => Some(s),
                    Ok(_) => None,
                    Err(_) => {
                        report(format_args!("Network lookup failed"));
                        None
                    }
                };
                send(
                    &output,
                    Reply {
                        action,
                        copy,
                        value,
                    },
                );
            })?;
        Ok(())
    }

    pub fn drain(&self) -> Vec<Reply> {
        let mut results = Vec::new();
        self.0.drain_into(&mut results, usize::MAX);
        results
    }
}

impl Drop for Lookup {
    fn drop(&mut self) {
        self.0.set_target_hwnd(0);
    }
}
