//! DDC/CI can block independently of Windows appearance settings. Serialize each
//! stream across reopens and post replies only to the originating menu.
use crate::display::Edit;
use crate::media::report;
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use std::sync::Arc;
use std::time::Duration;
use vnotch_core::display::NightLightOptions;
use vnotch_rust::events::{EventQueue, WM_VNOTCH_WAKE};
use vnotch_rust::sys::m05::{display_brightness as monitor, display_settings as appearance};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_changes_collapse_without_swallowing_the_next_session() {
        let (tx, rx) = unbounded();
        for (id, value) in [(1, 10), (1, 42), (1, 70), (2, 25)] {
            tx.send((id, Command::Brightness(value))).unwrap();
        }
        drop(tx);
        let mut events = Vec::new();
        run(&rx, |id, command| {
            if let Command::Brightness(percent) = command {
                events.push((id, percent));
            }
        });
        assert_eq!(events, [(1, 70), (2, 25)]);
    }

    #[test]
    fn closing_options_cancels_queued_strength() {
        let mut menu = crate::display::Menu::sample("Custom");
        let edit = menu.patch(crate::display::Action::Strength).unwrap();
        let (tx, rx) = unbounded();
        tx.send((1, Command::Options(edit))).unwrap();
        tx.send((1, Command::Closed)).unwrap();
        drop(tx);
        run(&rx, |_, _| panic!("detached view wrote night strength"));
    }

    #[test]
    fn reopening_cancels_a_debounced_write_before_reading_the_new_monitor() {
        let (tx, rx) = unbounded();
        tx.send((1, Command::Brightness(42))).unwrap();
        tx.send((2, Command::Read)).unwrap();
        drop(tx);
        let mut seen = Vec::new();
        run(&rx, |id, _| seen.push(id));
        assert_eq!(seen, [2]);
    }

    #[test]
    fn old_results_are_ignored_after_reopening() {
        let (tx, _rx) = unbounded();
        let mut worker = Worker {
            monitor: tx.clone(),
            appearance: tx,
            revision: 0,
            events: Arc::new(EventQueue::new(16, 0, WM_VNOTCH_WAKE)),
        };
        worker.open();
        let old = worker.revision;
        worker.open();
        worker
            .events
            .push((old, Reply::Brightness(Some(10))))
            .unwrap();
        worker
            .events
            .push((worker.revision, Reply::Brightness(Some(75))))
            .unwrap();
        assert!(matches!(
            worker.drain().as_slice(),
            [Reply::Brightness(Some(75))]
        ));
    }

    #[test]
    fn a_timed_out_monitor_read_cannot_supply_a_target_for_the_next_session() {
        let (release, wait) = bounded(1);
        let mut outstanding = None;
        let result = read_monitor(&mut outstanding, Duration::ZERO, move || {
            wait.recv().unwrap();
            None
        });
        assert!(result.is_none());
        assert!(
            read_monitor(&mut outstanding, Duration::ZERO, || panic!(
                "overlapping DDC query"
            ))
            .is_none()
        );
        let mut reopened = None;
        assert!(read_monitor(&mut reopened, Duration::ZERO, || panic!("reopened")).is_none());
        assert!(reopened.is_none());
        release.send(()).unwrap();
        outstanding.take().unwrap().join().unwrap();
    }

    #[test]
    fn strength_patch_debounces_while_schedule_flushes_immediately() {
        let mut menu = crate::display::Menu::sample("Custom");
        let strength = Command::Options(menu.patch(crate::display::Action::Strength).unwrap());
        let schedule = Command::Options(menu.patch(crate::display::Action::Schedule).unwrap());
        assert_eq!(strength.debounce(), Some(Duration::from_millis(140)));
        assert_eq!(schedule.debounce(), None);
        assert_eq!(
            Command::Brightness(50).debounce(),
            Some(Duration::from_millis(100))
        );
        assert_eq!(Command::Night.debounce(), None);
    }
}

pub enum Command {
    Read,
    Closed,
    Brightness(u8),
    Theme(bool),
    Night,
    Options(Edit),
}

impl Command {
    fn debounce(&self) -> Option<Duration> {
        match self {
            Self::Brightness(_) => Some(Duration::from_millis(100)),
            Self::Options(edit) if edit.patch.strength.is_some() => {
                Some(Duration::from_millis(140))
            }
            _ => None,
        }
    }
}

pub enum Reply {
    Brightness(Option<u8>),
    MonitorWrite(u8, bool),
    Appearance(Option<bool>, Option<NightLightOptions>),
    Theme(Option<bool>),
    Night(Option<bool>),
    SaveFailed(Edit, Option<NightLightOptions>),
}

type Request = (u64, Command);
type Events = EventQueue<(u64, Reply)>;

pub struct Worker {
    revision: u64,
    monitor: Sender<Request>,
    appearance: Sender<Request>,
    events: Arc<Events>,
}

fn run(rx: &Receiver<Request>, mut execute: impl FnMut(u64, Command)) {
    let mut next = None;
    while let Some((id, mut command)) = next.take().or_else(|| rx.recv().ok()) {
        let mut superseded = false;
        if let Some(wait) = command.debounce() {
            while let Ok((incoming, edit)) = rx.recv_timeout(wait) {
                if id != incoming || edit.debounce() != Some(wait) {
                    superseded = matches!(edit, Command::Read | Command::Closed)
                        || matches!(command, Command::Options(_)) && matches!(edit, Command::Night);
                    next = Some((incoming, edit));
                    break;
                }
                command = edit;
            }
        }
        if !superseded && !matches!(command, Command::Closed) {
            execute(id, command);
        }
    }
}

