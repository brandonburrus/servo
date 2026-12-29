#!/usr/bin/env python3
"""Do the mechanical part of a release pull request.

Usage: prepare-release.py VERSION [--date YYYY-MM-DD]

Run it once CHANGELOG.md and docs/content/changelog/<slug>.md hold the notes of
VERSION. It archives the outgoing docs, makes VERSION current in docs/versions.json,
sets it in the manifests and the lockfile, records the session log this version
writes and what a person reads of it, and stages the files of the release commit.
The release skill then checks, commits, and opens the pull request. A release
candidate is only listed in docs/versions.json, and the docs stay on the latest
stable release.

It can be run again, after an error or a change to the notes: what is done is skipped.
"""

from __future__ import annotations

import argparse
import datetime
import json
import re
import subprocess
import sys
from pathlib import Path
from typing import NoReturn

ROOT = Path(__file__).resolve().parents[1]
VERSION = re.compile(r"(?:0|[1-9]\d*)(?:\.(?:0|[1-9]\d*)){2}(?:-rc\.(?:0|[1-9]\d*))?")
STORE_TESTS = Path("core/src/store/tests.rs")
LOGS = Path("core/tests/fixtures/logs")
# What a person reads of each of those logs, which a test of the core writes.
SAID = Path("core/tests/fixtures/said")


def fail(message: str) -> NoReturn:
    print(f"error: {message}", file=sys.stderr)
    raise SystemExit(1)


def run(*command: str) -> None:
    print(f"$ {' '.join(command)}", flush=True)
    try:
        status = subprocess.run(command, cwd=ROOT, check=False).returncode
    except OSError as error:
        fail(f"could not run {command[0]}: {error}")
    if status != 0:
        fail(f"{command[0]} exited with {status}")


def write_said() -> None:
    """Write down what a person reads of the logs that have no such file yet.

    The test writes the file of every log. One that says something else than before is a
    change nobody looked at, so it is put back for the test to fail on.
    """
    before = {path: path.read_bytes() for path in (ROOT / SAID).glob("*.txt")}
    told = "test(a_session_says_what_is_written_down_of_it)"
    test = ("cargo", "nextest", "run", "-p", "servo-agent-core", "--locked", "-E", told)
    run("env", "UPDATE_SAID=1", *test)
    for path, text in before.items():
        path.write_bytes(text)
    run(*test)


def list_recorded_log(text: str, version: str) -> str:
    """Add the log of VERSION to the end of RECORDED_LOGS, once."""
    if f'\n        "{version}",\n' in text:
        return text
    match = re.search(r"(?ms)^const RECORDED_LOGS: .*?^\];$", text)
    if match is None:
        fail(f"{STORE_TESTS} has no RECORDED_LOGS")
    entry = (
        "    (\n"
        f'        "{version}",\n'
        f'        include_bytes!("../../tests/fixtures/logs/{version}.jsonl"),\n'
        "    ),\n"
    )
    end = match.end() - len("];")
    return text[:end] + entry + text[end:]


def manifest(root: Path) -> dict[str, object]:
    return json.loads((root / "docs/versions.json").read_text(encoding="utf-8"))


def outgoing(versions: dict[str, object], version: str) -> str | None:
    """The version whose docs still have to be archived, if any."""
    current = versions["current"]
    releases = versions["releases"]
    assert isinstance(current, str) and isinstance(releases, list)
    if current == version or "-rc." in version:
        return None
    archived = any(entry["version"] == current and entry["archived"] for entry in releases)
    return None if archived else current


def previous(versions: dict[str, object], version: str) -> str | None:
    """The stable release before VERSION, whose archive belongs to the same commit."""
    releases = versions["releases"]
    assert isinstance(releases, list)
    names = [entry["version"] for entry in releases]
    stable = [name for name in names[: names.index(version)] if "-rc." not in name]
    return stable[-1] if stable else None


def main(arguments: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("version")
    parser.add_argument("--date", default=datetime.datetime.now(datetime.UTC).date().isoformat())
    args = parser.parse_args(arguments)
    version = args.version
    if VERSION.fullmatch(version) is None:
        fail(f"{version!r} is not a release version, such as 1.2.3 or 1.2.3-rc.1")

    # Fails when the page is missing or empty, before anything is written.
    run(sys.executable, "scripts/release-steps.py", "notes", version)

    old = outgoing(manifest(ROOT), version)
    if old is not None:
        # The pages come from the tag, which a fresh clone may lack.
        run("git", "fetch", "--quiet", "origin", f"refs/tags/v{old}:refs/tags/v{old}")
        run("node", "docs/scripts/archive.mjs", old)
    release = ("node", "docs/scripts/release.mjs", version, "--date", args.date)
    run(*release, "--crates-published")
    candidate = "true" if "-rc." in version else "false"
    run(sys.executable, "scripts/set-release-version.py", f"v{version}", candidate)

    run("cargo", "build", "-p", "servo-agent", "--locked")
    log = LOGS / f"{version}.jsonl"
    if not (ROOT / log).exists():
        run(sys.executable, "scripts/record-golden-log.py")
    tests = ROOT / STORE_TESTS
    tests.write_text(
        list_recorded_log(tests.read_text(encoding="utf-8"), version), encoding="utf-8"
    )
    golden = ("nextest", "run", "-p", "servo-agent-core", "--locked", "-E", "test(golden_log)")
    run("cargo", *golden)

    said = SAID / f"{version}.txt"
    if not (ROOT / said).exists():
        write_said()

    slug = re.sub(r"[^0-9A-Za-z]+", "-", version).strip("-")
    files = ["CHANGELOG.md", "Cargo.toml", "Cargo.lock", "docs/versions.json"]
    files += [f"docs/content/changelog/{slug}.md", str(log), str(said), str(STORE_TESTS)]
    before = previous(manifest(ROOT), version)
    if before is not None and (ROOT / "docs/content/versions" / before).is_dir():
        files.append(f"docs/content/versions/{before}")
    run("git", "add", "--", *files)
    run("git", "status", "--short", "--", ":!docs/content/versions")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
