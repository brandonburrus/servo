"""Whether someone without write access can steer this run."""

from __future__ import annotations

import os
from dataclasses import dataclass
from typing import Any

from common import ActionError, GitHub

# Starting one of these takes write access.
BY_WRITERS = {"push", "schedule", "workflow_dispatch", "repository_dispatch", "release"}

# What the event is about, by where the event names it. Whoever wrote it steers the run.
WRITTEN = {
    "pull_request": ("pull_request",),
    "issues": ("issue",),
    "issue_comment": ("issue", "comment"),
    "pull_request_review": ("pull_request", "review"),
    "pull_request_review_comment": ("pull_request", "comment"),
    "discussion": ("discussion",),
    "discussion_comment": ("discussion", "comment"),
}


@dataclass(frozen=True)
class Verdict:
    """Whether a run is trusted, and why not."""

    trusted: bool
    reason: str = ""
    # The pull request that the event is about, when its branch is in this repository.
    pull: dict[str, Any] | None = None


def judge(github: GitHub, event: dict[str, Any], commit: str) -> Verdict:
    """The verdict on this run, with `commit` checked out."""
    name = os.environ.get("GITHUB_EVENT_NAME", "")
    if name not in BY_WRITERS and name not in WRITTEN:
        return Verdict(False, f"the event {name} runs with the repository's rights for anyone")

    pull = None
    if name in WRITTEN:
        try:
            pull = _pull(github, event)
        except ActionError as problem:
            return Verdict(False, f"the pull request could not be read: {problem}")
        if pull is not None and not _is_own(pull, github.repository):
            return Verdict(False, "the pull request comes from a fork")

        people = [os.environ.get("GITHUB_ACTOR", ""), os.environ.get("GITHUB_TRIGGERING_ACTOR", "")]
        people += [_author(event.get(part)) for part in WRITTEN[name]]
        if pull is not None:
            people.append(_author(pull))
        for person in dict.fromkeys(people):
            if not _can_write(github, person):
                shown = f"@{person}" if person else "someone whom GitHub does not name"
                return Verdict(False, f"{shown} cannot write to {github.repository}", pull)

    own = {os.environ.get("GITHUB_SHA", "")}
    if pull is not None:
        own.add(str((pull.get("head") or {}).get("sha", "")))
    if commit not in own:
        return Verdict(
            False, f"the commit that is checked out, {commit[:12]}, is not the event's own", pull
        )
    return Verdict(True, pull=pull)


def _pull(github: GitHub, event: dict[str, Any]) -> dict[str, Any] | None:
    if isinstance(event.get("pull_request"), dict):
        return event["pull_request"]
    issue = event.get("issue")
    if isinstance(issue, dict) and issue.get("pull_request"):
        # The event of a comment names the pull request and leaves out its branch.
        found = github.call("GET", f"pulls/{int(issue['number'])}")
        return found if isinstance(found, dict) else {}
    return None


def _is_own(pull: dict[str, Any], repository: str) -> bool:
    # A fork that was deleted leaves nothing here, which is not this repository either.
    source = ((pull.get("head") or {}).get("repo") or {}).get("full_name")
    return isinstance(source, str) and source.lower() == repository.lower()


def _author(thing: Any) -> str:
    user = thing.get("user") if isinstance(thing, dict) else None
    login = user.get("login") if isinstance(user, dict) else None
    return login if isinstance(login, str) else ""


def _can_write(github: GitHub, person: str) -> bool:
    """Whether `person` can write here. No answer is a no."""
    if not person or person.endswith("[bot]") or "/" in person:
        return False
    try:
        answer = github.call("GET", f"collaborators/{person}/permission")
    except ActionError:
        return False
    return isinstance(answer, dict) and answer.get("permission") in {"admin", "write"}
