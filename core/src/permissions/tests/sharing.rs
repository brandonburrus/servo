//! The policy a session shares, and what becomes of a refusal.

use std::path::Path;
use std::sync::{Arc, Mutex};

use servo_agent_plugin_sdk::{
    AutomationRun, CommandGlob, CommittedPayload, Denial, Event, EventPayload, FileAccess,
    FileRule, ForkedFrom, PathGlob, PathPlaces, PermissionAccess, PermissionMode,
    PermissionModeSource, PermissionPattern, PermissionVerdict, RunTerms, SessionId, TurnReason,
};

use crate::config::{CommandRule, GuardedFile, PermissionsConfig};
use crate::permissions::{
    Inherited, Lineage, Permissions, Policy, Remembered, Surroundings, is_closed, sort_refused,
};
use crate::plugins::RedactionBoundary;
use crate::session::Identity;
use crate::{Emitter, EventSink};

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<Event>>>);

impl EventSink for Log {
    fn write(&self, event: Event) -> std::io::Result<()> {
        self.0.lock().expect("log").push(event);
        Ok(())
    }
}

impl Log {
    fn events(&self) -> Vec<Event> {
        self.0.lock().expect("log").clone()
    }
}

fn rule(glob: &str, verdict: PermissionVerdict) -> CommandRule {
    CommandRule {
        glob: CommandGlob::parse(glob).expect("a glob"),
        verdict,
        source: Some("config.json".to_owned()),
        from_project: false,
    }
}

fn file(glob: &str, access: PermissionAccess, verdict: PermissionVerdict) -> GuardedFile {
    GuardedFile {
        rule: FileRule::new(PathGlob::parse(glob).expect("a glob"), access, verdict),
        source: None,
    }
}

