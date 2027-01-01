//! How often a whole command line walks the project, from its arguments to its session.
//!
//! Each step counts its own walks where it is tested, which says nothing of a step that
//! does again what the one before it did. Only the command line that joins them shows that.

use std::ffi::OsString;
use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CreateOpts, EndReason, Frontend, FrontendHost, FrontendStart, Manifest, Plugin, PluginConfig,
    Registry, Result, ResumeOpts, StartupStep,
};

use super::{in_throwaway_home, store_session};
use crate::checkouts::{Checkouts, write};

/// The terminal surface without its terminal: it settles the project, answering the
/// question with this when there is one, opens a session, and closes it.
struct OpensOne {
    accept: bool,
}

#[async_trait]
impl Plugin for OpensOne {
    fn manifest(&self) -> Manifest {
        Manifest::new("tui", "1.0.0", "opens one session")
    }

    async fn register(&self, registry: &mut Registry, _: &PluginConfig) -> Result<()> {
        registry.frontend(Arc::new(Self {
            accept: self.accept,
        }));
        Ok(())
    }
}

#[async_trait]
impl Frontend for OpensOne {
    fn id(&self) -> &'static str {
        "tui"
    }

    async fn run(&self, host: FrontendHost, start: FrontendStart) -> Result<u8> {
        let control = host.control().expect("the lifecycle hooks");
        let answer = match control.startup().await? {
            StartupStep::Ready(answer) => *answer,
            _ => control.answer_startup(self.accept).await?,
        };
        assert!(answer.proceed);
        let here = std::env::current_dir().expect("a working directory");
        let opened = match start.resume {
            Some(target) => {
                let opts = ResumeOpts::new(target, here);
                host.sessions().resume(opts).await?
            }
            None => {
                let opts = CreateOpts::none().with_cwd(here);
                host.sessions().create(opts).await?
            }
        };
        host.sessions()
            .close(opened.session, EndReason::Completed)
            .await?;
        Ok(0)
    }
}

/// Where a provider answers every request with a refusal that is not worth another try, so a
/// turn ends as soon as it is sent.
fn refusing() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = listener.local_addr().expect("an address");
    std::thread::spawn(move || {
        for connection in listener.incoming() {
            let mut connection = connection.expect("a connection");
            let _ = connection.read(&mut [0; 65536]);
            let _ = connection.write_all(
                b"HTTP/1.1 400 Bad Request\r\nconnection: close\r\ncontent-length: 2\r\n\r\n{}",
            );
        }
    });
    format!("http://{address}/v1")
}

/// Run `body` in a throwaway home, given its servo home.
///
/// No list of trust files can be kept there. On a busy machine a start can take long enough to
/// make one, and the walk for it, once the session is ready, may or may not be counted here.
fn at_home(test: &str, body: impl FnOnce(&Path)) {
    in_throwaway_home(&format!("tests::walks::{test}"), &[], |root| {
        let home = root.join("home/.servo");
        // `mock` is what `store_session` stores a session on.
        let config = serde_json::json!({
            "model": {"default": "mock/scenario"},
            "providers": {"mock": {"base_url": refusing(), "api_key_env": "PATH"}},
            "trust": {"deny_behavior": "no_config"},
        });
        write(&home.join("config.json"), &config.to_string());
        let no_list = home.join(servo_agent_plugin_sdk::TRUST_FILES_FILE);
        std::fs::create_dir(no_list).expect("a folder in place of the list");
        body(&home);
    });
}

/// How often `servo <args>` in `dir` walks the main checkout, and the worktree. It has to
/// exit with `code`.
fn walked(checkouts: &Checkouts, dir: &Path, args: &[&str], code: u8) -> (usize, usize) {
    std::env::set_current_dir(dir).expect("a working directory");
    let line: Vec<OsString> = ["servo"].iter().chain(args).map(OsString::from).collect();
    let (walks, ended) = checkouts.walks(|| crate::dispatch("servo", line.into_iter()));
    assert_eq!(format!("{ended:?}"), format!("{:?}", ExitCode::from(code)));
    walks
}

