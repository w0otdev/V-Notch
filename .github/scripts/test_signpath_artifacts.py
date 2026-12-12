import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

from reuse_native_artifacts import native_inputs


ROOT = Path(__file__).resolve().parents[2]
PWSH = shutil.which("pwsh")


class SignPathArtifactTests(unittest.TestCase):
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
