"""Preserve timestamps of unchanged tracked inputs alongside CI build outputs."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import time


def restore_input_timestamps(root: Path, manifest: Path, pathspecs=()) -> int:
    root = root.resolve()
    previous = json.loads(manifest.read_text(encoding="utf-8")) if manifest.exists() else {}
    files = previous.get("files", {}) if previous.get("root") == str(root) else {}
    tracked = subprocess.run(
        ["git", "-C", str(root), "ls-files", "-z", "--", *pathspecs],
        check=True, capture_output=True,
    ).stdout.decode("utf-8").split("\0")
    current = {}
    restored = 0
    now = time.time_ns()
    for name in tracked:
        if not name:
            continue
        path = root / name
        if path.is_symlink() or not path.is_file():
            continue
        stat = path.stat()
        with path.open("rb") as source:
            digest = hashlib.file_digest(source, "sha256").hexdigest()
        cached = files.get(name, {})
        if cached.get("sha256") == digest:
            modified = min(int(cached["mtime_ns"]), now)
            restored += 1
        else:
            # Changed inputs must remain newer than any restored build output.
            modified = now
        os.utime(path, ns=(stat.st_atime_ns, modified))
        current[name] = {"sha256": digest, "mtime_ns": path.stat().st_mtime_ns}

    # Snapshot before building: a failed build must not make older outputs look current.
    manifest.parent.mkdir(parents=True, exist_ok=True)
    manifest.write_text(json.dumps({"root": str(root), "files": current}), encoding="utf-8")
    return restored


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("pathspec", nargs="*")
    args = parser.parse_args()
    count = restore_input_timestamps(Path.cwd(), args.manifest, args.pathspec)
    print(f"Restored timestamps for {count} unchanged build inputs.")
