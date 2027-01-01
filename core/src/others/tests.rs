use std::fs;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::OtherState;

use super::finding::title_from_start;
use super::*;

mod open;

/// A home with stored sessions.
struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Self {
        Self(tempfile::tempdir().expect("a home"))
    }

    fn store(&self) -> SessionStore {
        SessionStore::new(self.0.path())
    }

    fn folder(&self, name: &str) -> PathBuf {
        let folder = self.0.path().canonicalize().unwrap().join(name);
        fs::create_dir_all(&folder).expect("a folder");
        folder
    }

    /// Keep the session `id` of `folder`, begun by a message that says `title`.
    fn keep(&self, id: &str, folder: &Path, title: &str, more: Value) {
        let id = SessionId::from(id);
        let mut created = json!({"type": "session.created", "schema_version": 6,
            "session_id": id, "depth": 0, "cwd": folder, "model": "m", "provider": "p",
            "api": "chat_completions", "executor": "none", "servo_version": "0.1.0",
            "plugins": [], "system_prompt_sha256": "abc", "system_prompt_blob": "sha256:abc"});
        let fields = created.as_object_mut().unwrap();
        fields.extend(more.as_object().cloned().unwrap_or_default());
        let said = json!({"type": "user.message", "msg_id": "m1",
            "content": [{"type": "text", "text": title}]});
        let dir = self.store().dir(&id).expect("a path");
        fs::create_dir_all(&dir).expect("a folder");
        fs::write(dir.join(EVENTS_FILE), log(&[created, said])).expect("a log");
    }

    fn finder(&self, this: &str, cwd: &Path) -> Finder {
        Finder {
            store: self.store(),
            hosts: HostFiles::new(self.0.path()),
            this: SessionId::from(this),
            cwd: cwd.to_path_buf(),
            user_home: None,
            closed: ReadLimits::default(),
        }
    }
}

fn log(events: &[Value]) -> String {
    let lines = events.iter().zip(1..).map(|(event, seq)| {
        let mut event = event.clone();
        event["seq"] = json!(seq);
        event["ts"] = json!("2026-12-09T10:00:00.000Z");
        format!("{event}\n")
    });
    lines.collect()
}

fn refused(found: Result<Found>) -> String {
    match found {
        Ok(found) => panic!("{} was found", found.session.id),
        Err(error) => error.to_string(),
    }
}

#[test]
fn a_session_is_found_by_a_start_that_only_it_has() {
    let home = Home::new();
    let (api, web) = (home.folder("api"), home.folder("web"));
    let plain = || json!({});
    home.keep("01AAAAAAAA", &api, "This one", plain());
    home.keep("01BBBBBB11", &api, "Rate limiter", plain());
    home.keep("01BBBBBB22", &api, "Docs", plain());
    home.keep("01CCCCCCCC", &web, "Elsewhere", plain());
    home.keep(
        "01DDDDDDDD",
        &api,
        "An agent",
        json!({"parent_id": "01AAAAAAAA", "depth": 1}),
    );
    home.keep(
        "01EEEEEEEE",
        &api,
        "Nightly",
        json!({"automation": {"name": "nightly"}}),
    );
    home.keep(
        "01FFFFFFFF",
        &api,
        "Of a plugin",
        json!({"purpose": "review"}),
    );
    let finder = home.finder("01AAAAAAAA", &api);

    let ids = |all| {
        let listed = finder.list(Scope::of(all)).expect("a list");
        let mut ids: Vec<String> = listed.sessions.into_iter().map(|one| one.short).collect();
        ids.sort();
        ids
    };
    assert_eq!(ids(false), ["01BBBBBB1", "01BBBBBB2"]);
    assert_eq!(ids(true), ["01BBBBBB1", "01BBBBBB2", "01CCCC"]);

    let found = finder.find("01bbbbbb1", Scope::Project).expect("one");
    assert_eq!(found.session.title.as_deref(), Some("Rate limiter"));
    assert_eq!(found.session.state, OtherState::Saved);
    assert!(found.host.is_none());

    let near = |start: &str| refused(finder.find(start, Scope::Project));
    for (start, why) in [
        ("01B", "too short"),
        ("01BB", "fits several sessions"),
        ("01ZZ", "no session has an ID"),
        ("01AA", "is this one"),
        ("01CC", "add --all if the user wants that"),
        ("01DD", "is an agent"),
        ("01EE", "is the run of an automation"),
        ("01FF", "was opened by a plugin"),
    ] {
        let said = near(start);
        assert!(said.contains(why), "{start}: {said}");
    }
    assert!(near("01BB").contains("Rate limiter") && near("01BB").contains("Docs"));
    assert!(finder.find("01CC", Scope::Everywhere).is_ok());

    crate::storage::archive(&home.store(), &SessionId::from("01CCCCCCCC"), true).expect("marked");
    let said = refused(finder.find("01CC", Scope::Everywhere));
    assert!(said.contains("is archived"), "{said}");
    assert_eq!(ids(true), ["01BBBBBB1", "01BBBBBB2"]);

    let title = |start| title_from_start(home.0.path(), start);
    assert_eq!(title("01bbbbbb2").as_deref(), Some("Docs"));
    assert_eq!(title("01BB"), None);
}

