import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import unittest
import xml.etree.ElementTree as ET

from reuse_native_artifacts import SIGNING_FILES, native_inputs
from signing_metadata import version_resource


ROOT = Path(__file__).resolve().parents[2]
PWSH = shutil.which("pwsh")


class SignPathArtifactTests(unittest.TestCase):
    def test_required_metadata_covers_only_project_files(self):
        configurations = {"Payload": {"V-Notch.exe", "vnotch_rust.dll", "uninstall.exe"},
                          "Installer": {"V-Notch-Setup.exe"}}
        for name, files in configurations.items():
            root = ET.parse(ROOT / f"scripts/SignPath-{name}.xml").getroot()
            parameter = root.find("./{*}parameters/{*}parameter")
            self.assertEqual({"name": "version", "required": "true"}, parameter.attrib)
            entries = root.findall("./{*}zip-file/{*}pe-file")
            self.assertEqual(files, {entry.get("path") for entry in entries})
            for entry in entries:
                self.assertEqual("V-Notch", entry.get("product-name"))
                self.assertEqual("${version}", entry.get("product-version"))
                self.assertIsNotNone(entry.find("{*}authenticode-sign"))

    def test_signing_uses_same_version_and_only_native_nsis_packaging(self):
        workflow = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        self.assertEqual(2, workflow.count('version: "${{ env.PRODUCT_VERSION }}"'))
        self.assertNotIn("artifact-configuration-slug: extractor", workflow)
        self.assertNotIn("PACKED_PAYLOAD", (ROOT / "V-Notch-Setup.nsi").read_text(encoding="utf-8"))
        self.assertLess(workflow.index("prepared_release.py restore"), workflow.index("signing_metadata.py"))
        self.assertLess(workflow.index("signing_metadata.py"), workflow.index("Upload unsigned payload"))
        self.assertIn("[Code signing policy]", workflow)
        self.assertLess(workflow.index("Get-AuthenticodeSignature"), workflow.index("signing_metadata.py"))

    def test_manual_signing_forwards_prepared_run_only_when_requested(self):
        script = (ROOT / "scripts/b.ps1").read_text(encoding="utf-8")
        self.assertIn('if ($PreparedRunId)', script)
        self.assertIn('"prepared-run-id=$PreparedRunId"', script)
        self.assertIn("scripts/b.ps1", SIGNING_FILES)

    def test_version_resource_retains_build_identity_and_distinguishes_dll(self):
        version = "2.6.1+build.123.1.sha." + "a" * 40
        for filename, kind in (("vnotch_rust.dll", 2), ("uninstall.exe", 1)):
            resource = version_resource(filename, version, "2.6.1.0")
            self.assertEqual(len(resource), struct.unpack_from("<H", resource)[0])
            fixed = struct.unpack_from("<13I", resource, 40)
            self.assertEqual((0xFEEF04BD, 65536, 131078, 65536, 131078, 65536), fixed[:6])
            self.assertEqual(kind, fixed[9])
            for value in ("V-Notch", version, filename, "2.6.1.0"):
                self.assertIn((value + "\0").encode("utf-16le"), resource)
        for invalid in ("1.2", "1.2.3.65536", "1.2.-3.4"):
            with self.assertRaises(ValueError):
                version_resource("uninstall.exe", version, invalid)

    def test_signing_verification_changes_do_not_change_native_build_inputs(self):
        before = {"rust/src/lib.rs": "same", "scripts/Assert-SignPathArtifacts.ps1": "before"}
        after = {**before, "scripts/Assert-SignPathArtifacts.ps1": "after",
                 ".github/scripts/test_signpath_artifacts.py": "new-test"}
        self.assertEqual(native_inputs(before), native_inputs(after))
        self.assertNotEqual(native_inputs(before), native_inputs({**before, "rust/src/lib.rs": "changed"}))

    @unittest.skipUnless(PWSH, "PowerShell is required")
    def test_test_certificate_trust_is_rejected_outside_disposable_hosted_runners(self):
        for actions, runner in (("false", "github-hosted"), ("true", "self-hosted"), ("", "")):
            with self.subTest(actions=actions, runner=runner), tempfile.TemporaryDirectory() as directory:
                path = Path(directory) / "unsigned.exe"
                path.write_bytes(b"unsigned fixture")
                result = subprocess.run(
                    [PWSH, "-NoProfile", "-NonInteractive", "-File", str(ROOT / "scripts/Assert-SignPathArtifacts.ps1"),
                     "-Path", str(path), "-TestSigning"],
                    env={**os.environ, "GITHUB_ACTIONS": actions, "RUNNER_ENVIRONMENT": runner},
                    capture_output=True, text=True, timeout=15,
                    creationflags=0x08000000 if os.name == "nt" else 0,
                )
                self.assertNotEqual(0, result.returncode)
                self.assertIn("Test certificate trust is allowed only on a GitHub-hosted", result.stderr)

    @unittest.skipUnless(PWSH and os.name == "nt", "Windows Authenticode is required")
    def test_production_verification_still_rejects_unsigned_artifacts(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "unsigned.exe"
            path.write_bytes(b"unsigned fixture")
            result = subprocess.run(
                [PWSH, "-NoProfile", "-NonInteractive", "-File", str(ROOT / "scripts/Assert-SignPathArtifacts.ps1"),
                 "-Path", str(path)], capture_output=True, text=True, timeout=15, creationflags=0x08000000,
            )
            self.assertNotEqual(0, result.returncode)
            self.assertIn("Missing Authenticode signing certificate", result.stderr)


if __name__ == "__main__":
    unittest.main()
