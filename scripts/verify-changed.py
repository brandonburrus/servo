#!/usr/bin/env python3
"""Verify only what the working tree changed.

Full verification belongs to CI (``.github/workflows/ci.yml``). Locally the
compile cost is what hurts, so this script maps the diff against the merge base
to workspace crates, adds the crates that depend on them, and runs clippy and
nextest for that set only. Formatting stays unconditional because it costs less
than checking whether it is needed.

Anything that can change how every crate is built (manifests, the lockfile, the
toolchain, the Taskfile, the CI workflow, this directory) selects the full
``task verify`` instead.
"""

from __future__ import annotations

import argparse
import json
import shlex
import subprocess
from pathlib import Path

# Paths that change the build or the gates themselves. A change to any of them
# falls back to `task verify`.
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

# Crates whose change means the real binary the end-to-end suite drives changed.
E2E_TRIGGERS = {"servo-agent", "servo-agent-e2e"}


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
    try:
        merge_base = run(["git", "merge-base", base, "HEAD"], root, capture=True).strip()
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
        if text in GLOBAL_FILES or text.startswith(GLOBAL_PATHS) or absolute in manifests:
            # `cargo deny` and `task deps:rule` read every workspace manifest, so a
            # member manifest is a gate input, not just that crate's business.
            global_change = True
            continue
        owners = [name for name, directory in dirs.items() if absolute.is_relative_to(directory)]
        if not owners:
            # Docs and the Python eval harness are outside the workspace.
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
    # The end-to-end suite drives the real binary, so it only earns its build when
    # the binary or the suite itself changed. A core edit reaches `servo-agent` as a
    # reverse dependency, but CI is where that coupling gets exercised.
    run_e2e = bool(direct & E2E_TRIGGERS)

    if global_change:
        print("verify:changed: a build or gate input changed; running the full gate")
        commands = [["task", "verify"]]
    else:
        print(
            f"verify:changed: {len(selected)} crate(s) affected: "
            f"{', '.join(sorted(selected)) or '(none)'}"
        )
        commands = [["cargo", "fmt", "--all", "--check"]]
        if selected:
            packages = [flag for name in sorted(selected) for flag in ("-p", name)]
            commands.append(
                ["cargo", "clippy", *packages, "--all-targets", "--locked", "--", "-D", "warnings"]
            )
            unit = [name for name in sorted(selected) if name != "servo-agent-e2e"]
            if unit:
                packages = [flag for name in unit for flag in ("-p", name)]
                commands.append(
                    [
                        "cargo",
                        "nextest",
                        "run",
                        *packages,
                        "--no-fail-fast",
                        "--no-tests=pass",
                        "--locked",
                    ]
                )
            if run_e2e:
                commands.append(
                    [
                        "cargo",
                        "build",
                        "-p",
                        "servo-agent",
                        "-p",
                        "servo-agent-e2e",
                        "--bins",
                        "--locked",
                    ]
                )
                # The MCP end-to-end tests start this example as their MCP server.
                commands.append(
                    [
                        "cargo",
                        "build",
                        "-p",
                        "servo-agent-plugin-mcp",
                        "--example",
                        "mcp_fixture",
                        "--locked",
                    ]
                )
                commands.append(
                    [
                        "cargo",
                        "nextest",
                        "run",
                        "-p",
                        "servo-agent-e2e",
                        "--no-fail-fast",
                        "--no-tests=pass",
                        "--locked",
                    ]
                )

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
