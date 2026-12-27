"""Exercise pre-push command routing without compiling or touching real outputs."""

import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
POWERSHELL = shutil.which("pwsh") or shutil.which("powershell.exe")


@unittest.skipUnless(POWERSHELL, "PowerShell is required to exercise the hook")
class PrePushPathsTests(unittest.TestCase):
    def run_hook(self, *options, changed_files=("rust/crates/vnotch-core/src/lib.rs",), reject_locale=False):
        with tempfile.TemporaryDirectory(prefix="vnotch-pre-push-") as temporary:
            root = Path(temporary)
            (root / "Tools").mkdir()
            shutil.copyfile(ROOT / "Tools/Test-PrePush.ps1", root / "Tools/Test-PrePush.ps1")
            (root / "Tools/Assert-ModelAssets.ps1").write_text("$global:LASTEXITCODE = 0", encoding="utf-8")
            diff_output = "; ".join(f"'{p}'" for p in changed_files)
            harness = root / "invoke.ps1"
            harness.write_text(f"""
param([switch]$Full, [switch]$SkipBuild, [switch]$RejectLocale)
$ErrorActionPreference = 'Stop'
$global:commands = [Collections.Generic.List[object]]::new()
function global:git {{
    $global:LASTEXITCODE = 0
    if ($args[0] -eq 'diff') {{ {diff_output} }}
}}
function global:python {{ $global:LASTEXITCODE = 9009 }} # Windows Store alias
$global:pythonCalls = [Collections.Generic.List[string]]::new()
function global:python3 {{
    $global:pythonCalls.Add($args[0])
    $global:LASTEXITCODE = 0
    if ($RejectLocale -and $args[0] -eq 'Tools/validate_locales.py') {{ $global:LASTEXITCODE = 1 }}
}}
function global:cargo {{
    $global:commands.Add(@($args | ForEach-Object {{ "$_" }}))
    $global:LASTEXITCODE = 0
}}
& "$PSScriptRoot/Tools/Test-PrePush.ps1" -BaseRef fixture -Full:$Full -SkipBuild:$SkipBuild
$expectedPythonCalls = if ($Full) {{ '-c,Tools/validate_locales.py,-m' }} else {{ '-c,Tools/validate_locales.py' }}
if (($global:pythonCalls -join ',') -ne $expectedPythonCalls) {{ throw "Unexpected Python invocations: $($global:pythonCalls -join ',')" }}
ConvertTo-Json -InputObject @($global:commands) -Depth 5 |
    Set-Content -LiteralPath "$PSScriptRoot/commands.json" -Encoding utf8
""", encoding="utf-8")
            result = subprocess.run(
                [POWERSHELL, "-NoProfile", "-File", str(harness), *options,
                 *(["-RejectLocale"] if reject_locale else [])],
                cwd=root, capture_output=True, text=True, timeout=30,
                creationflags=0x08000000 if sys.platform == "win32" else 0,
            )
            if reject_locale:
                self.assertNotEqual(0, result.returncode)
                self.assertIn("Step failed (1): Validate locales", result.stdout + result.stderr)
                self.assertNotIn("Lint Rust workspace", result.stdout)
                return []
            self.assertEqual(0, result.returncode, result.stdout + result.stderr)
            raw = (root / "commands.json").read_text(encoding="utf-8-sig").strip()
            commands = json.loads(raw) if raw else []
            if commands and isinstance(commands[0], str):
                commands = [commands]
            return commands

    def test_affected_crate_runs_fmt_clippy_and_targeted_cargo_test(self):
        commands = self.run_hook(changed_files=("rust/crates/vnotch-core/src/lib.rs",))
        self.assertEqual(["fmt", "clippy", "test"], [command[0] for command in commands])
        self.assertIn("--check", commands[0])
        self.assertIn("-D", commands[1])
        self.assertIn("warnings", commands[1])
        self.assertIn("-p", commands[2])
        self.assertIn("vnotch-core", commands[2])

    def test_shared_workspace_manifest_change_runs_full_workspace_tests(self):
        commands = self.run_hook(changed_files=("rust/Cargo.toml",))
        self.assertEqual(["fmt", "clippy", "test"], [command[0] for command in commands])
        self.assertIn("--workspace", commands[2])

    def test_full_suite_runs_workspace_fmt_clippy_and_tests(self):
        commands = self.run_hook("-Full")
        self.assertEqual(["fmt", "clippy", "test"], [command[0] for command in commands])
        self.assertIn("--workspace", commands[-1])

    def test_rejected_locale_stops_the_hook_after_interpreter_fallback(self):
        self.run_hook(reject_locale=True)

    def test_skip_build_skips_fmt_and_clippy_and_runs_tests(self):
        commands = self.run_hook("-SkipBuild")
        self.assertEqual(["test"], [command[0] for command in commands])
        self.assertIn("vnotch-core", commands[0])


if __name__ == "__main__":
    unittest.main()
