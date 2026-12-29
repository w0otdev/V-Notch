//! `ClipboardHistoryController` policy and debounce, independent of the window thread.
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded};
use vnotch_core::clipboard::ClipboardCapture;
use vnotch_core::settings::NotchSettings;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_original_format_before_considering_incidental_text() {
        let mut policy = Policy::from(&NotchSettings::default());
        let screenshot = [r"C:\Temp\{abc}.PNG".to_owned()];
        let clip = [r"C:\ScreenClip\temp.png".to_owned()];
        let files = [r"C:\Docs\report.pdf".to_owned()];
        assert_eq!(policy.choose(&files, true), Some(Kind::Files));
        assert_eq!(policy.choose(&clip, true), Some(Kind::Image));
        assert_eq!(policy.choose(&screenshot, false), Some(Kind::Files));
        assert_eq!(policy.choose(&screenshot, true), Some(Kind::Image));
        assert_eq!(
            policy.choose(&[clip[0].clone(), files[0].clone()], true),
            Some(Kind::Files)
        );
        policy.files = false;
        assert_eq!(policy.choose(&files, true), None);
        assert_eq!(policy.choose(&clip, true), Some(Kind::Image));
        policy.images = false;
        assert_eq!(policy.choose(&[], true), None);
        assert_eq!(policy.choose(&screenshot, true), None);
        assert_eq!(policy.choose(&[], false), Some(Kind::Text));
        policy.text = false;
        assert_eq!(policy.choose(&[], false), None);
        assert!(!policy.enabled());
    }

    #[test]
    fn changing_a_committed_filter_revokes_pending_and_queued_copies() {
        let mut data = NotchSettings::default();
        let mut monitor = Monitor::default();
        monitor.configure(&data);
        assert!(monitor.notice(0, false).is_none());
        assert!(monitor.notice(2, true).is_none());
        let notice = monitor.notice(3, false).unwrap();
        assert!(monitor.notice(3, false).is_none());
        assert_eq!(
            notice.policy.upgrade().unwrap().delay,
            Duration::from_millis(250)
        );
        data.clipboard_auto_delete_sensitive = true;
        monitor.configure(&data);
        assert!(notice.valid());
        data.clipboard_capture_text = false;
        monitor.configure(&data);
        assert!(!notice.valid());
        data.clipboard_capture_delay = -1;
        monitor.configure(&data);
        assert_eq!(monitor.policy.delay, Duration::from_millis(100));
        data.clipboard_capture_delay = 4000;
        monitor.configure(&data);
        assert_eq!(monitor.policy.delay, Duration::from_millis(2000));
    }

    #[test]
    fn disabling_capture_during_another_read_invalidates_already_queued_results() {
        let mut monitor = Monitor::default();
        let mut data = NotchSettings::default();
        monitor.configure(&data);
        let queued = monitor.notice(1, false).unwrap();
        let mut latest = monitor.notice(2, false).unwrap();
        latest.due = Instant::now();
        let (_tx, rx) = bounded(1);
        let result = read_latest(latest, &rx, |_, _| {
            data.clipboard_capture_text = false;
            monitor.configure(&data);
            assert!(!queued.valid());
            Ok(Attempt::Read(Box::default()))
        });
        assert!(result.is_none());
    }

    #[test]
    fn bursts_coalesce_and_busy_retries_stop_after_ten() {
        let mut monitor = Monitor::default();
        monitor.configure(&NotchSettings::default());
        let (tx, rx) = bounded(2);
        let first = monitor.notice(41, false).unwrap();
        tx.send(monitor.notice(42, false).unwrap()).unwrap();
        let mut attempts = Vec::new();
        let result = read_latest(first, &rx, |sequence, _| {
            attempts.push(sequence);
            if attempts.len() < 2 {
                Ok(Attempt::Busy)
            } else {
                Ok(Attempt::Read(Box::new(ClipboardCapture::default())))
            }
        });
        assert!(result.is_some());
        assert_eq!(attempts, [42, 42]);
        assert_eq!(retry_delay(0), Some(Duration::from_millis(30)));
        assert_eq!(retry_delay(2), Some(Duration::from_millis(120)));
        assert_eq!(retry_delay(9), Some(Duration::from_millis(240)));
        assert_eq!(retry_delay(10), None);
    }

    #[test]
    fn observe_deduplicates_sequences_and_skips_own_copies_even_when_capture_disabled() {
        let mut monitor = Monitor::default();
        let mut data = NotchSettings::default();
        monitor.configure(&data);

        assert!(!monitor.observe(0, false).0);
        assert!(!monitor.observe(10, true).0);
        assert!(!monitor.observe(10, false).0);

        let (changed, notice) = monitor.observe(11, false);
        assert!(changed);
        assert!(notice.is_some());
        let (dup_changed, dup_notice) = monitor.observe(11, false);
        assert!(!dup_changed);
        assert!(dup_notice.is_none());

        data.clipboard_capture_text = false;
        data.clipboard_capture_images = false;
        data.clipboard_capture_files = false;
        monitor.configure(&data);

        let (changed, notice) = monitor.observe(12, false);
        assert!(changed);
        assert!(notice.is_none());
        assert!(!monitor.observe(12, false).0);
        assert!(!monitor.observe(13, true).0);
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Image,
    Files,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Policy {
    pub text: bool,
    pub images: bool,
    pub files: bool,
    delay: Duration,
}

impl From<&NotchSettings> for Policy {
    fn from(data: &NotchSettings) -> Self {
        Self {
            text: data.clipboard_capture_text,
            images: data.clipboard_capture_images,
            files: data.clipboard_capture_files,
            delay: Duration::from_millis(
                data.clipboard_capture_delay
                    .clamp(100, 2000)
                    .unsigned_abs()
                    .into(),
            ),
        }
    }
}

impl Policy {
    pub fn enabled(&self) -> bool {
        self.text || self.images || self.files
    }

    pub fn choose(&self, paths: &[String], has_image: bool) -> Option<Kind> {
        let screenshot = matches!(paths, [path] if temporary_screenshot(path));
        if has_image && (paths.is_empty() || screenshot) {
            self.images.then_some(Kind::Image)
        } else if !paths.is_empty() {
            self.files.then_some(Kind::Files)
        } else {
            self.text.then_some(Kind::Text)
        }
    }
}

fn temporary_screenshot(path: &str) -> bool {
    let (dir, name) = path.rsplit_once(['/', '\\']).unwrap_or(("", path));
    let dir = dir.to_ascii_lowercase();
    (name.starts_with('{') && name.to_ascii_lowercase().ends_with("}.png"))
        || dir.contains("screenclip")
        || dir.contains("screenshots")
}

#[derive(Default)]
pub struct Monitor {
    policy: Arc<Policy>,
    last: u32,
}

impl Monitor {
    pub fn configure(&mut self, data: &NotchSettings) {
        let next = Policy::from(data);
        if *self.policy != next {
            self.policy = Arc::new(next);
        }
    }

    pub fn enabled(&self) -> bool {
        self.policy.enabled()
    }

    pub fn observe(&mut self, sequence: u32, own: bool) -> (bool, Option<Notice>) {
        if sequence == 0 || sequence == self.last {
            return (false, None);
        }
        self.last = sequence;
        if own {
            return (false, None);
        }
        let notice = self.enabled().then(|| Notice {
            sequence,
            due: Instant::now() + self.policy.delay,
            policy: Arc::downgrade(&self.policy),
        });
        (true, notice)
    }

    #[cfg(test)]
    pub(crate) fn notice(&mut self, sequence: u32, own: bool) -> Option<Notice> {
        self.observe(sequence, own).1
    }
}

pub struct Notice {
    sequence: u32,
    due: Instant,
    policy: Weak<Policy>,
}

impl Notice {
    pub fn valid(&self) -> bool {
        self.policy.strong_count() != 0
    }
}

pub enum Attempt {
    Busy,
    Ignore,
    Read(Box<ClipboardCapture>),
}

pub struct Captured {
    pub notice: Notice,
    pub clip: Box<ClipboardCapture>,
}

fn retry_delay(retry: u32) -> Option<Duration> {
    (retry < 10).then(|| Duration::from_millis(30 << retry.min(3)))
}

fn read_latest(
    mut notice: Notice,
    updates: &Receiver<Notice>,
    mut read: impl FnMut(u32, &Policy) -> crate::Result<Attempt>,
) -> Option<Captured> {
    let mut retries = 0;
    loop {
        match updates.recv_deadline(notice.due) {
            Ok(newer) => {
                notice = newer;
                retries = 0;
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return None,
            Err(RecvTimeoutError::Timeout) => {}
        }
        // The monitor is the sole long-lived owner. Don't keep older snapshots
        // valid during a blocking read if Apply replaces the capture filters.
        let policy = *notice.policy.upgrade()?;
        let result = read(notice.sequence, &policy);
        if !notice.valid() {
            return None;
        }
        match result {
            Ok(Attempt::Read(clip)) => return Some(Captured { notice, clip }),
            Ok(Attempt::Ignore) => return None,
            Ok(Attempt::Busy) => {
                notice.due = Instant::now() + retry_delay(retries)?;
                retries += 1;
            }
            Err(error) => {
                crate::media::report(format_args!("Reading clipboard snapshot: {error}"));
                return None;
            }
        }
    }
}

pub struct Reader {
    incoming: Sender<Notice>,
    queued: Receiver<Notice>,
}

impl Reader {
    pub fn start(output: Sender<Captured>) -> std::io::Result<Self> {
        let (incoming, queued) = bounded(1);
        let updates = queued.clone();
        std::thread::Builder::new()
            .name("MainView.ClipboardReader".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                while let Ok(notice) = updates.recv() {
                    if let Some(snapshot) =
                        read_latest(notice, &updates, crate::window::read_snapshot)
                        && output.try_send(snapshot).is_err()
                    {
                        crate::media::report(format_args!("Clipboard capture queue unavailable"));
                    }
                }
            })?;
        Ok(Self { incoming, queued })
    }

    pub fn update(&self, notice: Notice) {
        // Only the UI thread produces notices. A newer sequence replaces a pending read.
        let _ = self.queued.try_recv();
        if self.incoming.try_send(notice).is_err() {
            crate::media::report(format_args!("Clipboard reader unavailable"));
        }
    }
}
