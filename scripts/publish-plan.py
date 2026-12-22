#!/usr/bin/env python3
"""Derive the crates.io publish order from the workspace manifests.

Usage: publish-plan.py [--metadata FILE] [--list | --unpublished]

The workspace manifests are the source of truth: a package with
an omitted or `true` `publish` flag (metadata `publish` null) or a `publish`
registry list containing crates.io belongs to the published set, and
`publish = false` (metadata `publish` empty) does not. Published packages are ordered so every
workspace path dependency comes before its dependents. Ties break
alphabetically so the order is deterministic.

The script fails when a published package depends on an unpublished workspace
crate, when a workspace dependency cycle prevents an order, or when metadata is
missing a member or dependency.
"""

from __future__ import annotations

import argparse
import heapq
import json
import sys
from pathlib import Path
from typing import Any, NoReturn

CRATES_IO_REGISTRIES = frozenset(
    {
        "crates-io",
        "https://github.com/rust-lang/crates.io-index",
        "sparse+https://index.crates.io/",
    }
)


class PlanError(Exception):
    """A workspace manifest arrangement that cannot be published."""


def fail(message: str) -> NoReturn:
    print(f"error: {message}", file=sys.stderr)
    raise SystemExit(1)


def is_published(package: dict[str, Any]) -> bool:
    publish = package.get("publish")
    if publish is None:
        return True
    if not isinstance(publish, list):
        raise PlanError(
            f"{package.get('name', '<unnamed>')} has an invalid publish value {publish!r}"
        )
    if not publish:
        return False
    if not any(
        isinstance(registry, str) and registry in CRATES_IO_REGISTRIES for registry in publish
    ):
        registries = ", ".join(str(registry) for registry in publish)
        raise PlanError(
            f"{package.get('name', '<unnamed>')} publishes only to {registries}, not crates.io"
        )
    return True


def workspace_packages(metadata: dict[str, Any]) -> dict[str, dict[str, Any]]:
    members = metadata.get("workspace_members")
    packages = metadata.get("packages")
    if not isinstance(members, list) or not isinstance(packages, list):
        raise PlanError("metadata is missing workspace_members or packages")

    by_id: dict[str, dict[str, Any]] = {}
    for package in packages:
        if isinstance(package, dict) and isinstance(package.get("id"), str):
            by_id[package["id"]] = package

    workspace: dict[str, dict[str, Any]] = {}
    for member in members:
        package = by_id.get(member)
        if package is None or not isinstance(package.get("name"), str):
            raise PlanError(f"workspace member {member!r} is missing from metadata packages")
        name = package["name"]
        if name in workspace:
            raise PlanError(f"workspace package name {name} appears more than once")
        workspace[name] = package
    return workspace


def unpublished(metadata: dict[str, Any]) -> list[str]:
    workspace = workspace_packages(metadata)
    return sorted(name for name, package in workspace.items() if package.get("publish") == [])


def plan(metadata: dict[str, Any]) -> list[str]:
    workspace = workspace_packages(metadata)
    published = {name for name, package in workspace.items() if is_published(package)}
    if not published:
        raise PlanError("the workspace has no crate published to crates.io")

    dependencies: dict[str, set[str]] = {}
    for name in published:
        package = workspace[name]
        package_dependencies: set[str] = set()
        for dependency in package.get("dependencies", []):
            if not isinstance(dependency, dict) or not dependency.get("path"):
                continue
            dependency_name = dependency.get("name")
            if not isinstance(dependency_name, str):
                raise PlanError(f"{name} has a path dependency without a package name")
            if dependency_name not in workspace:
                raise PlanError(
                    f"{name} has a path dependency {dependency_name} "
                    "that is not a workspace package"
                )
            if dependency_name not in published:
                raise PlanError(
                    f"published crate {name} depends on unpublished "
                    f"workspace crate {dependency_name}"
                )
            if dependency_name != name:
                package_dependencies.add(dependency_name)
        dependencies[name] = package_dependencies

    dependents: dict[str, list[str]] = {name: [] for name in published}
    for name, package_dependencies in dependencies.items():
        for dependency_name in package_dependencies:
            dependents[dependency_name].append(name)

    ready = [
        name for name, package_dependencies in dependencies.items() if not package_dependencies
    ]
    heapq.heapify(ready)
    order: list[str] = []
    while ready:
        name = heapq.heappop(ready)
        order.append(name)
        for dependent in dependents[name]:
            dependencies[dependent].discard(name)
            if not dependencies[dependent]:
                heapq.heappush(ready, dependent)

    if len(order) != len(published):
        remaining = ", ".join(sorted(published - set(order)))
        raise PlanError(f"workspace dependency cycle among published crates: {remaining}")
    return order


def load_metadata(path: Path | None) -> dict[str, Any]:
    try:
        if path is None:
            raw = sys.stdin.read()
        else:
            raw = path.read_text()
        data = json.loads(raw)
    except (OSError, json.JSONDecodeError) as error:
        raise PlanError(f"cannot read cargo metadata: {error}") from error
    if not isinstance(data, dict):
        raise PlanError("cargo metadata is not a JSON object")
    return data


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--metadata", type=Path, help="read cargo metadata JSON from FILE")
    parser.add_argument(
        "--list",
        action="store_true",
        help="print the ordered crate names, one per line (the default)",
    )
    parser.add_argument(
        "--unpublished",
        action="store_true",
        help="print the workspace crates excluded from publishing, one per line",
    )
    arguments = parser.parse_args(argv)
    try:
        metadata = load_metadata(arguments.metadata)
        names = unpublished(metadata) if arguments.unpublished else plan(metadata)
    except PlanError as error:
        fail(str(error))
    print("\n".join(names))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
