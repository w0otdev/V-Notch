//! `SettingsUpdatePresenter`. A private `UpdaterHost` owns the job queue and
//! retains its installer lock through the handoff to application shutdown.
use crate::Result;
use crate::setup_backend::utility;
use serde_json::json;
use std::path::Path;
use std::time::{Duration, Instant};
use vnotch_core::i18n::LocaleService;
use vnotch_core::updater::{
    ReleaseInfo, UpdateSecurityPolicy, compare_versions, is_approved_update,
};
use vnotch_rust::sys::app_file_cleanup::CleanupLease;
use vnotch_rust::sys::m03::updater::{
    DownloadVerifyRequest, UpdateCheckRequest, UpdaterEvent, UpdaterHost, UpdaterHostConfig,
};

#[path = "update_view.rs"]
mod view;
pub use view::ProgressView;

const KEY: &str = include_str!("../../../../Security/update-public-key.pem");

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Status {
    Idle,
    Checking,
    Latest,
    Unavailable,
    Available,
    Preparing,
    Downloading(Option<f64>),
    Started,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    None,
    Detected,
    CloseProgress,
    CloseProgressAndWarn,
    RequestShutdown,
}

fn verification(release: &ReleaseInfo, current: &str, path: &str) -> Result<DownloadVerifyRequest> {
    if !is_approved_update(release) || compare_versions(&release.version, current) <= 0 {
        return Err("Update does not reference an approved newer release".into());
    }
    Ok(DownloadVerifyRequest {
        download_url: release.download_url.clone(),
        manifest_url: release.manifest_url.clone(),
        manifest_signature_url: release.manifest_signature_url.clone(),
        public_key_pem: KEY.to_owned(),
        expected_version: release.version.clone(),
        expected_installer: release.installer_name.clone(),
        current_version: current.to_owned(),
        destination_path: path.to_owned(),
        security_policy: UpdateSecurityPolicy::default(),
        expected_sha256: None,
    })
}

#[allow(
    clippy::cast_precision_loss,
    reason = "installer length is capped at 500 MiB"
)]
fn progress(bytes: u64, total: Option<u64>) -> Status {
    Status::Downloading(
        total
            .filter(|&n| n > 0)
            .map(|n| 100.0 * bytes.min(n) as f64 / n as f64),
    )
}

struct Stage {
    directory: String,
    path: String,
    lease: Option<CleanupLease>,
    started: bool,
}

