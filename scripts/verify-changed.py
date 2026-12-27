#!/usr/bin/env python3
"""Verify only what the working tree changed.

Full verification belongs to CI (``.github/workflows/ci.yml``). Locally the
compile cost is what hurts, so this script maps the diff against the merge base
to workspace crates, adds the crates that depend on them, and runs clippy and
nextest for that set only. Formatting and the spec lint stay unconditional because
they cost less than checking whether they are needed.

Anything that can change how every crate is built (manifests, the lockfile, the
toolchain, the Taskfile, the CI workflow, this directory) adds the audits and
the cheap invariants, which also type-check the CLI and so all it links. Linting
and testing the whole workspace stays with CI even then.
"""

from __future__ import annotations

import argparse
import json
import shlex
import subprocess
from pathlib import Path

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

# What costs less to run than to decide on. `spec:lint` is here because renaming a Rust
# test can break the list of acceptance tests in `spec/`.
ALWAYS = (["cargo", "fmt", "--all", "--check"], ["task", "spec:lint"])

# The parts of `task verify` that read those paths and build little.
GATE_TASKS = ("deny", "machete", "deps:rule", "invariants")

# `servo-agent` compiles these in, for `servo docs` and the test that holds its
# Markdown to the site's, so a change to them is a change to it.
EMBEDDED_PATHS = ("docs/content/latest/", "testing/docs-markdown/")
EMBEDDING_CRATE = "servo-agent"

# The suite's own crate. A change to the binary it drives is left to CI's
# `End-to-end` job; `task test:e2e` runs it by hand.
E2E_CRATE = "servo-agent-e2e"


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
    tracked = run(["git", "diff", "--name-only", merge_base, "--"], root, capture=True)
    untracked = run(["git", "ls-files", "--others", "--exclude-standard"], root, capture=True)
    return sorted({Path(line) for line in (*tracked.splitlines(), *untracked.splitlines()) if line})


def workspace(root: Path) -> tuple[dict[str, Path], dict[str, set[str]], set[Path]]:
    """Return ``name -> package dir``, ``name -> names that depend on it``, and manifests."""
    raw = run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"], root, capture=True
    )
    metadata = json.loads(raw)
    dirs: dict[str, Path] = {}
    manifests: set[Path] = set()
    for package in metadata["packages"]:
        manifest = Path(package["manifest_path"]).resolve()
        manifests.add(manifest)
        dirs[package["name"]] = manifest.parent

    by_dir = {directory: name for name, directory in dirs.items()}
    dependents: dict[str, set[str]] = {name: set() for name in dirs}
    for package in metadata["packages"]:
        for dependency in package["dependencies"]:
            path = dependency.get("path")
            if path is None:
                continue
            depended_on = by_dir.get(Path(path).resolve())
            if depended_on is not None and depended_on != package["name"]:
                dependents[depended_on].add(package["name"])
    return dirs, dependents, manifests


def select(
    root: Path, paths: list[Path], dirs: dict[str, Path], manifests: set[Path]
) -> tuple[bool, set[str]]:
    """Return whether a global input changed and the directly affected crates."""
    global_change = False
    selected: set[str] = set()
    for path in paths:
        text = path.as_posix()
        absolute = (root / path).resolve()
        if text in GLOBAL_FILES or text.startswith(GLOBAL_PATHS):
            global_change = True
            continue
        if absolute in manifests:
            # `cargo deny` and `task deps:rule` read every workspace manifest, so a
            # member manifest is a gate input as well as that crate's business.
            global_change = True
        if text.startswith(EMBEDDED_PATHS):
            selected.add(EMBEDDING_CRATE)
            continue
        owners = [name for name, directory in dirs.items() if absolute.is_relative_to(directory)]
        if not owners:
            # The docs site and the Python eval harness are outside the workspace.
            continue
        selected.add(max(owners, key=lambda name: len(dirs[name].parts)))
    return global_change, selected


def with_dependents(selected: set[str], dependents: dict[str, set[str]]) -> set[str]:
    everything = set(selected)
    pending = list(selected)
    while pending:
        name = pending.pop()
        for dependent in dependents[name]:
            if dependent not in everything:
                everything.add(dependent)
                pending.append(dependent)
    return everything


def plan(global_change: bool, direct: set[str], selected: set[str]) -> list[list[str]]:
    """Return the commands that verify ``selected``, the changed crates and their dependents."""
    commands = [*ALWAYS]
    if global_change:
        commands += [["task", name] for name in GATE_TASKS]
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
    dirs, dependents, manifests = workspace(root)
    global_change, direct = select(root, paths, dirs, manifests)
    selected = with_dependents(direct, dependents)
    if global_change:
        print("verify:changed: a build or gate input changed; adding the audits and invariants")
    else:
        print(
            f"verify:changed: {len(selected)} crate(s) affected: "
            f"{', '.join(sorted(selected)) or '(none)'}"
        )
    commands = plan(global_change, direct, selected)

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