#[test]
fn a_session_in_a_folder_that_is_closed_to_this_one_is_not_there() {
    let home = Home::new();
    let (api, secret) = (home.folder("api"), home.folder("secret"));
    home.keep("01CCCCCCCC", &secret, "Hidden", json!({}));
    let by_path = ReadLimits::new(vec![secret.clone()], Vec::new());
    let pattern = format!("/{}/**", secret.display());
    let rule = ReadRule::new(pattern, PermissionVerdict::Ask);
    let by_rule = ReadLimits::new(Vec::new(), vec![rule]);
    for closed in [by_path, by_rule] {
        let finder = Finder {
            closed: closed.clone(),
            ..home.finder("01AAAAAAAA", &api)
        };
        let listed = finder.list(Scope::Everywhere).expect("a list");
        assert!(listed.sessions.is_empty(), "{closed:?}");
        let said = refused(finder.find("01CC", Scope::Everywhere));
        assert!(said.contains("closed to this one"), "{said}");
    }
}

#[test]
fn a_session_answers_only_when_it_is_held_to_every_read_limit_of_the_one_that_asks() {
    let rule = |verdict| ReadRule::new("**/*.pem", verdict);
    let limits = |paths: &[&str], rules: Vec<ReadRule>| {
        ReadLimits::new(paths.iter().map(PathBuf::from).collect(), rules)
    };
    let (ask, deny) = (PermissionVerdict::Ask, PermissionVerdict::Deny);
    let open = limits(&[], Vec::new());
    let asks = limits(&["/home/me/.ssh"], vec![rule(ask)]);
    assert!(may_be_told(&open, &asks).is_ok());
    assert!(may_be_told(&asks, &asks).is_ok());
    // It is closed further there.
    assert!(may_be_told(&asks, &limits(&["/home/me"], vec![rule(deny)])).is_ok());

    fn said(asking: &ReadLimits, there: &ReadLimits) -> String {
        let told = may_be_told(asking, there);
        told.expect_err("it is refused").to_string()
    }
    let path = said(&asks, &open);
    assert!(path.contains("/home/me/.ssh"), "{path}");
    let missing = said(&asks, &limits(&["/home/me/.ssh"], Vec::new()));
    assert!(missing.contains("**/*.pem"), "{missing}");
    let denied = limits(&[], vec![rule(deny)]);
    assert!(said(&denied, &limits(&[], vec![rule(ask)])).contains("**/*.pem"));
}

#[test]
fn questions_are_counted_for_each_session_since_the_user_wrote() {
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join(EVENTS_FILE);
    let asked = |to: &str| json!({"type": "session.questioned", "to": to});
    let wrote = json!({"type": "user.message", "msg_id": "m1", "content": []});
    let count = |events: &[Value], to: &str| {
        fs::write(&path, log(events)).expect("a log");
        questions(&path, &SessionId::from(to)).expect("it is read")
    };
    let twice = [asked("01B"), asked("01C"), asked("01B")];
    assert_eq!((count(&twice, "01B"), count(&twice, "01C")), (2, 1));
    assert_eq!(count(&[asked("01B"), wrote, asked("01B")], "01B"), 1);
}

/// The user approved these words.
#[test]
fn the_copy_is_told_who_asks_and_how_to_answer() {
    assert_eq!(
        frame("Why Redis?", true),
        "Another session of the user's has a question for this one. Answer it from the \
         conversation so far, in one reply, for someone who hasn't seen that conversation. Name \
         files by path. If the conversation doesn't answer it, say so. No command can be run for \
         it.\n\nYour last try called a command. Answer in words.\n\nQuestion: Why Redis?"
    );
}

#[test]
fn a_session_is_held_to_closed_paths_only_while_a_sandbox_confines_it() {
    let permissions = Permissions::default();
    let denied = Some(vec![PathBuf::from("/home/me/clients")]);
    let confined = super::limits(&permissions, denied.clone(), true).expect("limits");
    let free = super::limits(&permissions, denied, false).expect("limits");
    assert!(may_be_told(&confined, &confined).is_ok());
    assert!(may_be_told(&confined, &free).is_err());
    assert!(may_be_told(&free, &free).is_ok());
    assert!(super::limits(&permissions, None, true).is_err());

    let ran = |executors: &[Option<&str>]| {
        let events = executors.iter().zip(1..).map(|(executor, seq)| {
            let mut event = json!({"type": "session.resumed", "seq": seq,
                "ts": "2026-12-09T10:00:00.000Z", "recovered_events": 1, "dropped_bytes": 0,
                "servo_version": "0.1.0", "system_prompt_sha256": "abc",
                "system_prompt_blob": "sha256:abc"});
            if let Some(executor) = executor {
                event["executor"] = json!(executor);
            }
            serde_json::from_value(event).expect("an event")
        });
        saved::was_confined(&events.collect::<Vec<_>>())
    };
    assert!(ran(&[Some("linux"), None]));
    assert!(!ran(&[Some("linux"), Some("none"), Some("linux")]));
}

