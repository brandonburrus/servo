use std::fmt::Debug;

use serde_json::{Value, json};

use super::*;
use crate::protocol::{
    CommittedPayload, Event, PermissionAccess, PermissionPattern, PermissionVerdict, PickItem,
    QueuedInput, SpendLimits, ToolDefinition, TransientPayload,
};
use crate::{
    AgentInfo, AgentLoad, AgentSent, AgentState, BrowserCell, BrowserColumn, BrowserRow,
    BrowserRowKind, BrowserSource, BrowserView, ChangeStatus, Completion, ContextPart, LineCounts,
    PagePart, PageRow, PermissionCause, PermissionCheckPart, PermissionEntry, PermissionModeSource,
    ProjectMode, Role, StoredSession,
};
use crate::{ModelPick, PageAction, PageChoice, PageField, PageKey, PagePreview};

/// Asserts that `value` is written as `wire` and read back unchanged.
fn shaped<T: Serialize + DeserializeOwned + PartialEq + Debug>(value: &T, wire: Value) {
    assert_eq!(serde_json::to_value(value).unwrap(), wire);
    assert_eq!(&serde_json::from_value::<T>(wire).unwrap(), value);
}

/// The one name a text has, at `name`.
fn one(name: std::ops::Range<usize>) -> Vec<std::ops::Range<usize>> {
    vec![name]
}

/// Asserts that a call with nothing optional set is written as `wire`.
fn called<C: Call + PartialEq + Debug>(call: &C, method: &str, wire: Value) {
    assert_eq!(C::METHOD, method);
    shaped(call, wire);
}

#[test]
fn the_greeting_is_pinned() {
    // `hello` is how two versions that disagree find out, so these exact bytes are
    // what every later version has to read.
    called(
        &Hello::new(ClientKind::Surface, "0.12.0"),
        "hello",
        json!({"protocol": 8, "version": "0.12.0", "client": "surface"}),
    );
    shaped(
        &Welcome::new(
            SessionId::new("s"),
            "0.12.0",
            Running::default()
                .with_turn(true)
                .with_queued(2)
                .with_jobs(1)
                .with_agents(3)
                .with_slash(1),
        ),
        json!({
            "protocol": 8,
            "version": "0.12.0",
            "session_id": "s",
            "running": {"turn": true, "queued": 2, "jobs": 1, "agents": 3, "slash": 1},
        }),
    );
    called(&Stop {}, "stop", json!({}));
}

#[test]
fn a_greeting_from_a_later_version_is_still_read() {
    let later = json!({"protocol": 9, "version": "9.0.0", "client": "surface", "env": {"A": "b"}});
    let hello: Hello = serde_json::from_value(later).unwrap();
    assert_eq!((hello.protocol, hello.version.as_str()), (9, "9.0.0"));
}

#[test]
fn the_calls_that_drive_a_session_have_their_shapes() {
    called(&Open::default(), "open", json!({}));
    called(
        &Open::default().with_after(Some(7)),
        "open",
        json!({"after": 7}),
    );
    called(&History::new(40), "history", json!({"before": 40}));
    called(&SendInput::new("hi"), "send", json!({"text": "hi"}));
    called(
        &SendInput::new("hi").with_front(true),
        "send",
        json!({"text": "hi", "front": true}),
    );
    called(
        &SteerInput::new("hi").with_attachments(vec![AttachmentId::new("file_1")]),
        "steer",
        json!({"text": "hi", "attachments": ["file_1"]}),
    );
    let named = json!({"text": "see @a.rs", "expand": [{"start": 4, "end": 9}]});
    let expand = one(4..9);
    called(
        &SendInput::new("see @a.rs").with_expand(expand.clone()),
        "send",
        named.clone(),
    );
    called(
        &SteerInput::new("see @a.rs").with_expand(expand),
        "steer",
        named,
    );
    let from = json!({"text": "it crashes", "from": "acme/app#7"});
    called(
        &SendInput::new("it crashes").with_from(Some("acme/app#7".to_owned())),
        "send",
        from.clone(),
    );
    called(
        &SteerInput::new("it crashes").with_from(Some("acme/app#7".to_owned())),
        "steer",
        from,
    );
    called(
        &TakeQueued::new(QueueId::new("queue_1")),
        "queue.take",
        json!({"queue_id": "queue_1"}),
    );
    called(
        &DropQueued::new(QueueId::new("queue_1")),
        "queue.drop",
        json!({"queue_id": "queue_1"}),
    );
    called(
        &SendUnsent::new(QueueId::new("queue_1")),
        "queue.send",
        json!({"queue_id": "queue_1"}),
    );
    called(
        &Attach::new("a.png", "aGk="),
        "attachment",
        json!({"name": "a.png", "data_b64": "aGk="}),
    );
    called(&Interrupt::default(), "interrupt", json!({"jobs": false}));
    called(&RunShell::new("ls"), "shell", json!({"command": "ls"}));
    called(&Reload {}, "reload", json!({}));
    called(&Leave::default(), "leave", json!({}));
    called(
        &Leave::default().with_end(true),
        "leave",
        json!({"end": true}),
    );
    let program = ServerReached::Stdio {
        command: "npx".to_owned(),
        args: Vec::new(),
        env: std::collections::BTreeMap::new(),
    };
    called(
        &GiveServers::new(vec![GivenServer::new("docs", program)]),
        "servers.give",
        json!({"servers": [{"name": "docs", "transport": "stdio", "command": "npx"}]}),
    );
}

