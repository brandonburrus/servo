use std::io::{BufRead as _, BufReader as Lines, Write as _};

use serde_json::{Value, json};
use servo_agent_core::host::{HostFile, HostState};
use servo_agent_core::{
    PendingSearch, ProjectContent, ProjectWalk, TRUST_FILE, TrustStore, project_walks,
};
use servo_agent_plugin_sdk::SessionId;
use servo_agent_plugin_sdk::protocol::rpc::TrustAnswer;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, DuplexStream, ReadHalf};
use tokio::io::{WriteHalf, split};

use super::*;
use crate::host::tests::{STORED, at_home, files, hold, posing, posing_in, program};
use crate::tests::store_session;

mod agents;
mod attention;
mod automations;
mod branching;
mod browsing;
mod describing;
mod inspecting;
mod keeping;
mod mcp;
mod memories;
mod packing;
mod passing;
mod projecting;
mod providing;
mod reflection;
mod settings;
mod signing;
mod skills;
#[cfg(feature = "voice")]
mod voicing;
mod widgets;
mod workspaces;

/// How long anything here may take.
const SOON: Duration = Duration::from_secs(30);

/// The app at the other end of what `servo rpc` serves.
struct Other {
    lines: tokio::io::Lines<BufReader<ReadHalf<DuplexStream>>>,
    input: WriteHalf<DuplexStream>,
    last: u64,
}

impl Other {
    /// An app that has said nothing yet.
    fn silent(app: &Arc<App>) -> Self {
        let (near, far) = tokio::io::duplex(64 * 1024);
        let (input, output) = split(far);
        let app = Arc::clone(app);
        tokio::spawn(async move { app.serve(input, output).await });
        let (lines, input) = split(near);
        Self {
            lines: BufReader::new(lines).lines(),
            input,
            last: 0,
        }
    }

    async fn greeting(app: &Arc<App>) -> Self {
        let mut other = Self::silent(app);
        other.call("hello", hello(PROTOCOL)).await;
        other
    }

    async fn say(&mut self, said: &Value) {
        let line = format!("{said}\n");
        let written = self.input.write_all(line.as_bytes()).await;
        written.expect("written");
    }

    /// The next message, or nothing once there are no more.
    async fn hears(&mut self) -> Option<Value> {
        let line = tokio::time::timeout(SOON, self.lines.next_line()).await;
        let line = line.expect("something is said").expect("a line")?;
        Some(serde_json::from_str(&line).expect("JSON"))
    }

    /// Ask without waiting for the answer, and give back the number of the call.
    async fn ask(&mut self, method: &str, params: Value) -> u64 {
        self.last += 1;
        let id = self.last;
        self.say(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        id
    }

    async fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.ask(method, params).await;
        loop {
            let said = self.hears().await.expect("it goes on");
            if said["id"] == id && said.get("method").is_none() {
                return said;
            }
        }
    }
}

fn hello(protocol: u32) -> Value {
    json!({"protocol": protocol, "client": {"name": "test", "version": "0"}})
}

/// Serve whoever is at the other end of `stream`, with the home that is in `root`.
pub(crate) fn serve(root: &std::path::Path, stream: DuplexStream) {
    let (input, output) = split(stream);
    let app = app(root);
    tokio::spawn(async move { app.serve(input, output).await });
}

fn app(root: &std::path::Path) -> Arc<App> {
    app_at(root, At::Process)
}

fn app_at(root: &std::path::Path, at: At) -> Arc<App> {
    let home = root.join("home/.servo");
    let hosts = Hosts::new(home.clone(), program(root));
    Arc::new(App::new(home, hosts, Given::default(), at))
}

