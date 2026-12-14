import json
import contextlib
import io
import os
from pathlib import Path
import sys
import tempfile
import subprocess
import tomllib
import unittest
from unittest.mock import patch

from check_sarif import check
from ci_scope import needs_windows, release_eligible, scope

CREATE_NO_WINDOW = 0x08000000 if sys.platform == "win32" else 0


class PipelineChecks(unittest.TestCase):
    def test_workspace_locks_patched_serde_json(self):
        lock = Path(__file__).resolve().parents[2] / "rust" / "Cargo.lock"
        with lock.open("rb") as source:
            packages = tomllib.load(source)["package"]
        versions = [p["version"] for p in packages if p["name"] == "serde_json"]
        self.assertTrue(versions)
        for version in versions:
            self.assertGreaterEqual(tuple(map(int, version.split("."))), (1, 0, 157))

    def test_native_artifact_runs_download_integration_tests(self):
        path = Path(__file__).resolve().parents[2] / ".github/workflows/ci.yml"
        job = path.read_text(encoding="utf-8").split("\n  native-artifact:\n", 1)[1].split("\n  desktop-integration:", 1)[0]
        commands = [line.split() for line in job.splitlines() if line.strip().startswith("cargo test ")]
        ffi = [args for args in commands if "-p" in args and args[args.index("-p") + 1] == "vnotch-ffi"]
        self.assertTrue(any("--locked" in args and (
            "--tests" in args or ("--test" in args and args[args.index("--test") + 1] == "native_download")
        ) for args in ffi), "native_download must run before the native artifact is uploaded")

    def test_desktop_ci_uses_separate_production_and_test_artifacts(self):
        path = Path(__file__).resolve().parents[2] / ".github/workflows/desktop-integration.yml"
        workflow = path.read_text(encoding="utf-8")
        self.assertIn("VNotchRustArtifactPath: ${{ github.workspace }}/artifacts/native/vnotch_rust.dll", workflow)
        self.assertIn("VNotchTestRustArtifactPath: ${{ github.workspace }}/artifacts/native-hooks/vnotch_rust.dll", workflow)
        steps = [[line.strip() for line in step.splitlines()] for step in workflow.split("\n      - ")]
        for artifact, directory in (("tested-native", "native"), ("tested-native-hooks", "native-hooks")):
            with self.subTest(artifact=artifact):
                download = next(step for step in steps if f"name: {artifact}" in step)
                self.assertTrue(any(line.startswith("uses: actions/download-artifact@") for line in download))
                self.assertIn("if: ${{ steps.reuse.outputs.hit != 'true' && (inputs.use-tested-native) }}", download)
                self.assertIn(f"path: artifacts/{directory}", download)

    def test_desktop_standalone_builds_hooks_in_an_isolated_directory(self):
        path = Path(__file__).resolve().parents[2] / ".github/workflows/desktop-integration.yml"
        steps = path.read_text(encoding="utf-8").split("\n      - ")
        production = next(step for step in steps if step.startswith("name: Build Rust native artifacts for standalone run\n"))
        hooks = next(step for step in steps if step.startswith("name: Build isolated native test hooks for standalone run\n"))
        self.assertNotIn("--features test-hooks", production)
        self.assertIn("if: ${{ steps.reuse.outputs.hit != 'true' && (!inputs.use-tested-native) }}", hooks)
        self.assertIn("--features test-hooks --target-dir rust/target/test-hooks", hooks)
        for target in ("release", "x86_64-pc-windows-msvc/release"):
            self.assertIn(f"rust/target/test-hooks/{target}/vnotch_rust.dll", hooks)
        self.assertIn("Copy-Item -LiteralPath $source -Destination artifacts/native-hooks/vnotch_rust.dll", hooks)

    def test_desktop_checks_the_copied_test_dll_before_running_tests(self):
        root = Path(__file__).resolve().parents[2]
        workflow = (root / ".github/workflows/desktop-integration.yml").read_text(encoding="utf-8")
        command = "python .github/scripts/check_ffi_exports.py --dll Tests/bin/Release/net10.0-windows10.0.19041.0/win-x64/vnotch_rust.dll --test-hooks"
        self.assertIn(command, workflow)
        self.assertLess(workflow.index("dotnet build V-Notch.sln"), workflow.index(command))
        self.assertLess(workflow.index(command), workflow.index("dotnet test Tests/VNotch.Tests.csproj"))

    def test_known_docs_can_skip_windows(self):
        self.assertFalse(needs_windows(["README.md", "docs/setup.md"]))
        self.assertFalse(needs_windows(["README.md", "docs\\setup.md"]))
        self.assertFalse(needs_windows(["README.md", "docs/BROWSER_VOLUME_COMPATIBILITY.md"]))

    def test_packaged_docs_and_unknown_changes_require_windows(self):
        for paths in (
            [],
            ["CHANGELOG.md"],
            ["PRIVACY_POLICY.md"],
            ["PRIVACY_POLICY_VI.md"],
            ["TERMS_OF_SERVICE.md"],
            ["THIRD_PARTY_NOTICES.md"],
            ["docs/PRIVACY_POLICY.md"],
            ["docs/PRIVACY_POLICY_VI.md"],
            ["docs/TERMS_OF_SERVICE.md"],
            ["docs/THIRD_PARTY_NOTICES.md"],
            ["docs/licenses/Hardcodet.NotifyIcon.Wpf-MIT.txt"],
            ["docs\\PRIVACY_POLICY.md"],
            ["docs\\PRIVACY_POLICY_VI.md"],
            ["docs\\TERMS_OF_SERVICE.md"],
            ["docs\\THIRD_PARTY_NOTICES.md"],
            ["docs\\licenses\\Hardcodet.NotifyIcon.Wpf-MIT.txt"],
            ["README.md", "Services\\SpotifyJson.cs"],
            ["README.md", "Native\\Services\\Url.cpp"],
            ["README.md", "V-Notch.csproj"],
            [".gitleaks.toml"],
        ):
            with self.subTest(paths=paths):
                self.assertTrue(needs_windows(paths))

    def test_tags_and_new_branches_require_windows(self):
        self.assertTrue(scope("a" * 40, "b" * 40, "refs/tags/v2.0.0"))
        self.assertTrue(scope("0" * 40, "b" * 40, "refs/heads/main"))
        self.assertTrue(scope("0" * 40, "b" * 40, "refs/heads/master"))
        self.assertTrue(scope("a" * 40, "b" * 40, "refs/heads/master"))

    def test_actual_git_diff_cannot_hide_source_deletion_as_a_docs_rename(self):
        # Hooks export repository-local variables. A nested fixture repository
        # must not inherit them, or even `git init` can reconfigure the caller.
        git_environment = os.environ.copy()
        local_variables = subprocess.run(
            ["git", "rev-parse", "--local-env-vars"], check=True, capture_output=True,
            text=True, creationflags=CREATE_NO_WINDOW).stdout.splitlines()
        for name in local_variables:
            git_environment.pop(name, None)
        with patch.dict(os.environ, git_environment, clear=True), tempfile.TemporaryDirectory(prefix="vnotch-scope-test-") as temporary:
            root = Path(temporary).resolve()
            self.assertTrue(root.is_relative_to(Path(tempfile.gettempdir()).resolve()))
            def git(*args):
                return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True, text=True, creationflags=CREATE_NO_WINDOW).stdout.strip()
            def commit():
                git("add", ".")
                git("-c", "user.name=Scope Test", "-c", "user.email=scope@example.invalid", "-c", "commit.gpgsign=false", "commit", "--quiet", "-m", "Scope test")
                return git("rev-parse", "HEAD")
            git("init", "--quiet")
            (root / "App.cs").write_text("class Program {}", encoding="utf-8")
            (root / "README.md").write_text("Documentation", encoding="utf-8")
            base = commit()
            (root / "README.md").write_text("Updated documentation", encoding="utf-8")
            docs = commit()
            self.assertTrue(scope(base, docs, "refs/heads/main", root))
            self.assertFalse(scope(base, docs, "refs/pull/1/merge", root))
            # A syntactically valid SHA need not exist in the checkout (for
            # example, the previous tip after a force-push).
            missing = "f" * 40
            for before, after in ((missing, docs), (base, missing)):
                with self.subTest(base=before, head=after):
                    diagnostic = io.StringIO()
                    with contextlib.redirect_stderr(diagnostic):
                        self.assertTrue(scope(before, after, "refs/pull/1/merge", root))
                    self.assertIn("requiring full validation", diagnostic.getvalue())
                    self.assertIn("git diff exited 128", diagnostic.getvalue())
            (root / "docs").mkdir()
            git("mv", "App.cs", "docs/App.md")
            renamed = commit()
            self.assertTrue(scope(docs, renamed, "refs/heads/main", root))

    def test_only_successful_validation_of_release_commit_is_eligible(self):
        job = {"name": "Windows validation", "head_sha": "a" * 40, "status": "completed", "conclusion": "success"}
        self.assertTrue(release_eligible({"jobs": [job]}, "a" * 40))
        for status in ("skipped", "failure", "cancelled"):
            self.assertFalse(release_eligible({"jobs": [{**job, "conclusion": status}]}, "a" * 40))
        with self.assertRaises(ValueError):
            release_eligible({"jobs": [job]}, "b" * 40)
        with self.assertRaises(ValueError):
            release_eligible({"jobs": []}, "a" * 40)

    def test_sarif_fails_closed_and_accepts_a_clean_completed_analysis(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            with self.assertRaises(ValueError):
                check(directory)
            report = directory / "csharp.sarif"
            run = {"tool": {"driver": {"name": "CodeQL"}}, "results": [], "invocations": [{"executionSuccessful": True}]}
            data = {"version": "2.1.0", "runs": [run]}
            report.write_text(json.dumps(data), encoding="utf-8")
            self.assertEqual(1, check(directory))
            invalid_reports = [
                {**data, "runs": []},
                {**data, "runs": [{**run, "results": [{}]}]},
                {**data, "runs": [{**run, "results": None}]},
                {**data, "runs": [{**run, "tool": {"driver": {"name": "Other"}}}]},
                {**data, "runs": [{**run, "invocations": [{"executionSuccessful": False}]}]},
            ]
            for invalid in invalid_reports:
                with self.subTest(report=invalid), self.assertRaises(ValueError):
                    report.write_text(json.dumps(invalid), encoding="utf-8")
                    check(directory)
            with self.assertRaises(ValueError):
                report.write_text("invalid json", encoding="utf-8")
                check(directory)
            # Extractor diagnostic notifications do not fail the SAST gate when execution was successful
            diagnostic_report = {
                **data,
                "runs": [
                    {
                        **run,
                        "invocations": [
                            {
                                "executionSuccessful": True,
                                "toolExecutionNotifications": [
                                    {"level": "error", "descriptor": {"id": "cs/compilation-error"}, "message": {"text": "Diagnostics"}}
                                ],
                            }
                        ],
                    }
                ],
            }
            report.write_text(json.dumps(diagnostic_report), encoding="utf-8")
            self.assertEqual(1, check(directory))

    def test_release_workflow_requires_ci_validation_and_compatibility_for_manual_signing(self):
        root = Path(__file__).resolve().parents[2]
        workflow = (root / ".github/workflows/release.yml").read_text(encoding="utf-8")
        payload_xml = (root / "scripts/SignPath-Payload.xml").read_text(encoding="utf-8")
        self.assertIn('path="translation/VNotch.Translation.dll"', payload_xml)
        self.assertIn("release/translation/VNotch.Translation.dll", workflow)
        self.assertIn("id: manual-validation", workflow)
        self.assertIn("if: github.event_name == 'workflow_dispatch' && !inputs.test-signing && !inputs.prepare-only", workflow)
        self.assertIn("ci_scope.py release", workflow.split("id: manual-validation", 1)[1].split("id: manual\n", 1)[0])
        self.assertIn("ci_run_id: ${{ github.event.workflow_run.id || steps.manual-validation.outputs.run_id }}", workflow)
        sign_updates = workflow.split("\n  sign-updates:\n", 1)[1].split("\n  release:\n", 1)[0]
        self.assertEqual(2, sign_updates.count("run-id: ${{ needs.verify-validation.outputs.ci_run_id }}"))
        self.assertNotIn("if: github.event_name == 'workflow_run'", sign_updates)
        self.assertIn("./Tools/Assert-UpdateCompatibility.ps1 @params", sign_updates)
        self.assertIn("./Tools/Assert-ForwardUpdateCompatibility.ps1 @params", sign_updates)

    def test_ci_workflow_hardens_rust_cache_and_pins_audit_tools(self):
        ci = (Path(__file__).resolve().parents[2] / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        native = ci.split("\n  native-artifact:\n", 1)[1].split("\n  desktop-integration:\n", 1)[0]
        self.assertIn("~/.cargo/registry/cache", native)
        self.assertNotIn("~/.cargo/registry/src", native)
        self.assertIn("steps.rust-verify.outcome == 'success'", native)
        self.assertNotIn("steps.rust-toolchain.outputs.hash }}-\n", native)
        self.assertIn("CARGO_AUDIT_SHA256:", native)
        self.assertIn("CARGO_DENY_SHA256:", native)
        self.assertIn("cargo deny --manifest-path rust/Cargo.toml check", native)
        self.assertNotIn("Uninstall/packages.lock.json", ci)


if __name__ == "__main__":
    unittest.main()
