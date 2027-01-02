#!/usr/bin/env python3
"""Delete the caches of ``main`` that a newer one replaced, for the job ``Old caches`` of CI.

GitHub keeps 10 GB of caches for a repository and then drops the one used longest ago,
which is as likely to be the fuzzing corpus of last night as a cache nobody needs. A
cache that a newer one replaced is never restored again, so it goes first.

Only keys that this script knows are touched. Needs ``gh`` with ``actions: write``.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess

MAIN = "refs/heads/main"
# What of a key changes from one cache to the next that replaces it.
REPLACED_BY = (
    re.compile(r"(deps-.+)-[0-9a-f]{12}(-[^-]+-[^-]+)"),
    re.compile(r"(docs-npm-.+)-[0-9a-f]{64}()"),
    re.compile(r"(fuzz-corpus-.+)-\d+-\d+()"),
    re.compile(r"(setup-uv-.+)-[0-9a-f]{64}()"),
    # By the version of the runner's image, and the list.
    re.compile(r"(packages-.+)-[0-9.]+-[0-9a-f]{12}()"),
)


def series(key: str) -> tuple[str, ...] | None:
    """What a cache has in common with those that replace it."""
    return next((match.groups() for known in REPLACED_BY if (match := known.fullmatch(key))), None)


def replaced(caches: list[dict]) -> list[dict]:
    """The caches of ``main`` that have a newer one of the same series."""
    seen: set[tuple[str, ...]] = set()
    old = []
    for cache in sorted(caches, key=lambda cache: cache["created_at"], reverse=True):
        found = series(cache["key"])
        if cache["ref"] != MAIN or found is None:
            continue
        if found in seen:
            old.append(cache)
        seen.add(found)
    return old


def megabytes(caches: list[dict]) -> int:
    return round(sum(cache["size_in_bytes"] for cache in caches) / 1_000_000)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--dry-run", action="store_true", help="only say what would go")
    arguments = parser.parse_args()
    api = f"repos/{os.environ['GITHUB_REPOSITORY']}/actions/caches"
    listed = subprocess.run(
        ["gh", "api", "--paginate", "--jq", ".actions_caches[]", f"{api}?per_page=100"],
        capture_output=True,
        check=True,
        text=True,
    ).stdout
    caches = [json.loads(line) for line in listed.splitlines()]
    old = replaced(caches)
    for cache in old:
        print(f"replaced: {cache['key']} ({megabytes([cache])} MB)")
        if not arguments.dry_run:
            # GitHub may have dropped it in the meantime, which is as good.
            subprocess.run(["gh", "api", "-X", "DELETE", f"{api}/{cache['id']}"], check=False)
    kept = [cache for cache in caches if cache not in old]
    print(f"{len(kept)} caches left, {megabytes(kept)} MB of 10000")


if __name__ == "__main__":
    main()
