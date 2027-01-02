"""Run the translation build's cache check with inherited PowerShell module paths."""

import hashlib
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
WINDOWS_POWERSHELL = shutil.which("powershell.exe")
POWERSHELL_CORE = shutil.which("pwsh")
INPUTS = (
    "scripts/Build-TranslationRuntime.ps1",
    "Tools/TranslationRuntime/CMakeLists.txt",
    "Tools/TranslationRuntime/sentencepiece.json",
    "Tools/TranslationRuntime/LiteTranslationRuntime.cpp",
    "Tools/TranslationRuntime/LiteTranslationAbi.h",
    "Tools/TranslationRuntime/LiteTranslationChunks.h",
)
RUNTIME_FILES = (
    "VNotch.Translation.dll", "ctranslate2.dll", "libiomp5md.dll",
    "msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll",
)


class InstallerRuntimeTests(unittest.TestCase):
    def test_cpu_runtime_is_published_separately(self):
        staging = (ROOT / "scripts/Stage-ReleasePayload.ps1").read_text(encoding="utf-8")
        workflow = (ROOT / ".github/workflows/llama-runtime.yml").read_text(encoding="utf-8")
        self.assertNotIn("Stage-MlRuntime.ps1", staging)
        self.assertIn("Stage-MlRuntime.ps1", workflow)
        self.assertIn("gh release upload", workflow)
        self.assertIn("'avx2', 'noavx'", workflow)

    def test_smart_crop_runtime_is_not_staged(self):
        script = (ROOT / "scripts/Stage-MlRuntime.ps1").read_text(encoding="utf-8")
        for name in ("onnxruntime.dll", "DirectML.dll"):
            self.assertNotIn(f"OutputPath  = '{name}'", script)
        self.assertIn("LLamaSharp.Backend.Cpu", script)

    def test_native_installer_excludes_only_the_retired_managed_notices(self):
        staging = (ROOT / "scripts/Stage-ReleasePayload.ps1").read_text(encoding="utf-8")
        self.assertIn("-ExcludedPaths @('Licenses/LLamaSharp-Managed-Dependencies.txt')", staging)
        installer = (ROOT / "V-Notch-Setup.nsi").read_text(encoding="utf-8")
        self.assertRegex(installer, r"SetCompress auto\s+File /oname=extract-payload\.exe")

    def test_local_and_artifact_installer_builds_stage_and_verify_translation(self):
        script = (ROOT / "scripts/b.ps1").read_text(encoding="utf-8")
        before_stage, sep, after_stage = script.rpartition("Stage-ReleasePayload.ps1")
        self.assertTrue(sep, "scripts/b.ps1 must invoke Stage-ReleasePayload.ps1")
        self.assertRegex(
            before_stage,
            r"(?m)^\s*& \(Join-Path \$scriptDir 'Build-TranslationRuntime\.ps1'\) -Root \$repoRoot$",
        )
        before_signing = after_stage.split("if ($CertificateThumbprint)", 1)[0]
        self.assertIn('Join-Path $publishDir "translation/$name"', before_signing)
        on_demand = {"ctranslate2.dll", "libiomp5md.dll"}
        for name in set(RUNTIME_FILES) - on_demand:
            with self.subTest(name=name):
                self.assertIn("'" + name + "'", before_signing)
        staging = (ROOT / "scripts/Stage-ReleasePayload.ps1").read_text(encoding="utf-8")
        for name in on_demand:
            with self.subTest(name=name):
                self.assertNotIn(name, staging)
                self.assertNotIn(name, before_signing)
        self.assertIn("Copy-DirectoryFiles -SourceRoot $translationSource -DestinationRoot $translationDestination -AllowedExtensions @('.txt')", staging)


@unittest.skipUnless(sys.platform == "win32" and WINDOWS_POWERSHELL and POWERSHELL_CORE,
                     "Windows PowerShell and PowerShell Core are required")
class TranslationRuntimeBuildTests(unittest.TestCase):
    def test_cached_build_prefers_windows_powershell_modules_over_inherited_core_modules(self):
        core = subprocess.run(
            [POWERSHELL_CORE, "-NoProfile", "-Command", "$PSHOME"],
            capture_output=True, text=True, check=True, timeout=15, creationflags=0x08000000,
        )
        core_modules = Path(core.stdout.strip()) / "Modules"
        with tempfile.TemporaryDirectory(prefix="vnotch translation build ") as temporary:
            root = Path(temporary)
            for name in INPUTS:
                target = root / name
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(ROOT / name, target)
            output = root / "Tools/TranslationRuntime/out"
            output.mkdir(parents=True)
            signature = ":".join(hashlib.sha256((root / name).read_bytes()).hexdigest().upper()
                                 for name in INPUTS)
            (output / "build.signature").write_text(signature, encoding="ascii")
            for name in RUNTIME_FILES:
                (output / name).write_bytes(b"cached runtime fixture")
            harness = root / "invoke.ps1"
            # Preserve the parent's PSModulePath, putting PowerShell 7 modules
            # before Windows PowerShell's, to verify Windows PowerShell isolation.
            harness.write_text(r'''
param([string]$CoreModules)
$ErrorActionPreference = 'Stop'
$env:PSModulePath = $CoreModules + [IO.Path]::PathSeparator + (Join-Path $PSHOME 'Modules')
& "$PSScriptRoot/scripts/Build-TranslationRuntime.ps1" -Root $PSScriptRoot
''', encoding="utf-8")
            result = subprocess.run(
                [WINDOWS_POWERSHELL, "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(harness),
                 "-CoreModules", str(core_modules)],
                cwd=root, capture_output=True, text=True, timeout=30,
                creationflags=0x08000000,
            )
            self.assertEqual(0, result.returncode, result.stdout + result.stderr)
            self.assertEqual(signature, (output / "build.signature").read_text(encoding="ascii"))
            self.assertFalse((root / ".cache").exists(), "Cached builds must not download or compile")
            for name in RUNTIME_FILES:
                self.assertEqual(b"cached runtime fixture", (output / name).read_bytes())


if __name__ == "__main__":
    unittest.main()