fn argv(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

fn numbered(payloads: Vec<CommittedPayload>) -> Vec<Event> {
    payloads
        .into_iter()
        .enumerate()
        .map(|(index, payload)| {
            Event::committed(index as u64 + 1, "2026-12-23T10:00:00Z".to_owned(), payload)
        })
        .collect()
}

fn created(forked_through: Option<u64>) -> CommittedPayload {
    let mut created: CommittedPayload = serde_json::from_value(serde_json::json!({
        "type": "session.created",
        "schema_version": servo_agent_plugin_sdk::EVENT_SCHEMA_VERSION,
        "session_id": "sess_1",
        "cwd": "/",
        "model": "m",
        "provider": "p",
        "api": "chat_completions",
        "executor": "none",
        "servo_version": "0",
        "plugins": [],
        "system_prompt_sha256": "0",
        "system_prompt_blob": "sha256:0",
    }))
    .expect("a created record");
    if let (CommittedPayload::SessionCreated { forked_from, .. }, Some(seq)) =
        (&mut created, forked_through)
    {
        *forked_from = Some(ForkedFrom::new(SessionId::from("sess_0"), 1, seq));
    }
    created
}

fn remembered(pattern: &str) -> CommittedPayload {
    CommittedPayload::PermissionRemembered {
        kind: servo_agent_plugin_sdk::PermissionKind::Command,
        pattern: pattern.to_owned(),
        access: None,
    }
}

fn answers(permissions: &Permissions) -> Vec<String> {
    permissions
        .report(false)
        .answers
        .into_iter()
        .map(|answer| answer.pattern)
        .collect()
}

#[test]
fn a_log_gives_back_the_answers_and_the_mode_it_holds() {
    let events = numbered(vec![
        created(None),
        CommittedPayload::PermissionModeChanged {
            mode: PermissionMode::Manual,
        },
        remembered("git push"),
        remembered("npm install"),
        remembered("npm install"),
        CommittedPayload::PermissionForgotten {
            kind: Some(servo_agent_plugin_sdk::PermissionKind::Command),
            pattern: Some("git push".to_owned()),
            access: None,
        },
        CommittedPayload::PermissionRemembered {
            kind: servo_agent_plugin_sdk::PermissionKind::File,
            pattern: "/work/a".to_owned(),
            access: Some(PermissionAccess::Write),
        },
        // Neither can be read, so neither allows anything.
        remembered(""),
        CommittedPayload::PermissionRemembered {
            kind: servo_agent_plugin_sdk::PermissionKind::File,
            pattern: "/work/b".to_owned(),
            access: None,
        },
    ]);
    let permissions = Permissions::default();
    permissions.restore(Remembered::from_events(&events));

    assert_eq!(answers(&permissions), ["npm install", "/work/a"]);
    let report = permissions.report(false);
    assert_eq!(report.mode, PermissionMode::Manual);
    assert_eq!(report.mode_source, PermissionModeSource::Session);

    let mut cleared = events;
    cleared.extend(
        numbered(vec![CommittedPayload::PermissionForgotten {
            kind: None,
            pattern: None,
            access: None,
        }])
        .into_iter()
        .map(|event| match event.payload {
            EventPayload::PermissionForgotten { .. } => Event::committed(
                99,
                String::new(),
                CommittedPayload::PermissionForgotten {
                    kind: None,
                    pattern: None,
                    access: None,
                },
            ),
            _ => event,
        }),
    );
    permissions.restore(Remembered::from_events(&cleared));
    assert!(answers(&permissions).is_empty());
}

#[test]
fn a_fork_keeps_its_sources_mode_and_none_of_its_answers() {
    let events = numbered(vec![
        created(Some(3)),
        CommittedPayload::PermissionModeChanged {
            mode: PermissionMode::Manual,
        },
        remembered("git push"),
        remembered("npm install"),
    ]);
    let permissions = Permissions::default();
    permissions.restore(Remembered::from_events(&events));

    assert_eq!(answers(&permissions), ["npm install"], "its own answer");
    assert_eq!(permissions.policy().mode, PermissionMode::Manual);
}

#[test]
fn a_mode_chosen_before_the_first_message_waits_for_the_log() {
    let log = Log::default();
    let emitter = Emitter::new(Arc::new(log.clone()));
    let identity = Identity::pending();
    let permissions = Permissions::default();
    permissions.record_in(
        emitter.clone(),
        identity.clone(),
        RedactionBoundary::default(),
    );

    permissions
        .choose(PermissionMode::Manual)
        .expect("a mode is chosen");
    assert!(log.events().is_empty(), "nothing names the session yet");
    assert!(permissions.in_use());

    identity.seal(vec![created(None)]);
    assert!(identity.ensure_created(&emitter));
    permissions.settle();
    permissions.settle();
    permissions
        .choose(PermissionMode::Manual)
        .expect("the same mode is no change");

    let modes = log
        .events()
        .iter()
        .filter(|event| matches!(event.payload, EventPayload::PermissionModeChanged { .. }))
        .count();
    assert_eq!(modes, 1);
}

#[test]
fn forgetting_takes_back_one_spelling_or_all_and_says_how_many() {
    let permissions = Permissions::default();
    permissions
        .remember(&[
            PermissionPattern::command("git push"),
            PermissionPattern::file("/work/a", PermissionAccess::Read),
            PermissionPattern::file("/work/a", PermissionAccess::Write),
        ])
        .expect("remembered");

    assert_eq!(permissions.forget(Some("git  push")).expect("ok"), 1);
    assert_eq!(permissions.forget(Some("git push")).expect("ok"), 0);
    assert_eq!(permissions.forget(Some("/work/a")).expect("ok"), 2);
    assert_eq!(permissions.forget(None).expect("ok"), 0);
    assert!(
        permissions
            .remember(&[PermissionPattern::command("")])
            .is_err()
    );
}

/// The log of a session that works in `cwd`, which `parent` started, and which holds
/// `modes` after what it copied through `copied`.
fn log_above(
    cwd: &str,
    parent: Option<&str>,
    copied: Option<u64>,
    modes: &[PermissionMode],
) -> Vec<Event> {
    let mut started = created(copied);
    if let CommittedPayload::SessionCreated {
        cwd: folder,
        parent_id,
        ..
    } = &mut started
    {
        *folder = cwd.to_owned();
        *parent_id = parent.map(SessionId::from);
    }
    let modes = modes.iter().copied();
    let chosen = modes.map(|mode| CommittedPayload::PermissionModeChanged { mode });
    numbered(std::iter::once(started).chain(chosen).collect())
}

fn above(logs: &[Vec<Event>]) -> Lineage {
    let mut lineage = Lineage::default();
    for log in logs {
        lineage.add(log);
    }
    lineage
}

fn guarded(rules: &[FileRule]) -> Vec<&str> {
    rules.iter().map(|rule| rule.pattern.as_str()).collect()
}

#[test]
fn an_agents_session_that_is_opened_is_held_to_the_mode_above_it() {
    let (all, manual) = (PermissionMode::All, PermissionMode::Manual);
    let config = PermissionsConfig::default();
    let permissions = Permissions::new(&config);
    let lineage = above(&[log_above("/owner", None, None, &[manual])]);
    permissions
        .hold_to(&lineage, "/owner".as_ref())
        .expect("held");

    let own = log_above("/owner", Some("sess_0"), None, &[all]);
    permissions.restore(Remembered::from_events(&own));
    let report = permissions.report(false);
    assert_eq!(report.mode, manual, "its own log does not loosen it");
    assert_eq!(report.mode_source, PermissionModeSource::Parent);
    let refused = permissions.choose(all).expect_err("looser").to_string();
    assert!(
        refused.contains("in manual, and this one cannot be looser"),
        "{refused}"
    );
    permissions.configure(&config);
    assert_eq!(permissions.report(false).mode, manual, "nor does a reload");
    permissions.choose(manual).expect("as strict");
}

#[test]
fn an_agents_session_that_is_opened_can_be_stricter_than_what_is_above_it() {
    let permissions = Permissions::default();
    let lineage = above(&[log_above("/owner", None, None, &[])]);
    permissions
        .hold_to(&lineage, "/owner".as_ref())
        .expect("held");

    permissions
        .choose(PermissionMode::Manual)
        .expect("stricter");
    assert_eq!(permissions.report(false).mode, PermissionMode::Manual);
    permissions
        .choose(PermissionMode::All)
        .expect("nothing above says otherwise");
}

/// The mode of each session above counts, as it was chosen there last. One an agent only
/// has in its copy of the conversation above was never its own.
#[test]
fn the_strictest_mode_of_a_lineage_leaves_out_the_copied_ones() {
    let (all, manual) = (PermissionMode::All, PermissionMode::Manual);
    let mode = |logs: &[Vec<Event>]| {
        let permissions = Permissions::default();
        permissions
            .hold_to(&above(logs), "/owner".as_ref())
            .expect("held");
        permissions.report(false).mode
    };
    let top = log_above("/owner", None, None, &[manual, all]);
    assert_eq!(mode(std::slice::from_ref(&top)), all, "the last one counts");
    let agent = |copied| log_above("/owner", Some("sess_0"), copied, &[manual]);
    assert_eq!(mode(&[agent(None), top.clone()]), manual);
    assert_eq!(mode(&[agent(Some(2)), top]), all, "it was copied");
    let fork = log_above("/owner", None, Some(2), &[manual]);
    assert_eq!(mode(&[fork]), manual, "a fork keeps its source's");
}

#[test]
fn an_agents_session_that_is_opened_guards_the_checkouts_above_it() {
    let (read, deny) = (PermissionAccess::Read, PermissionVerdict::Deny);
    let config = PermissionsConfig {
        files: vec![
            file("secrets/**", read, deny),
            file("/abs/**", read, deny),
            file("docs/**", read, PermissionVerdict::Allow),
        ],
        ..PermissionsConfig::default()
    };
    let lineage = above(&[
        log_above("/agent", Some("sess_0"), None, &[]),
        log_above("/middle", Some("sess_0"), None, &[]),
        log_above("/owner", None, None, &[]),
    ]);
    assert_eq!(lineage.top_folder(), Some("/owner".as_ref()));

    let permissions = Permissions::new(&PermissionsConfig::default());
    permissions
        .hold_to(&lineage, "/agent".as_ref())
        .expect("held");
    let wanted = [
        "secrets/**",
        "/abs/**",
        "/middle/secrets/**",
        "/owner/secrets/**",
    ];
    assert_eq!(guarded(&permissions.file_rules(&config)), wanted);
    permissions.configure(&config);
    assert_eq!(guarded(&permissions.current_file_rules()), wanted);
}

#[test]
fn an_always_entry_holds_until_a_reload_reads_the_file() {
    let manual = PermissionsConfig {
        mode: PermissionMode::Manual,
        ..PermissionsConfig::default()
    };
    let permissions = Permissions::new(&manual);
    permissions
        .add_entries(&[
            PermissionPattern::command("npm install"),
            PermissionPattern::file("/a", PermissionAccess::Read),
        ])
        .expect("added");
    assert_eq!(
        permissions.policy().commands.len(),
        1,
        "files are not added"
    );

    permissions
        .choose(PermissionMode::All)
        .expect("the owner may be looser");
    permissions.configure(&manual);
    let policy = permissions.policy();
    assert!(policy.commands.is_empty());
    assert_eq!(
        policy.mode,
        PermissionMode::All,
        "a reload keeps the choice"
    );
}

#[test]
fn a_nested_run_gets_no_more_than_the_session_that_started_it() {
    let parent = Permissions::new(&PermissionsConfig {
        mode: PermissionMode::Manual,
        commands: vec![
            rule("cargo test", PermissionVerdict::Allow),
            rule("git push", PermissionVerdict::Deny),
        ],
        files: vec![file(
            "migrations/**",
            PermissionAccess::Write,
            PermissionVerdict::Ask,
        )],
        ..PermissionsConfig::default()
    });
    parent
        .remember(&[PermissionPattern::command("npm install")])
        .expect("remembered");
    let handed: Inherited = serde_json::from_str(
        &serde_json::to_string(&parent.inherited("/work".as_ref(), &"caller".into()))
            .expect("it crosses a socket"),
    )
    .expect("and is read back");
    assert_eq!(handed.mode(), PermissionMode::Manual);

    let own = PermissionsConfig {
        mode: PermissionMode::All,
        commands: vec![
            rule("rm", PermissionVerdict::Allow),
            rule("curl", PermissionVerdict::Ask),
            rule("git push", PermissionVerdict::Deny),
        ],
        files: vec![file(
            "keys/**",
            PermissionAccess::Read,
            PermissionVerdict::Deny,
        )],
        ..PermissionsConfig::default()
    };
    let nested = Permissions::under(handed.clone(), &own, "/work".as_ref()).expect("a policy");
    let policy = nested.policy();
    let commands: Vec<&str> = policy
        .commands
        .iter()
        .map(|rule| rule.glob.as_str())
        .collect();
    assert_eq!(commands, ["cargo test", "git push", "curl"]);
    assert_eq!(policy.mode, PermissionMode::Manual);
    assert_eq!(policy.mode_source, PermissionModeSource::Parent);
    assert_eq!(policy.file_rules().len(), 2);
    assert_eq!(answers(&nested), ["npm install"]);

    // The session it resumes was given an answer and a looser mode of its own.
    nested.restore(Remembered::from_events(&numbered(vec![
        created(None),
        CommittedPayload::PermissionModeChanged {
            mode: PermissionMode::All,
        },
        remembered("rm -rf"),
    ])));
    assert_eq!(answers(&nested), ["npm install"]);
    assert_eq!(nested.policy().mode, PermissionMode::Manual);
    assert!(nested.choose(PermissionMode::All).is_err());

    // A project can still be stricter than the caller.
    let loose = Permissions::default().inherited("/work".as_ref(), &"caller".into());
    let strict = Permissions::under(
        loose,
        &PermissionsConfig {
            mode: PermissionMode::Manual,
            project_mode: Some((PermissionMode::Manual, ".servo.json".to_owned())),
            ..PermissionsConfig::default()
        },
        "/work".as_ref(),
    )
    .expect("a policy");
    assert_eq!(strict.policy().mode, PermissionMode::Manual);
}

/// A run a command starts in another folder is still held to the files its caller
/// guards in its own.
#[test]
fn a_nested_run_elsewhere_guards_its_callers_checkout_too() {
    let ask = PermissionVerdict::Ask;
    let parent = Permissions::new(&PermissionsConfig {
        files: vec![
            file("migrations/**", PermissionAccess::Write, ask),
            file("**/*.pem", PermissionAccess::Read, PermissionVerdict::Deny),
            file("/etc/hosts", PermissionAccess::Write, ask),
            file("~/.ssh", PermissionAccess::Read, ask),
            file("docs/**", PermissionAccess::Write, PermissionVerdict::Allow),
        ],
        ..PermissionsConfig::default()
    });
    let files = |workspace: &str| -> Vec<String> {
        let handed = parent.inherited("/work".as_ref(), &"caller".into());
        Permissions::under(handed, &PermissionsConfig::default(), workspace.as_ref())
            .expect("a policy")
            .policy()
            .files
            .iter()
            .map(|file| file.rule.pattern.to_string())
            .collect()
    };
    let own = [
        "migrations/**",
        "**/*.pem",
        "/etc/hosts",
        "~/.ssh",
        "docs/**",
    ];
    assert_eq!(files("/work"), own);
    let elsewhere = files("/other");
    assert_eq!(elsewhere[..own.len()], own);
    assert_eq!(
        elsewhere[own.len()..],
        ["/work/migrations/**", "/work/**/*.pem"]
    );
}

#[test]
fn a_policy_is_in_use_only_when_something_could_be_stopped() {
    let with = |commands, files, mode| {
        Policy::of(&PermissionsConfig {
            commands,
            files,
            mode,
            ..PermissionsConfig::default()
        })
    };
    let allow = vec![rule("ls", PermissionVerdict::Allow)];
    assert!(!with(allow.clone(), Vec::new(), PermissionMode::All).in_use());
    assert!(with(allow.clone(), Vec::new(), PermissionMode::Manual).in_use());
    assert!(!with(allow, Vec::new(), PermissionMode::Manual).guards());

    let ask = vec![file("a", PermissionAccess::Read, PermissionVerdict::Ask)];
    let policy = with(Vec::new(), ask, PermissionMode::All);
    assert!(policy.in_use() && policy.guards() && policy.asks_about_files());
    let deny = vec![file("a", PermissionAccess::Read, PermissionVerdict::Deny)];
    assert!(!with(Vec::new(), deny, PermissionMode::All).asks_about_files());
}

#[test]
fn refusals_are_sorted_by_who_can_allow_them() {
    let policy = Policy::of(&PermissionsConfig {
        files: vec![
            file(
                "migrations/**",
                PermissionAccess::Write,
                PermissionVerdict::Ask,
            ),
            file("**/*.pem", PermissionAccess::Read, PermissionVerdict::Deny),
        ],
        ..PermissionsConfig::default()
    });
    let around = Surroundings {
        dir: "/work".into(),
        checkout: "/work".into(),
        workspace: "/work".into(),
        ..Surroundings::default()
    };
    let denials = [
        Denial::new("file-write-create", "/work/migrations/1.sql"),
        Denial::new("file-write-create", "/work/migrations/1.sql"),
        // Moving the folder would free what is in it.
        Denial::new("file-write-unlink", "/work/migrations"),
        Denial::new("file-read-data", "/work/migrations/1.sql"),
        Denial::new("file-write-unlink", "/work/key.pem"),
        Denial::new("network-outbound", "example.test:443"),
        Denial::new("file-write-create", "/opt/x"),
    ];
    let sorted = sort_refused(&denials, &policy, &around, &FileAccess::default());

    let asked: Vec<&str> = sorted
        .asks
        .iter()
        .filter_map(|item| item.path.as_deref())
        .collect();
    assert_eq!(asked, ["/work/migrations/1.sql", "/work/migrations"]);
    assert!(sorted.denied);
    let others: Vec<&str> = sorted
        .others
        .iter()
        .map(|denial| denial.target.as_str())
        .collect();
    assert_eq!(
        others,
        ["/work/migrations/1.sql", "example.test:443", "/opt/x"]
    );

    let protected = ["/work/.env".into()];
    for (path, expected) in [
        ("/work/key.pem", true),
        ("/work/.env", true),
        ("/work/.env/a", true),
        ("/work/.envs", false),
        ("/work/migrations/1.sql", false),
    ] {
        let closed = is_closed(Path::new(path), &protected, &policy, &around);
        assert_eq!(closed, expected, "{path}");
    }
}

#[test]
fn a_refused_move_is_every_entrys_whose_files_it_would_take_away() {
    let both = |verdict| {
        vec![
            file("keys/*", PermissionAccess::Read, verdict),
            file("keys/*", PermissionAccess::Write, verdict),
            file("db/**/*.sql", PermissionAccess::Write, verdict),
            file("**/*.pem", PermissionAccess::Write, verdict),
        ]
    };
    let policy = Policy::of(&PermissionsConfig {
        files: both(PermissionVerdict::Ask),
        ..PermissionsConfig::default()
    });
    let around = Surroundings {
        dir: "/other/src".into(),
        checkout: "/other".into(),
        workspace: "/work".into(),
        ..Surroundings::default()
    };
    let sort = |operation: &str, target: &str| {
        let sorted = sort_refused(
            &[Denial::new(operation, target)],
            &policy,
            &around,
            &FileAccess::default(),
        );
        assert_eq!(sorted.others.is_empty(), !sorted.asks.is_empty());
        sorted
            .asks
            .iter()
            .filter_map(|item| item.access)
            .collect::<Vec<_>>()
    };
    let (read, write) = (PermissionAccess::Read, PermissionAccess::Write);

    // Removing a file that is guarded both ways needs both.
    assert_eq!(sort("file-write-unlink", "/work/keys/a"), [read, write]);
    assert_eq!(sort("file-write-data", "/work/keys/a"), [write]);
    assert_eq!(sort("file-read-data", "/work/keys/a"), [read]);
    // Both checkouts count, and so does a folder on the way to the files.
    assert_eq!(sort("file-write-unlink", "/other/db"), [write]);
    assert_eq!(sort("file-write-unlink", "/work/db/sub"), [write]);
    assert_eq!(sort("file-clone", "/work/keys"), [read, write]);
    // These are refused for another reason.
    assert!(sort("file-write-create", "/work/db/sub/a.txt").is_empty());
    assert!(sort("file-write-unlink", "/work/src/.git").is_empty());
    assert!(sort("network-outbound", "/work/keys/a").is_empty());
}

/// Something else stopped a file the owner allowed, such as a folder the sandbox
/// lets nobody write in, and the owner's answer cannot settle that.
#[test]
fn a_file_the_command_was_let_past_is_not_asked_about_again() {
    let policy = Policy::of(&PermissionsConfig {
        files: vec![
            file("/notes/**", PermissionAccess::Write, PermissionVerdict::Ask),
            file(
                "/notes/kept",
                PermissionAccess::Write,
                PermissionVerdict::Deny,
            ),
        ],
        ..PermissionsConfig::default()
    });
    let past = FileAccess::enforced(vec![FileRule::new(
        PathGlob::literal("/notes".as_ref()),
        PermissionAccess::Write,
        PermissionVerdict::Allow,
    )]);
    let around = Surroundings::default();
    let sort = |target: &str| {
        let denial = Denial::new("file-write-create", target);
        sort_refused(&[denial], &policy, &around, &past)
    };

    let other = sort("/notes/a");
    assert!(other.asks.is_empty() && !other.denied);
    assert_eq!(other.others.len(), 1);
    assert!(
        sort("/notes/kept").denied,
        "a deny holds whatever is allowed"
    );
}

/// A command can bury the refusal of a guarded file under more than are kept.
#[test]
fn refusals_that_were_not_kept_might_be_a_guarded_file() {
    let guarded = Policy::of(&PermissionsConfig {
        files: vec![file(
            "keys/**",
            PermissionAccess::Read,
            PermissionVerdict::Deny,
        )],
        ..PermissionsConfig::default()
    });
    let dropped = [Denial::new("refusals-dropped", "")];
    let sort = |policy: &Policy| {
        sort_refused(
            &dropped,
            policy,
            &Surroundings::default(),
            &FileAccess::default(),
        )
    };
    assert!(sort(&guarded).denied);
    assert!(!sort(&Policy::default()).denied);
}

/// An agent can have a checkout of its own, and can still name the owner's files.
#[test]
fn an_agent_in_its_own_checkout_is_held_to_the_entries_in_the_owners_too() {
    let (read, write) = (PermissionAccess::Read, PermissionAccess::Write);
    let permissions = Permissions::new(&PermissionsConfig {
        files: vec![
            file("./secrets", read, PermissionVerdict::Deny),
            file("**/*.pem", write, PermissionVerdict::Ask),
            file("db/seed", write, PermissionVerdict::Allow),
            file("/etc/hosts", write, PermissionVerdict::Ask),
            file("~/.netrc", read, PermissionVerdict::Deny),
        ],
        ..PermissionsConfig::default()
    });
    let guards = |rules: Vec<FileRule>, checkout: &str, path: &str| {
        let home = std::path::Path::new("/home/me");
        let places = PathPlaces::new(std::path::Path::new(checkout), Some(home), &[]);
        rules.iter().any(|rule| {
            let files = rule.pattern.resolve(&places).expect("a matcher");
            rule.verdict != PermissionVerdict::Allow && files.is_match(std::path::Path::new(path))
        })
    };

    // Nobody said yet where the owner works, so there is only the agent's.
    let agents = || {
        permissions
            .agent_file_rules("/trees/a".as_ref())
            .expect("rules")
    };
    assert!(guards(agents(), "/trees/a", "/trees/a/secrets/k"));
    assert!(!guards(agents(), "/trees/a", "/work/secrets/k"));

    permissions.work_in("/work".into());
    for (path, guarded) in [
        ("/trees/a/secrets/k", true),
        ("/work/secrets/k", true),
        ("/work/certs/a.pem", true),
        ("/etc/hosts", true),
        ("/home/me/.netrc", true),
        ("/work/db/seed", false),
        ("/elsewhere/secrets/k", false),
    ] {
        assert_eq!(guards(agents(), "/trees/a", path), guarded, "{path}");
    }
    // Nothing is said twice about one that works where the owner does.
    let shared = permissions
        .agent_file_rules("/work".as_ref())
        .expect("rules");
    assert_eq!(shared.len(), permissions.current_file_rules().len());

    // Git writes a new checkout whole, out of one that stays guarded.
    let filling = || {
        permissions
            .file_rules_around_new_checkout("/source".as_ref())
            .expect("rules")
    };
    for (path, guarded) in [
        ("/trees/a/secrets/k", false),
        ("/trees/a/certs/a.pem", false),
        ("/source/secrets/k", true),
        ("/work/secrets/k", true),
        ("/work/certs/a.pem", true),
        ("/etc/hosts", true),
    ] {
        assert_eq!(guards(filling(), "/trees/a", path), guarded, "{path}");
    }
}

#[test]
fn a_run_nested_in_an_agent_is_held_in_the_owners_checkout() {
    let permissions = Permissions::new(&PermissionsConfig {
        files: vec![file(
            "secrets",
            PermissionAccess::Read,
            PermissionVerdict::Deny,
        )],
        ..PermissionsConfig::default()
    });
    let entries = || -> Vec<String> {
        let inherited = permissions.inherited("/trees/a".as_ref(), &"caller".into());
        assert_eq!(inherited.checkout, std::path::Path::new("/trees/a"));
        inherited
            .entries
            .into_iter()
            .map(|entry| entry.pattern.pattern)
            .collect()
    };
    assert_eq!(entries(), ["secrets"]);
    permissions.work_in("/work".into());
    assert_eq!(entries(), ["secrets", "/work/secrets"]);
}

/// The sandbox pins what leads to a guarded file, so what it refused about one is that
/// entry's.
#[cfg(unix)]
#[test]
fn a_refusal_in_the_owners_checkout_or_about_a_link_is_an_entrys() {
    let tree = tempfile::tempdir().expect("temp dir");
    let root = tree.path().canonicalize().expect("canonical");
    std::fs::create_dir(root.join("store")).expect("dir");
    std::os::unix::fs::symlink("hop", root.join(".env")).expect("link");
    std::os::unix::fs::symlink("store/env", root.join("hop")).expect("link");
    let policy = Policy::of(&PermissionsConfig {
        files: vec![file(
            ".env",
            PermissionAccess::Write,
            PermissionVerdict::Ask,
        )],
        ..PermissionsConfig::default()
    });
    let around = Surroundings {
        dir: "/trees/a".into(),
        checkout: "/trees/a".into(),
        workspace: "/trees/a".into(),
        owners: Some(root.clone()),
        ..Surroundings::default()
    };
    for (operation, name, asked) in [
        ("file-write-unlink", ".env", true),
        ("file-write-unlink", "hop", true),
        ("file-write-unlink", "store", true),
        ("file-write-create", "store/env", true),
        ("file-write-unlink", "store/other", false),
        ("file-write-create", "hop2", false),
    ] {
        let target = root.join(name).display().to_string();
        let denials = [Denial::new(operation, target.clone())];
        let sorted = sort_refused(&denials, &policy, &around, &FileAccess::default());
        assert_eq!(sorted.asks.len(), usize::from(asked), "{operation} {name}");
        assert_eq!(sorted.others.is_empty(), asked, "{operation} {name}");
    }
}

#[test]
fn a_move_drops_the_answers_given_before_it_and_keeps_the_mode() {
    let events = numbered(vec![
        created(None),
        CommittedPayload::PermissionModeChanged {
            mode: PermissionMode::Manual,
        },
        remembered("git push"),
        CommittedPayload::SessionMoved {
            from: "/a".to_owned(),
            to: "/b".to_owned(),
            fork: None,
        },
        remembered("npm install"),
    ]);
    let permissions = Permissions::default();
    permissions.restore(Remembered::from_events(&events));

    assert_eq!(answers(&permissions), ["npm install"]);
    assert_eq!(permissions.policy().mode, PermissionMode::Manual);
}

/// An entry like `mcp-*` is written to stop questions, so it does not also say that
/// a read-only session may call a tool nobody vouches for.
#[test]
fn only_an_entry_that_spells_out_the_command_and_its_argument_allows_it_by_name() {
    use PermissionVerdict::{Allow, Ask, Deny};
    let call = ["mcp-hub", "search", "--text", "a b"];
    for (glob, verdict, by_name) in [
        ("mcp-hub search", Allow, true),
        ("mcp-hub  search", Allow, true),
        ("mcp-hub search --text *", Allow, true),
        ("mcp-hub search --text", Allow, true),
        // It covers another call of the same tool.
        ("mcp-hub search --limit *", Allow, false),
        ("mcp-hub", Allow, false),
        ("mcp-hub *", Allow, false),
        ("mcp-hub sear*", Allow, false),
        ("mcp-hub search*", Allow, false),
        ("mcp-* search", Allow, false),
        ("mcp-*", Allow, false),
        ("*", Allow, false),
        ("mcp-hub sear", Allow, false),
        ("mcp-other search", Allow, false),
        ("./mcp-hub search", Allow, false),
        ("mcp-hub search", Ask, false),
        ("mcp-hub search", Deny, false),
    ] {
        let policy = Policy {
            commands: vec![rule(glob, verdict)],
            ..Policy::default()
        };
        assert_eq!(
            policy.allows_by_name(&argv(&call)),
            by_name,
            "{glob} {verdict:?}"
        );
    }
}

#[test]
fn what_is_allowed_by_name_is_one_word_as_the_entry_writes_it() {
    let policy = Policy {
        commands: vec![
            rule("mcp-hub search all", PermissionVerdict::Allow),
            rule("mcp-hub *", PermissionVerdict::Allow),
        ],
        ..Policy::default()
    };

    for (call, by_name) in [
        (&["mcp-hub", "search", "all"][..], true),
        // One tool whose name holds a space, and one named like the wildcard.
        (&["mcp-hub", "search all"], false),
        (&["mcp-hub", "*"], false),
        (&["mcp-hub"], false),
        (&[], false),
    ] {
        assert_eq!(policy.allows_by_name(&argv(call)), by_name, "{call:?}");
    }
}

/// An answer was about the session it was given in, which may write. "Always" is an
/// entry like any other, before and after a reload reads it back.
#[test]
fn an_answer_for_the_session_allows_nothing_by_name_and_always_does() {
    let permissions = Permissions::new(&PermissionsConfig::default());
    let call = argv(&["mcp-hub", "search"]);
    let pattern = [PermissionPattern::command("mcp-hub search")];

    permissions.remember(&pattern).expect("remembered");
    assert!(!permissions.policy().allows_by_name(&call));
    permissions.add_entries(&pattern).expect("added");
    assert!(permissions.policy().allows_by_name(&call));
}

#[test]
fn a_nested_run_is_allowed_by_name_what_its_caller_is_and_nothing_of_its_own() {
    let allowing = |glob| PermissionsConfig {
        commands: vec![rule(glob, PermissionVerdict::Allow)],
        ..PermissionsConfig::default()
    };
    let place = tempfile::tempdir().expect("temp dir");
    let caller = Permissions::new(&allowing("mcp-hub search"));

    let nested = Permissions::under(
        caller.inherited(place.path(), &"caller".into()),
        &allowing("mcp-hub delete"),
        place.path(),
    )
    .expect("a nested run");

    let allowed = |tool| nested.policy().allows_by_name(&argv(&["mcp-hub", tool]));
    assert!(allowed("search"));
    assert!(!allowed("delete"));
}

fn run_in(mode: PermissionMode) -> RunTerms {
    RunTerms::default()
        .with_permissions(Some(mode))
        .with_automation(Some(
            AutomationRun::new("fix-ci").with_trigger(Some("a failed check on GitHub".to_owned())),
        ))
}

fn run_ended() -> CommittedPayload {
    CommittedPayload::RunEnded {
        turn_id: None,
        reason: TurnReason::Completed,
        stopped_by: None,
        result: None,
    }
}

fn chosen(mode: PermissionMode) -> CommittedPayload {
    CommittedPayload::PermissionModeChanged { mode }
}

fn started(mode: PermissionMode) -> CommittedPayload {
    CommittedPayload::RunStarted {
        terms: run_in(mode),
    }
}

/// `permissions` that have what a log of `payloads` says.
fn restored(payloads: Vec<CommittedPayload>) -> Permissions {
    let permissions = Permissions::default();
    let mut all = vec![created(None)];
    all.extend(payloads);
    permissions.restore(Remembered::from_events(&numbered(all)));
    permissions
}

#[test]
fn a_run_has_the_stricter_mode_and_nothing_that_was_allowed_before_it() {
    use PermissionMode::{All, Manual};
    for (sessions, runs, holds) in [
        (All, Manual, Manual),
        (Manual, All, Manual),
        (All, All, All),
    ] {
        let permissions = restored(vec![chosen(sessions), remembered("git push")]);
        permissions.hold_run(&run_in(runs), true);
        assert_eq!(permissions.policy().mode, holds);
        assert!(answers(&permissions).is_empty());
        let told = permissions.started_by().expect("a fact");
        assert!(
            told.contains("because of a failed check on GitHub"),
            "{told}"
        );

        permissions
            .remember(&[PermissionPattern::command("npm install")])
            .expect("remembered");
        assert_eq!(answers(&permissions), ["npm install"]);
        permissions.release_run();
        assert_eq!(permissions.policy().mode, sessions);
        assert_eq!(answers(&permissions), ["git push", "npm install"]);
        assert_eq!(permissions.started_by(), None);
    }
}

#[test]
fn a_run_without_a_mode_of_its_own_leaves_the_sessions_as_it_is() {
    let permissions = restored(vec![remembered("git push")]);
    permissions.hold_run(&RunTerms::default(), true);
    assert_eq!(answers(&permissions), ["git push"]);
}

#[test]
fn a_run_that_was_cut_off_is_held_to_the_same_again() {
    let log = || {
        vec![
            chosen(PermissionMode::All),
            remembered("git push"),
            started(PermissionMode::Manual),
            remembered("npm install"),
        ]
    };
    let permissions = restored(log());
    assert_eq!(permissions.policy().mode, PermissionMode::Manual);
    permissions.hold_run(&run_in(PermissionMode::Manual), false);
    assert_eq!(
        answers(&permissions),
        ["npm install"],
        "it was allowed in the run"
    );
    permissions.release_run();
    assert_eq!(answers(&permissions), ["git push", "npm install"]);
    assert_eq!(permissions.policy().mode, PermissionMode::All);

    let mut over = log();
    over.push(run_ended());
    let permissions = restored(over);
    assert_eq!(answers(&permissions), ["git push", "npm install"]);
    assert_eq!(permissions.policy().mode, PermissionMode::All);
}

#[test]
fn the_owner_can_choose_another_mode_while_a_run_works() {
    let permissions = restored(vec![chosen(PermissionMode::All)]);
    permissions.hold_run(&run_in(PermissionMode::Manual), true);
    permissions.choose(PermissionMode::All).expect("chosen");
    assert_eq!(permissions.policy().mode, PermissionMode::All);

    let log = vec![started(PermissionMode::Manual), chosen(PermissionMode::All)];
    assert_eq!(restored(log).policy().mode, PermissionMode::All);
}

#[test]
fn what_is_forgotten_during_a_run_does_not_come_back_after_it() {
    for (pattern, left) in [(Some("git push"), vec!["ls"]), (None, vec![])] {
        let permissions = restored(vec![remembered("git push"), remembered("ls")]);
        permissions.hold_run(&run_in(PermissionMode::Manual), true);
        let gone = permissions.forget(pattern).expect("forgotten");
        assert_eq!(gone, 2 - left.len());
        assert!(answers(&permissions).is_empty());
        permissions.release_run();
        assert_eq!(answers(&permissions), left);

        let log = restored(vec![
            remembered("git push"),
            remembered("ls"),
            started(PermissionMode::Manual),
            CommittedPayload::PermissionForgotten {
                kind: None,
                pattern: pattern.map(str::to_owned),
                access: None,
            },
            run_ended(),
        ]);
        assert_eq!(answers(&log), left);
    }
}

/// A session at work and one that reads its log again come to the same.
#[test]
fn a_log_gives_back_what_was_in_force() {
    let git = || remembered("git push");
    let answer = [PermissionPattern::command("git push")];
    let live = restored(vec![git()]);
    live.hold_run(&run_in(PermissionMode::Manual), true);
    live.remember(&answer).expect("remembered");
    assert_eq!(
        answers(&live),
        ["git push"],
        "it was given again in the run"
    );
    let log = restored(vec![git(), started(PermissionMode::Manual), git()]);
    assert_eq!(answers(&log), ["git push"]);
    live.remember(&[PermissionPattern::command("ls")])
        .expect("remembered");
    assert_eq!(live.forget(Some("ls")).expect("forgotten"), 1);
    assert_eq!(answers(&live), ["git push"]);
    assert_eq!(live.forget(Some("git push")).expect("forgotten"), 1);
    live.release_run();
    assert!(answers(&live).is_empty());

    // Another run that begins puts an end to one that was cut off.
    let cut_off = vec![git(), started(PermissionMode::Manual)];
    let live = restored(cut_off.clone());
    live.hold_run(&run_in(PermissionMode::All), true);
    let log = restored([cut_off, vec![started(PermissionMode::All)]].concat());
    assert_eq!(live.policy().mode, log.policy().mode);
    assert_eq!(live.policy().mode, PermissionMode::All);
}

#[test]
fn an_answer_that_cannot_be_read_keeps_none_of_them() {
    let permissions = restored(Vec::new());
    let good = PermissionPattern::command("git push");
    let bad = PermissionPattern::command("");
    assert!(permissions.remember(&[good.clone(), bad.clone()]).is_err());
    assert!(permissions.add_entries(&[good, bad]).is_err());
    assert!(answers(&permissions).is_empty());
    assert!(permissions.policy().commands.is_empty());
}
