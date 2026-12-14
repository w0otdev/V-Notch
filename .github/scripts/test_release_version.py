from pathlib import Path
import io
import json
import re
import tempfile
import unittest
import xml.etree.ElementTree as ET
from unittest.mock import patch
from urllib.error import HTTPError

from release_version import changelog_notes, latest_stable_version, manual_identity, release_identity


class ReleaseVersionTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.project = Path(self.temporary.name) / "App.csproj"
        self.project.write_text("<Project><PropertyGroup><Version>2.0.0</Version></PropertyGroup></Project>", encoding="utf-8")

    def identity(self, branch="main", number="184", attempt="1", run_id="1234567890", sha="a" * 40, latest_stable="2.0.0"):
        return release_identity(self.project, branch, number, attempt, run_id, sha, latest_stable)

    def test_beta_is_next_patch_and_all_assets_share_identity(self):
        for branch in ("main", "master"):
            result = self.identity(branch=branch)
            self.assertEqual("2.0.1-beta.184.1", result["version"])
            self.assertEqual("v" + result["version"], result["tag"])
            self.assertEqual("2.0.184.1", result["windows_version"])
            self.assertTrue(result["informational_version"].startswith(result["version"] + "+build.1234567890.1.sha."))
            self.assertEqual("true", result["prerelease"])

    def test_new_pushes_and_reruns_never_reuse_beta_identity(self):
        identities = [self.identity(number=str(number), attempt=str(attempt)) for number in (184, 185) for attempt in (1, 2)]
        for key in ("version", "tag", "windows_version"):
            self.assertEqual(4, len({value[key] for value in identities}))
        self.assertEqual(self.identity(), self.identity())  # matrix jobs/partial retries are deterministic

    def test_stable_tag_keeps_project_version(self):
        result = self.identity(branch="v2.0.0")
        self.assertEqual("2.0.0", result["version"])
        self.assertEqual("2.0.0.0", result["windows_version"])
        self.assertEqual("false", result["prerelease"])

    def test_manual_build_keeps_project_version_and_correlates_request(self):
        result = manual_identity(self.project, "request-123", "a" * 40, "a" * 40, "123456", "1")
        self.assertEqual("2.0.0", result["version"])
        self.assertEqual("2.0.0.0", result["windows_version"])
        self.assertEqual("manual-request-123", result["tag"])
        self.assertEqual("true", result["eligible"])
        self.assertIn("sha." + "a" * 40, result["informational_version"])

    def test_manual_build_rejects_changed_source_and_output_injection(self):
        with self.assertRaisesRegex(ValueError, "branch changed"):
            manual_identity(self.project, "request-123", "b" * 40, "a" * 40, "123456", "1")
        for request_id in ("x\neligible=false", "../release", "x" * 65):
            with self.subTest(request_id=request_id), self.assertRaises(ValueError):
                manual_identity(self.project, request_id, "", "a" * 40, "123456", "1")

    def test_manual_ui_build_can_use_its_run_id(self):
        result = manual_identity(self.project, "", "", "a" * 40, "123456", "1")
        self.assertEqual("manual-123456", result["tag"])

    def test_checkout_contains_release_notes_for_project_version(self):
        root = Path(__file__).resolve().parents[2]
        import xml.etree.ElementTree as ET
        version = ET.parse(root / "V-Notch.csproj").findtext("./PropertyGroup/Version")
        notes = changelog_notes(root / "CHANGELOG.md", version)
        self.assertTrue(notes.strip())
        self.assertEqual(notes, changelog_notes(root / "CHANGELOG.md", version + "-beta.1.1"))

    def test_notes_select_only_the_requested_version_and_keep_subheadings(self):
        changelog = Path(self.temporary.name) / "CHANGELOG.md"
        changelog.write_text("# Changelog\n\n## [2.0.1] - 2026-10-31\n\n### Fixed\n\n- Giữ dữ liệu.\n\n## [2.0.0] - 2026-10-24\n\nOld release.\n", encoding="utf-8")
        expected = "### Fixed\n\n- Giữ dữ liệu.\n"
        self.assertEqual(expected, changelog_notes(changelog, "2.0.1"))
        self.assertEqual(expected, changelog_notes(changelog, "2.0.1-beta.1.1"))
        self.assertEqual("Old release.\n", changelog_notes(changelog, "2.0.0"))

    def test_stable_notes_fail_closed_but_a_future_beta_can_use_the_build_summary(self):
        changelog = Path(self.temporary.name) / "CHANGELOG.md"
        changelog.write_text("# Changelog\n\n## [2.0.1] - 2026-10-31\n\n", encoding="utf-8")
        for version in ("2.0.1", "2.0.0", "invalid"):
            with self.subTest(version=version), self.assertRaises(ValueError):
                changelog_notes(changelog, version)
        self.assertEqual("", changelog_notes(changelog, "2.0.2-beta.1.1"))

    def test_preparing_stable_keeps_beta_core_until_stable_is_published(self):
        before = self.identity()
        self.project.write_text("<Project><PropertyGroup><Version>2.0.1</Version></PropertyGroup></Project>", encoding="utf-8")
        prepared = self.identity(number="185")  # main's version bump, stable is still 2.0.0
        self.assertEqual("2.0.1-beta.184.1", before["version"])
        self.assertEqual("2.0.1-beta.185.1", prepared["version"])
        self.assertEqual("2.0.1", self.identity(branch="v2.0.1")["version"])
        after = self.identity(number="186", latest_stable="2.0.1")
        self.assertEqual("2.0.2-beta.186.1", after["version"])

    def test_unreleased_project_and_first_release_use_project_core(self):
        self.assertEqual("2.0.0-beta.184.1", self.identity(latest_stable="1.9.3")["version"])
        self.assertEqual("2.0.0-beta.184.1", self.identity(latest_stable=None)["version"])

    def test_stale_project_or_invalid_stable_version_is_rejected(self):
        for version in ("2.0.1", "invalid", "2.0.0-beta.1", "2.00.0"):
            with self.subTest(version=version), self.assertRaises(ValueError):
                self.identity(latest_stable=version)

    def test_latest_stable_api_only_accepts_published_numeric_stable_tags(self):
        payload = {"tag_name": "v2.0.0", "draft": False, "prerelease": False}
        with patch("release_version.urlopen", return_value=io.BytesIO(json.dumps(payload).encode())) as request:
            self.assertEqual("2.0.0", latest_stable_version("w0otdev/V-Notch", "fixture-token"))
            self.assertEqual("https://api.github.com/repos/w0otdev/V-Notch/releases/latest", request.call_args.args[0].full_url)
        for change in ({"draft": True}, {"prerelease": True}, {"tag_name": "v2.0.1-beta.1"}, {"tag_name": "nightly"}):
            with self.subTest(change=change), patch("release_version.urlopen", return_value=io.BytesIO(json.dumps(payload | change).encode())), self.assertRaises(ValueError):
                latest_stable_version("w0otdev/V-Notch", "fixture-token")

    def test_only_api_404_means_no_stable_other_errors_fail_closed(self):
        for code in (404, 403, 429, 500):
            error = HTTPError("https://api.github.com/fixture", code, "fixture error", {}, None)
            with self.subTest(code=code), patch("release_version.urlopen", side_effect=error):
                if code == 404:
                    self.assertIsNone(latest_stable_version("w0otdev/V-Notch", "fixture-token"))
                else:
                    with self.assertRaises(HTTPError):
                        latest_stable_version("w0otdev/V-Notch", "fixture-token")

    def test_ref_sha_and_number_errors_fail_closed(self):
        for values in ({"branch": "feature"}, {"branch": "v2.0.1"}, {"sha": "short"},
                       {"number": "0"}, {"attempt": "01"}, {"run_id": "text"},
                       {"number": "65535"}, {"attempt": "65535"}):
            with self.subTest(values=values), self.assertRaises(ValueError):
                self.identity(**values)

    def test_two_component_stable_tag_is_normalized_and_validated(self):
        payload = {"tag_name": "v2.6", "draft": False, "prerelease": False}
        with patch("release_version.urlopen", return_value=io.BytesIO(json.dumps(payload).encode())):
            self.assertEqual("2.6.0", latest_stable_version("w0otdev/V-Notch", "fixture-token"))
        for bad_tag in ("v2", "v2.06", "v2.65535"):
            with self.subTest(bad_tag=bad_tag), patch("release_version.urlopen", return_value=io.BytesIO(json.dumps(payload | {"tag_name": bad_tag}).encode())), self.assertRaises(ValueError):
                latest_stable_version("w0otdev/V-Notch", "fixture-token")

        self.project.write_text("<Project><PropertyGroup><Version>2.6.1</Version></PropertyGroup></Project>", encoding="utf-8")
        self.assertEqual("2.6.1-beta.184.1", self.identity(latest_stable="2.6")["version"])
        self.project.write_text("<Project><PropertyGroup><Version>2.6.0</Version></PropertyGroup></Project>", encoding="utf-8")
        self.assertEqual("2.6.1-beta.184.1", self.identity(latest_stable="2.6")["version"])
        self.project.write_text("<Project><PropertyGroup><Version>2.5.9</Version></PropertyGroup></Project>", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "behind the latest stable release"):
            self.identity(latest_stable="2.6")
        self.project.write_text("<Project><PropertyGroup><Version>2.6</Version></PropertyGroup></Project>", encoding="utf-8")
        with self.assertRaises(ValueError):
            self.identity(latest_stable=None)


class ReleaseDocumentationTests(unittest.TestCase):
    def test_readme_release_refs_match_the_release_identity(self):
        root = Path(__file__).resolve().parents[2]
        readme = (root / "README.md").read_text(encoding="utf-8")
        instructions = readme.split("Build with GitHub Actions", 1)[1].split("</details>", 1)[0]
        stable = re.search(r"(?i)stable tag[^\n]*?`(v<version>)`", instructions)
        self.assertIsNotNone(stable, "Document the stable release tag and its version placeholder")
        project = root / "V-Notch.csproj"
        version = ET.parse(project).findtext("./PropertyGroup/Version")
        tag = re.sub(r"<version>", version, stable[1], flags=re.IGNORECASE)
        identity = release_identity(project, tag, "10", "1", "100", "a" * 40, None)
        self.assertEqual((tag, "false"), (identity["tag"], identity["prerelease"]))
        self.assertRegex(instructions, r"(?i)pushes to `main` or `master`[^.]*beta release tag")


if __name__ == "__main__":
    unittest.main()