impl Stage {
    fn new(name: &str) -> Result<Self> {
        let value = utility(&json!({"operation":"staging","name":name}))?;
        let directory = value["directory"]
            .as_str()
            .ok_or("missing staging directory")?;
        Ok(Self {
            directory: directory.to_owned(),
            path: value["path"]
                .as_str()
                .ok_or("missing installer path")?
                .to_owned(),
            lease: Some(CleanupLease::acquire(Path::new(directory))?),
            started: false,
        })
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if !self.started && self.lease.is_some() {
            // Only remove the exact staged file and an empty directory. The
            // worker owns partial downloads until it observes cancellation.
            for (path, directory) in [(&self.path, false), (&self.directory, true)] {
                if let Err(error) =
                    vnotch_rust::sys::setup_fs::delete_entry_by_handle(Path::new(path), directory)
                {
                    crate::media::report(format_args!(
                        "Could not remove staged update entry: {error}"
                    ));
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub online: bool,
    pub prerelease: bool,
}

pub struct Presenter {
    host: UpdaterHost,
    channel: bool,
    online: bool,
    status: Status,
    release: Option<ReleaseInfo>,
    active: Option<(u64, Instant)>,
    stage: Option<Stage>,
}

impl Presenter {
    pub fn new(
        current: &str,
        cache_path: Option<String>,
        Policy { online, prerelease }: Policy,
    ) -> Result<Self> {
        Ok(Self {
            host: UpdaterHost::with_config(UpdaterHostConfig {
                current_version: current.to_owned(),
                public_key_pem: Some(KEY.to_owned()),
                cache_path,
                ..UpdaterHostConfig::default()
            })?,
            channel: prerelease,
            online,
            status: Status::Idle,
            release: None,
            active: None,
            stage: None,
        })
    }

    pub fn status(&self) -> Status {
        self.status
    }
    pub fn current_version(&self) -> &str {
        self.host.current_version()
    }
    pub fn detected(&self) -> Option<&ReleaseInfo> {
        self.release.as_ref()
    }
    pub fn can_check(&self) -> bool {
        self.online && self.active.is_none() && self.status != Status::Started
    }
    pub fn can_download(&self) -> bool {
        self.can_check() && self.status == Status::Available
    }

    pub fn label(&self, loc: &LocaleService) -> String {
        if !self.online {
            return loc.get("update.localOnly");
        }
        self.status
            .label(loc, self.detected().map_or("", |r| &r.version))
    }
}

impl Status {
    pub fn busy(self) -> bool {
        matches!(
            self,
            Self::Checking | Self::Preparing | Self::Downloading(_) | Self::Started
        )
    }

    pub fn label(self, loc: &LocaleService, version: &str) -> String {
        loc.get(match self {
            Status::Idle => "settings.checkUpdatesStatus",
            Status::Checking => "settings.checkingUpdates",
            Status::Latest => "settings.upToDate",
            Status::Unavailable => "update.releaseUnavailable",
            Status::Available => {
                return loc.get("settings.updateAvailable").replace("{0}", version);
            }
            Status::Preparing => "update.preparing",
            Status::Downloading(None) => "update.downloading",
            Status::Downloading(Some(value)) => {
                return loc
                    .get("update.downloadingPercent")
                    .replace("{0}", &value.trunc().to_string());
            }
            Status::Started => "update.installingTitle",
        })
    }
}

impl Presenter {
    pub fn configure(&mut self, Policy { online, prerelease }: Policy) -> Effect {
        if self.status == Status::Started || (self.online, self.channel) == (online, prerelease) {
            return Effect::None;
        }
        let effect = self.cancel();
        self.online = online;
        if self.channel != prerelease {
            self.channel = prerelease;
            self.release = None;
            self.status = Status::Idle;
        }
        effect
    }

    pub fn check(&mut self, force_refresh: bool) {
        if !self.can_check() {
            return;
        }
        let id = self.host.start_check_async(UpdateCheckRequest {
            current_version: self.current_version().into(),
            include_prereleases: self.channel,
            cached_etag: None,
            feed_url: None,
            force_refresh,
            use_feed_cache: true,
        });
        self.active = Some((id, Instant::now() + Duration::from_secs(30)));
        self.status = Status::Checking;
    }

    pub fn download(&mut self) -> Result<bool> {
        if self.status == Status::Checking && self.has_candidate() {
            self.cancel();
        }
        if !self.can_download() {
            return Ok(false);
        }
        let release = self.detected().ok_or("No candidate")?;
        let mut request = verification(release, self.current_version(), "")?;
        let stage = Stage::new(&release.installer_name)?;
        request.destination_path.clone_from(&stage.path);
        let id = self.host.start_download_and_verify_async(request);
        self.stage = Some(stage);
        self.active = Some((id, Instant::now() + Duration::from_mins(15)));
        self.status = Status::Preparing;
        Ok(true)
    }

    pub fn cancel(&mut self) -> Effect {
        let Some((id, _)) = self.active.take() else {
            return Effect::None;
        };
        self.host.cancel_job(id);
        self.host.release_installer(id);
        if self.stage.take().is_some() {
            self.status = Status::Available;
            Effect::CloseProgress
        } else {
            self.status = self.fallback(Status::Idle);
            Effect::None
        }
    }

    pub fn has_candidate(&self) -> bool {
        self.online && self.detected().is_some_and(|r| r.is_newer_version)
    }

    fn fallback(&self, status: Status) -> Status {
        if self.has_candidate() {
            Status::Available
        } else {
            status
        }
    }

    fn accept(&mut self, release: ReleaseInfo) -> Effect {
        if release.is_prerelease && !self.channel {
            return Effect::None;
        }
        let newer = compare_versions(&release.version, self.current_version()) > 0;
        if newer
            && (!release.is_newer_version
                || !is_approved_update(&release)
                || self.detected().is_some_and(|previous| {
                    compare_versions(&release.version, &previous.version) < 0
                }))
        {
            return Effect::None;
        }
        self.release = newer.then_some(release);
        self.status = if newer {
            Status::Available
        } else {
            Status::Latest
        };
        Effect::Detected
    }

    pub fn poll(&mut self) -> Effect {
        if self
            .active
            .is_some_and(|(_, deadline)| Instant::now() >= deadline)
        {
            if self.cancel() == Effect::CloseProgress {
                return Effect::CloseProgressAndWarn;
            }
            self.status = self.fallback(Status::Unavailable);
        }
        let mut result = Effect::None;
        for event in self.host.drain_events(64) {
            let effect = self.receive(event, |stage| {
                let response = utility(&json!({"operation":"launch","exe":stage.path,
                    "directory":stage.directory,"mode":"update"}))?;
                Ok(response.as_bool() == Some(true))
            });
            if effect != Effect::None {
                result = effect;
            }
        }
        result
    }

    fn checked(&mut self, releases: &[ReleaseInfo], failed: bool) -> Effect {
        self.active = None;
        self.status = self.fallback(Status::Unavailable);
        if !self.online || failed {
            return Effect::None;
        }
        let candidate = releases
            .iter()
            .filter(|r| self.channel || !r.is_prerelease)
            .find(|r| r.is_newer_version)
            .or_else(|| releases.iter().find(|r| self.channel || !r.is_prerelease))
            .cloned()
            .or_else(|| {
                let cached = self.host.get_latest_cached_snapshot();
                (cached.includes_prereleases == self.channel)
                    .then_some(cached.release)
                    .flatten()
            });
        candidate.map_or(Effect::None, |release| self.accept(release))
    }

    fn downloaded(
        &mut self,
        job_id: u64,
        (cancelled, verified_path): (bool, Option<&str>),
        launch: impl FnOnce(&Stage) -> Result<bool>,
    ) -> Effect {
        let active = self.active.map(|(id, _)| id);
        if active != Some(job_id) || self.stage.is_none() {
            if self.status != Status::Started {
                self.host.release_installer(job_id);
            }
            return Effect::None;
        }
        if let Some(stage) = self.stage.as_mut()
            && self.online
            && verified_path == Some(stage.path.as_str())
            && launch(stage).unwrap_or_else(|error| {
                crate::media::report(format_args!("Verified update handoff failed: {error}"));
                false
            })
        {
            stage.started = true;
            self.active = None;
            self.status = Status::Started;
            return Effect::RequestShutdown;
        }
        self.cancel();
        if cancelled {
            Effect::CloseProgress
        } else {
            Effect::CloseProgressAndWarn
        }
    }

    fn receive_progress(&mut self, job_id: u64, bytes: u64, total: Option<u64>) -> Effect {
        if self.active.is_some_and(|(id, _)| id == job_id) && self.stage.is_some() {
            self.status = progress(bytes, total);
        }
        Effect::None
    }

    fn receive(
        &mut self,
        event: UpdaterEvent,
        launch: impl FnOnce(&Stage) -> Result<bool>,
    ) -> Effect {
        let active = self.active.map(|(id, _)| id);
        match event {
            UpdaterEvent::CheckCompleted {
                job_id,
                releases,
                cancelled,
                error,
                error_code,
                ..
            } if active == Some(job_id) && self.status == Status::Checking => self.checked(
                &releases,
                cancelled || error.is_some() || error_code.is_some(),
            ),
            UpdaterEvent::DownloadProgress {
                job_id,
                downloaded_bytes,
                total_bytes,
            } => self.receive_progress(job_id, downloaded_bytes, total_bytes),
            UpdaterEvent::DownloadFinished {
                job_id,
                verified,
                path,
                cancelled,
                error,
                error_code,
            } => {
                let verified_path = path
                    .as_deref()
                    .filter(|_| verified && !cancelled && error.is_none() && error_code.is_none());
                self.downloaded(job_id, (cancelled, verified_path), launch)
            }
            UpdaterEvent::CheckCompleted { .. } => Effect::None,
        }
    }
}

impl Drop for Presenter {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(Default)]
pub struct BadgeTransition {
    entered: Option<f64>,
    exit_started: Option<f64>,
    active: bool,
}

impl BadgeTransition {
    pub(crate) const ENTER_MS: f64 = 400.0;
    const EXIT_MS: f64 = 300.0;

    pub fn begin_enter(&mut self, now: f64, reduced: bool) {
        self.entered = (!reduced).then_some(now);
        self.exit_started = None;
        self.active = !reduced;
    }

    pub fn is_exiting(&self) -> bool {
        self.exit_started.is_some()
    }

    pub fn begin_exit(&mut self, now: f64, reduced: bool) {
        if self.is_exiting() {
            return;
        }
        self.exit_started = Some(now);
        self.active = !reduced && self.entrance(now) > 1e-4;
    }

    fn entrance(&self, now: f64) -> f64 {
        self.entered.map_or(1.0, |started| {
            let t = crate::motion::progress(now - started, Self::ENTER_MS);
            1.0 - (1.0 - t).powi(3)
        })
    }

    pub fn sample(&self, now: f64, reduced: bool) -> (f64, f64) {
        if !self.active || reduced {
            return (0.0, if self.is_exiting() { 0.0 } else { 1.0 });
        }
        let enter = self.entrance(now);
        if let Some(start) = self.exit_started {
            // UpdateBadge::sample already multiplied the frame by its live
            // entrance. Apply only the factor needed to fade from the cut.
            let t = crate::motion::progress(now - start, Self::EXIT_MS);
            let factor = self.entrance(start) / enter.max(f64::EPSILON);
            (0.0, factor.min(1.0) * (1.0 - t.powi(3)))
        } else {
            (-4.0 * (1.0 - enter), enter)
        }
    }

    pub fn animating(&self, now: f64, reduced: bool) -> bool {
        if !self.active || reduced {
            return false;
        }
        if let Some(start) = self.exit_started {
            now - start < Self::EXIT_MS
        } else {
            self.entered
                .is_some_and(|start| now - start < Self::ENTER_MS)
        }
    }

    pub fn finished_exit(&self, now: f64, reduced: bool) -> bool {
        self.is_exiting() && !self.animating(now, reduced)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badge_transition_enters_400ms_cubic_out_and_exits_300ms_cubic_in() {
        let mut trans = BadgeTransition::default();
        trans.begin_enter(100.0, false);
        assert!(trans.animating(100.0, false));
        let (y0, a0) = trans.sample(100.0, false);
        assert!((y0 + 4.0).abs() < 1e-9 && a0.abs() < 1e-9);
        let (ym, am) = trans.sample(300.0, false);
        assert!(ym > -4.0 && ym < 0.0 && am > 0.5 && am < 1.0);
        assert!(!trans.animating(500.0, false));
        assert_eq!(trans.sample(500.0, false), (0.0, 1.0));
        trans.begin_exit(600.0, false);
        assert!(trans.is_exiting() && trans.animating(750.0, false));
        let (_, mid_exit) = trans.sample(750.0, false);
        trans.begin_exit(750.0, false);
        assert!((trans.sample(750.0, false).1 - mid_exit).abs() < 1e-9);
        assert!(mid_exit > 0.5 && mid_exit < 1.0);
        assert!(trans.finished_exit(900.0, false));
        assert_eq!(trans.sample(900.0, false), (0.0, 0.0));
        trans.begin_enter(950.0, true);
        assert!(!trans.animating(950.0, true));
        assert_eq!(trans.sample(950.0, true), (0.0, 1.0));
    }

    #[test]
    fn interrupted_badge_entrance_fades_from_the_visible_alpha_only_once() {
        let mut badge = BadgeTransition::default();
        badge.begin_enter(0.0, false);
        let alpha = badge.sample(100.0, false).1;
        badge.begin_exit(100.0, false);
        assert_eq!(badge.sample(100.0, false), (0.0, 1.0));
        let frame_entrance = 1.0 - (1.0_f64 - 250.0 / 400.0).powi(3);
        let painted = frame_entrance * badge.sample(250.0, false).1;
        assert!((painted - alpha * 0.875).abs() < 1e-9);
        assert_eq!(badge.sample(400.0, false), (0.0, 0.0));
        badge.begin_enter(500.0, true);
        badge.begin_exit(510.0, false);
        assert_eq!(badge.sample(510.0, false), (0.0, 1.0));
        assert!(badge.finished_exit(510.0, true));
    }

    #[test]
    fn cancel_ignores_late_download_messages_and_restores_the_retry_action() -> Result<()> {
        let mut p = Presenter::new(
            "1.0.0",
            None,
            Policy {
                online: true,
                prerelease: false,
            },
        )?;
        p.active = Some((12, Instant::now() + Duration::from_secs(2)));
        p.status = Status::Downloading(Some(42.0));
        p.stage = Some(Stage {
            directory: String::new(),
            path: "fixture".into(),
            lease: None,
            started: false,
        });
        assert_eq!(p.cancel(), Effect::CloseProgress);
        assert_eq!(p.cancel(), Effect::None);
        p.receive_progress(12, 100, Some(100));
        assert_eq!(
            p.downloaded(12, (false, Some("fixture")), |_| panic!("cancelled job")),
            Effect::None
        );
        assert_eq!(p.status(), Status::Available);
        assert!(p.stage.is_none());
        Ok(())
    }

    #[test]
    fn presenter_limits_progress_and_formats_both_labels() {
        assert_eq!(progress(11, Some(10)), Status::Downloading(Some(100.0)));
        assert_eq!(progress(0, Some(0)), Status::Downloading(None));
        assert_eq!(progress(9, None), Status::Downloading(None));
        assert_eq!(progress(1, Some(4)), Status::Downloading(Some(25.0)));
    }

    #[test]
    fn stale_offline_and_failed_checks_do_not_enable_download() -> Result<()> {
        let mut p = Presenter::new(
            "1.0.0",
            None,
            Policy {
                online: false,
                prerelease: false,
            },
        )?;
        p.check(true);
        assert!(p.active.is_none());
        p.configure(Policy {
            online: true,
            prerelease: false,
        });
        let complete = |job_id, error_code| UpdaterEvent::CheckCompleted {
            job_id,
            not_modified: false,
            has_more: false,
            etag: None,
            retry_after_seconds: 0,
            releases: Vec::new(),
            cancelled: false,
            error_code,
            error: None,
        };
        p.active = Some((7, Instant::now() + Duration::from_secs(1)));
        p.status = Status::Checking;
        p.receive(complete(5, None), |_| {
            panic!("stale check launched installer")
        });
        assert_eq!(p.status, Status::Checking);
        p.receive(complete(7, Some("HTTP_ERROR")), |_| unreachable!());
        assert!(p.can_check() && !p.can_download());
        assert_eq!(p.status, Status::Unavailable);
        p.status = Status::Checking;
        p.active = Some((9, Instant::now()));
        p.poll();
        assert_eq!(p.status, Status::Unavailable);
        Ok(())
    }

    #[test]
    fn refresh_keeps_the_verified_candidate_until_a_valid_newer_reply() -> Result<()> {
        let mut p = Presenter::new(
            "1.0.0",
            None,
            Policy {
                online: true,
                prerelease: false,
            },
        )?;
        let mut releases = vnotch_core::updater::parse_github_releases_json(
            br#"[{"tag_name":"v3.0.0","draft":false,"prerelease":false}]"#,
        )?;
        let mut release = releases.pop().ok_or("missing fixture")?;
        release.installer_name = vnotch_core::updater::SETUP_NAME.into();
        let prefix = "https://github.com/w0otdev/V-Notch/releases/download/v3.0.0";
        release.download_url = format!("{prefix}/{}", release.installer_name);
        release.manifest_url = format!("{prefix}/manifest.json");
        release.manifest_signature_url = format!("{}.sig", release.manifest_url);
        release.is_newer_version = true;
        let mut check = |p: &mut Presenter, version: &str, prerelease, verified| {
            version.clone_into(&mut release.version);
            release.is_prerelease = prerelease;
            release.is_newer_version = verified;
            p.active = Some((9, Instant::now() + Duration::from_secs(1)));
            p.status = Status::Checking;
            p.receive(
                UpdaterEvent::CheckCompleted {
                    job_id: 9,
                    not_modified: false,
                    has_more: false,
                    etag: None,
                    retry_after_seconds: 0,
                    releases: vec![release.clone()],
                    cancelled: false,
                    error_code: None,
                    error: None,
                },
                |_| unreachable!(),
            );
        };
        check(&mut p, "3.0.0", false, false);
        assert!(!p.can_download());
        check(&mut p, "3.0.0", false, true);
        check(&mut p, "2.0.0", false, true);
        check(&mut p, "4.0.0", true, true);
        assert!(p.can_download());
        assert_eq!(p.detected().map(|r| r.version.as_str()), Some("3.0.0"));
        check(&mut p, "4.0.0", false, true);
        assert_eq!(p.detected().map(|r| r.version.as_str()), Some("4.0.0"));
        p.configure(Policy {
            online: false,
            prerelease: true,
        });
        assert!(p.detected().is_none() && !p.can_download());
        Ok(())
    }

    #[test]
    fn only_the_active_verified_path_can_trigger_handoff() -> Result<()> {
        let mut p = Presenter::new(
            "1.0.0",
            None,
            Policy {
                online: true,
                prerelease: false,
            },
        )?;
        let mut launches = 0;
        for (id, verified, path, expected) in [
            (3, false, "fixture", Effect::CloseProgressAndWarn),
            (3, true, "other", Effect::CloseProgressAndWarn),
            (4, true, "fixture", Effect::None),
            (3, true, "fixture", Effect::RequestShutdown),
        ] {
            p.active = Some((3, Instant::now() + Duration::from_secs(1)));
            p.status = Status::Preparing;
            p.stage = Some(Stage {
                directory: String::new(),
                path: "fixture".into(),
                lease: None,
                started: false,
            });
            let done = UpdaterEvent::DownloadFinished {
                job_id: id,
                verified,
                path: Some(path.into()),
                cancelled: false,
                error: None,
                error_code: None,
            };
            assert_eq!(
                p.receive(done, |_| {
                    launches += 1;
                    Ok(true)
                }),
                expected
            );
        }
        assert_eq!(launches, 1);
        assert_eq!(p.status, Status::Started);
        assert_eq!(p.cancel(), Effect::None);
        Ok(())
    }

    #[test]
    fn only_signed_manifest_flow_and_production_publisher_are_used() -> Result<()> {
        let mut releases = vnotch_core::updater::parse_github_releases_json(
            br#"[{"tag_name":"v3.0.0","draft":false,"prerelease":false}]"#,
        )?;
        let release = releases.first_mut().ok_or("missing fixture")?;
        release.installer_name = vnotch_core::updater::SETUP_NAME.into();
        let prefix = "https://github.com/w0otdev/V-Notch/releases/download/v3.0.0";
        release.download_url = format!("{prefix}/{}", release.installer_name);
        release.manifest_url = format!("{prefix}/V-Notch-update-manifest.json");
        release.manifest_signature_url = format!("{}.sig", release.manifest_url);
        let request = verification(release, "2.6.1", "fixture")?;
        assert!(request.expected_sha256.is_none());
        assert!(!request.security_policy.require_authenticode);
        assert!(request.security_policy.allowed_publisher_names.is_empty());
        assert_eq!(request.public_key_pem, KEY);
        assert!(verification(release, "3.0.0", "fixture").is_err());
        release.manifest_signature_url = "https://example.org/test".into();
        assert!(verification(release, "2.6.1", "fixture").is_err());
        Ok(())
    }
}
