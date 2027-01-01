//! Sessions that run in processes of their own, with real terminals as their clients.

#![cfg(unix)]

mod asking;
mod broken;
mod choosing;
mod commands;
mod detaching;
mod editors;
mod elsewhere;
mod ending;
mod environment;
mod keychain;
mod leaving;
mod listing;
mod moving;
mod notifying;
mod opening;
mod others;
mod paging;
mod previewing;
mod questions;
mod relay;
mod resuming;
mod rpc;
mod searching;
mod sending;
mod several;
mod starting;
mod stopping;
mod surviving;
mod switching;
mod terminal;
mod waiting;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use servo_agent_core::connection::{Client, Connected, RemoteSession};
use servo_agent_core::host::{HostFile, HostFiles, HostRecord, ProgramCopies};
use servo_agent_e2e::common::harness::{self, WHO, process_of};
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::{Reply, ToolCall};
use servo_agent_plugin_sdk::protocol::connection::{ClientKind, Hello};

/// How long anything may take before it counts as stuck.
const PATIENCE: Duration = Duration::from_secs(20);

/// A home of a test's own. Dropping it ends the hosts that are left in it, and fails the
/// test that left one.
struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Self {
        let home = Self(tempfile::tempdir().expect("a home"));
        home.has_run(&harness::binary("servo-fixture"));
        home
    }

    /// Make this a home that `program` was used in before.
    fn has_run(&self, program: &Path) {
        harness::used_before(&self.servo(), program);
    }

    fn path(&self) -> &Path {
        self.0.path()
    }

    fn servo(&self) -> PathBuf {
        self.path().join(".servo")
    }

    /// Every host that runs here.
    fn hosts(&self) -> Vec<HostRecord> {
        let list = HostFiles::new(&self.servo()).list().expect("a listing");
        assert!(list.unreadable.is_empty(), "{:?}", list.unreadable);
        list.hosts
    }

    /// Run a command of the shell here, as in the terminal's build.
    fn servo_at(&self, folder: &Path, mock: &Mock, args: &[&str]) -> Output {
        harness::command_for("servo-fixture", self.path(), &mock.base_url())
            .env("FIXTURE_COPIES", "1")
            .current_dir(folder)
            .args(args)
            .output()
            .expect("it runs")
    }

    /// The one host that runs here.
    fn host(&self) -> HostRecord {
        let mut hosts = self.hosts();
        assert_eq!(hosts.len(), 1, "{hosts:?}");
        hosts.remove(0)
    }

    /// Whether no host has got as far as leaving anything here, not even one that has ended.
    fn never_had_a_host(&self) -> bool {
        match std::fs::read_dir(self.servo().join("run")) {
            // The locks of the copies that `has_run` made, and which version was used here.
            Ok(mut run) => run.all(|entry| {
                let name = entry.expect("an entry").file_name();
                name == "programs" || name == "servo-version"
            }),
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        }
    }

    /// Ask every host that runs here to end, and wait until it has.
    fn stop_all(&self) {
        for host in self.hosts() {
            stop(&host);
            eventually("the host ended", || !runs(host.pid));
        }
    }

    /// Whether no program runs here, by the copy that each host and terminal keeps.
    fn nothing_runs(&self) -> bool {
        let copies = ProgramCopies::new(&self.servo());
        copies.remove_unused().expect("they can be looked at");
        let mut left = Vec::new();
        for version in std::fs::read_dir(self.servo().join("programs"))
            .into_iter()
            .flatten()
        {
            let version = version.expect("an entry").path();
            left.extend(version.is_dir().then_some(version));
        }
        left.is_empty()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let left = HostFiles::new(&self.servo())
            .list()
            .unwrap_or_default()
            .hosts;
        for host in &left {
            signal(host.pid, "KILL");
        }
        if !std::thread::panicking() {
            assert!(left.is_empty(), "the test left a host running: {left:?}");
        }
    }
}

/// End the session of `host`, as a client that asks for it.
fn stop(host: &HostRecord) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    runtime.block_on(async {
        let hello = Hello::new(ClientKind::Surface, "0.0.0");
        let connected: Connected = Client::connect(&host.socket, hello)
            .await
            .expect("it answers");
        let session = RemoteSession::join(connected).await.expect("it is joined");
        session.stop().await.expect("it ends");
    });
}

fn signal(pid: u32, name: &str) {
    let sent = Command::new("kill")
        .args([format!("-{name}"), pid.to_string()])
        .status()
        .expect("kill runs");
    assert!(sent.success(), "process {pid} is gone already");
}

/// Whether the process `pid` runs, and is not only waiting to be cleared away.
fn runs(pid: u32) -> bool {
    let listed = Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .stderr(Stdio::null())
        .output()
        .expect("ps runs");
    let state = String::from_utf8_lossy(&listed.stdout);
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}

fn eventually(what: &str, mut so: impl FnMut() -> bool) {
    let give_up = Instant::now() + PATIENCE;
    while !so() {
        assert!(Instant::now() < give_up, "never so: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// What a command printed, once it is known that it did not fail.
fn printed(output: &Output) -> String {
    assert!(output.status.success(), "{output:?}");
    let said = String::from_utf8_lossy(&output.stderr);
    // A computer that cannot run the sandbox hears so at each start.
    let mut said = said
        .lines()
        .filter(|line| !line.starts_with("warning: no sandbox: "));
    assert_eq!(said.next(), None, "{output:?}");
    String::from_utf8(output.stdout.clone()).expect("text")
}

/// A reply that runs `command`.
fn calls(command: &str) -> Reply {
    Reply {
        tool_calls: vec![ToolCall {
            name: "bash".to_owned(),
            arguments: serde_json::json!({ "command": command, "description": "Do it" }),
        }],
        ..Reply::default()
    }
}

fn says(text: &str) -> Reply {
    Reply {
        text: Some(text.to_owned()),
        ..Reply::default()
    }
}

/// A reply that takes about two seconds to be written, and its last words.
fn slowly() -> (Reply, String) {
    let words: Vec<String> = (1..=40).map(|word| format!("word-{word}.")).collect();
    let reply = Reply {
        piece_ms: 45,
        ..says(&words.join(" "))
    };
    (reply, "word-39. word-40.".to_owned())
}
