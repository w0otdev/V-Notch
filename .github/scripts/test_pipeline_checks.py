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

    def test_native_artifact_runs_rust_tests_and_builds_pure_native_binaries(self):
        path = Path(__file__).resolve().parents[2] / ".github/workflows/ci.yml"
        job = path.read_text(encoding="utf-8").split("\n  native-artifact:\n", 1)[1].split("\n  desktop-integration:", 1)[0]
        commands = [line.split() for line in job.splitlines() if line.strip().startswith("cargo ")]
        ffi = [args for args in commands if args[:2] == ["cargo", "test"] and "-p" in args and args[args.index("-p") + 1] == "vnotch-ffi"]
        self.assertTrue(any("--locked" in args and (
            "--tests" in args or ("--test" in args and args[args.index("--test") + 1] == "native_download")
        ) for args in ffi), "native_download must run before the native artifact is uploaded")
        self.assertIn("cargo fmt --manifest-path rust/Cargo.toml --all -- --check", job)
        self.assertIn("cargo test --manifest-path rust/Cargo.toml -p vnotch-app", job)
        self.assertIn("cargo test --manifest-path rust/Cargo.toml -p vnotch-uninstall", job)
        self.assertIn("cargo build --manifest-path rust/Cargo.toml --release -p vnotch-app -p vnotch-uninstall", job)
        self.assertIn("rust/target/release/V-Notch.exe", job)
        self.assertIn("rust/target/release/vnotch-uninstall.exe", job)

    def test_desktop_ci_runs_pure_rust_workspace_without_dotnet(self):
        path = Path(__file__).resolve().parents[2] / ".github/workflows/desktop-integration.yml"
        workflow = path.read_text(encoding="utf-8")
        for forbidden in ("setup-dotnet", "dotnet ", "V-Notch.sln", "V-Notch.csproj", "packages.lock.json", "global.json", "vnotch_rust.dll"):
            with self.subTest(forbidden=forbidden):
                self.assertNotIn(forbidden, workflow)
        self.assertIn("cargo test --manifest-path rust/Cargo.toml --workspace", workflow)
        self.assertIn("cargo build --manifest-path rust/Cargo.toml --release -p vnotch-app -p vnotch-uninstall", workflow)
        self.assertIn("./Tools/Initialize-DesktopTestRunner.ps1", workflow)
        self.assertIn("./Tools/Assert-DesktopTests.ps1 -ResultsDirectory artifacts/desktop-test-results", workflow)
        steps = [[line.strip() for line in step.splitlines()] for step in workflow.split("\n      - ")]
        download = next(step for step in steps if "name: tested-native" in step)
        self.assertTrue(any(line.startswith("uses: actions/download-artifact@") for line in download))
        self.assertIn("if: ${{ steps.reuse.outputs.hit != 'true' && (inputs.use-tested-native) }}", download)
        self.assertIn("path: artifacts/native", download)

    def test_ci_workflow_has_zero_dotnet_or_self_contained_references(self):
        ci = (Path(__file__).resolve().parents[2] / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        for forbidden in (
            "setup-dotnet",
            "dotnet ",
            "V-Notch.sln",
            "V-Notch.csproj",
            "packages.lock.json",
            "DesktopRuntime",
            "SelfContained",
            "vnotch_rust.dll",
            "global.json",
            "language: csharp",
        ):
            with self.subTest(forbidden=forbidden):
                self.assertNotIn(forbidden, ci)
        for required in (
            "./scripts/Build-TranslationRuntime.ps1",
            "./scripts/b.ps1 -TestedNativeArtifactDirectory artifacts/native",
            "./Tools/Assert-ModelAssets.ps1",
            "Tools/Assert-UpdateCompatibility.ps1",
            "Tools/Assert-ForwardUpdateCompatibility.ps1",
            "Tools/Assert-PackageAudit.ps1",
            "Tests/ReleaseGateTests.ps1",
        ):
            with self.subTest(required=required):
                self.assertIn(required, ci)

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
            ["docs/licenses/OnnxRuntime-1.24.4.txt"],
            ["docs\\PRIVACY_POLICY.md"],
            ["docs\\PRIVACY_POLICY_VI.md"],
            ["docs\\TERMS_OF_SERVICE.md"],
            ["docs\\THIRD_PARTY_NOTICES.md"],
            ["docs\\licenses\\DirectML-1.15.4.txt"],
            ["README.md", "rust\\crates\\vnotch-app\\src\\main.rs"],
            ["README.md", "Tools\\TranslationRuntime\\CMakeLists.txt"],
            ["README.md", "rust\\Cargo.toml"],
            [".gitleaks.toml"],
        ):
            with self.subTest(paths=paths):
                self.assertTrue(needs_windows(paths))

    def test_tags_and_new_branches_require_windows(self):
        self.assertTrue(scope("a" * 40, "b" * 40, "refs/tags/v2.7.0"))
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
            (root / "main.rs").write_text("fn main() {}", encoding="utf-8")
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
            git("mv", "main.rs", "docs/App.md")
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
            report = directory / "codeql.sarif"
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
                                    {"level": "error", "descriptor": {"id": "rust/diagnostic"}, "message": {"text": "Diagnostics"}}
                                ],
                            }
                        ],
                    }
                ],
            }
            report.write_text(json.dumps(diagnostic_report), encoding="utf-8")
            self.assertEqual(1, check(directory))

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