#[test]
fn where_a_session_goes_on_is_asked_and_told() {
    called(&Place::default(), "place", json!({}));
    called(
        &Place::default().with_from(Some(SessionId::new("one"))),
        "place",
        json!({"from": "one"}),
    );
    shaped(&Settled::default(), json!({}));
    shaped(
        &Settled::default().with_note(Some("there is no commit yet".to_owned())),
        json!({"note": "there is no commit yet"}),
    );
    shaped(
        &Settled::default().with_moved(Some(Moved::new(SessionId::new("two")))),
        json!({"moved": {"session_id": "two"}}),
    );
    let moved = Moved::new(SessionId::new("two"))
        .with_cwd(Some("/trees/two".into()))
        .with_warnings(vec![Warning::new("it is not trusted", "trust it")]);
    shaped(
        &Settled::default()
            .with_note(Some("in a worktree".to_owned()))
            .with_moved(Some(moved)),
        json!({"note": "in a worktree", "moved": {
            "session_id": "two", "cwd": "/trees/two",
            "warnings": [{"message": "it is not trusted", "hint": "trust it"}],
        }}),
    );
}

#[test]
fn what_a_person_types_is_completed_by_its_kind() {
    called(
        &Complete::file("src/m"),
        "complete",
        json!({"kind": "file", "typed": "src/m"}),
    );
    called(
        &Complete::arguments("model", "openai/"),
        "complete",
        json!({"kind": "arguments", "command": "model", "typed": "openai/"}),
    );
    shaped(&Completions::default(), json!({}));
    let rows = vec![
        Completion::new("src/main.rs", ""),
        Completion::new("high", "Thinks longer").with_label("High"),
    ];
    shaped(
        &Completions::new(rows).with_reading(true),
        json!({
            "rows": [
                {"value": "src/main.rs"},
                {"value": "high", "label": "High", "detail": "Thinks longer"},
            ],
            "reading": true,
        }),
    );
    let unknown = json!({"kind": "weather", "typed": "su"});
    serde_json::from_value::<Complete>(unknown).expect_err("there is no such kind");
}

/// It is typed into again, so its names have to be where they were.
#[test]
fn a_message_that_was_taken_back_names_what_it_named() {
    shaped(&Taken::new("hi", Vec::new()), json!({"text": "hi"}));
    shaped(
        &Taken::new("see @a.rs", Vec::new()).with_expand(one(4..9)),
        json!({"text": "see @a.rs", "expand": [{"start": 4, "end": 9}]}),
    );
}

#[test]
fn a_call_about_an_agent_is_the_sessions_with_the_agent_named() {
    let about = |wire: Value| {
        let mut wire = wire;
        wire["agent"] = json!("3.1");
        wire
    };
    called(
        &ForAgent::new("3.1", Open::default().with_after(Some(7))),
        "open",
        about(json!({"after": 7})),
    );
    called(
        &ForAgent::new("3.1", History::new(40)),
        "history",
        about(json!({"before": 40})),
    );
    called(
        &ForAgent::new("3.1", SendInput::new("hi")),
        "send",
        about(json!({"text": "hi"})),
    );
    called(
        &ForAgent::new("3.1", SteerInput::new("hi")),
        "steer",
        about(json!({"text": "hi"})),
    );
    called(
        &ForAgent::new("3.1", Interrupt::default()),
        "interrupt",
        about(json!({"jobs": false})),
    );
    for (sent, wire) in [
        (AgentSent::Queued, "queued"),
        (AgentSent::Delivered, "delivered"),
        (AgentSent::Continued, "continued"),
    ] {
        shaped(&AgentTold::new(sent), json!({"delivery": wire}));
    }
    assert!(serde_json::from_value::<ForAgent<Open>>(json!({"limit": 3})).is_err());
}

#[test]
fn an_agents_event_is_the_sessions_with_the_agent_named() {
    let item = StreamItem::Lagged { dropped: 3 };
    let wire = json!({"agent": "2", "type": "lagged", "dropped": 3});
    let told = ForAgent::new("2", item);
    assert_eq!(<ForAgent<StreamItem> as Tell>::METHOD, "event");
    assert_eq!(serde_json::to_value(&told).unwrap(), wire);
    let read: ForAgent<StreamItem> = serde_json::from_value(wire).unwrap();
    assert_eq!(read.agent, "2");
    assert!(matches!(read.call, StreamItem::Lagged { dropped: 3 }));

    assert_eq!(AgentClosed::METHOD, "agent.closed");
    shaped(&AgentClosed::new("2"), json!({"agent": "2"}));
}