/// Be a host of protocol 0 until it is stopped, and give back what it was asked.
fn old_host(
    root: &std::path::Path,
    file: HostFile,
    listener: std::os::unix::net::UnixListener,
    running: Value,
) -> Vec<String> {
    let held = hold(root);
    let mut asked = Vec::new();
    for stream in listener.incoming() {
        let mut stream = stream.expect("somebody connects");
        for line in Lines::new(stream.try_clone().expect("cloned")).lines() {
            // Whoever left without reading everything has reset it.
            let Ok(line) = line else { break };
            let call: Value = serde_json::from_str(&line).expect("JSON");
            let method = call["method"].as_str().expect("a method").to_owned();
            let result = match method.as_str() {
                "hello" => json!({
                    "protocol": 0, "version": "0.0.9", "session_id": STORED,
                    "running": running,
                }),
                _ => json!({}),
            };
            let answer = json!({"jsonrpc": "2.0", "id": call["id"], "result": result});
            let stops = method == "stop";
            asked.push(method);
            if stops {
                file.remove().expect("removed");
                drop(held);
                let _ = writeln!(stream, "{answer}");
                return asked;
            }
            // Whoever leaves does not wait for this.
            let _ = writeln!(stream, "{answer}");
        }
    }
    unreachable!("a listener goes on");
}

#[test]
fn a_host_too_old_to_talk_to_is_ended_once_the_owner_says_so() {
    at_home(
        "rpc::tests::a_host_too_old_to_talk_to_is_ended_once_the_owner_says_so",
        |root| async move {
            store_session(&root, STORED, &root.join("project").to_string_lossy());
            let (file, listener) = posing(&root, std::process::id());
            let place = root.clone();
            let running = json!({"turn": true, "queued": 0, "jobs": 2});
            let host = std::thread::spawn(move || old_host(&place, file, listener, running));
            let mut other = Other::greeting(&app(&root)).await;

            let asked = other.call("sessions.open", json!({"id": STORED})).await;
            let need = &asked["result"]["needs"];
            assert_eq!(need["kind"], "stop_old", "{asked}");
            assert_eq!(need["version"], "0.0.9", "{asked}");
            assert_eq!(need["running"]["jobs"], 2, "{asked}");

            let answers = json!({"stop_old": true});
            let opened = json!({"id": STORED, "answers": answers});
            let opened = other.call("sessions.open", opened).await;
            assert_eq!(opened["result"]["opened"]["id"], STORED, "{opened}");
            let heard = host.join().expect("it ended");
            let polite = ["hello", "leave", "hello", "leave", "hello", "stop"];
            assert_eq!(heard, polite);
            let stopped = other.call("sessions.stop", json!({"id": STORED})).await;
            assert_eq!(stopped["result"], json!({}), "{stopped}");
        },
    );
}

/// Nothing is lost with it, so nobody is asked.
#[test]
fn a_host_of_an_older_servo_makes_way_when_it_has_nothing_to_do() {
    at_home(
        "rpc::tests::a_host_of_an_older_servo_makes_way_when_it_has_nothing_to_do",
        |root| async move {
            store_session(&root, STORED, &root.join("project").to_string_lossy());
            let (file, listener) = posing_in(&root, std::process::id(), HostState::Idle);
            let place = root.clone();
            let running = json!({"turn": false, "queued": 0, "jobs": 0});
            let host = std::thread::spawn(move || old_host(&place, file, listener, running));
            let mut other = Other::greeting(&app(&root)).await;
            let opened = other.call("sessions.open", json!({"id": STORED})).await;
            assert_eq!(opened["result"]["opened"]["id"], STORED, "{opened}");
            assert_eq!(host.join().expect("it ended"), ["hello", "hello", "stop"]);
            let stopped = other.call("sessions.stop", json!({"id": STORED})).await;
            assert_eq!(stopped["result"], json!({}), "{stopped}");
        },
    );
}

#[test]
fn an_app_has_so_many_sessions_open_and_no_more() {
    at_home(
        "rpc::tests::an_app_has_so_many_sessions_open_and_no_more",
        |root| async move {
            let app = app(&root);
            app.open().opening = SESSIONS_MOST;
            let mut other = Other::greeting(&app).await;
            let folder = json!({"cwd": root.join("project")});
            let new = json!({"new": folder});
            let refused = other.call("sessions.open", new.clone()).await;
            assert_eq!(refused["error"]["data"]["code"], "too_many", "{refused}");
            app.open().opening -= 1;
            let asked = other.call("sessions.open", new).await;
            let digest = &asked["result"]["needs"]["digest"];
            let trust = json!({"accept": true, "digest": digest});
            let trusted = json!({"new": folder, "answers": {"trust": trust}});
            let answer = other.call("sessions.open", trusted).await;
            let opened = &answer["result"]["opened"];
            assert_eq!(opened["handle"], "s1", "{answer}");
            assert_eq!(
                app.open().opening,
                SESSIONS_MOST - 1,
                "its room is free again"
            );
            other
                .call("sessions.stop", json!({"id": opened["id"]}))
                .await;
        },
    );
}

