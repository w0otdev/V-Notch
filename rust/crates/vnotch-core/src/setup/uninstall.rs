//! Uninstall orchestration, step policy, and setup wizard dialog models.

use serde::{Deserialize, Serialize};

use crate::error::VnCoreError;

/// Active presentation mode for `SetupWindow`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SetupWizardMode {
    /// Fresh installation wizard showing all 8 steps.
    Fresh = 0,
    /// Existing-installation upgrade wizard collapsed to steps `{2, 6, 7}`.
    Upgrade = 1,
    /// `--update` unattended auto-update collapsed to steps `{6, 7}`.
    AutoUpdate = 2,
}

/// Step identifiers in `SetupWindow` (`0..=7`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WizardStepView {
    /// Canonical step index (`0..=7`).
    pub index: u8,
    /// Localization key suffix (e.g., `"language"`, `"terms"`, `"install"`).
    pub key: &'static str,
    /// Whether the step is visible for the active wizard mode.
    pub visible: bool,
    /// Renumbered `1`-based display ordinal for visible steps during upgrades (`0` if hidden).
    pub visible_ordinal: u8,
}

/// Structured wizard model serialized by `vn_setup_build_dialog_model`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupWizardModel {
    /// Initial active step index (`0` = fresh, `2` = upgrade, `6` = auto-update).
    pub initial_step_index: u8,
    /// Whether an existing `V-Notch.exe` was detected at the target path.
    pub is_upgrade: bool,
    /// Whether `--update` auto-update mode collapsed the wizard to install/finish.
    pub is_auto_update: bool,
    /// All 8 step definitions with visibility and renumbering metadata.
    pub steps: Vec<WizardStepView>,
}

const WIZARD_STEP_KEYS: [&str; 8] = [
    "language", "welcome", "terms", "about", "location", "startup", "install", "finish",
];

/// Builds the 8-step setup wizard visibility and renumbering model matching `SetupWindow.xaml.cs`.
#[must_use]
pub fn build_setup_wizard_model(mode: SetupWizardMode) -> SetupWizardModel {
    let initial_step_index = match mode {
        SetupWizardMode::Fresh => 0,
        SetupWizardMode::Upgrade => 2,
        SetupWizardMode::AutoUpdate => 6,
    };
    let mut visible_ordinal = 0u8;
    let mut steps = Vec::with_capacity(WIZARD_STEP_KEYS.len());
    for (idx, key) in WIZARD_STEP_KEYS.iter().enumerate() {
        let visible = match mode {
            SetupWizardMode::Fresh => true,
            SetupWizardMode::Upgrade => matches!(idx, 2 | 6 | 7),
            SetupWizardMode::AutoUpdate => matches!(idx, 6 | 7),
        };
        let ord = if visible {
            visible_ordinal += 1;
            visible_ordinal
        } else {
            0
        };
        steps.push(WizardStepView {
            index: u8::try_from(idx).unwrap_or(u8::MAX),
            key,
            visible,
            visible_ordinal: ord,
        });
    }
    SetupWizardModel {
        initial_step_index,
        is_upgrade: mode != SetupWizardMode::Fresh,
        is_auto_update: mode == SetupWizardMode::AutoUpdate,
        steps,
    }
}

/// Real OS/test seam for the 7-step uninstall pipeline in `SetupOperations.ExecuteUninstallCleanupSteps`.
pub trait UninstallStepHost {
    /// Step 1 (fatal): validate install directory and preflight cleanup.
    ///
    /// # Errors
    /// Aborts uninstall immediately and returns `false` on error.
    fn validate_cleanup_preflight(&mut self, install_dir: &str) -> Result<(), VnCoreError>;

    /// Step 2 (fatal): stop running `V-Notch.exe` instances.
    ///
    /// # Errors
    /// Aborts uninstall immediately and returns `false` on error.
    fn stop_running_instances(&mut self) -> Result<(), VnCoreError>;

    /// Step 3 (best-effort): remove `HKCU\...\Run` startup registration.
    ///
    /// # Errors
    /// Recorded as a warning; subsequent steps still execute.
    fn remove_startup(&mut self) -> Result<(), VnCoreError>;

    /// Step 4 (best-effort): remove ARP/App/Legacy Inno registry trees.
    ///
    /// # Errors
    /// Recorded as a warning; subsequent steps still execute.
    fn remove_uninstall_registry(&mut self) -> Result<(), VnCoreError>;

    /// Step 5 (best-effort): remove Desktop and Start Menu shortcuts.
    ///
    /// # Errors
    /// Recorded as a warning; subsequent steps still execute.
    fn remove_shortcuts(&mut self) -> Result<(), VnCoreError>;

    /// Step 6 (best-effort): remove `AppData` folders, runtime logs, and temp artifacts.
    ///
    /// # Errors
    /// Recorded as a warning; subsequent steps still execute.
    fn remove_app_data(&mut self, install_dir: &str) -> Result<(), VnCoreError>;

    /// Step 7 (fatal): schedule post-exit directory removal.
    ///
    /// # Errors
    /// Causes uninstall execution to return `false`.
    fn schedule_directory_cleanup(&mut self, install_dir: &str) -> Result<(), VnCoreError>;
}

/// Outcome of [`execute_uninstall_cleanup_steps`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallStepsOutcome {
    /// `true` if fatal steps (1, 2, 7) all succeeded.
    pub succeeded: bool,
    /// Non-fatal or fatal error messages collected during execution.
    pub warnings: Vec<String>,
}