#[test]
fn a_state_lists_the_agents_and_how_busy_they_are() {
    let plain = AgentInfo::new("1", "agent", "look", AgentState::Queued);
    let whole = AgentInfo::new("1.2", "scout", "find it", AgentState::Failed)
        .with_reason(Some("the model is out".to_owned()))
        .with_definition(Some("explorer".to_owned()))
        .with_session_id(Some(SessionId::new("s")))
        .with_depth(2)
        .with_model(Some("p/m".to_owned()))
        .with_effort(Some("high".parse().unwrap()))
        .with_requests(4)
        .with_tokens(900)
        .with_cost_micros(Some(12))
        .with_limits(SpendLimits {
            requests: Some(9),
            ..SpendLimits::default()
        })
        .with_started_at_ms(5)
        .with_ended_at_ms(Some(6))
        .with_activity(Some("ls".to_owned()))
        .with_read_only(true)
        .with_enforced(false)
        .with_branch(Some("agents/find-it".to_owned()));
    let agents = AgentsState::new(AgentLoad::new(2, 1), vec![plain, whole]);
    let state = State::default().with_agents(Some(agents.clone()));
    shaped(
        &state,
        json!({"agents": {
            "load": {"running": 2, "queued": 1},
            "list": [
                {
                    "id": "1", "label": "agent", "state": "queued", "task": "look",
                    "depth": 1, "requests": 0, "tokens": 0, "started_at_ms": 0,
                    "read_only": false, "enforced": true,
                },
                {
                    "id": "1.2", "label": "scout", "state": "failed",
                    "reason": "the model is out", "task": "find it",
                    "definition": "explorer", "session_id": "s", "depth": 2,
                    "model": "p/m", "effort": "high", "requests": 4, "tokens": 900,
                    "cost_micros": 12, "limits": {"requests": 9}, "started_at_ms": 5,
                    "ended_at_ms": 6, "activity": "ls", "read_only": true,
                    "enforced": false, "branch": "agents/find-it",
                },
            ],
        }}),
    );
    assert_eq!(state.changes_since(&state), None);
    let mut told = State::default();
    told.merge(state);
    assert_eq!(told.agents, Some(agents));
}

#[test]
fn set_names_the_one_thing_it_changes() {
    called(
        &Set::Model("p/m".to_owned()),
        "set",
        json!({"model": "p/m"}),
    );
    called(
        &Set::Effort(Some("high".to_owned())),
        "set",
        json!({"effort": "high"}),
    );
    called(&Set::Effort(None), "set", json!({"effort": null}));
    called(&Set::Name("n".to_owned()), "set", json!({"name": "n"}));
    called(
        &Set::Mode(PermissionMode::Manual),
        "set",
        json!({"mode": "manual"}),
    );
}

#[test]
fn a_state_says_what_decides_the_commands() {
    let report = PermissionReport {
        mode: PermissionMode::Manual,
        mode_source: PermissionModeSource::Config("~/.servo/config.json".to_owned()),
        project_mode: Some(ProjectMode::new(
            PermissionMode::Manual,
            ".servo/config.json",
        )),
        entries: vec![PermissionEntry::new(
            PermissionPattern::command("git push"),
            PermissionVerdict::Ask,
            Some("-c".to_owned()),
        )],
        answers: vec![PermissionPattern::file("a.txt", PermissionAccess::Read)],
        read_only_commands: vec!["ls".to_owned()],
        always_refused: vec!["sudo".to_owned()],
        files_enforced: true,
        local_ports: Default::default(),
        sites: Default::default(),
        reviewer: None,
    };
    shaped(
        &State::default().with_permissions(Some(report)),
        json!({"permissions": {
            "mode": "manual",
            "mode_source": {"config": "~/.servo/config.json"},
            "project_mode": {"mode": "manual", "file": ".servo/config.json"},
            "entries": [{
                "pattern": {"kind": "command", "pattern": "git push"},
                "verdict": "ask", "source": "-c",
            }],
            "answers": [{"kind": "file", "pattern": "a.txt", "access": "read"}],
            "read_only_commands": ["ls"],
            "always_refused": ["sudo"],
            "files_enforced": true,
        }}),
    );
    shaped(
        &State::default().with_permissions(Some(PermissionReport::default())),
        json!({"permissions": {"mode": "all", "mode_source": "default", "files_enforced": false}}),
    );
}

#[test]
fn a_line_is_checked_part_by_part() {
    called(
        &CheckPermissions {
            line: "ls && git push".to_owned(),
        },
        "permissions.check",
        json!({"line": "ls && git push"}),
    );
    shaped(
        &PermissionCheck::new(PermissionVerdict::Allow, Vec::new()),
        json!({"verdict": "allow"}),
    );
    let push = PermissionCause::entry("git push", Some("-c".to_owned()));
    let parts = vec![
        PermissionCheckPart::new("ls", None, PermissionVerdict::Allow, None),
        PermissionCheckPart::new("git push", None, PermissionVerdict::Ask, Some(push)),
        PermissionCheckPart::new(
            "a.txt",
            Some(PermissionAccess::Write),
            PermissionVerdict::Ask,
            Some(PermissionCause::mode(PermissionMode::Auto, None)),
        ),
    ];
    shaped(
        &PermissionCheck::new(PermissionVerdict::Ask, parts)
            .with_reviewed(true)
            .with_unreadable(Some("$x".to_owned())),
        json!({
            "verdict": "ask",
            "reviewed": true,
            "unreadable": "$x",
            "parts": [
                {"text": "ls", "verdict": "allow"},
                {
                    "text": "git push", "verdict": "ask",
                    "cause": {"type": "entry", "entry": "git push", "source": "-c"},
                },
                {
                    "text": "a.txt", "access": "write", "verdict": "ask",
                    "cause": {"type": "mode", "mode": "auto"},
                },
            ],
        }),
    );
}