/// The host is told where the files of the project are, so it searches no second time, whether
/// the owner was asked about the project or not.
#[test]
fn the_host_of_a_session_is_told_where_the_files_are() {
    at_home(
        "rpc::tests::the_host_of_a_session_is_told_where_the_files_are",
        |root| async move {
            let config = root.join("home/.servo/config.json");
            let text = std::fs::read_to_string(&config).expect("a config");
            let mut text: Value = serde_json::from_str(&text).expect("JSON");
            text["trust"] = json!({"deny_behavior": "no_config"});
            std::fs::write(&config, text.to_string()).expect("written");
            let project = root.join("project");
            std::fs::write(project.join(".servo.json"), "{}").expect("written");
            let given = Given::default();
            for accept in [Some(false), Some(true), None] {
                let projects = Projects::new(ProjectConfigPolicy::RequireTrust, given.clone());
                let settle = |reply| opening::trusted(&projects, &project, reply);
                let mut settled = settle(None).expect("settled");
                if let Some(accept) = accept {
                    let need = settled.expect_err("it is not trusted yet");
                    settled = settle(Some(TrustAnswer::new(accept, need.digest))).expect("settled");
                }
                let walk = settled.expect("it can be opened").walk;

                let before = project_walks(&project);
                let policy = projects.policy_in(&project);
                let sources = crate::app::sources_at(Some(&project), policy, &given);
                let sources = sources.expect("sources").with_walk(walk);
                let review = sources.review().expect("a review");
                assert_eq!(review.is_trusted(), accept != Some(false));
                assert_eq!(project_walks(&project), before, "{accept:?}");
            }

            // The folders it looks in anyway change nothing.
            text["skills"] = json!({"project_dirs": [".claude/skills"]});
            std::fs::write(&config, text.to_string()).expect("written");
            let projects = Projects::new(ProjectConfigPolicy::RequireTrust, given.clone());
            let settled = opening::trusted(&projects, &project, None).expect("settled");
            let walk = settled.expect("it is trusted").walk;
            assert_ne!(walk, ProjectWalk::default());

            // A plugin that looks elsewhere opens files that only a search of its own finds.
            text["skills"] = json!({"project_dirs": ["tools/skills"]});
            std::fs::write(&config, text.to_string()).expect("written");
            let projects = Projects::new(ProjectConfigPolicy::RequireTrust, given.clone());
            let settled = opening::trusted(&projects, &project, None).expect("settled");
            let walk = settled.expect("it is trusted").walk;
            assert_eq!(walk, ProjectWalk::default());
        },
    );
}

