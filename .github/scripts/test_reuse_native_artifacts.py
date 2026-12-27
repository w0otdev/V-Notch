import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import reuse_native_artifacts as reuse


class NativeArtifactReuseTests(unittest.TestCase):
    def setUp(self):
        self.env = {
            "GITHUB_WORKFLOW": "CI",
            "GITHUB_EVENT_NAME": "push",
            "GITHUB_REF": "refs/heads/development",
            "GITHUB_REPOSITORY": "owner/repo",
            "GITHUB_RUN_ID": "124",
        }
        self.run = {
            "id": 123,
            "event": "push",
            "path": reuse.WORKFLOW,
            "head_repository": {"full_name": "owner/repo"},
            "head_branch": "development",
            "head_sha": "a" * 40,
        }
        self.job = {
            "name": reuse.JOB_NAMES["native"],
            "status": "completed",
            "conclusion": "success",
            "head_sha": "a" * 40,
        }
        self.artifacts = [{"name": name, "expired": False} for name in reuse.ARTIFACTS]

    def api(self, path):
        if "/workflows/" in path:
            return {"workflow_runs": [self.run]}
        if "/jobs?" in path:
            return {"jobs": [self.job], "total_count": 1}
        if "/artifacts?" in path:
            return {"artifacts": self.artifacts}
        self.fail(f"Unexpected API request: {path}")

    def source(self, matches=True):
        return reuse.find_source(self.env, "development", self.api, lambda sha: matches)

    def test_same_repository_pr_can_reuse_trusted_push_artifacts(self):
        event = {"pull_request": {"head": {"ref": "development", "repo": {"full_name": "owner/repo"}}}}
        self.assertEqual(
            "development",
            reuse.trusted_branch(
                {**self.env, "GITHUB_EVENT_NAME": "pull_request", "GITHUB_REF": "refs/pull/1/merge"}, event
            ),
        )
        self.assertEqual(123, self.source())

    def test_installer_scripts_do_not_change_native_binaries(self):
        baseline = {"rust/crates/vnotch-app/src/main.rs": "same", "scripts/b.ps1": "old", "V-Notch-Setup.nsi": "old"}
        updated = {"rust/crates/vnotch-app/src/main.rs": "same", "scripts/b.ps1": "new", "V-Notch-Setup.nsi": "new"}
        self.assertEqual(reuse.native_inputs(baseline), reuse.native_inputs(updated))

    def test_forks_untrusted_branches_tags_and_standalone_runs_are_rejected(self):
        for values, event in (
            (
                {"GITHUB_EVENT_NAME": "pull_request"},
                {"pull_request": {"head": {"ref": "development", "repo": {"full_name": "fork/repo"}}}},
            ),
            ({"GITHUB_REF": "refs/heads/feature"}, {}),
            ({"GITHUB_REF": "refs/tags/v1"}, {}),
            ({"GITHUB_WORKFLOW": "Desktop integration"}, {}),
        ):
            with self.subTest(values=values):
                self.assertIsNone(reuse.trusted_branch({**self.env, **values}, event))

    def test_native_input_change_requires_new_validation(self):
        self.assertIsNone(self.source(matches=False))
        baseline = {"rust/crates/vnotch-app/src/main.rs": "old", "Tests/ReleaseGateTests.ps1": "old"}
        self.assertEqual(
            reuse.native_inputs(baseline),
            reuse.native_inputs({**baseline, "Tests/ReleaseGateTests.ps1": "new"}),
        )
        self.assertNotEqual(
            reuse.native_inputs(baseline),
            reuse.native_inputs({**baseline, "rust/crates/vnotch-app/src/main.rs": "new"}),
        )

    def test_build_command_change_is_not_hidden_by_reuse_wiring(self):
        workflow = "  native-artifact:\n    runs-on: windows-latest\n    steps:\n"
        build = "      - name: Build Rust\n        run: |\n          cargo build --locked\n"
        baseline = workflow + build
        wiring = (
            "      - name: Resolve reusable native artifacts\n"
            "        run: python .github/scripts/reuse_native_artifacts.py resolve\n"
        )
        self.assertEqual(reuse.build_commands(baseline), reuse.build_commands(workflow + wiring + build))
        self.assertNotEqual(
            reuse.build_commands(baseline),
            reuse.build_commands(baseline.replace("--locked", "--release")),
        )
        self.assertNotEqual(
            reuse.build_commands(baseline),
            reuse.build_commands(baseline.replace("windows-latest", "ubuntu-latest")),
        )
        with self.assertRaises(ValueError):
            reuse.build_commands("jobs: {}")

    def test_failed_cancelled_skipped_and_running_native_jobs_are_not_reused(self):
        for conclusion in ("failure", "cancelled", "skipped", None):
            with self.subTest(conclusion=conclusion):
                self.job["conclusion"] = conclusion
                self.assertIsNone(self.source())
        self.job.update(status="in_progress", conclusion=None)
        self.assertIsNone(self.source())

    def test_wrong_repository_branch_workflow_event_and_commit_are_rejected(self):
        for key, value in (
            ("head_repository", {"full_name": "fork/repo"}),
            ("head_branch", "feature"),
            ("event", "pull_request"),
            ("path", ".github/workflows/other.yml"),
            ("head_sha", "b" * 40),
        ):
            with self.subTest(key=key), patch.dict(self.run, {key: value}):
                self.assertIsNone(self.source())

    def test_missing_expired_and_ambiguous_artifacts_are_rejected(self):
        for artifacts in (
            [],
            self.artifacts + [self.artifacts[0]],
            [{**artifact, "expired": True} for artifact in self.artifacts],
        ):
            with self.subTest(artifacts=artifacts), patch.object(self, "artifacts", artifacts):
                self.assertIsNone(self.source())

    def test_current_run_cannot_reuse_itself(self):
        self.run["id"] = 124
        self.assertIsNone(self.source())

    def test_missing_or_non_pe_artifacts_do_not_mark_native_job_as_reused(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            previous = os.getcwd()
            os.chdir(root)
            try:
                with patch.object(reuse, "output") as output:
                    with self.assertRaises(ValueError):
                        reuse.select_outputs({**self.env, "NATIVE_SOURCE_RUN": "123"})
                    output.assert_not_called()
                for name in reuse.OUTPUTS["native"]:
                    target = root / name
                    target.parent.mkdir(parents=True, exist_ok=True)
                    target.write_bytes(b"NOT_A_PE")
                with patch.object(reuse, "output") as output:
                    with self.assertRaisesRegex(ValueError, "Invalid PE header"):
                        reuse.select_outputs({**self.env, "NATIVE_SOURCE_RUN": "123"})
                    output.assert_not_called()
            finally:
                os.chdir(previous)

    def test_native_probe_failure_does_not_mark_job_as_reused(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in reuse.OUTPUTS["native"]:
                target = root / name
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(b"MZ-valid-pe")
            previous = os.getcwd()
            os.chdir(root)
            try:
                with patch.object(reuse.subprocess, "run", side_effect=subprocess.CalledProcessError(1, "probe")), \
                        patch.object(reuse, "output") as output:
                    with self.assertRaises(subprocess.CalledProcessError):
                        reuse.select_outputs({**self.env, "NATIVE_SOURCE_RUN": "123"})
                    output.assert_not_called()
            finally:
                os.chdir(previous)

    def test_workflow_selects_verified_artifacts_before_rust_steps(self):
        workflow = (Path(__file__).resolve().parents[2] / reuse.WORKFLOW).read_text(encoding="utf-8")
        native = workflow.split("\n  native-artifact:\n")[1].split("\n  desktop-integration:")[0]
        self.assertEqual(1, native.count("        id: reuse\n"))
        self.assertEqual(1, native.count("        id: cached-native\n"))
        self.assertLess(native.index("reuse_native_artifacts.py select"), native.index("cargo clippy"))
        for name in reuse.ARTIFACTS:
            self.assertIn(f"name: {name}\n", native)
        self.assertIn("github-token: ${{ github.token }}", native)


if __name__ == "__main__":
    unittest.main()
