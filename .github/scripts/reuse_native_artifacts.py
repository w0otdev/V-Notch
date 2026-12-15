"""Reuse tested native binaries from a trusted push with identical native inputs."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys

from ci_reuse import JOB_NAMES, OUTPUTS, api_get, output, relevant


WORKFLOW = ".github/workflows/ci.yml"
# These files only run after the native outputs have been built and validated.
SIGNING_FILES = {
    ".github/workflows/release.yml", ".github/scripts/prepared_release.py",
    ".github/scripts/test_prepared_release.py", ".github/scripts/signing_metadata.py",
    ".github/scripts/test_signpath_artifacts.py", ".github/scripts/test_translation_runtime_build.py",
    ".github/scripts/reuse_native_artifacts.py", "scripts/Build-SignPathInstaller.ps1",
    "scripts/SignPath-Payload.xml", "scripts/SignPath-Installer.xml", "scripts/SignPath-Extractor.xml",
    "scripts/b.ps1", "README.md", "docs/CODE_SIGNING_POLICY.md", "docs/CODE_SIGNING_POLICY_VI.md",
}
REUSE_FILES = SIGNING_FILES | {WORKFLOW, "V-Notch-Setup.nsi",
                               ".github/scripts/test_reuse_native_artifacts.py", "scripts/Assert-SignPathArtifacts.ps1"}
REUSE_STEPS = {"Resolve reusable native artifacts", "Select native validation outputs"}
ARTIFACTS = {"tested-native", "tested-native-hooks"}
TRUSTED_BRANCHES = {"development", "main", "master"}


def trusted_branch(env, event):
    if env.get("GITHUB_WORKFLOW") == "Release Installer" and env.get("GITHUB_EVENT_NAME") == "workflow_dispatch":
        branch = env.get("GITHUB_REF", "").removeprefix("refs/heads/")
        return branch if branch in TRUSTED_BRANCHES else None
    if env.get("GITHUB_WORKFLOW") != "CI":
        return None
    if env.get("GITHUB_EVENT_NAME") == "push":
        branch = env.get("GITHUB_REF", "").removeprefix("refs/heads/")
        return branch if branch in TRUSTED_BRANCHES else None
    if env.get("GITHUB_EVENT_NAME") == "pull_request":
        head = event.get("pull_request", {}).get("head", {})
        if head.get("repo", {}).get("full_name") == env["GITHUB_REPOSITORY"]:
            branch = head.get("ref")
            return branch if branch in TRUSTED_BRANCHES else None
    return None


def build_commands(workflow):
    match = re.search(r"(?ms)^  native-artifact:\n(.*?)(?=^  [a-z][\w-]*:|\Z)", workflow)
    if not match:
        raise ValueError("Missing native artifact job")
    job = match[1]
    commands = [job.split("    steps:\n", 1)[0]]
    for step in job.split("\n      - "):
        if step.splitlines()[0].removeprefix("name: ") in REUSE_STEPS:
            continue
        run = re.search(r"(?m)^(?: {8})?run: (.*)$", step)
        if not run:
            continue
        command = run[1]
        if command == "|":
            command = "\n".join(line[10:] for line in step[run.end():].splitlines()
                                if line.startswith("          "))
        commands.append(command)
    return commands


def native_inputs(entries):
    return {path: identity for path, identity in entries.items()
            if path not in REUSE_FILES and relevant("native", path, {})}


def git_inputs(revision):
    listing = subprocess.check_output(["git", "ls-tree", "-rz", revision]).decode("utf-8")
    return dict(reversed(item.split("\t", 1)) for item in listing.split("\0") if item)


def matching_inputs(sha):
    if not re.fullmatch(r"[0-9a-f]{40}", sha):
        raise ValueError("Invalid source commit")
    # Hosted checkouts are shallow. Fetch only the authenticated candidate commit.
    subprocess.run(["git", "fetch", "--no-tags", "--depth=1", "origin", sha], check=True)
    if native_inputs(git_inputs(sha)) != native_inputs(git_inputs("HEAD")):
        return False
    source_workflow = subprocess.check_output(["git", "show", f"{sha}:{WORKFLOW}"]).decode("utf-8")
    return build_commands(source_workflow) == build_commands(Path(WORKFLOW).read_text(encoding="utf-8"))


def find_source(env, branch, api=api_get, matches=matching_inputs):
    prefix = f"repos/{env['GITHUB_REPOSITORY']}/actions"
    runs = api(f"{prefix}/workflows/ci.yml/runs?event=push&branch={branch}&per_page=10")["workflow_runs"]
    for run in runs:
        if str(run["id"]) == env["GITHUB_RUN_ID"]:
            continue
        if (run.get("event") != "push" or run.get("path") != WORKFLOW
                or run.get("head_branch") != branch
                or run.get("head_repository", {}).get("full_name") != env["GITHUB_REPOSITORY"]):
            continue
        jobs = api(f"{prefix}/runs/{run['id']}/jobs?filter=latest&per_page=100")
        native = [job for job in jobs["jobs"] if job.get("name") == JOB_NAMES["native"]]
        if jobs.get("total_count", 0) > 100 or len(native) != 1:
            continue
        job = native[0]
        if job.get("status") != "completed":
            continue
        if job.get("conclusion") != "success":
            # A newer native failure must not be hidden by an older artifact.
            return None
        if job.get("head_sha") != run["head_sha"] or not matches(run["head_sha"]):
            continue
        artifacts = api(f"{prefix}/runs/{run['id']}/artifacts?per_page=100")
        available = [artifact["name"] for artifact in artifacts["artifacts"]
                     if artifact["name"] in ARTIFACTS and not artifact.get("expired", True)]
        if len(available) == len(ARTIFACTS) and set(available) == ARTIFACTS:
            return run["id"]
    return None


def select_outputs(env):
    cached = env.get("CACHED_NATIVE_HIT") == "true"
    source = env.get("NATIVE_SOURCE_RUN", "")
    if source:
        if not source.isdecimal():
            raise ValueError("Invalid native source run")
        for name in OUTPUTS["native"]:
            path = Path(name)
            if path.is_symlink() or not path.is_file() or path.stat().st_size == 0:
                raise ValueError(f"Missing native artifact: {name}")
        for name, flags in ((OUTPUTS["native"][0], []),
                            (OUTPUTS["native"][2], ["--test-hooks"])):
            subprocess.run([sys.executable, ".github/scripts/check_ffi_exports.py", "--dll", name, *flags],
                           check=True)
        message = (f"Reused tested native artifacts from https://github.com/{env['GITHUB_REPOSITORY']}"
                   f"/actions/runs/{source}: identical native inputs and build commands; no Rust compilation.")
        print(message)
        if env.get("GITHUB_STEP_SUMMARY"):
            with open(env["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as summary:
                summary.write(message + "\n\n")
    output("hit", str(cached or bool(source)).lower())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("resolve", "select"))
    args = parser.parse_args()
    env = os.environ
    if args.mode == "select":
        select_outputs(env)
        return
    event = json.loads(Path(env["GITHUB_EVENT_PATH"]).read_text(encoding="utf-8"))
    branch = trusted_branch(env, event)
    source = find_source(env, branch) if branch else None
    output("run-id", str(source) if source else "")
    print(f"Native artifact source: {source or 'none; native verification is required'}")


if __name__ == "__main__":
    main()
