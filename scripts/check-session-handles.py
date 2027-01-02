#!/usr/bin/env python3
"""Keep the types that stand for a session answering what they can.

The session traits of the SDK have defaults, so that a stand-in in a test writes
only what it needs. A real type that leaves a method out compiles and answers
"none" or "no". So each one names here what it leaves to the default, and a new
method of a trait has to be answered or named for every type.

A command says itself whether it reaches the network, for the same reason.
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

TRAITS = {
    "SessionRef": "plugin-sdk/src/session.rs",
    "SessionOps": "plugin-sdk/src/session.rs",
    "SessionDriver": "plugin-sdk/src/session.rs",
    "FrontendServices": "plugin-sdk/src/frontend.rs",
}

# "<path>::<Type>", and for each trait what the type leaves to the default.
UNANSWERED: dict[str, dict[str, str]] = {
    "core/src/child.rs::Lineage": {
        "SessionRef": "plugin_dir approval_report title activity standing waits_for",
        "SessionOps": "complete complete_reference complete_session",
    },
    # What `session_of_lineage!` gives CurrentSession and ChildSession alike. What the lineage
    # answers and this does not is what only CurrentSession has, by `everything`.
    "core/src/child.rs::$handle": {
        "SessionRef": (
            "plugin_dir approval_report assignment hosted_work automation title activity standing "
            "waits_for"
        ),
        "SessionOps": (
            "rename record_take context edit_context log_warning warn_owner start_turn "
            "apply_config_later log_event ask_owner plugin_settings save_plugin_settings "
            "tell_owner goes_on stay_open context_text ask_summarizer own_model "
            "past_sessions other_sessions complete complete_reference complete_session models"
        ),
    },
    "core/src/child.rs::ChildSession": {
        "SessionDriver": (
            "steer ephemeral_fork handoff answer_other tell_other wait_for_end resolve_approval "
            "permissions "
            "check_permissions check_glob set_permission_mode set_budget forget_permission "
            "resolve_grant resolve_permission resolve_permission_always resolve_question "
            "watch history set_in_view view take_queued drop_queued send_unsent retry_turn "
            "reload apply_config run_shell system_prompt inspect change_views "
            "changes command_changes spending_report spending_totals context_use read_output "
            "read_blob widgets press_widget file_changes changed_content "
            "interrupt_run workflow stop_workflow"
        ),
    },
    "core/src/actor.rs::Driven": {
        "SessionRef": "",
        "SessionOps": "",
        "SessionDriver": (
            "set_in_view spending_totals context_use widgets press_widget workflow stop_workflow"
        ),
    },
    "core/src/connection/remote.rs::RemoteSession": {
        "SessionRef": (
            "dir plugin_dir top_id top_plugin_dir hooks_active assignment "
            "hosted_work automation is_offline waits_for"
        ),
        "SessionOps": (
            "fire_hook plugin_ctx elicit grant_listen ask_browser start_child host_job "
            "run_line start_worktree end_worktree allow_start stop_job leave_note "
            "read_only only_command work_origin allowed_by_name context edit_context "
            "log_warning warn_owner start_turn apply_config_later log_event ask_owner "
            "plugin_settings save_plugin_settings tell_owner goes_on stay_open "
            "context_text ask_summarizer own_model past_sessions other_sessions "
            "hold_project release_project project_hold tell_model"
        ),
        "SessionDriver": (
            "ephemeral_fork answer_other tell_other wait_for_end forget_permission view inspect"
        ),
    },
    "core/src/connection/services.rs::Services": {
        "FrontendServices": (
            "machine pick_previewing set_up_provider import_setup theme set_theme "
            "replace_slash_commands replace_prompt_adornments replace_statuses "
            "replace_dictations dictate"
        ),
    },
}

COMMANDS = re.compile(r"^impl(?:<[^>]*>)? Command for (\w+)", re.M)


def block(code: str, start: int) -> str:
    """The text between the braces of the item that begins at ``start``."""
    opened = code.index("{", start)
    depth = 0
    for at in range(opened, len(code)):
        depth += {"{": 1, "}": -1}.get(code[at], 0)
        if depth == 0:
            return code[opened:at]
    raise ValueError("unbalanced braces")


def methods(code: str, indent: str = "") -> list[str]:
    return re.findall(rf"^{indent}    (?:async )?fn (\w+)", code, re.M)


def gaps(root: Path, unanswered: dict[str, dict[str, str]]) -> list[str]:
    problems = []
    known = {}
    for name, path in TRAITS.items():
        code = (root / path).read_text(encoding="utf-8")
        known[name] = methods(block(code, code.index(f"pub trait {name}")))
    for key, traits in unanswered.items():
        path, kind = key.split("::")
        code = (root / path).read_text(encoding="utf-8")
        for trait, names in traits.items():
            found = re.search(rf"^( *)impl {trait} for {re.escape(kind)} ", code, re.M)
            if found is None:
                problems.append(f"{path}: {kind} does not implement {trait}")
                continue
            answered = methods(block(code, found.start()), found[1])
            missing = {name for name in known[trait] if name not in answered}
            named = set(names.split())
            problems.extend(
                f"{path}: {kind} does not answer {trait}::{name}; answer it, or name it in "
                "scripts/check-session-handles.py"
                for name in sorted(missing - named)
            )
            problems.extend(
                f"{path}: {kind} answers {trait}::{name}, or there is none; take it out of "
                "scripts/check-session-handles.py"
                for name in sorted(named - missing)
            )
    return problems


def silent_commands(root: Path) -> list[str]:
    problems = []
    sources = [*root.glob("core/src/**/*.rs"), *root.glob("cli/src/**/*.rs")]
    sources.extend(root.glob("plugins/*/src/**/*.rs"))
    for path in sorted(sources):
        relative = path.relative_to(root)
        if "tests" in relative.parts or path.stem in ("tests", "testing"):
            continue
        code = path.read_text(encoding="utf-8")
        for found in COMMANDS.finditer(code):
            if "has_network" not in methods(block(code, found.start())):
                problems.append(
                    f"{relative.as_posix()}: {found[1]} does not say whether it reaches the "
                    "network from outside the sandbox; write Command::has_network"
                )
    return problems


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--root", type=Path, default=Path(__file__).resolve().parents[1], help="workspace root"
    )
    root = parser.parse_args(argv).root
    problems = gaps(root, UNANSWERED) + silent_commands(root)
    for problem in problems:
        print(problem)
    if problems:
        print(f"check-session-handles: {len(problems)} problem(s)", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
