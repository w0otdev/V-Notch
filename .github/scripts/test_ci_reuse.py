import json
import os
from pathlib import Path
import re
import tempfile
import unittest
from unittest.mock import patch

import ci_reuse as reuse


class ReuseInputTests(unittest.TestCase):
    def setUp(self):
        self.entries = {
            "rust/Cargo.toml": "blob-cargo",
            "rust/crates/vnotch-app/src/main.rs": "blob-app",
            "V-Notch-Setup.nsi": "blob-nsis",
            "Tests/ReleaseGateTests.ps1": "blob-gate",
        }

    def changed_jobs(self, path, entries=None):
        entries = self.entries if entries is None else entries
        changed = {**entries, path: "changed"}
        return {
            kind
            for kind in reuse.JOB_NAMES
            if reuse.fingerprint(kind, entries, {}) != reuse.fingerprint(kind, changed, {})
        }

    def test_non_native_installer_and_ps_gate_edits_skip_native_rebuild(self):
        for path in ("V-Notch-Setup.nsi", "README.md", "Tests/ReleaseGateTests.ps1"):
            with self.subTest(path=path):
                self.assertEqual(set(reuse.JOB_NAMES) - {"native"}, self.changed_jobs(path))

    def test_native_inputs_include_rust_assets_locales_and_build_metadata(self):
        for path in (
            "rust/Cargo.toml",
            "rust/Cargo.lock",
            "rust/crates/vnotch-app/src/main.rs",
            "Locales/vi.json",
            "Assets/icons/logo.ico",
            "Assets/AiUsage/claude-statusline.ps1",
            "Security/update-public-key.pem",
            "app.manifest",
            "Tests/golden/sample.json",
            "Tests/TranslationChunkTests.cpp",
            "Tools/TranslationRuntime/CMakeLists.txt",
            "unknown-input.bin",
        ):
            with self.subTest(path=path):
                self.assertEqual(set(reuse.JOB_NAMES), self.changed_jobs(path))

    def test_workflow_or_reuse_policy_change_invalidates_every_job(self):
        for path in (".github/workflows/ci.yml", ".github/workflows/desktop-integration.yml", ".github/scripts/ci_reuse.py"):
            self.assertEqual(set(reuse.JOB_NAMES), self.changed_jobs(path))

    def test_file_addition_deletion_and_rename_change_the_fingerprint(self):
        for entries in (
            {},
            {"rust/Cargo.toml": "blob-cargo"},
            {**self.entries, "rust/crates/vnotch-app/src/extra.rs": "blob-extra"},
        ):
            before = reuse.fingerprint("native", self.entries, {})
            self.assertNotEqual(before, reuse.fingerprint("native", entries, {}))

    def test_branch_day_and_runner_image_are_part_of_the_key(self):
        before = reuse.fingerprint("validation", self.entries, {})
        for name in ("GITHUB_REPOSITORY", "GITHUB_REF", "RUNNER_OS", "RUNNER_ARCH", "ImageVersion", "utc_day"):
            self.assertNotEqual(before, reuse.fingerprint("validation", self.entries, {name: "changed"}))