/// A project that is known opens before the search of all of it, which ends with a list that
/// no longer trusts what was added meanwhile.
#[test]
fn a_known_project_is_searched_once_its_session_is_open() {
    at_home(
        "rpc::tests::a_known_project_is_searched_once_its_session_is_open",
        |root| async move {
            let project = root.join("project");
            std::fs::write(project.join(".servo.json"), "{}").expect("written");
            let store = TrustStore::at(root.join("home/.servo").join(TRUST_FILE));
            let content = ProjectContent::resolve(&project).expect("content");
            store.grant(&content).expect("granted");
            let slow = PendingSearch::after_a_slow_start(store, &project);
            slow.expect("a search").finish();
            let before = project_walks(&project);
            // Where a start opens nothing, so only a search of everything finds it.
            std::fs::create_dir(project.join("elsewhere")).expect("made");
            std::fs::write(project.join("elsewhere/.servo.json"), "{}").expect("written");

            let mut other = Other::greeting(&app(&root)).await;
            let new = json!({"new": {"cwd": project}});
            let answer = other.call("sessions.open", new.clone()).await;
            let opened = &answer["result"]["opened"];
            assert_eq!(opened["handle"], "s1", "{answer}");
            let list = root.join("home/.servo/trust-files.json");
            let patience = std::time::Instant::now() + SOON;
            let listed = || std::fs::read_to_string(&list).expect("the lists");
            while listed().contains(".servo.json") {
                assert!(std::time::Instant::now() < patience, "it never ended");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(project_walks(&project) - before, 1);
            other
                .call("sessions.stop", json!({"id": opened["id"]}))
                .await;

            let asked = other.call("sessions.open", new).await;
            assert_eq!(asked["result"]["needs"]["kind"], "trust", "{asked}");
        },
    );
}

#[test]
fn a_file_that_is_no_folder_opens_no_session() {
    at_home(
        "rpc::tests::a_file_that_is_no_folder_opens_no_session",
        |root| async move {
            let mut other = Other::greeting(&app(&root)).await;
            std::fs::write(root.join("file"), "").expect("written");
            for cwd in [root.join("file"), PathBuf::from("project")] {
                let refused = other
                    .call("sessions.open", json!({"new": {"cwd": cwd}}))
                    .await;
                let code = &refused["error"]["data"]["code"];
                assert_eq!(code, "invalid", "{refused}");
            }
        },
    );
}

#[tokio::test]
async fn an_app_says_hello_first_and_once() {
    let root = tempfile::tempdir().expect("a folder");
    let app = app(root.path());
    let mut other = Other::silent(&app);
    let early = other.call("sessions.list", json!({})).await;
    assert_eq!(early["error"]["code"], NOT_GREETED, "{early}");
    let unread = other.call("hello", json!({"protocol": "one"})).await;
    assert_eq!(unread["error"]["code"], INVALID_PARAMS, "{unread}");
    let welcome = other.call("hello", hello(PROTOCOL)).await;
    assert_eq!(welcome["result"]["protocol"], PROTOCOL, "{welcome}");
    let again = other.call("hello", hello(PROTOCOL)).await;
    assert_eq!(again["error"]["code"], NOT_GREETED, "{again}");

    let mut newer = Other::silent(&self::app(root.path()));
    let welcome = newer.call("hello", hello(PROTOCOL + 1)).await;
    assert_eq!(welcome["result"]["protocol"], PROTOCOL, "{welcome}");
    let refused = newer.call("sessions.list", json!({})).await;
    assert_eq!(refused["error"]["code"], NOT_GREETED, "{refused}");
}

/// Each is answered by the task that reads what its own parameters are.
#[tokio::test]
async fn every_call_of_the_protocol_is_answered() {
    let root = tempfile::tempdir().expect("a folder");
    let mut other = Other::greeting(&app(root.path())).await;
    let schemas = servo_agent_plugin_sdk::protocol::rpc::schemas();
    let methods = schemas["methods"].as_object().expect("methods");
    let calls = methods.iter().filter(|(_, it)| it.get("reply").is_some());
    let mut count = 0;
    for (method, _) in calls.filter(|(method, _)| *method != Hello::METHOD) {
        // No call takes a number, so nothing is done.
        let refused = other.call(method, json!(7)).await;
        assert_eq!(
            refused["error"]["code"], INVALID_PARAMS,
            "{method}: {refused}"
        );
        count += 1;
    }
    assert!(count > 100, "{count}");
}

/// What a call that can hold a key got wrong is not said back.
#[tokio::test]
async fn a_key_is_in_no_refusal() {
    let root = tempfile::tempdir().expect("a folder");
    let mut other = Other::greeting(&app(root.path())).await;
    let servers = json!([{"name": "docs", "env": "sk-secret"}]);
    let asked = json!({"id": STORED, "mcp_servers": servers});
    let refused = other.call("sessions.open", asked).await;
    assert_eq!(refused["error"]["code"], INVALID_PARAMS, "{refused}");
    assert!(!refused.to_string().contains("sk-secret"), "{refused}");
}

#[tokio::test]
async fn what_an_app_gets_wrong_is_refused_and_the_rest_goes_on() {
    let root = tempfile::tempdir().expect("a folder");
    let mut other = Other::greeting(&app(root.path())).await;
    for (method, params, code) in [
        ("sessions.paint", json!({}), UNKNOWN_METHOD),
        ("sessions.list", json!({"limit": "all"}), INVALID_PARAMS),
        ("sessions.open", json!({"id": 4}), INVALID_PARAMS),
        ("sessions.close", json!({}), INVALID_PARAMS),
    ] {
        let refused = other.call(method, params).await;
        assert_eq!(refused["error"]["code"], code, "{method}: {refused}");
    }
    for (method, params) in [
        ("sessions.close", json!({"handle": "s7"})),
        ("session.send", json!({"handle": "s7", "params": {}})),
    ] {
        let refused = other.call(method, params).await;
        assert_eq!(refused["error"]["data"]["code"], "not_open", "{refused}");
    }
    let missing = other.call("sessions.open", json!({"id": STORED})).await;
    assert_eq!(missing["error"]["data"]["code"], "not_found", "{missing}");
    other
        .say(&json!({"jsonrpc": "2.0", "id": 90, "method": 3}))
        .await;
    let malformed = other.hears().await.expect("an answer");
    assert_eq!(malformed["error"]["code"], INVALID_REQUEST, "{malformed}");
    let listed = other.call("sessions.list", json!({})).await;
    assert_eq!(listed["result"]["sessions"], json!([]), "{listed}");

    other.input.write_all(b"not JSON\n").await.expect("written");
    let last = other.hears().await.expect("an answer");
    assert_eq!(last["error"]["code"], PARSE_ERROR, "{last}");
    assert_eq!(
        other.hears().await,
        None,
        "it cannot be understood any more"
    );
}

#[test]
fn an_app_hears_when_a_session_starts_and_ends() {
    at_home(
        "rpc::tests::an_app_hears_when_a_session_starts_and_ends",
        |root| async move {
            let mut other = Other::greeting(&app(&root)).await;
            let none = other.call("sessions.watch", json!({})).await;
            assert_eq!(none["result"]["sessions"], json!([]), "{none}");
            let (mut file, _listener) = posing(&root, std::process::id());
            // Nobody has written in it yet, so it is not told of until it works.
            let found = files(&root).find(&SessionId::new(STORED));
            let mut record = found.expect("read").expect("it is there");
            record.state = HostState::Working;
            file.update(&record).expect("written");
            let told = other.hears().await.expect("it is told");
            assert_eq!(told["method"], "sessions.changed", "{told}");
            assert_eq!(told["params"]["changed"][0]["id"], STORED, "{told}");
            file.remove().expect("removed");
            let told = other.hears().await.expect("it is told");
            assert_eq!(told["params"]["removed"], json!([STORED]), "{told}");
        },
    );
}

#[test]
fn a_folder_is_trusted_before_a_session_is_opened_there() {
    at_home(
        "rpc::tests::a_folder_is_trusted_before_a_session_is_opened_there",
        |root| async move {
            let mut other = Other::greeting(&app(&root)).await;
            let folder = root.join("project");
            let asked = other.call("folders.trust", json!({"path": folder})).await;
            let digest = &asked["result"]["needs"]["digest"];
            assert!(digest.is_string(), "{asked}");
            let stale = json!({"accept": true, "digest": "another"});
            let stale = json!({"path": folder, "answer": stale});
            let again = other.call("folders.trust", stale).await;
            assert_eq!(again["result"], asked["result"], "it is asked again");
            let answer = json!({"accept": true, "digest": digest});
            let answered = json!({"path": folder, "answer": answer});
            let answered = other.call("folders.trust", answered).await;
            assert_eq!(answered["result"], json!({}), "{answered}");
            let settled = other.call("folders.trust", json!({"path": folder})).await;
            assert_eq!(settled["result"], json!({}), "{settled}");
            for path in [PathBuf::from("project"), root.join("nothing")] {
                let refused = other.call("folders.trust", json!({"path": path})).await;
                let code = &refused["error"]["data"]["code"];
                assert_eq!(code, "invalid", "{refused}");
            }
        },
    );
}