#[test]
fn an_answer_names_the_request_it_is_for() {
    called(
        &Answer::Approval {
            approval_id: ApprovalId::new("apr_1"),
            decision: ApprovalDecision::AllowOnce,
        },
        "answer",
        json!({"approval_id": "apr_1", "decision": "allow_once"}),
    );
    called(
        &Answer::Question {
            question_id: QuestionId::new("q_1"),
            reply: QuestionReply::Answered("yes".to_owned()),
        },
        "answer",
        json!({"question_id": "q_1", "reply": {"answered": "yes"}}),
    );
    called(
        &Answer::Question {
            question_id: QuestionId::new("q_1"),
            reply: QuestionReply::Declined,
        },
        "answer",
        json!({"question_id": "q_1", "reply": "declined"}),
    );
    let globs = vec![PermissionPattern::command("git push")];
    let wire = json!([{"kind": "command", "pattern": "git push"}]);
    for (answer, wire) in [
        (PermissionAnswer::Once, json!("once")),
        (
            PermissionAnswer::Session(globs.clone()),
            json!({"session": wire}),
        ),
        (PermissionAnswer::Always(globs), json!({"always": wire})),
        (PermissionAnswer::deny(None), json!({"deny": {}})),
        (
            PermissionAnswer::deny(Some("not today".to_owned())),
            json!({"deny": {"reason": "not today"}}),
        ),
    ] {
        called(
            &Answer::Permission {
                permission_id: PermissionId::new("perm_1"),
                answer,
            },
            "answer",
            json!({"permission_id": "perm_1", "answer": wire}),
        );
    }
    assert!(
        serde_json::from_value::<Answer>(json!({"decision": "allow_once"})).is_err(),
        "an answer to nothing in particular is not an answer"
    );
}

#[test]
fn slash_commands_and_what_they_show_have_their_shapes() {
    called(
        &RunSlash::new("jobs", "ls"),
        "slash.run",
        json!({"name": "jobs", "args": "ls"}),
    );
    shaped(
        &SlashEnded::new(SlashOutcome::Cancelled),
        json!({"outcome": "cancelled"}),
    );
    called(&CancelSlash {}, "slash.cancel", json!({}));
    called(
        &ReadDetail::new(3, 0),
        "page.detail",
        json!({"page_id": 3, "row": 0}),
    );
    called(&CloseAside::new(2), "aside.close", json!({"aside_id": 2}));
    shaped(&Print::new("hi"), json!({"text": "hi"}));
    assert_eq!(Progress::METHOD, "ui.progress");
    shaped(
        &Progress::new(NoticeKind::Compaction, "Compaction is running..."),
        json!({"notice": "compaction", "text": "Compaction is running..."}),
    );
    shaped(
        &Aside::new(2, "btw"),
        json!({"aside_id": 2, "title": "btw"}),
    );
    shaped(
        &Aside::new(2, "btw").with_text(Some("said".to_owned())),
        json!({"aside_id": 2, "title": "btw", "text": "said"}),
    );
    called(
        &SwitchTo::Stored(StoredSession::new("01J")),
        "ui.switch",
        json!({"type": "stored", "id": "01J"}),
    );
    called(
        &PickParams::new(SessionId::new("s"), "Which?", vec![PickItem::new("one")]),
        "ui.pick",
        json!({
            "session_id": "s",
            "title": "Which?",
            "items": [{"label": "one", "detail": null, "trailing": null}],
        }),
    );
    let offers = ModelOffers::new("a/b", Vec::new()).with_role(Some("Reviewer".to_owned()));
    called(
        &PickModel::new(offers),
        "ui.model",
        json!({"offers": {
            "current": "a/b", "conversation_tokens": 0, "providers": [], "role": "Reviewer",
        }}),
    );
    for (pick, says) in [
        (None, json!({})),
        (
            Some(ModelPick::new("a/c")),
            json!({"pick": {"model": "a/c"}}),
        ),
        (
            Some(
                ModelPick::new("a/c")
                    .with_effort(Some("low".to_owned()))
                    .with_save_default(true),
            ),
            json!({"pick": {"model": "a/c", "effort": "low", "save_default": true}}),
        ),
    ] {
        let picked = ModelPicked::new(pick);
        assert_eq!(serde_json::to_value(&picked).unwrap(), says);
        assert_eq!(serde_json::from_value::<ModelPicked>(says).unwrap(), picked);
    }
    called(&SetUpProvider::default(), "ui.provider", json!({}));
    for (name, says) in [(None, json!({})), (Some("acme"), json!({"name": "acme"}))] {
        let chosen = ProviderChosen::new(name.map(str::to_owned));
        assert_eq!(serde_json::to_value(&chosen).unwrap(), says);
    }
}

