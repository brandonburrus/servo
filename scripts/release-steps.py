#!/usr/bin/env python3
"""The steps of a release that the workflows take on GitHub.

Usage:
  release-steps.py notes VERSION
  release-steps.py start COMMIT
  release-steps.py publish VERSION COMMIT
  release-steps.py report VERSION COMMIT RUN_URL NEEDS_JSON

`notes` prints the release notes, for the pull request and the GitHub release.
`start` runs for each push to `main` that changes the docs manifest. When COMMIT is a
release commit it creates the draft release and the tag, and starts release.yml on
the tag. `publish` runs last in release.yml: it makes the draft public and starts the
docs deployment. `report` comments the outcome on the release pull request.

Each can be run again, and makes only what is missing. A workflow is started by name
because what the token of a workflow run pushes or publishes starts none.
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
import tomllib
from collections.abc import Iterator
from pathlib import Path
from typing import Any, NoReturn

REPOSITORY = "brandonburrus/servo"
OWNER = REPOSITORY.split("/")[0]
API = f"repos/{REPOSITORY}"
SITE = "https://getservo.dev"
ROOT = Path(__file__).resolve().parents[1]
# The most releases that GitHub lists at once.
PAGE = 100
VERSION = re.compile(r"(?:0|[1-9]\d*)(?:\.(?:0|[1-9]\d*)){2}(?:-rc\.(?:0|[1-9]\d*))?")


class StepError(Exception):
    """A release that is not in the state the step needs."""


def run(command: list[str], stdin: str | None = None) -> str:
    try:
        result = subprocess.run(
            command, input=stdin, capture_output=True, text=True, check=False, cwd=ROOT
        )
    except OSError as error:
        raise StepError(f"could not run {command[0]}: {error}") from error
    if result.returncode != 0:
        problem = result.stderr.strip() or result.stdout.strip()
        raise StepError(f"{' '.join(command[:3])} failed: {problem}")
    return result.stdout


def gh(*arguments: str, stdin: str | None = None) -> str:
    return run(["gh", *arguments], stdin)


def api(path: str, body: dict[str, Any] | None = None) -> Any:
    if body is None:
        return json.loads(gh("api", f"{API}/{path}"))
    return json.loads(gh("api", f"{API}/{path}", "--input", "-", stdin=json.dumps(body)))


def require_version(version: str) -> None:
    if VERSION.fullmatch(version) is None:
        raise StepError(f"{version!r} is not a release version")


def is_candidate(version: str) -> bool:
    return "-rc." in version


def notes(version: str, root: Path = ROOT) -> str:
    """The changelog page without its front matter, readable outside the docs site."""
    slug = re.sub(r"[^0-9A-Za-z]+", "-", version).strip("-")
    page = root / "docs/content/changelog" / f"{slug}.md"
    if not page.is_file():
        raise StepError(f"{page.relative_to(root)} does not exist")
    match = re.fullmatch(r"---\n.*?\n---\n(.*)", page.read_text(encoding="utf-8"), re.DOTALL)
    if match is None or not match[1].strip():
        raise StepError(f"{page.relative_to(root)} has no front matter or no notes")
    return match[1].strip().replace("](/", f"]({SITE}/") + "\n"


def released_version(commit: str, root: Path = ROOT) -> str | None:
    """The version COMMIT releases, or None when it is another kind of commit."""
    manifest = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    version = manifest["workspace"]["package"]["version"]
    subject = run(["git", "log", "-1", "--format=%s", commit]).strip()
    if re.fullmatch(rf"chore: release v{re.escape(version)}(?: \(#\d+\))?", subject) is None:
        return None
    require_version(version)
    versions = json.loads((root / "docs/versions.json").read_text(encoding="utf-8"))
    current = versions["current"]
    # The docs stay on the latest stable release, so a candidate is only listed.
    if is_candidate(version):
        if all(entry["version"] != version for entry in versions["releases"]):
            raise StepError(f"docs/versions.json does not list {version}")
    elif current != version:
        raise StepError(f"docs/versions.json names {current}, and the workspace is {version}")
    return version


def releases() -> Iterator[dict[str, Any]]:
    page = 1
    while listed := api(f"releases?per_page={PAGE}&page={page}"):
        yield from listed
        if len(listed) < PAGE:
            return
        page += 1


def find_release(tag: str) -> dict[str, Any] | None:
    """The release of TAG. A draft has no address by tag, so it is looked up in the list."""
    found = [release for release in releases() if release["tag_name"] == tag]
    if len(found) > 1:
        raise StepError(f"{tag} has {len(found)} releases; delete the ones that are not needed")
    return found[0] if found else None


def tagged_commit(tag: str) -> str | None:
    # Every tag that starts with the name, so an absent one is an empty list and no error.
    refs = api(f"git/matching-refs/tags/{tag}")
    target = next((ref["object"] for ref in refs if ref["ref"] == f"refs/tags/{tag}"), None)
    if target is None:
        return None
    if target["type"] == "tag":
        target = api(f"git/tags/{target['sha']}")["object"]
    return str(target["sha"])


def start(commit: str) -> str:
    version = released_version(commit)
    if version is None:
        return f"{commit} is not a release commit"
    tag = f"v{version}"
    text = notes(version)

    # Everything is looked at before anything is made.
    tagged = tagged_commit(tag)
    if tagged not in (None, commit):
        raise StepError(f"{tag} exists on {tagged}, not on {commit}; a tag is never moved")
    release = find_release(tag)
    if release is not None and not release["draft"]:
        return f"{tag} is already published"

    # The draft comes first, because the tag's workflow uploads to it.
    if release is None:
        api(
            "releases",
            {
                "tag_name": tag,
                "target_commitish": commit,
                "name": version,
                "body": text,
                "draft": True,
                "prerelease": is_candidate(version),
            },
        )
    if tagged is None:
        made = api(
            "git/tags",
            {"tag": tag, "message": f"Servo {version}", "object": commit, "type": "commit"},
        )
        api("git/refs", {"ref": f"refs/tags/{tag}", "sha": made["sha"]})
    runs = api(f"actions/workflows/release.yml/runs?branch={tag}&per_page=1")
    if runs["total_count"]:
        page = runs["workflow_runs"][0]["html_url"]
        return f"{tag} has a run already; run its failed jobs again: {page}"
    gh("workflow", "run", "release.yml", "--repo", REPOSITORY, "--ref", tag)
    return f"started the release of {tag}"


def publish(version: str, commit: str) -> str:
    require_version(version)
    tag = f"v{version}"
    release = find_release(tag)
    if release is None:
        raise StepError(f"{tag} has no release")
    if release["draft"]:
        # Again, because the approval can come days after the upload.
        run([sys.executable, "scripts/release-assets.py", "check", version, commit])
        gh("release", "edit", tag, "--repo", REPOSITORY, "--draft=false")
        release = api(f"releases/tags/{tag}")
    if release.get("immutable") is not True:
        raise StepError(
            f"{tag} is public but not immutable; turn immutable releases on in the settings"
        )
    deploy = ("docs-pages.yml", "--repo", REPOSITORY, "--ref", "main", "-f", f"ref={tag}")
    gh("workflow", "run", *deploy)
    return f"published {tag} and started the docs deployment"


def outcome(version: str, run_url: str, needs: dict[str, dict[str, Any]]) -> str:
    packages = {
        "pypi": "The Python package `servo-workflow`",
        "pypi-sdk": "The Python package `servo-agent-sdk`",
        "npm": "The npm package `servo-agent-sdk`",
    }
    there = [name for job, name in packages.items() if needs[job]["result"] == "success"]
    missing = [name for name in packages.values() if name not in there]
    if needs["publish"]["result"] == "success":
        page = f"https://github.com/{REPOSITORY}/releases/tag/v{version}"
        text = f"@{OWNER} [Servo {version}]({page}) is published."
        if missing:
            text += "".join(f" {name} is not." for name in missing)
            text += f" Servo works without that. [Run the failed jobs again]({run_url})."
        return text
    stopped = [name for name, job in needs.items() if job["result"] in ("failure", "cancelled")]
    if needs["crates"]["result"] == "success":
        public = "The crates are published, and the GitHub release may not be."
    elif "crates" in stopped:
        public = "Some crates may be published. The GitHub release is not."
    else:
        public = "Nothing is public."
    if there:
        public = public.replace("Nothing is public.", "No crate is published.")
        public += "".join(f" {name} is published." for name in there)
    return (
        f"@{OWNER} The release of {version} stopped at: {', '.join(stopped) or 'an unknown job'}. "
        f"{public} [Run the failed jobs again]({run_url}) if it was an accident: "
        "each one skips what is done."
    )


def report(version: str, commit: str, run_url: str, needs: str) -> str:
    require_version(version)
    text = outcome(version, run_url, json.loads(needs))
    branch = f"release/v{version}"
    pulls = [pull for pull in api(f"commits/{commit}/pulls") if pull["head"]["ref"] == branch]
    if not pulls:
        return f"no pull request to comment on: {text}"
    api(f"issues/{pulls[0]['number']}/comments", {"body": text})
    return text


def usage() -> NoReturn:
    print(__doc__.split("\n\n")[1], file=sys.stderr)
    raise SystemExit(2)


def main(arguments: list[str]) -> int:
    try:
        match arguments:
            case ["notes", version]:
                require_version(version)
                print(notes(version), end="")
            case ["start", commit]:
                print(start(commit))
            case ["publish", version, commit]:
                print(publish(version, commit))
            case ["report", version, commit, run_url, needs]:
                print(report(version, commit, run_url, needs))
            case _:
                usage()
    except StepError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
