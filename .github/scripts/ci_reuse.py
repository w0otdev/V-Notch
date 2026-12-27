"""Reuse successful CI jobs only for identical inputs, runner image and UTC day."""

import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import subprocess
import urllib.request


JOB_NAMES = {
    "native": "Build tested native artifact",
    "desktop": "Desktop integration tests",
    "validation": "Windows validation",
}
OUTPUTS = {
    "native": [
        "rust/target/release/V-Notch.exe",
        "rust/target/release/vnotch-uninstall.exe",
    ],
    "desktop": ["artifacts/desktop-test-results/desktop-integration.json"],
    "validation": ["artifacts/package-audit.json"],
}
NON_NATIVE_PATHS = {
    "V-Notch-Setup.nsi",
    "README.md",
    "README_VI.md",
    "CONTRIBUTING.md",
    "GLOBAL_RELEASE_AUDIT.md",
    "DEVOPS_PIPELINE_AUDIT.md",
}


def relevant(kind, path):
    # Pipeline, build metadata, fixtures and unknown files always invalidate results.
    if kind == "native":
        if path.startswith((
            "rust/",
            "Tools/TranslationRuntime/",
            "Locales/",
            "Assets/",
            "Security/",
            "Tests/golden/",
            ".github/",
        )):
            return True
        if path in NON_NATIVE_PATHS or (path.startswith("Tests/") and path.endswith(".ps1")):
            return False
        return True
    return True


def fingerprint(kind, entries, environment):
    inputs = sorted((path, identity) for path, identity in entries.items() if relevant(kind, path))
    data = json.dumps([kind, environment, inputs], sort_keys=True, separators=(",", ":")).encode()
    return hashlib.sha256(data).hexdigest()


def tracked_inputs(root):
    listing = subprocess.run(["git", "ls-tree", "-rz", "HEAD"], cwd=root,
                             check=True, capture_output=True).stdout
    entries = {}
    for item in listing.split(b"\0"):
        if item:
            identity, path = item.decode("utf-8").split("\t", 1)
            entries[path] = identity
    return entries


def enabled(env):
    return (env.get("GITHUB_EVENT_NAME") == "push"
            and env.get("GITHUB_REF") in ("refs/heads/development", "refs/heads/main", "refs/heads/master")
            and env.get("GITHUB_WORKFLOW") == "CI")


def output(name, value):
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as stream:
        stream.write(f"{name}<<CI_REUSE_VALUE\n{value}\nCI_REUSE_VALUE\n")


def proof_path(root, kind):
    return root / "artifacts" / "ci-reuse" / f"{kind}.json"


def artifact_files(root, kind):
    result = {}
    for pattern in OUTPUTS[kind]:
        matches = sorted(root.glob(pattern))
        if not matches:
            raise ValueError(f"Missing reusable output: {pattern}")
        for path in matches:
            if path.is_symlink() or not path.is_file() or not path.resolve().is_relative_to(root.resolve()):
                raise ValueError("Reusable output must be a regular file inside the workspace")
            with path.open("rb") as source:
                result[path.relative_to(root).as_posix()] = hashlib.file_digest(source, "sha256").hexdigest()
    return result


def clear_outputs(root, kind):
    # A rejected/partial cache must not contaminate newly collected evidence.
    for pattern in OUTPUTS[kind]:
        for path in root.glob(pattern):
            if not path.resolve().is_relative_to(root.resolve()):
                raise ValueError("Cannot clear a cached output outside the workspace")
            if path.is_file() or path.is_symlink():
                path.unlink()
    proof_path(root, kind).unlink(missing_ok=True)


def api_get(path):
    request = urllib.request.Request(f"https://api.github.com/{path}", headers={
        "Authorization": f"Bearer {os.environ['GH_TOKEN']}",
        "Accept": "application/vnd.github+json", "X-GitHub-Api-Version": "2022-11-28",
    })
    with urllib.request.urlopen(request, timeout=20) as response:
        return json.load(response)