#[test]
fn a_page_is_sent_without_the_details_behind_its_rows() {
    let page = Page::table(
        "Messages",
        ["id"],
        vec![
            PageRow::new(["m1"]).with_detail_lazy(|| panic!("nobody opened the row")),
            PageRow::new(["m2"]),
        ],
    );
    called(
        &ShowPage::new(4, &page),
        "ui.page",
        json!({
            "page_id": 4,
            "title": "Messages",
            "content": {
                "type": "table",
                "columns": ["id"],
                "rows": [
                    {"cells": ["m1"], "has_detail": true},
                    {"cells": ["m2"], "has_detail": false},
                ],
            },
        }),
    );
    called(
        &ShowPage::new(5, &Page::text("Prompt", "words")),
        "ui.page",
        json!({"page_id": 5, "title": "Prompt", "content": {"type": "text", "text": "words"}}),
    );
    let parts = vec![
        PagePart::Note {
            text: "about".into(),
        },
        PagePart::Rule,
        PagePart::Text {
            text: "words".into(),
            marker: Some("[core.base]".into()),
            language: None,
        },
        PagePart::Text {
            text: "more".into(),
            marker: None,
            language: Some("python".into()),
        },
    ];
    called(
        &ShowPage::new(6, &Page::parts("Prompt", parts)),
        "ui.page",
        json!({"page_id": 6, "title": "Prompt", "content": {"type": "parts", "parts": [
            {"type": "note", "text": "about"},
            {"type": "rule"},
            {"type": "text", "text": "words", "marker": "[core.base]"},
            {"type": "text", "text": "more", "language": "python"},
        ]}}),
    );
}

#[test]
fn a_page_to_look_through_is_sent_with_its_rows_and_read_by_sheet() {
    struct Source;
    impl BrowserSource for Source {
        fn read(&self, _row: usize, _sheet: Sheet) -> Vec<PagePart> {
            panic!("nobody opened a row")
        }
        fn find(&self, _text: &str) -> Vec<usize> {
            panic!("nobody searched")
        }
    }
    let cell = |text: &str| BrowserCell::new(text, Role::Dim);
    let rows = vec![
        BrowserRow::new("Session", cell("◆"), vec![0])
            .with_kind(BrowserRowKind::Whole)
            .with_name(Some("Top".into()))
            .with_facts(vec![cell("2s")]),
        BrowserRow::new("Build", cell("$"), vec![0, 1])
            .with_other(Some("make".into()))
            .with_title(Some("Build it".into()))
            .with_quiet(true)
            .with_at("10:00".into())
            .with_cells(vec![
                cell("2s").with_value(Some(2000)),
                BrowserCell::default(),
            ])
            .with_under(Some(0))
            .with_within(Some(0))
            .with_sheets(vec![Sheet::Details, Sheet::RequestBody]),
    ];
    let views = vec![
        BrowserView::new("All", vec![0]),
        BrowserView::new("Cost", vec![0])
            .with_headings(true)
            .with_within(true)
            .with_other(true),
    ];
    let columns = vec![
        BrowserColumn::new("Time").with_sorted(Some("Slowest".into())),
        BrowserColumn::new("Result"),
    ];
    let browser = Browser::new(views, columns, rows)
        .with_start(1)
        .with_view(1);
    called(
        &ShowPage::new(4, &Page::browser("Inspect", browser, Source)),
        "ui.page",
        json!({"page_id": 4, "title": "Inspect", "content": {"type": "browser", "browser": {
            "views": [
                {"name": "All", "columns": [0]},
                {"name": "Cost", "columns": [0], "headings": true, "within": true, "other": true},
            ],
            "columns": [{"name": "Time", "sorted": "Slowest"}, {"name": "Result"}],
            "rows": [
                {
                    "kind": "whole", "text": "Session", "name": "Top",
                    "mark": {"text": "◆", "tone": "dim"}, "views": [0], "sheets": ["details"],
                    "facts": [{"text": "2s", "tone": "dim"}],
                },
                {
                    "kind": "item", "text": "Build", "other": "make", "title": "Build it",
                    "mark": {"text": "$", "tone": "dim"}, "quiet": true, "at": "10:00",
                    "cells": [{"text": "2s", "tone": "dim", "value": 2000}, {"tone": "faint"}],
                    "views": [0, 1], "under": 0, "within": 0,
                    "sheets": ["details", "request_body"],
                },
            ],
            "start": 1, "view": 1,
        }}}),
    );
    called(
        &ReadDetail::new(4, 1).with_sheet(Some(Sheet::Records)),
        "page.detail",
        json!({"page_id": 4, "row": 1, "sheet": "records"}),
    );
    called(
        &FindInPage::new(4, "make"),
        "page.find",
        json!({"page_id": 4, "text": "make"}),
    );
    shaped(&FoundRows::new(vec![1]), json!({"rows": [1]}));
    shaped(&DetailText::new("one"), json!({"text": "one"}));
    let parts = vec![
        PagePart::heading_with("Time", "2s", Role::Prose),
        PagePart::field("Folder", "/work"),
        PagePart::Command {
            text: "make".into(),
        },
        PagePart::Output { text: "ok".into() },
        PagePart::markdown("`make` it"),
        PagePart::Bar {
            name: "Model".into(),
            fill: vec![(0, 500)],
            value: "1s".into(),
            tone: Role::Accent,
        },
        PagePart::Link {
            text: "To it".into(),
            row: Some(1),
            sheet: Some(Sheet::Request),
        },
        PagePart::Record {
            seq: 3,
            kind: "tool.started".into(),
            clock: "10:00:00".into(),
            json: Some("{}".into()),
        },
        PagePart::Fold {
            name: "User".into(),
            preview: "fix".into(),
            size: "1 token".into(),
            new: true,
            open: true,
            parts: vec![PagePart::text("fix")],
        },
        PagePart::heading_of("1 file changes", LineCounts::new(1, 2)),
        PagePart::File {
            path: "a.rs".into(),
            status: ChangeStatus::Modified,
            note: "Changed back".into(),
            counts: Some(LineCounts::new(1, 2)),
        },
        PagePart::Diff {
            path: "a.rs".into(),
            diff: FileDiff::Binary,
            file: None,
        },
    ];
    shaped(
        &DetailText::parts(parts),
        json!({"parts": [
            {"type": "heading", "text": "Time", "note": "2s", "tone": "prose"},
            {"type": "field", "name": "Folder", "value": "/work", "tone": "prose"},
            {"type": "command", "text": "make"},
            {"type": "output", "text": "ok"},
            {"type": "markdown", "text": "`make` it"},
            {"type": "bar", "name": "Model", "fill": [[0, 500]], "value": "1s", "tone": "accent"},
            {"type": "link", "text": "To it", "row": 1, "sheet": "request"},
            {"type": "record", "seq": 3, "kind": "tool.started", "clock": "10:00:00", "json": "{}"},
            {
                "type": "fold", "name": "User", "preview": "fix", "size": "1 token", "new": true,
                "open": true, "parts": [{"type": "text", "text": "fix"}],
            },
            {
                "type": "heading", "text": "1 file changes", "tone": "prose",
                "counts": {"added": 1, "removed": 2},
            },
            {
                "type": "file", "path": "a.rs", "status": "modified", "note": "Changed back",
                "counts": {"added": 1, "removed": 2},
            },
            {"type": "diff", "path": "a.rs", "diff": {"kind": "binary"}},
        ]}),
    );
}

