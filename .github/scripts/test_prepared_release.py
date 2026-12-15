import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from prepared_release import METADATA, SIGNING_FILES, VARIANTS, inventory, matching_source, record, resolve, restore
from reuse_native_artifacts import native_inputs


class PreparedReleaseTests(unittest.TestCase):
    def setUp(self):
        self.env = {"GITHUB_SHA": "a" * 40, "GITHUB_REPOSITORY": "owner/repo",
                    "BUILD_VARIANT": "framework-dependent", "RELEASE_VERSION": "2.6.1",
                    "WINDOWS_VERSION": "2.6.1.0", "INFORMATIONAL_VERSION": "2.6.1",
                    "GITHUB_EVENT_NAME": "workflow_dispatch", "PREPARED_RUN_ID": "123"}
        self.run = {"event": "workflow_dispatch", "path": ".github/workflows/release.yml",
                    "head_repository": {"full_name": "owner/repo"}, "head_branch": "development",
                    "head_sha": "a" * 40, "status": "completed", "conclusion": "success", "run_attempt": 1}
        self.artifacts = {"total_count": 1, "artifacts": [{"name": "prepared-release-framework-dependent-1",
                                                         "expired": False, "size_in_bytes": 100}]}

    def api(self, path):
        if path.endswith("/123"):
            return self.run
        self.assertTrue(path.endswith("/123/artifacts?per_page=100"))
        return self.artifacts

    def prepare(self, directory, variant="framework-dependent"):
        env = {**self.env, "BUILD_VARIANT": variant}
        source, prepared = directory / "source", directory / "prepared"
        (source / "translation").mkdir(parents=True)
        for name in ("V-Notch.exe", "vnotch_rust.dll", "uninstall.exe", "translation/VNotch.Translation.dll"):
            (source / name).write_bytes(("fixture " + name).encode())
        prepared.mkdir()
        (prepared / VARIANTS[variant]).write_bytes(b"setup fixture")
        (prepared / (VARIANTS[variant] + ".sha256")).write_text("checksum fixture")
        record(env, prepared, source)
        return env, source, prepared

    def test_both_variants_restore_complete_payload_without_merging(self):
        for variant in VARIANTS:
            with self.subTest(variant=variant), tempfile.TemporaryDirectory() as temporary:
                directory = Path(temporary)
                env, source, prepared = self.prepare(directory, variant)
                destination = directory / "restored"
                restore(env, prepared, destination)
                self.assertEqual(inventory(source), inventory(destination))
                self.assertFalse((destination / VARIANTS[variant]).exists())
                with self.assertRaises(FileExistsError):
                    restore(env, prepared, destination)

    def test_changed_missing_or_extra_file_is_rejected_before_restore(self):
        for change in ("changed", "missing", "extra"):
            with self.subTest(change=change), tempfile.TemporaryDirectory() as temporary:
                directory = Path(temporary)
                env, _, prepared = self.prepare(directory)
                target = prepared / "payload/V-Notch.exe"
                if change == "changed":
                    target.write_bytes(b"tampered")
                elif change == "missing":
                    target.unlink()
                else:
                    (prepared / "extra.exe").write_bytes(b"unexpected")
                with self.assertRaisesRegex(ValueError, "inventory or SHA-256"):
                    restore(env, prepared, directory / "restored")
                self.assertFalse((directory / "restored").exists())

    def test_other_source_repository_variant_or_version_cannot_be_signed(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            env, _, prepared = self.prepare(directory)
            for key, value in (("GITHUB_SHA", "b" * 40), ("GITHUB_REPOSITORY", "fork/repo"),
                               ("BUILD_VARIANT", "self-contained"), ("RELEASE_VERSION", "2.6.2"),
                               ("WINDOWS_VERSION", "2.6.2.0"), ("INFORMATIONAL_VERSION", "2.6.2")):
                with self.subTest(key=key), self.assertRaisesRegex(ValueError, "does not match"):
                    restore({**env, key: value}, prepared, directory / "restored")

    def test_manifest_cannot_omit_the_complete_payload(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            env, _, prepared = self.prepare(directory)
            (prepared / "payload/translation/VNotch.Translation.dll").unlink()
            metadata = json.loads((prepared / METADATA).read_text())
            metadata["files"] = inventory(prepared)
            (prepared / METADATA).write_text(json.dumps(metadata))
            with self.assertRaisesRegex(ValueError, "complete application payload"):
                restore(env, prepared, directory / "restored")

    def test_only_successful_trusted_preparation_at_exact_commit_is_accepted(self):
        self.assertEqual("prepared-release-framework-dependent-1", resolve(self.env, self.api)["artifact-name"])
        for key, value in (("event", "pull_request"), ("path", ".github/workflows/other.yml"),
                           ("head_repository", {"full_name": "fork/repo"}), ("head_branch", "feature"),
                           ("head_sha", "b" * 40), ("status", "in_progress"), ("conclusion", "failure")):
            original = self.run[key]
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.run[key] = value
                resolve(self.env, self.api, lambda sha: False)
            self.run[key] = original

    def test_expired_missing_duplicate_or_paginated_artifacts_are_rejected(self):
        original = self.artifacts
        artifact = original["artifacts"][0]
        for document in ({"artifacts": []}, {"artifacts": [{**artifact, "expired": True}]},
                         {"artifacts": [artifact, artifact]}, {"total_count": 101, "artifacts": [artifact]}):
            with self.subTest(document=document), self.assertRaises(ValueError):
                self.artifacts = document
                resolve(self.env, self.api)
        self.artifacts = original

    def test_invalid_run_id_and_combining_preparation_with_resume_are_rejected(self):
        for values in ({"PREPARED_RUN_ID": "../123"}, {"PREPARED_RUN_ID": "0"}, {"PREPARE_ONLY": "true"},
                       {"GITHUB_EVENT_NAME": "workflow_run"}):
            with self.subTest(values=values), self.assertRaises(ValueError):
                resolve({**self.env, **values}, self.api)

    def test_preparation_changes_keep_native_binaries_reusable(self):
        before = {"rust/src/lib.rs": "same", "scripts/Build-SignPathInstaller.ps1": "old"}
        after = {**before, "scripts/Build-SignPathInstaller.ps1": "new",
                 ".github/scripts/prepared_release.py": "new", ".github/scripts/test_prepared_release.py": "new"}
        self.assertEqual(native_inputs(before), native_inputs(after))
        self.assertNotEqual(native_inputs(before), native_inputs({**after, "rust/src/lib.rs": "new"}))

    def test_resume_preserves_original_build_metadata(self):
        result = resolve(self.env, self.api)
        self.assertEqual("2.6.1+build.123.1.sha." + "a" * 40, result["informational-version"])
        self.assertEqual("a" * 40, result["source-sha"])
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            env, _, prepared = self.prepare(directory)
            metadata = json.loads((prepared / METADATA).read_text())
            metadata["identity"]["informationalVersion"] = result["informational-version"]
            (prepared / METADATA).write_text(json.dumps(metadata))
            signing = {**env, "GITHUB_SHA": "b" * 40, "PREPARED_SOURCE_SHA": result["source-sha"],
                       "INFORMATIONAL_VERSION": result["informational-version"]}
            restore(signing, prepared, directory / "restored")

    def test_legacy_payload_only_accepts_reviewed_packaging_transition(self):
        import prepared_release as release
        source = {"V-Notch-Setup.nsi": release.ORIGINAL_NSIS, "rust/src/lib.rs": "same"}
        current = {**source, "V-Notch-Setup.nsi": release.SIGNING_NSIS}
        for path in (None, "rust/src/lib.rs", "V-Notch-Setup.nsi", "V-Notch.csproj", "unrelated.bin"):
            candidate = current if not path else {**current, path: "other"}
            with self.subTest(path=path), patch("prepared_release.subprocess.run"), patch(
                    "prepared_release.git_inputs", side_effect=[source, candidate]):
                self.assertEqual(path is None, matching_source(release.PREPARED_261))

    def test_only_signing_orchestration_can_change_without_rebuilding(self):
        baseline = {"V-Notch.csproj": "version-2.6.1", "App.cs": "app", "rust/src/lib.rs": "native",
                    "V-Notch-Setup.nsi": "packaging", **{path: "old" for path in SIGNING_FILES}}
        for path in baseline:
            changed = {**baseline, path: "changed"}
            with self.subTest(path=path), patch("prepared_release.subprocess.run"), patch(
                    "prepared_release.git_inputs", side_effect=[baseline, changed]):
                self.assertEqual(path in SIGNING_FILES, matching_source("b" * 40))
        self.run["head_sha"] = "b" * 40
        self.assertEqual("b" * 40, resolve(self.env, self.api, lambda sha: True)["source-sha"])
        with self.assertRaisesRegex(ValueError, "sources changed"):
            resolve(self.env, self.api, lambda sha: False)


if __name__ == "__main__":
    unittest.main()