#[test]
fn a_session_in_which_nothing_was_said_answers_nothing() {
    let refused = has_said_something(&[]).expect_err("there is nothing to copy");
    assert!(refused.to_string().contains("nothing was said in it yet"));
}

/// What an `&` finds, as the values of its rows and what they say.
fn offered(finder: &Finder, typed: &str, all: bool) -> Vec<(String, String)> {
    let scope = Scope::of(all);
    let matching = finder.matching(typed, scope).expect("an answer");
    let rows = naming::rows(matching, scope).rows.into_iter();
    let mut rows: Vec<_> = rows.map(|row| (row.value, row.detail)).collect();
    rows.sort();
    rows
}

#[test]
fn an_and_offers_the_sessions_of_the_project_and_says_that_there_are_others() {
    let home = Home::new();
    let (api, web) = (home.folder("api"), home.folder("web"));
    let row = |value: &str, detail: &str| (value.to_owned(), detail.to_owned());
    home.keep("01AAAAAAAA", &api, "This one", json!({}));
    let finder = home.finder("01AAAAAAAA", &api);
    let nothing = finder.matching("", Scope::Project).expect("an answer");
    assert!(naming::rows(nothing, Scope::Project).absent);

    home.keep("01BBBBBBBB", &api, "Rate limiter", json!({}));
    home.keep("01CCCCCCCC", &api, "Fix \"it\"", json!({}));
    home.keep("01DDDDDDDD", &api, "Docs", json!({}));
    home.keep("01EEEEEEEE", &web, "Docs", json!({}));
    home.keep("01FFFFFFFF", &web, "Limits", json!({}));
    let nightly = json!({"automation": {"name": "nightly"}});
    home.keep("01GGGGGGGG", &web, "Limited", nightly);

    assert_eq!(
        offered(&finder, "", false),
        [
            row("", "2 more"),
            row("\"Rate limiter\"", "saved · 01BBBB"),
            row("01CCCC", "saved · 01CCCC"),
            row("01DDDD", "saved · 01DDDD"),
        ]
    );
    let limiter = row("\"Rate limiter\"", "saved · 01BBBB");
    assert_eq!(
        offered(&finder, "\"LIM", false),
        [row("", "1 more"), limiter]
    );
    assert_eq!(
        offered(&finder, "\"lim", true),
        [
            row("\"Limits\"", "web · saved · 01FFFF"),
            row("\"Rate limiter\"", "api · saved · 01BBBB"),
        ]
    );
    assert_eq!(offered(&finder, "01cc", false)[0].0, "01CCCC");
    let none = finder
        .matching("nothing", Scope::Project)
        .expect("an answer");
    let none = naming::rows(none, Scope::Project);
    assert!(none.rows.is_empty() && !none.absent, "the list stays");
}

/// A session that knows the others of `finder`.
struct Asks(Finder);

#[async_trait]
impl OtherSessions for Asks {
    async fn list(&self, all: bool) -> Result<OthersListed> {
        self.0.list(Scope::of(all))
    }

    async fn ask(&self, _: &str, _: &str, _: bool) -> Result<String> {
        unreachable!("naming one asks nothing")
    }

    async fn named(&self, name: &str, is_id: bool) -> Result<Vec<NamedSession>> {
        self.0.named(name, is_id)
    }
}

#[tokio::test]
async fn the_model_is_told_which_sessions_a_message_names() {
    let home = Home::new();
    let (api, web) = (home.folder("api"), home.folder("web"));
    home.keep("01AAAAAAAA", &api, "This one", json!({}));
    home.keep("01BBBBBBBB", &api, "Rate limiter", json!({}));
    home.keep("01CCCCCCCC", &web, "Rate limiter", json!({}));
    home.keep("01DDDDDDDD", &web, "Docs", json!({}));
    let asks = Asks(home.finder("01AAAAAAAA", &api));
    let note = async |names: &[&str]| naming::note(names, &asks).await;

    assert_eq!(
        note(&["&\"Rate limiter\"", "&\"Rate limiter\""])
            .await
            .as_deref(),
        Some(
            "The user's message names these sessions:\n\
             - &\"Rate limiter\" is session 01BBBB, which is saved and not open.\n\
             Ask what it knows with: session ask 01BBBB \"<question>\""
        ),
        "the one of this project is meant"
    );
    assert_eq!(
        note(&["&01bbbb", "&\"Docs\"", "&\"Gone\"", "&01AAAA"])
            .await
            .as_deref(),
        Some(
            "The user's message names these sessions:\n\
             - &01bbbb is session 01BBBB, which is saved and not open.\n\
             - &\"Docs\" is session 01DDDD, which is saved and not open.\n\
             Ask what one knows with: session ask <id> \"<question>\" --all"
        )
    );
    assert_eq!(note(&["&\"Gone\""]).await, None);
}