#[test]
fn how_full_the_context_is_leaves_out_what_is_not_known() {
    called(&ReadContextUse::default(), "context.use", json!({}));
    shaped(&ContextUse::default(), json!({}));
    let full = ContextUse::default()
        .with_used(Some(5))
        .with_window(Some(9));
    shaped(&full, json!({"used": 5, "window": 9}));
    shaped(
        &full.with_parts(vec![ContextPart::new("Skills", 3)]),
        json!({"used": 5, "window": 9, "parts": [{"name": "Skills", "tokens": 3}]}),
    );
}

#[test]
fn data_is_asked_and_answered_by_its_source() {
    called(&ReadData::Prompt, "data", json!({"source": "prompt"}));
    called(
        &ReadData::Request { seq: 9 },
        "data",
        json!({"source": "request", "seq": 9}),
    );
    shaped(
        &Data::Request {
            request: StoredRequest::unverified(9, "it changed", "look again"),
        },
        json!({"source": "request", "request": {
            "seq": 9, "verified": false, "reason": "it changed", "hint": "look again",
        }}),
    );
    let report = PromptReport {
        definitions: ToolDefinition::bash(),
        sections: vec![crate::PromptSection::new("core.base", 0, 4)],
        ..PromptReport::default()
    };
    let wire = serde_json::to_value(Data::Prompt { report }).unwrap();
    assert_eq!(
        wire["report"]["sections"],
        json!([{"id": "core.base", "start": 0, "end": 4}])
    );
    assert_eq!(
        wire["report"]["definitions"][0]["function"]["name"],
        json!("bash")
    );
}

