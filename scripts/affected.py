#!/usr/bin/env python3
"""Work out which tests a pull request needs, for the ``Plan`` job of CI.

A crate is affected when a file of its own changed or a crate it depends on is
affected. ``.github/workflows/ci.yml`` runs the unit tests of the affected crates,
split into the jobs of ``GROUPS``, and drives the ``servo`` binary when a crate it
is built from is affected, which is any of them.

The macOS parts run only for a pull request that touches what they are there to try
(``NATIVE_PATHS``), because GitHub runs five Mac jobs at a time for all of them. The
Linux sandbox is tried on each supported Ubuntu for the same changes.

For the rest, the selection errs towards running too much: a path that nothing here knows runs
everything, and so does every run that is not for a pull request (``main``, above
all), and one for a release branch.

``verify-changed.py`` answers the same question for a working tree, from the same map.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
from dataclasses import dataclass, field
from pathlib import Path

# The jobs that the unit tests are split into, by the time they take. A crate that is
# not named here is in `OTHERS`: its tests are quick, and a runner for each would
# spend a minute on setup to run a second of tests.
GROUPS = {
    "core": ("servo-agent-core", "servo-agent-testkit"),
    "tui": ("servo-agent-tui",),
    "cli": ("servo-agent",),
}
OTHERS = "sdk and plugins"

# Its tests need the binaries built, so they are not part of the unit run.
E2E_CRATE = "servo-agent-e2e"
CLI_CRATE = "servo-agent"
SANDBOX_CRATE = "servo-agent-plugin-sandbox"
# The macOS unit part runs the tests of the first, and the permission tests of the second.
NATIVE_CRATES = {SANDBOX_CRATE, "servo-agent-core"}
# A pull request that changes none of these leaves the macOS parts to `main` and to the
# release's own pull request. They are the sandbox, which only a Mac enforces, the
# permissions, which read a command line as the older `bash` of macOS does, and what
# defines the parts.
NATIVE_PATHS = (
    "plugins/sandbox/",
    "core/src/permissions/",
    "core/src/permissions.rs",
    "cli/src/sandbox/",
    "cli/src/sandbox.rs",
    "cli/src/widgets.rs",
    ".github/actions/",
    ".github/workflows/ci.yml",
    "Taskfile.yml",
)

# Files outside a crate that it reads, and whose tests hold it to them. A change to one
# runs the tests of that crate, and not those of its dependents: the pages of the docs
# are the only ones in the program, and there they are text to print.
# `test_affected.py` fails when a crate reads a file that is missing here.
TEST_INPUTS = {
    "CHANGELOG.md": ("servo-agent",),
    "app/page/test/code-colors/": ("servo-agent-tui",),
    "core/tests/fixtures/": ("servo-agent-tui",),
    "docs/content/latest/": ("servo-agent",),
    "docs/content/latest/reference/harness-plugins.mdx": ("servo-agent-e2e",),
    "docs/content/latest/reference/programmatic-agents.mdx": ("servo-agent-e2e",),
    "docs/content/latest/reference/programmatic-agents-python.mdx": ("servo-agent-e2e",),
    "docs/content/latest/reference/programmatic-agents-typescript.mdx": ("servo-agent-e2e",),
    "docs/content/latest/reference/configuration/": ("servo-agent-core",),
    "docs/public/config.json": ("servo-agent",),
    "testing/docs-markdown/": ("servo-agent",),
    "testing/jsonc/": ("servo-agent-core", "servo-agent-tui"),
    "testing/project-walk/": ("servo-agent-core", "servo-agent-plugin-sandbox"),
}

# What no test of a crate reads. Everything else outside the crates, such as the
# lockfile, the toolchain, the Taskfile, and the workflow itself, can change any test.
UNTESTED_PATHS = (
    ".claude/",
    ".github/ISSUE_TEMPLATE/",
    # These have a workflow of their own.
    ".github/workflows/action.yml",
    "action/",
    ".impeccable/",
    "app/",
    "docs/",
    "fuzz/",
    "quality/",
    "scripts/",
    "spec/",
)
UNTESTED_FILES = ("deny.toml", "ruff.toml", "rustfmt.toml", ".gitignore", ".gitattributes")
# The Mac app, with the types it reads `servo rpc` with, which change with the protocol,
# what defines its jobs, and the command whose pages it reads and answers in a view of its own.
APP_PATHS = (
    "app/",
    ".github/actions/",
    ".github/workflows/ci.yml",
    "Taskfile.yml",
    "plugins/checkpoints/",
    # The Linux app's package, and what the app asks the `servo` in it.
    "scripts/linux-package.py",
    "cli/src/mac_app.rs",
    "cli/src/update",
    # A test of the app holds the policy of its frame for canvases against the one here.
    "plugins/web/src/server.rs",
)
# These scripts decide what CI runs and what passes.
CI_SCRIPTS = ("scripts/affected.py", "scripts/check-coverage.py", "scripts/dependency-key.py")
# What `Lint` has nothing to say about.
PROSE_PATHS = ("docs/", "spec/")


@dataclass(frozen=True)
class Workspace:
    """The crates, where they are, which others depend on each, and their features."""

    dirs: dict[str, Path]
    dependents: dict[str, set[str]]
    features: dict[str, set[str]] = field(default_factory=dict)

    @property
    def manifests(self) -> set[Path]:
        return {directory / "Cargo.toml" for directory in self.dirs.values()}

    def owner(self, path: Path) -> str | None:
        """The crate that the absolute `path` belongs to, the innermost where they nest."""
        owners = [name for name, directory in self.dirs.items() if path.is_relative_to(directory)]
        return max(owners, key=lambda name: len(self.dirs[name].parts), default=None)


def workspace(root: Path) -> Workspace:
    raw = subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"],
        cwd=root,
        check=True,
        text=True,
        capture_output=True,
    ).stdout
    packages = json.loads(raw)["packages"]
    dirs = {
        package["name"]: Path(package["manifest_path"]).resolve().parent for package in packages
    }
    by_dir = {directory: name for name, directory in dirs.items()}
    dependents: dict[str, set[str]] = {name: set() for name in dirs}
    for package in packages:
        for dependency in package["dependencies"]:
            path = dependency.get("path")
            if path is None:
                continue
            depended_on = by_dir.get(Path(path).resolve())
            if depended_on is not None and depended_on != package["name"]:
                dependents[depended_on].add(package["name"])
    features = {package["name"]: set(package["features"]) for package in packages}
    return Workspace(dirs, dependents, features)


def with_dependents(selected: set[str], dependents: dict[str, set[str]]) -> set[str]:
    everything = set(selected)
    pending = list(selected)
    while pending:
        for dependent in dependents[pending.pop()] - everything:
            everything.add(dependent)
            pending.append(dependent)
    return everything


def readers(path: str) -> set[str]:
    """The crates whose tests read `path`, which is outside of them."""
    return {
        crate
        for prefix, crates in TEST_INPUTS.items()
        if path == prefix or (prefix.endswith("/") and path.startswith(prefix))
        for crate in crates
    }


def untested(path: str) -> bool:
    """Whether no test of a crate reads `path`, which is outside of them."""
    return (
        path.startswith(UNTESTED_PATHS)
        or path in UNTESTED_FILES
        or ("/" not in path and path.endswith(".md"))
    )


def diff(root: Path, *revisions: str) -> list[str]:
    """The paths that differ between `revisions`, or from one to the working tree.

    Without renames, so that a file that left a crate counts for that crate too.
    """
    raw = subprocess.run(
        ["git", "diff", "--name-only", "--no-renames", "-z", *revisions, "--"],
        cwd=root,
        check=True,
        text=True,
        capture_output=True,
    ).stdout
    return [path for path in raw.split("\0") if path]


@dataclass(frozen=True)
class Selection:
    """What a change touches. `everything` is why nothing was left out, if so."""

    everything: str | None
    # Crates with a changed file, those and their dependents, and the crates to test.
    changed: set[str]
    affected: set[str]
    tested: set[str]
    lint: bool
    native: bool
    app: bool


def full(crates: Workspace, why: str, native: bool = True, app: bool = True) -> Selection:
    names = set(crates.dirs)
    return Selection(why, names, names, names, True, native, app)


def select(root: Path, paths: list[str], crates: Workspace) -> Selection:
    changed: set[str] = set()
    read: set[str] = set()
    native = any(path.startswith(NATIVE_PATHS) for path in paths)
    app = any(path.startswith(APP_PATHS) for path in paths)
    for path in paths:
        owner = crates.owner(root / path)
        known = readers(path)
        read |= known
        if owner is not None:
            changed.add(owner)
        elif path in CI_SCRIPTS or not (known or untested(path)):
            return full(crates, f"{path} can change any test", native, app)
    affected = with_dependents(changed, crates.dependents)
    lint = any(not path.startswith(PROSE_PATHS) for path in paths)
    return Selection(None, changed, affected, affected | read, lint, native, app)


def flags(chosen: set[str], crates: Workspace) -> str:
    """The flags with which Cargo builds the crates of one job.

    A build of the whole workspace turns on every feature that any crate asks another
    for, and some tests exist only with one. A job builds a few crates, so it names their
    features itself. `fuzz` stays off: it adds entry points that no test here calls.
    """
    features = sorted(
        f"{crate}/{feature}"
        for crate in chosen
        for feature in crates.features.get(crate, set()) - {"default", "fuzz"}
    )
    packages = " ".join(f"-p {crate}" for crate in sorted(chosen))
    return packages + (f" --features {','.join(features)}" if features else "")


def outputs(selection: Selection, crates: Workspace) -> dict[str, str]:
    """The outputs of the ``Plan`` job, which the other jobs read."""
    named = {crate for group in GROUPS.values() for crate in group}
    groups = {name: set(group) for name, group in GROUPS.items()}
    groups[OTHERS] = selection.tested - named - {E2E_CRATE}
    unit = [
        {"name": name, "packages": flags(chosen, crates)}
        for name, group in groups.items()
        if (chosen := group & selection.tested)
    ]
    e2e = E2E_CRATE in selection.tested
    macos = [
        part
        for part, wanted in {
            "unit": bool(NATIVE_CRATES & selection.affected),
            "cli": CLI_CRATE in selection.affected,
            "e2e": e2e,
        }.items()
        if wanted and selection.native
    ]
    # All that covers a crate runs when the crate changed, so its number is whole. That
    # of another crate leaves out the tests that did not run.
    floors = sorted(selection.changed - {E2E_CRATE})
    return {
        "unit": json.dumps(unit),
        "e2e": json.dumps(e2e),
        "macos": json.dumps(macos),
        "linux_sandbox": json.dumps(selection.native and SANDBOX_CRATE in selection.affected),
        "lint": json.dumps(selection.lint),
        "app": json.dumps(selection.app),
        "floors": " ".join(floors),
    }


def summary(selection: Selection, planned: dict[str, str]) -> str:
    def names(crates: set[str]) -> str:
        return ", ".join(f"`{name}`" for name in sorted(crates)) or "none"

    if selection.everything is not None:
        left_out = "" if selection.native else " The macOS parts are left to `main`."
        return f"### Plan\n\nEverything runs: {selection.everything}.{left_out}\n"
    jobs = ", ".join(group["name"] for group in json.loads(planned["unit"])) or "none"
    return (
        "### Plan\n\n"
        f"- Changed crates: {names(selection.changed)}\n"
        f"- Tested crates: {names(selection.tested - {E2E_CRATE})}\n"
        f"- Unit test jobs: {jobs}\n"
        f"- End-to-end: {'yes' if planned['e2e'] == 'true' else 'no'}\n"
        f"- macOS: {', '.join(json.loads(planned['macos'])) or 'no'}\n"
        f"- Mac app: {'yes' if planned['app'] == 'true' else 'no'}\n"
    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--base", help="git revision that HEAD is compared with; without one, everything runs"
    )
    args = parser.parse_args()

    root = Path(__file__).resolve().parent.parent
    crates = workspace(root)
    if args.base:
        selection = select(root, diff(root, args.base, "HEAD"), crates)
    else:
        selection = full(crates, "this run is not for a pull request, or it is for a release")

    planned = outputs(selection, crates)
    report = summary(selection, planned)
    print(report)
    for name, value in planned.items():
        print(f"{name}={value}")
    for variable, text in (
        ("GITHUB_OUTPUT", "".join(f"{name}={value}\n" for name, value in planned.items())),
        ("GITHUB_STEP_SUMMARY", report),
    ):
        if path := os.environ.get(variable):
            with open(path, "a") as file:
                file.write(text)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
