import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
import unittest
from unittest.mock import patch

from build_cache import restore_input_timestamps


class BuildCacheTests(unittest.TestCase):
    def restore(self, root, manifest, names):
        tracked = ("\0".join(names) + "\0").encode("utf-8")
        with patch("build_cache.subprocess.run", return_value=subprocess.CompletedProcess([], 0, stdout=tracked)):
            return restore_input_timestamps(root, manifest)

    def test_checkout_timestamps_are_restored_only_for_unchanged_content(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / "unchanged ü.cpp"
            changed = root / "changed.cpp"
            source.write_text("before", encoding="utf-8")
            changed.write_text("before", encoding="utf-8")
            manifest = root / ".cache/inputs.json"
            names = [source.name, changed.name]
            self.restore(root, manifest, names)
            original_time = source.stat().st_mtime_ns
            checkout_time = original_time + 10_000_000_000
            os.utime(source, ns=(checkout_time, checkout_time))
            changed.write_text("after!", encoding="utf-8")
            os.utime(changed, ns=(1_000_000_000, 1_000_000_000))
            before_restore = time.time_ns()

            self.assertEqual(1, self.restore(root, manifest, names))
            self.assertEqual(original_time, source.stat().st_mtime_ns)
            self.assertGreaterEqual(changed.stat().st_mtime_ns, before_restore - 100)
            self.assertEqual("after!", changed.read_text(encoding="utf-8"))

    def test_added_and_deleted_files_update_the_snapshot(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            deleted = root / "deleted.cpp"
            deleted.write_text("old", encoding="utf-8")
            manifest = root / ".cache/inputs.json"
            self.restore(root, manifest, [deleted.name])
            deleted.unlink()
            added = root / "added.cpp"
            added.write_text("new", encoding="utf-8")

            self.assertEqual(0, self.restore(root, manifest, [deleted.name, added.name]))
            self.assertEqual([added.name], list(json.loads(manifest.read_text(encoding="utf-8"))["files"]))

    def test_input_from_a_failed_build_stays_newer_than_older_output(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / "broken.cpp"
            source.write_text("invalid source", encoding="utf-8")
            output = root / "old.exe"
            output.write_bytes(b"old build")
            os.utime(output, ns=(1_000_000_000, 1_000_000_000))
            manifest = root / ".cache/inputs.json"
            self.restore(root, manifest, [source.name])

            self.assertEqual(1, self.restore(root, manifest, [source.name]))
            self.assertGreater(source.stat().st_mtime_ns, output.stat().st_mtime_ns)

    def test_cache_from_another_workspace_does_not_restore_old_timestamps(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / "input.cpp"
            source.write_text("same content", encoding="utf-8")
            manifest = root / ".cache/inputs.json"
            self.restore(root, manifest, [source.name])
            cached = json.loads(manifest.read_text(encoding="utf-8"))
            cached["root"] = str(root / "another-workspace")
            manifest.write_text(json.dumps(cached), encoding="utf-8")
            os.utime(source, ns=(1_000_000_000, 1_000_000_000))

            self.assertEqual(0, self.restore(root, manifest, [source.name]))
            self.assertGreater(source.stat().st_mtime_ns, 1_000_000_000)


if __name__ == "__main__":
    unittest.main()