class ReuseProofTests(unittest.TestCase):
    def setUp(self):
        self.env = {
            "GITHUB_REPOSITORY": "owner/repo",
            "GITHUB_REF": "refs/heads/development",
            "GITHUB_EVENT_NAME": "push",
            "GITHUB_WORKFLOW": "CI",
        }
        self.proof = {
            "key": "key",
            "kind": "native",
            "repository": "owner/repo",
            "ref": self.env["GITHUB_REF"],
            "sha": "a" * 40,
            "run_id": 123,
            "attempt": 1,
        }
        self.run = {
            "status": "completed",
            "conclusion": "failure",
            "event": "push",
            "path": ".github/workflows/ci.yml",
            "head_repository": {"full_name": "owner/repo"},
            "head_branch": "development",
            "head_sha": "a" * 40,
            "run_attempt": 1,
        }
        self.job = {
            "name": reuse.JOB_NAMES["native"],
            "status": "completed",
            "conclusion": "success",
            "head_sha": "a" * 40,
        }

    def api(self, path):
        if "/workflows/ci.yml/runs?" in path:
            return {"workflow_runs": [{"id": 123}]}
        if "/attempts/1/jobs?" in path:
            return {"jobs": [self.job]}
        return self.run

    def test_a_successful_job_in_an_otherwise_failed_run_can_be_reused(self):
        link = reuse.verify_proof(self.proof, "native", "key", self.env, self.api)
        self.assertEqual("https://github.com/owner/repo/actions/runs/123", link)

    def test_failed_skipped_cancelled_and_incomplete_jobs_cannot_be_reused(self):
        for status in ("failure", "skipped", "cancelled", "timed_out", None):
            with self.subTest(status=status), self.assertRaises(ValueError):
                self.job["conclusion"] = status
                reuse.verify_proof(self.proof, "native", "key", self.env, self.api)
        self.job.update(status="in_progress", conclusion="success")
        with self.assertRaises(ValueError):
            reuse.verify_proof(self.proof, "native", "key", self.env, self.api)

    def test_an_older_success_cannot_hide_a_more_recent_failure(self):
        def api(path):
            if "/workflows/ci.yml/runs?" in path:
                return {"workflow_runs": [{"id": 124}]}
            if "/124/jobs?" in path:
                return {"jobs": [{**self.job, "conclusion": "failure"}], "total_count": 1}
            return self.api(path)

        with self.assertRaisesRegex(ValueError, "Latest CI"):
            reuse.verify_proof(self.proof, "native", "key", self.env, api)

    def test_wrong_origin_inputs_or_retry_are_rejected(self):
        for key, value in (
            ("repository", "fork/repo"),
            ("ref", "refs/pull/1/merge"),
            ("key", "other"),
            ("kind", "validation"),
            ("sha", "b" * 40),
            ("attempt", 2),
            ("run_id", "123"),
        ):
            with self.subTest(key=key), self.assertRaises(ValueError):
                reuse.verify_proof({**self.proof, key: value}, "native", "key", self.env, self.api)
        for key, value in (
            ("event", "pull_request"),
            ("path", ".github/workflows/other.yml"),
            ("head_branch", "untrusted"),
            ("status", "in_progress"),
            ("head_repository", {"full_name": "fork/repo"}),
        ):
            with self.subTest(key=key), patch.dict(self.run, {key: value}), self.assertRaises(ValueError):
                reuse.verify_proof(self.proof, "native", "key", self.env, self.api)

    def test_missing_ambiguous_or_wrong_commit_job_is_rejected(self):
        for jobs in ([], [self.job, self.job], [{**self.job, "head_sha": "b" * 40}]):
            with self.assertRaises(ValueError):
                reuse.verify_proof(
                    self.proof,
                    "native",
                    "key",
                    self.env,
                    lambda path: {"jobs": jobs} if "/jobs?" in path else self.run,
                )

    def test_pr_tags_and_standalone_desktop_runs_do_not_read_or_write_proofs(self):
        self.assertTrue(reuse.enabled(self.env))
        for values in (
            {"GITHUB_EVENT_NAME": "pull_request"},
            {"GITHUB_REF": "refs/tags/v1"},
            {"GITHUB_WORKFLOW": "Desktop integration"},
            {"GITHUB_EVENT_NAME": "schedule"},
            {"GITHUB_REF": "refs/heads/untrusted"},
        ):
            self.assertFalse(reuse.enabled({**self.env, **values}))

    def test_required_artifacts_are_hashed_and_missing_files_are_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in reuse.OUTPUTS["native"]:
                file = root / name
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_bytes(b"MZfixture")
            before = reuse.artifact_files(root, "native")
            file.write_bytes(b"MZdifferent")
            self.assertNotEqual(before, reuse.artifact_files(root, "native"))
            file.unlink()
            with self.assertRaises(ValueError):
                reuse.artifact_files(root, "native")

    def test_invalid_cache_is_cleared_before_new_desktop_evidence_runs(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            report = root / "artifacts/desktop-test-results/desktop-integration.json"
            report.parent.mkdir(parents=True)
            report.write_text('{"status":"completed"}', encoding="utf-8")
            unrelated = root / "source.rs"
            unrelated.write_text("keep", encoding="utf-8")
            reuse.clear_outputs(root, "desktop")
            self.assertFalse(report.exists())
            self.assertTrue(unrelated.exists())

    def test_api_failure_falls_back_to_running_checks_and_clears_old_outputs(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            proof = reuse.proof_path(root, "desktop")
            proof.parent.mkdir(parents=True)
            proof.write_text(json.dumps(self.proof), encoding="utf-8")
            report = root / "artifacts/desktop-test-results/desktop-integration.json"
            report.parent.mkdir(parents=True)
            report.write_text('{"status":"completed"}', encoding="utf-8")
            output = root / "output.txt"
            env = {
                **self.env,
                "CI_REUSE_KEY": "key",
                "CI_REUSE_CACHE_HIT": "true",
                "GITHUB_OUTPUT": str(output),
                "GITHUB_STEP_SUMMARY": str(root / "summary.md"),
            }
            with patch.dict(os.environ, env), patch("sys.argv", ["ci_reuse.py", "check", "desktop"]), \
                    patch.object(reuse.Path, "cwd", return_value=root), \
                    patch.object(reuse, "verify_proof", side_effect=OSError("API unavailable")):
                reuse.main()
            self.assertIn("hit<<CI_REUSE_VALUE\nfalse\n", output.read_text(encoding="utf-8"))
            self.assertFalse(report.exists())
            self.assertFalse(proof.exists())


class ReuseWorkflowTests(unittest.TestCase):
    def test_success_proofs_are_written_last_without_bypassing_required_checks(self):
        root = Path(__file__).resolve().parents[2]
        for filename in ("ci.yml", "desktop-integration.yml"):
            workflow = (root / ".github/workflows" / filename).read_text(encoding="utf-8")
            blocks = re.split(r"(?=^  [a-z][\w-]*:\s*$)", workflow, flags=re.M)
            checked = 0
            for block in blocks:
                if "id: reuse-key" not in block:
                    continue
                checked += 1
                self.assertIn("continue-on-error: true\n        uses: actions/cache/restore@", block)
                self.assertIn("GH_TOKEN: ${{ github.token }}", block)
                self.assertIn("CI_REUSE_CACHE_HIT: ${{ steps.reuse-cache.outputs.cache-hit }}", block)
                record = block.split("      - name: Record successful validation evidence", 1)[1]
                self.assertIn("if: steps.reuse-key.outputs.enabled == 'true' && steps.reuse.outputs.hit != 'true'", record)
                self.assertNotIn("always()", record)
                self.assertNotIn("!cancelled()", record)
                self.assertNotIn("restore-keys:", record)
            self.assertEqual(2 if filename == "ci.yml" else 1, checked)


if __name__ == "__main__":
    unittest.main()
