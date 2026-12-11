"""Keep generated test-report artifacts out of the application's default items."""

import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
DOTNET = shutil.which("dotnet")


@unittest.skipUnless(DOTNET, "The .NET SDK is required to evaluate project items")
class ProjectItemsTests(unittest.TestCase):
    def test_test_results_are_excluded_without_removing_application_items(self):
        with tempfile.TemporaryDirectory(prefix="vnotch-project-items-") as temporary:
            root = Path(temporary)
            for name in ("V-Notch.csproj", "Directory.Build.props"):
                shutil.copyfile(ROOT / name, root / name)

            fixtures = (
                "App.xaml.cs",
                "Windows/MainWindow.xaml",
                "Windows/MainWindow.xaml.cs",
                "TestResults/FailedOnly/build/obj/V-Notch/release_win-x64/App.g.cs",
                "TestResults/FailedOnly/build/obj/V-Notch/release_win-x64/Windows/MainWindow.g.cs",
                "TestResults/FailedOnly/build/obj/V-Notch/release_win-x64/Windows/SettingsWindow.g.cs",
                "TestResults/FailedOnly/build/obj/V-Notch/release_win-x64/V-Notch.AssemblyInfo.cs",
                "TestResults/FailedOnly/build/obj/V-Notch/release_win-x64/Window.xaml",
                "TestResults/FailedOnly/build/obj/V-Notch/release_win-x64/Strings.resx",
                "TestResults/FailedOnly/results.trx",
            )
            for name in fixtures:
                fixture = root / name
                fixture.parent.mkdir(parents=True, exist_ok=True)
                fixture.touch()

            for configuration in ("Debug", "Release"):
                with self.subTest(configuration=configuration):
                    # Evaluation only: no targets, restore, or compilation.
                    result = subprocess.run(
                        [DOTNET, "msbuild", "V-Notch.csproj",
                         f"-p:Configuration={configuration}",
                         "-getItem:Compile,Page,EmbeddedResource,None"],
                        cwd=root, capture_output=True, text=True, timeout=30,
                        creationflags=0x08000000 if sys.platform == "win32" else 0,
                    )
                    self.assertEqual(0, result.returncode, result.stdout + result.stderr)
                    items = json.loads(result.stdout)["Items"]
                    paths = {
                        kind: {item["Identity"].replace("\\", "/") for item in entries}
                        for kind, entries in items.items()
                    }
                    self.assertIn("App.xaml.cs", paths["Compile"])
                    self.assertIn("Windows/MainWindow.xaml.cs", paths["Compile"])
                    self.assertIn("Windows/MainWindow.xaml", paths["Page"])
                    for kind, entries in paths.items():
                        leaked = sorted(path for path in entries if path.startswith("TestResults/"))
                        self.assertEqual([], leaked, f"Test report artifacts included in {kind}")


if __name__ == "__main__":
    unittest.main()