fn reply(events: &Events, id: u64, data: Reply) {
    if let Err(error) = events.push((id, data)) {
        report(format_args!("Display wake: {error}"));
    }
}

fn read<T, E: std::fmt::Display>(result: Result<T, E>) -> Option<T> {
    result
        .map_err(|e| report(format_args!("Display settings: {e}")))
        .ok()
}

fn change(command: Command) -> Option<Reply> {
    Some(match command {
        Command::Read => Reply::Appearance(
            read(appearance::theme(0)),
            read(appearance::night_light_options()),
        ),
        Command::Theme(light) => Reply::Theme(read(appearance::theme(if light { 2 } else { 1 }))),
        Command::Night => {
            let result = read(appearance::night_light(1)).and_then(|_| {
                std::thread::sleep(Duration::from_millis(500));
                read(appearance::night_light(0))
            });
            Reply::Night(result)
        }
        Command::Options(edit) => {
            if read(appearance::set_night_light_options(&edit.patch)).is_some() {
                return None;
            }
            Reply::SaveFailed(edit, read(appearance::night_light_options()))
        }
        Command::Brightness(_) | Command::Closed => return None,
    })
}

static DDC_CALL: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

// A DDC/CI driver call cannot be interrupted. Give each read a private reply
// channel and keep at most one outstanding query if the driver stops responding.
fn read_monitor(
    outstanding: &mut Option<std::thread::JoinHandle<()>>,
    timeout: Duration,
    query: impl FnOnce() -> Option<monitor::BrightnessTarget> + Send + 'static,
) -> Option<monitor::BrightnessTarget> {
    if outstanding.as_ref().is_some_and(|task| !task.is_finished()) {
        return None;
    }
    let permit = DDC_CALL.try_acquire().ok()?;
    let (tx, rx) = bounded(1);
    let task = read(
        std::thread::Builder::new()
            .name("preview-monitor-query".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                // The receiver is dropped when the timeout expires.
                let result = query();
                drop(permit);
                let _ = tx.send(result);
            }),
    )?;
    match rx.recv_timeout(timeout) {
        Ok(target) => {
            *outstanding = None;
            target
        }
        Err(error) => {
            report(format_args!("Display brightness query: {error}"));
            *outstanding = Some(task);
            None
        }
    }
}

fn brightness_loop(hwnd: isize, rx: &Receiver<Request>, output: &Events) {
    let mut target = None;
    let mut outstanding = None;
    run(rx, |id, command| match command {
        Command::Read => {
            target = read_monitor(&mut outstanding, Duration::from_secs(4), move || {
                monitor::query(hwnd)
            })
            .map(|device| (id, device));
            reply(
                output,
                id,
                Reply::Brightness(target.as_ref().map(|(_, t)| t.percent)),
            );
        }
        Command::Brightness(percent) => {
            if let Some((owner, device)) = &target
                && *owner == id
            {
                let applied = DDC_CALL
                    .try_acquire()
                    .is_ok_and(|_permit| read(monitor::set(device, u32::from(percent))).is_some());
                reply(output, id, Reply::MonitorWrite(percent, applied));
            }
        }
        _ => {}
    });
}

impl Worker {
    pub fn start(hwnd: isize) -> std::io::Result<Self> {
        let events = Arc::new(EventQueue::new(64, hwnd, WM_VNOTCH_WAKE));
        let (monitor, rx) = unbounded();
        let output = Arc::clone(&events);
        std::thread::Builder::new()
            .name("preview-brightness".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                brightness_loop(hwnd, &rx, &output);
            })?;
        let (appearance, rx) = unbounded();
        let output = Arc::clone(&events);
        std::thread::Builder::new()
            .name("preview-appearance".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                run(&rx, |id, command| {
                    if let Some(data) = change(command) {
                        reply(&output, id, data);
                    }
                });
            })?;
        Ok(Self {
            revision: 0,
            monitor,
            appearance,
            events,
        })
    }

    pub fn open(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        if self.monitor.send((self.revision, Command::Read)).is_err() {
            report(format_args!("Brightness worker stopped"));
        }
        if self.submit(Command::Read).is_err() {
            reply(&self.events, self.revision, Reply::Appearance(None, None));
        }
    }

    pub fn close(&self) {
        // WPF cancels debounced night options when their view is detached.
        if self.submit(Command::Closed).is_err() {
            report(format_args!("Display appearance worker stopped"));
        }
    }

    pub fn submit(&self, command: Command) -> Result<(), Command> {
        let tx = if matches!(command, Command::Brightness(_)) {
            &self.monitor
        } else {
            &self.appearance
        };
        tx.send((self.revision, command)).map_err(|err| err.0.1)
    }

    pub fn drain(&self) -> Vec<Reply> {
        let mut results = Vec::new();
        self.events.drain_into(&mut results, usize::MAX);
        results
            .into_iter()
            .filter_map(|(id, data)| (id == self.revision).then_some(data))
            .collect()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.events.set_target_hwnd(0);
    }
}
