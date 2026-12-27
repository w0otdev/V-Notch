import json
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path


RUNNER = Path(__file__).resolve().parents[2] / "Tools/Invoke-TestShard.ps1"
PWSH = shutil.which("pwsh")


@unittest.skipUnless(PWSH, "PowerShell is required to exercise the shard runner")
class ShardAssignmentTests(unittest.TestCase):
    def test_each_module_runs_once_when_discovered_case_counts_differ(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "Cargo.toml").write_text("[workspace]\nmembers = []\n", encoding="utf-8")
            modules = [f"vnotch_core::module_{i:02}" for i in range(16)]
            (root / "tests.txt").write_text(
                "\n".join(f"{name}::works: test" for name in modules), encoding="utf-8"
            )
            harness = root / "run.ps1"
            harness.write_text(r"""
param($runner)
$ErrorActionPreference = 'Stop'
function cargo {
    if ($args -contains '--list') {
        $rows = @(Get-Content "$PSScriptRoot/tests.txt")
        if ($index % 2 -eq 1) { $rows += 'vnotch_core::module_00::extra_test: test' }
        $rows
    }
    $global:LASTEXITCODE = 0
}
foreach ($index in 0..3) {
    & $runner -ShardIndex $index -TotalShards 4 -ManifestPath "$PSScriptRoot/Cargo.toml" -ResultsDirectory $PSScriptRoot
}
""", encoding="utf-8")
            result = subprocess.run(
                [PWSH, "-NoProfile", "-File", str(harness), str(RUNNER)],
                capture_output=True, text=True, timeout=30,
            )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            assigned = []
            for plan_path in root.glob("shard-*.json"):
                plan = json.loads(plan_path.read_text(encoding="utf-8-sig"))
                assigned.extend(plan["modules"])
            self.assertCountEqual(assigned, modules)


if __name__ == "__main__":
    unittest.main()