/// The session opens on what the start loaded, so the walk that decided on trust is the
/// only one.
#[test]
fn a_surface_walks_each_checkout_once_for_its_start_and_first_session() {
    at_home(
        "a_surface_walks_each_checkout_once_for_its_start_and_first_session",
        |home| {
            crate::plugins::install("servo", vec![Arc::new(OpensOne { accept: false })]);
            let checkouts = Checkouts::untrusted();
            checkouts.grant_in(home);

            for (dir, once) in checkouts.each() {
                let walks = walked(&checkouts, &dir, &[], 0);
                assert_eq!(walks, once, "{}", dir.display());
            }
        },
    );
}

/// The project a session is brought back from is the one that is walked, once for the
/// start and the resume, and the one the resume was typed in is not.
#[test]
fn a_surface_that_resumes_walks_the_sessions_own_project_once() {
    at_home(
        "a_surface_that_resumes_walks_the_sessions_own_project_once",
        |home| {
            crate::plugins::install("servo", vec![Arc::new(OpensOne { accept: false })]);
            let checkouts = Checkouts::untrusted();
            checkouts.grant_in(home);
            let id = "20261218-100000-abcd";
            let root = home.ancestors().nth(2).expect("the throwaway directory");
            store_session(root, id, checkouts.main().to_str().expect("utf8"));

            let typed_in = checkouts.worktree();
            let walks = walked(&checkouts, &typed_in, &["session", "resume", id], 0);

            assert_eq!(walks, (1, 0));
        },
    );
}

/// How often a surface walks a project it has to ask about, answers with `accept`, and
/// opens a session in.
fn walked_when_asked(test: &str, accept: bool, expected: usize) {
    at_home(test, |_| {
        crate::plugins::install("servo", vec![Arc::new(OpensOne { accept })]);
        let checkouts = Checkouts::untrusted();

        let walks = walked(&checkouts, &checkouts.main(), &[], 0);

        assert_eq!(walks, (expected, 0));
    });
}

/// The question is asked from one walk, and what the answer loads is judged by another,
/// since the files can change while the question waits. The session adds none.
#[test]
fn a_surface_whose_project_is_declined_walks_once_more_for_the_answer() {
    walked_when_asked(
        "a_surface_whose_project_is_declined_walks_once_more_for_the_answer",
        false,
        2,
    );
}

/// One walk to ask and one to load, as when it is declined, and one in between so that what
/// is granted is what was asked about.
#[test]
fn a_surface_whose_project_is_trusted_walks_twice_more_for_the_answer() {
    walked_when_asked(
        "a_surface_whose_project_is_trusted_walks_twice_more_for_the_answer",
        true,
        3,
    );
}

#[test]
fn a_headless_run_walks_each_checkout_once() {
    at_home("a_headless_run_walks_each_checkout_once", |home| {
        let checkouts = Checkouts::untrusted();
        checkouts.grant_in(home);

        for (dir, once) in checkouts.each() {
            let walks = walked(&checkouts, &dir, &["run", "hi"], 1);
            assert_eq!(walks, once, "{}", dir.display());
        }
    });
}

/// The definition and the session are each read under a trust decision of their own, so a
/// config written between the two is not taken for the one that was trusted.
#[test]
fn a_run_that_follows_a_definition_walks_once_for_it_and_once_for_its_session() {
    at_home(
        "a_run_that_follows_a_definition_walks_once_for_it_and_once_for_its_session",
        |home| {
            write(
                &home.join("agents/reader.md"),
                "---\nname: reader\ndescription: Reads.\n---\nRead.\n",
            );
            let checkouts = Checkouts::untrusted();
            checkouts.grant_in(home);

            for (dir, (main, worktree)) in checkouts.each() {
                let args = ["run", "--agent", "reader", "hi"];
                let walks = walked(&checkouts, &dir, &args, 1);
                assert_eq!(walks, (2 * main, 2 * worktree), "{}", dir.display());
            }
        },
    );
}