#[test]
fn a_moment_is_made_of_events_a_client_already_reads() {
    let started = Event::committed(
        3,
        "2026-01-01T00:00:00.000Z".to_owned(),
        CommittedPayload::TurnStarted {
            turn_id: TurnId::new("turn_1"),
        },
    );
    let output = Event::transient(TransientPayload::ToolOutput {
        call_id: CallId::new("call_1"),
        data: "so far".to_owned(),
    });
    let queued = QueuedInput::new(QueueId::new("queue_1"), TurnId::new("turn_2"), "next @a")
        .with_attachments(vec!["a.png".to_owned()])
        .with_expand(one(5..7));
    shaped(
        &Moment::new(HistoryPage::new(vec![started], true), 3)
            .with_live(vec![output])
            .with_queue(vec![queued]),
        json!({
            "page": {
                "events": [{
                    "type": "turn.started", "seq": 3, "ts": "2026-01-01T00:00:00.000Z",
                    "turn_id": "turn_1",
                }],
                "more": true,
            },
            "live": [{"type": "tool.output", "call_id": "call_1", "data": "so far"}],
            "waiting": [],
            "queue": [{
                "id": "queue_1", "turn_id": "turn_2", "steering": false, "text": "next @a",
                "attachments": ["a.png"], "expand": [{"start": 5, "end": 7}],
            }],
            "position": 3,
        }),
    );
}

#[test]
fn a_state_says_since_when_a_turn_runs_and_who_looks_on() {
    shaped(
        &State::default()
            .with_activity(Some(
                ActivityState::new(Phase::Working, None)
                    .with_turn_started_at_ms(Some(1_767_225_600_000)),
            ))
            .with_surfaces(Some(2)),
        json!({
            "activity": {"phase": "working", "turn_started_at_ms": 1_767_225_600_000_u64},
            "surfaces": 2,
        }),
    );
}

fn whole() -> State {
    State::default()
        .with_session(Some(SessionState::new(SessionId::new("s"))))
        .with_model(Some(ModelState::new("p/m", ReasoningInfo::default())))
        .with_activity(Some(ActivityState::new(Phase::Idle, None)))
        .with_jobs(Some(vec!["job_1".to_owned()]))
}

#[test]
fn a_state_change_holds_only_the_groups_that_changed() {
    let told = whole();
    let now = told
        .clone()
        .with_activity(Some(ActivityState::new(Phase::Working, None)))
        .with_jobs(Some(Vec::new()));
    let change = now.changes_since(&told).expect("two groups changed");
    shaped(
        &change,
        json!({"activity": {"phase": "working"}, "jobs": []}),
    );
    let mut merged = told;
    merged.merge(change);
    assert_eq!(merged, now);
}

#[test]
fn a_state_that_did_not_change_is_not_sent() {
    assert_eq!(whole().changes_since(&whole()), None);
}

#[test]
fn the_first_state_is_sent_whole() {
    assert_eq!(whole().changes_since(&State::default()), Some(whole()));
}

#[test]
fn an_adornment_is_sent_as_it_was_drawn() {
    shaped(
        &PromptState::new(
            None,
            vec![Adornment::new(
                "jobs",
                PromptAdornmentSlot::AboveRight,
                5,
                vec![PromptAdornmentSpan::new("2 jobs", Role::Dim)],
            )],
        ),
        json!({"adornments": [{
            "id": "jobs", "slot": "above-right", "order": 5,
            "spans": [{"text": "2 jobs", "role": "dim"}],
        }]}),
    );
    shaped(
        &Adornment::new("plan", PromptAdornmentSlot::AboveRight, 1, Vec::new())
            .with_waits(Some(crate::Waiting::new("A plan waits", "Review", "/plan"))),
        json!({
            "id": "plan", "slot": "above-right", "order": 1, "spans": [],
            "waits": {"says": "A plan waits", "verb": "Review", "opens": "/plan"},
        }),
    );
}

#[test]
fn a_command_says_what_a_surface_needs_to_know_first() {
    let doc = CommandDoc::new("compact", "Summarize").with_usage("[focus]");
    shaped(
        &SlashState::new(doc, crate::CommandActivity::new("Asking"), true, true),
        json!({
            "name": "compact", "usage": "[focus]", "summary": "Summarize",
            "activity": { "text": "Asking" }, "cancellable": true, "echoed": true,
        }),
    );
}

#[test]
fn an_upload_is_printed_without_its_bytes() {
    let printed = format!("{:?}", Attach::new("a.png", "c2VjcmV0"));
    assert!(printed.contains("a.png") && !printed.contains("c2VjcmV0"));
}

#[test]
fn a_piece_of_the_worst_text_still_fits_a_line() {
    // Every character here doubles when it is escaped, which is the most one can.
    let piece = Piece::new(u64::MAX, "\"".repeat(PIECE_SIZE), false);
    let line = serde_json::to_string(&piece).unwrap();
    assert!(line.len() + 128 < LINE_LIMIT, "{}", line.len());
}

