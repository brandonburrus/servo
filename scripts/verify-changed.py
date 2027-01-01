#!/usr/bin/env python3
"""Verify only what the working tree changed.

Full verification belongs to CI (``.github/workflows/ci.yml``). Locally the
compile cost is what hurts, so this script maps the diff against the merge base
to workspace crates, adds the crates that depend on them, and runs clippy and
nextest for that set only. Formatting and the spec lint stay unconditional because
they cost less than checking whether they are needed. ``affected.py`` maps paths to
crates, for CI too.

Anything that can change how every crate is built (manifests, the lockfile, the
toolchain, the Taskfile, the CI workflow, this directory, a path that nothing here
knows) adds the audits and the cheap invariants, which also type-check the CLI and
so all it links. A change to a crate that the invariants read adds them alone.
Linting and testing the whole workspace stays with CI even then.
"""

from __future__ import annotations

import argparse
import shlex
import subprocess
from pathlib import Path

from affected import E2E_CRATE, Workspace, diff, readers, untested, with_dependents, workspace

# Paths that change the build or the gates themselves. A change to any of them
# also runs `GATE_TASKS`.
GLOBAL_PATHS = (".cargo/", ".github/", "scripts/")
GLOBAL_FILES = (
    "Cargo.toml",
    "Cargo.lock",
    "Taskfile.yml",
    "rust-toolchain.toml",
    "rustfmt.toml",
    "clippy.toml",
    "deny.toml",
    "ruff.toml",
)

# What `task invariants` reads besides those: the types of the SDK, which the schema, the
# app's types, and the checks of its public API come from, the handles in core that
# forward to a session, the CLI, which has to build without its frontend, and the Python
# of the action and of `quality/`.
INVARIANT_PATHS = (
    "sdk/",
    "protocol/",
    "plugin-sdk/",
    "core/src/",
    "cli/",
    "action/",
    "quality/",
    "app/page/src/",
)

# What costs less to run than to decide on. `spec:lint` is here because renaming a Rust
# test can break the list of acceptance tests in `spec/`.
ALWAYS = (["cargo", "fmt", "--all", "--check"], ["task", "spec:lint"])

# The parts of `task verify` that read those paths and build little.
GATE_TASKS = ("deny", "machete", "deps:rule", "invariants")


def run(command: list[str], root: Path, *, capture: bool = False) -> str:
    result = subprocess.run(
        command,
        cwd=root,
        check=True,
        text=True,
        capture_output=capture,
    )
    return result.stdout if capture else ""


def repo_root() -> Path:
    return Path(run(["git", "rev-parse", "--show-toplevel"], Path.cwd(), capture=True).strip())


def resolve_base(root: Path, requested: str | None) -> str:
    if requested is not None:
        run(["git", "rev-parse", "--verify", requested], root, capture=True)
        return requested
    for candidate in ("origin/main", "origin/master", "main", "master"):
        try:
            run(["git", "rev-parse", "--verify", candidate], root, capture=True)
        except subprocess.CalledProcessError:
            continue
        return candidate
    return "HEAD"


def changed_paths(root: Path, base: str) -> list[Path]:
    heads = ["HEAD"]
    try:
        # An uncommitted merge leaves HEAD behind what the working tree already
        # holds, so the other side counts too, or all it brought in reads as changed.
        run(["git", "rev-parse", "-q", "--verify", "MERGE_HEAD"], root, capture=True)
        heads.append("MERGE_HEAD")
    except subprocess.CalledProcessError:
        pass
    try:
        merge_base = run(["git", "merge-base", base, *heads], root, capture=True).strip()
    except subprocess.CalledProcessError:
        merge_base = base
    untracked = run(["git", "ls-files", "--others", "--exclude-standard", "-z"], root, capture=True)
    return sorted(
        {Path(path) for path in (*diff(root, merge_base), *untracked.split("\0")) if path}
    )


def select(root: Path, paths: list[Path], crates: Workspace) -> tuple[bool, set[str]]:
    """Return whether a global input changed and the directly affected crates."""
    global_change = False
    selected: set[str] = set()
    for path in paths:
        text = path.as_posix()
        absolute = (root / path).resolve()
        if text in GLOBAL_FILES or text.startswith(GLOBAL_PATHS):
            global_change = True
            continue
        if absolute in crates.manifests:
            # `cargo deny` and `task deps:rule` read every workspace manifest, so a
            # member manifest is a gate input as well as that crate's business.
            global_change = True
        # The docs site and the Python eval harness are outside the workspace, but some
        # crates embed a page or hold a test to it.
        known = readers(text)
        selected |= known
        owner = crates.owner(absolute)
        if owner is not None:
            selected.add(owner)
        elif not known and not untested(text):
            global_change = True
    return global_change, selected


def plan(
    global_change: bool, direct: set[str], selected: set[str], invariants: bool = False
) -> list[list[str]]:
    """Return the commands that verify ``selected``, the changed crates and their dependents."""
    commands = [*ALWAYS]
    if global_change:
        commands += [["task", name] for name in GATE_TASKS]
    elif invariants:
        commands.append(["task", "invariants"])
    if not selected:
        return commands
    packages = [flag for name in sorted(selected) for flag in ("-p", name)]
    commands.append(
        ["cargo", "clippy", *packages, "--all-targets", "--locked", "--", "-D", "warnings"]
    )
    unit = [flag for name in sorted(selected - {E2E_CRATE}) for flag in ("-p", name)]
    if unit:
        commands.append(
            ["cargo", "nextest", "run", *unit, "--no-fail-fast", "--no-tests=pass", "--locked"]
        )
    # A change to the binary that the suite drives is left to CI's `End-to-end` job;
    # `task test:e2e` runs it by hand.
    if E2E_CRATE in direct:
        # The task builds each binary on its own: one build of both would unify
        # the suite's `fixtures` feature into the `servo` it drives.
        commands.append(["task", "test:e2e", "--", "--no-fail-fast"])
    return commands


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", help="git revision to diff against (default: origin/main)")
    parser.add_argument(
        "--dry-run", action="store_true", help="print the commands without running them"
    )
    args = parser.parse_args()

    root = repo_root()
    base = resolve_base(root, args.base)
    paths = changed_paths(root, base)
    crates = workspace(root)
    global_change, direct = select(root, paths, crates)
    selected = with_dependents(direct, crates.dependents)
    if global_change:
        print("verify:changed: a build or gate input changed; adding the audits and invariants")
    else:
        print(
            f"verify:changed: {len(selected)} crate(s) affected: "
            f"{', '.join(sorted(selected)) or '(none)'}"
        )
    invariants = any(path.as_posix().startswith(INVARIANT_PATHS) for path in paths)
    commands = plan(global_change, direct, selected, invariants)

    for command in commands:
        print(f"→ {shlex.join(command)}")
        if not args.dry_run:
            subprocess.run(command, cwd=root, check=True)
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except subprocess.CalledProcessError as error:
        raise SystemExit(error.returncode) from error