/// Executes the 7-step uninstall pipeline matching `SetupOperations.ExecuteUninstallCleanupSteps`.
pub fn execute_uninstall_cleanup_steps(
    install_dir: &str,
    host: &mut dyn UninstallStepHost,
) -> UninstallStepsOutcome {
    let mut warnings = Vec::new();
    if let Err(err) = host.validate_cleanup_preflight(install_dir) {
        warnings.push(err.to_string());
        return UninstallStepsOutcome {
            succeeded: false,
            warnings,
        };
    }
    if let Err(err) = host.stop_running_instances() {
        warnings.push(err.to_string());
        return UninstallStepsOutcome {
            succeeded: false,
            warnings,
        };
    }
    run_best_effort_uninstall_steps(install_dir, host, &mut warnings);
    let succeeded = match host.schedule_directory_cleanup(install_dir) {
        Ok(()) => true,
        Err(err) => {
            warnings.push(err.to_string());
            false
        }
    };
    UninstallStepsOutcome {
        succeeded,
        warnings,
    }
}

fn run_best_effort_uninstall_steps(
    install_dir: &str,
    host: &mut dyn UninstallStepHost,
    warnings: &mut Vec<String>,
) {
    for result in [
        host.remove_startup(),
        host.remove_uninstall_registry(),
        host.remove_shortcuts(),
        host.remove_app_data(install_dir),
    ] {
        if let Err(err) = result {
            warnings.push(err.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeHost {
        trace: Vec<&'static str>,
        fail_step: u8,
    }

    impl UninstallStepHost for FakeHost {
        fn validate_cleanup_preflight(&mut self, _install_dir: &str) -> Result<(), VnCoreError> {
            self.trace.push("1");
            if self.fail_step == 1 {
                return Err(VnCoreError::Failure("bad".to_owned()));
            }
            Ok(())
        }

        fn stop_running_instances(&mut self) -> Result<(), VnCoreError> {
            self.trace.push("2");
            if self.fail_step == 2 {
                return Err(VnCoreError::Failure("running".to_owned()));
            }
            Ok(())
        }

        fn remove_startup(&mut self) -> Result<(), VnCoreError> {
            self.trace.push("3");
            if self.fail_step == 36 {
                return Err(VnCoreError::Failure("3".to_owned()));
            }
            Ok(())
        }

        fn remove_uninstall_registry(&mut self) -> Result<(), VnCoreError> {
            self.trace.push("4");
            if self.fail_step == 36 {
                return Err(VnCoreError::Failure("4".to_owned()));
            }
            Ok(())
        }

        fn remove_shortcuts(&mut self) -> Result<(), VnCoreError> {
            self.trace.push("5");
            if self.fail_step == 36 {
                return Err(VnCoreError::Failure("5".to_owned()));
            }
            Ok(())
        }

        fn remove_app_data(&mut self, _install_dir: &str) -> Result<(), VnCoreError> {
            self.trace.push("6");
            if self.fail_step == 36 {
                return Err(VnCoreError::Failure("6".to_owned()));
            }
            Ok(())
        }

        fn schedule_directory_cleanup(&mut self, _install_dir: &str) -> Result<(), VnCoreError> {
            self.trace.push("7");
            Ok(())
        }
    }

    #[test]
    fn short_circuits_on_step_1_and_2_and_continues_on_3_to_6() {
        let mut h1 = FakeHost {
            trace: Vec::new(),
            fail_step: 1,
        };
        let r1 = execute_uninstall_cleanup_steps("C:\\App", &mut h1);
        assert!(!r1.succeeded);
        assert_eq!(h1.trace, ["1"]);

        let mut h2 = FakeHost {
            trace: Vec::new(),
            fail_step: 2,
        };
        let r2 = execute_uninstall_cleanup_steps("C:\\App", &mut h2);
        assert!(!r2.succeeded);
        assert_eq!(h2.trace, ["1", "2"]);

        let mut h3 = FakeHost {
            trace: Vec::new(),
            fail_step: 36,
        };
        let r3 = execute_uninstall_cleanup_steps("C:\\App", &mut h3);
        assert!(r3.succeeded);
        assert_eq!(h3.trace, ["1", "2", "3", "4", "5", "6", "7"]);
        assert_eq!(r3.warnings.len(), 4);
    }

    #[test]
    fn wizard_model_collapses_for_upgrade_and_auto_update() {
        let fresh = build_setup_wizard_model(SetupWizardMode::Fresh);
        assert_eq!(fresh.initial_step_index, 0);
        assert_eq!(fresh.steps.iter().filter(|s| s.visible).count(), 8);

        let upgrade = build_setup_wizard_model(SetupWizardMode::Upgrade);
        assert_eq!(upgrade.initial_step_index, 2);
        let vis: Vec<_> = upgrade
            .steps
            .iter()
            .filter(|s| s.visible)
            .map(|s| (s.index, s.visible_ordinal))
            .collect();
        assert_eq!(vis, vec![(2, 1), (6, 2), (7, 3)]);

        let auto = build_setup_wizard_model(SetupWizardMode::AutoUpdate);
        assert_eq!(auto.initial_step_index, 6);
        let auto_vis: Vec<_> = auto
            .steps
            .iter()
            .filter(|s| s.visible)
            .map(|s| s.index)
            .collect();
        assert_eq!(auto_vis, vec![6, 7]);
    }
}