def verify_proof(proof, kind, key, env, api=api_get):
    if (proof.get("key") != key or proof.get("kind") != kind
            or proof.get("repository") != env["GITHUB_REPOSITORY"] or proof.get("ref") != env["GITHUB_REF"]):
        raise ValueError("Cache proof does not belong to these inputs/repository/branch")
    run_id, attempt = proof.get("run_id"), proof.get("attempt")
    if not isinstance(run_id, int) or not isinstance(attempt, int) or run_id <= 0 or attempt <= 0:
        raise ValueError("Invalid source run identity")
    prefix = f"repos/{env['GITHUB_REPOSITORY']}/actions/runs/{run_id}"
    run = api(prefix)
    if (run.get("status") != "completed" or run.get("event") != "push"
            or run.get("path") != ".github/workflows/ci.yml"
            or run.get("head_repository", {}).get("full_name") != env["GITHUB_REPOSITORY"]
            or run.get("head_branch") != env["GITHUB_REF"].removeprefix("refs/heads/")
            or run.get("head_sha") != proof.get("sha") or run.get("run_attempt") != attempt):
        raise ValueError("Source run is incomplete, retried, or outside the trusted CI branch")
    # Overall CI may have failed. Only the individual job's success is reusable.
    jobs = []
    for page in range(1, 11):
        batch = api(f"{prefix}/attempts/{attempt}/jobs?per_page=100&page={page}").get("jobs", [])
        jobs.extend(batch)
        if len(batch) < 100:
            break
    name = JOB_NAMES[kind]
    matches = [job for job in jobs if job.get("name") == name or
               (kind == "desktop" and job.get("name", "").endswith(" / " + name))]
    if (len(matches) != 1 or matches[0].get("status") != "completed"
            or matches[0].get("conclusion") != "success" or matches[0].get("head_sha") != proof.get("sha")):
        raise ValueError("Source job did not complete successfully for the recorded commit")
    # Do not hide a newer failure behind an older successful cache entry.
    branch = env["GITHUB_REF"].removeprefix("refs/heads/")
    latest = api(f"repos/{env['GITHUB_REPOSITORY']}/actions/workflows/ci.yml/runs"
                 f"?event=push&branch={branch}&status=completed&per_page=1").get("workflow_runs", [])
    if len(latest) != 1:
        raise ValueError("Cannot identify the latest completed CI run")
    latest_id = latest[0].get("id")
    if not isinstance(latest_id, int) or latest_id <= 0:
        raise ValueError("Invalid latest CI run identity")
    if latest_id != run_id:
        recent = api(f"repos/{env['GITHUB_REPOSITORY']}/actions/runs/{latest_id}/jobs?filter=latest&per_page=100")
        matches = [job for job in recent.get("jobs", []) if job.get("name") == name or
                   (kind == "desktop" and job.get("name", "").endswith(" / " + name))]
        if (recent.get("total_count", 0) > 100 or len(matches) != 1
                or matches[0].get("status") != "completed" or matches[0].get("conclusion") != "success"):
            raise ValueError("Latest CI did not pass this job; run it again")
    return f"https://github.com/{env['GITHUB_REPOSITORY']}/actions/runs/{run_id}"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("key", "check", "record"))
    parser.add_argument("kind", choices=JOB_NAMES)
    args = parser.parse_args()
    root = Path.cwd()
    env = os.environ
    if args.mode == "key":
        active = enabled(env)
        output("enabled", str(active).lower())
        output("paths", "\n".join([proof_path(root, args.kind).relative_to(root).as_posix(), *OUTPUTS[args.kind]]))
        context = {name: env.get(name, "") for name in
                   ("GITHUB_REPOSITORY", "GITHUB_REF", "RUNNER_OS", "RUNNER_ARCH", "ImageOS", "ImageVersion")}
        context["utc_day"] = datetime.now(timezone.utc).date().isoformat()
        entries = tracked_inputs(root)
        output("key", "ci-success-v2-" + fingerprint(args.kind, entries, context))
        return
    key = env["CI_REUSE_KEY"]
    proof_file = proof_path(root, args.kind)
    if args.mode == "record":
        if not enabled(env):
            raise ValueError("Only push CI on trusted branches may record reusable results")
        proof = {"key": key, "kind": args.kind, "repository": env["GITHUB_REPOSITORY"],
                 "ref": env["GITHUB_REF"], "sha": env["GITHUB_SHA"],
                 "run_id": int(env["GITHUB_RUN_ID"]), "attempt": int(env["GITHUB_RUN_ATTEMPT"]),
                 "files": artifact_files(root, args.kind)}
        proof_file.parent.mkdir(parents=True, exist_ok=True)
        proof_file.write_text(json.dumps(proof, sort_keys=True), encoding="utf-8")
        return
    reused = False
    message = "Run checks: no exact successful-result cache for these inputs."
    if enabled(env) and env.get("CI_REUSE_CACHE_HIT") == "true":
        try:
            proof = json.loads(proof_file.read_text(encoding="utf-8"))
            link = verify_proof(proof, args.kind, key, env)
            if artifact_files(root, args.kind) != proof.get("files"):
                raise ValueError("Cached artifact contents do not match their recorded hashes")
            reused = True
            message = f"Reused [{JOB_NAMES[args.kind]}]({link}) at `{proof['sha']}`: identical inputs and runner image."
        except (OSError, ValueError, KeyError, TypeError) as error:
            message = f"Run checks: reusable result rejected ({type(error).__name__}: {error})."
    if not reused:
        clear_outputs(root, args.kind)
    output("hit", str(reused).lower())
    print(message)
    if env.get("GITHUB_STEP_SUMMARY"):
        with open(env["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as summary:
            summary.write(f"### CI reuse: {JOB_NAMES[args.kind]}\n\n{message}\n\n")


if __name__ == "__main__":
    main()