#[test]
fn what_is_done_on_a_page_has_its_shapes() {
    struct Nothing;
    impl BrowserSource for Nothing {
        fn read(&self, _row: usize, _sheet: Sheet) -> Vec<PagePart> {
            Vec::new()
        }
        fn find(&self, _text: &str) -> Vec<usize> {
            Vec::new()
        }
    }
    let views = vec![BrowserView::new("All", Vec::new())];
    let rows = vec![
        BrowserRow::new("Runs", BrowserCell::default(), vec![0]).with_kind(BrowserRowKind::Label),
        BrowserRow::new("make", BrowserCell::default(), vec![0])
            .with_id("make".into())
            .with_follow(true)
            .with_actions(vec![PageAction::new(
                "change",
                Some(PageKey::Enter),
                "Change",
            )])
            .with_sheets(vec![Sheet::Whole]),
    ];
    let browser = Browser::new(views, Vec::new(), rows)
        .with_empty(vec![PagePart::note("No rule yet")])
        .with_actions(vec![
            PageAction::new("add", Some(PageKey::Letter('a')), "Add"),
            PageAction::new("save", Some(PageKey::Ctrl('S')), "Save"),
            PageAction::new("export", None, "Export"),
        ]);
    let page = Page::browser("Rules", browser, Nothing);
    let content = json!({"type": "browser", "browser": {
        "views": [{"name": "All"}],
        "rows": [
            {"kind": "label", "text": "Runs", "mark": {"tone": "faint"}, "views": [0], "sheets": ["details"]},
            {
                "kind": "item", "text": "make", "mark": {"tone": "faint"}, "views": [0],
                "sheets": ["whole"], "id": "make", "follow": true,
                "actions": [{"id": "change", "key": "enter", "label": "Change"}],
            },
        ],
        "start": 0, "view": 0,
        "empty": [{"type": "note", "text": "No rule yet"}],
        "actions": [
            {"id": "add", "key": {"letter": "a"}, "label": "Add"},
            {"id": "save", "key": {"ctrl": "S"}, "label": "Save"},
            {"id": "export", "label": "Export"},
        ],
    }});
    called(
        &ShowPage::new(4, &page).with_open(true),
        "ui.page",
        json!({"page_id": 4, "title": "Rules", "content": content.clone(), "open": true}),
    );
    assert_eq!(ChangePage::METHOD, "ui.page.show");
    shaped(
        &ChangePage::new(4, &page),
        json!({"page_id": 4, "title": "Rules", "content": content}),
    );
    shaped(&ChangePage::close(4), json!({"page_id": 4}));
    assert_eq!(SayOnPage::METHOD, "ui.page.say");
    shaped(
        &SayOnPage::new(4, "Saved"),
        json!({"page_id": 4, "text": "Saved"}),
    );

    let act = PageAct::new("change", vec!["make".into()]);
    assert_eq!(act.row(), Some("make"));
    called(
        &ActOnPage::new(4, act),
        "page.act",
        json!({"page_id": 4, "action": "change", "rows": ["make"]}),
    );
    let add = PageAct::new("add", Vec::new());
    assert_eq!(add.row(), None);
    shaped(
        &ActOnPage::new(4, add),
        json!({"page_id": 4, "action": "add"}),
    );
}

#[test]
fn a_question_on_a_page_has_its_shapes() {
    let field = PageField::new("git").with_hint("npm test".into());
    let choices = vec![
        PageChoice::new("Ask me first").with_note("It waits".into()),
        PageChoice::new("Run it"),
    ];
    let question = PageQuestion::new("Which command?")
        .with_text(vec![PagePart::note("It covers more")])
        .with_field(Some(field.clone().with_secret(true)))
        .with_choices(choices)
        .with_start(1)
        .with_path(vec!["Rules".into(), "Add".into()])
        .with_error(Some("Say which".into()))
        .with_verb(Some("Next".into()));
    called(
        &AskOnPage::new(4, question),
        "ui.page.ask",
        json!({"page_id": 4, "question": {
            "title": "Which command?",
            "text": [{"type": "note", "text": "It covers more"}],
            "field": {"text": "git", "hint": "npm test", "secret": true},
            "choices": [{"label": "Ask me first", "note": "It waits"}, {"label": "Run it"}],
            "start": 1,
            "path": ["Rules", "Add"],
            "error": "Say which",
            "verb": "Next",
        }}),
    );

    // What a text comes to is asked for, so only that there is something is sent.
    let preview = PagePreview::new(|text| vec![PagePart::text(text)]);
    assert_eq!(format!("{preview:?}"), "PagePreview");
    assert_eq!(preview, preview.clone());
    assert_ne!(preview, PagePreview::new(|text| vec![PagePart::text(text)]));
    let previewed = PageQuestion::new("").with_field(Some(field.with_preview(Some(preview))));
    let sent = serde_json::to_value(AskOnPage::new(4, previewed)).expect("it is written");
    assert_eq!(
        sent,
        json!({
            "page_id": 4,
            "question": {"field": {"text": "git", "hint": "npm test"}, "start": 0},
            "previews": true,
        })
    );
    called(
        &PreviewAnswer::new(4, "git push"),
        "page.preview",
        json!({"page_id": 4, "text": "git push"}),
    );

    shaped(&PageAnswered::new(None), json!({}));
    shaped(
        &PageAnswered::new(Some(PageAnswer::Chosen(1))),
        json!({"answer": {"chosen": 1}}),
    );
    let typed = PageAnswer::Typed("sk-1".into());
    assert!(!format!("{typed:?}").contains("sk-1"), "it may be a secret");
    shaped(
        &PageAnswered::new(Some(typed)),
        json!({"answer": {"typed": "sk-1"}}),
    );
}
