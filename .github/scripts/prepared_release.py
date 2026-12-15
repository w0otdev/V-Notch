"""Keep complete, immutable installer payloads for signing without another build."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess

from ci_reuse import api_get, output
from reuse_native_artifacts import SIGNING_FILES, git_inputs


DIRECTORY = Path("artifacts/prepared-release")
METADATA = "prepared-release.json"
VARIANTS = {"framework-dependent": "V-Notch-Setup.exe", "self-contained": "V-Notch-Setup-SelfContained.exe"}
# The original 2.6.1 payload predates the release tooling on master. Permit
# only the reviewed packaging and maintenance changes for this exact source.
PREPARED_261 = "c9e0b9c89d98f69586d6277c5c53174d58f4e78a"
ORIGINAL_NSIS = "100644 blob f3cacdec85d396e9dc02c530e69b2dd0811a3eb6"
SIGNING_NSIS = "100644 blob 1514d46d5981d1febb867b8da5817bc6084a8ae1"
REVIEWED_261 = {
    "V-Notch-Setup.nsi": SIGNING_NSIS,
    ".github/scripts/release_version.py": "100644 blob 60cc18368fbad44d006372375db587d7462323f9",
    ".github/scripts/test_release_version.py": "100644 blob 1bdf831126e094247d8bc94feae9b63bb607ec56",
    ".github/workflows/artifact-cleanup.yml": "100644 blob 58ae3be23e28a8f93b0786721fd238f03544323a",
    "Tools/Remove-OldActionArtifacts.ps1": "100644 blob 7a59379daa84211b00b549db998935de9f5206b6",
    ".gitignore": "100644 blob 957c34a2ff57065cf7e0aacf5096bbceb861802c",
}


def identity(env):
    source = env.get("PREPARED_SOURCE_SHA") or env["GITHUB_SHA"]
    if not re.fullmatch(r"[0-9a-f]{40}", source):
        raise ValueError("A complete preparation source commit is required.")
    variant = env["BUILD_VARIANT"]
    if variant not in VARIANTS:
        raise ValueError("Unknown prepared installer variant.")
    return {"schema": 1, "purpose": "unsigned-release", "repository": env["GITHUB_REPOSITORY"],
            "sha": source, "variant": variant, "version": env["RELEASE_VERSION"],
            "windowsVersion": env["WINDOWS_VERSION"], "informationalVersion": env["INFORMATIONAL_VERSION"]}


def inventory(directory):
    files = {}
    for path in sorted(directory.rglob("*")):
        if path.is_symlink():
            raise ValueError(f"Prepared artifacts cannot contain symbolic links: {path}")
        name = path.relative_to(directory).as_posix()
        if path.is_file() and name != METADATA:
            with path.open("rb") as stream:
                digest = hashlib.file_digest(stream, "sha256").hexdigest()
            files[name] = {"size": path.stat().st_size, "sha256": digest}
    return files


def require_files(files, variant):
    required = {VARIANTS[variant], VARIANTS[variant] + ".sha256",
                "payload/V-Notch.exe", "payload/vnotch_rust.dll", "payload/uninstall.exe",
                "payload/translation/VNotch.Translation.dll"}
    if not required <= files.keys() or any(files[name]["size"] <= 0 for name in required):
        raise ValueError("The prepared artifact must include the setup and complete application payload.")


def record(env, directory=DIRECTORY, payload=Path("release")):
    expected = identity(env)
    directory.mkdir(parents=True, exist_ok=True)
    shutil.copytree(payload, directory / "payload")
    files = inventory(directory)
    require_files(files, expected["variant"])
    (directory / METADATA).write_text(json.dumps({"identity": expected, "files": files}, indent=2), encoding="utf-8")
    print(f"Prepared {expected['variant']} {expected['version']} at {expected['sha']}: {len(files)} files.")


def restore(env, directory=DIRECTORY, payload=Path("release")):
    document = json.loads((directory / METADATA).read_text(encoding="utf-8"))
    expected = identity(env)
    if document.get("identity") != expected:
        raise ValueError("Prepared artifact repository, source, variant or version does not match this signing run.")
    actual = inventory(directory)
    if actual != document.get("files"):
        raise ValueError("Prepared artifact file inventory or SHA-256 checksums do not match.")
    require_files(actual, expected["variant"])
    # Refuse to merge with another build or replace files modified by signing.
    shutil.copytree(directory / "payload", payload)
    print(f"Restored verified {expected['variant']} payload from {expected['sha']}; no application or Rust build.")


def matching_source(sha):
    if not re.fullmatch(r"[0-9a-f]{40}", sha):
        return False
    subprocess.run(["git", "fetch", "--no-tags", "--depth=1", "origin", sha], check=True)
    original = git_inputs(sha)
    current = git_inputs("HEAD")
    if sha == PREPARED_261 and original.get("V-Notch-Setup.nsi") == ORIGINAL_NSIS:
        for path, approved in REVIEWED_261.items():
            if current.get(path) == approved:
                original[path] = approved
    return all(original.get(path) == current.get(path)
               for path in (original.keys() | current.keys()) - SIGNING_FILES)


def resolve(env, api=api_get, matches=matching_source):
    run_id = env.get("PREPARED_RUN_ID", "")
    if not re.fullmatch(r"[1-9][0-9]*", run_id):
        raise ValueError("Prepared run ID must be a positive integer.")
    if env.get("GITHUB_EVENT_NAME") != "workflow_dispatch" or env.get("PREPARE_ONLY") == "true":
        raise ValueError("Prepared artifacts can only be consumed by a separate manual signing request.")
    expected = identity(env)
    prefix = f"repos/{expected['repository']}/actions/runs/{run_id}"
    run = api(prefix)
    if (run.get("event") != "workflow_dispatch" or run.get("path") != ".github/workflows/release.yml"
            or run.get("head_repository", {}).get("full_name") != expected["repository"]
            or run.get("head_branch") not in {"development", "main", "master"}
            or run.get("status") != "completed" or run.get("conclusion") != "success"):
        raise ValueError("Preparation must be a successful trusted workflow.")
    source = run.get("head_sha", "")
    if not re.fullmatch(r"[0-9a-f]{40}", source) or (source != expected["sha"] and not matches(source)):
        raise ValueError("Application, packaging or native sources changed since preparation.")
    attempt = str(run.get("run_attempt", ""))
    if not re.fullmatch(r"[1-9][0-9]*", attempt):
        raise ValueError("Missing preparation run attempt.")
    name = f"prepared-release-{expected['variant']}-{attempt}"
    document = api(prefix + "/artifacts?per_page=100")
    matches = [artifact for artifact in document["artifacts"]
               if artifact.get("name") == name and not artifact.get("expired", True)]
    if document.get("total_count", 0) > 100 or len(matches) != 1 or matches[0].get("size_in_bytes", 0) <= 0:
        raise ValueError("A unique, unexpired prepared release artifact is required.")
    return {"artifact-name": name, "source-sha": source,
            "informational-version": f"{expected['version']}+build.{run_id}.{attempt}.sha.{source}"}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("record", "restore", "resolve"))
    args = parser.parse_args()
    if args.mode == "resolve":
        for name, value in resolve(os.environ).items():
            output(name, value)
    elif args.mode == "record":
        record(os.environ)
    else:
        restore(os.environ)


if __name__ == "__main__":
    main()
