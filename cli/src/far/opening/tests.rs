use std::path::PathBuf;

use serde_json::{Value, json};

use super::*;
use crate::far::tests::There;

pub(in crate::far) fn far(link: Link) -> Far {
    let new = StartSession::new(PathBuf::from("/app"));
    Far::new(
        link,
        "mini",
        Some(asks(Which::New(new))),
        &TerminalArgs::default(),
    )
}

fn needs_trust(digest: &str, opens_without: bool) -> Value {
    json!({"needs": {
        "kind": "trust", "root": "/app", "files": ["AGENTS.md"], "keys": ["hooks"],
        "opens_without": opens_without, "digest": digest,
    }})
}

#[tokio::test]
async fn the_owner_is_asked_about_the_project_before_anything_is_opened() {
    let (link, mut mini) = There::greeted("").await;
    let far = far(link);
    let answers = async {
        let asked = mini.hears("sessions.open").await;
        assert_eq!(asked["params"]["on_lost"], "detach");
        mini.answers(&asked, needs_trust("d1", false)).await;
    };
    let (step, ()) = tokio::join!(far.startup(), answers);
    let Ok(StartupStep::Ask(question)) = step else {
        panic!("nothing was asked");
    };
    assert_eq!(
        question.detail,
        "This config sets hooks. Project /app is not trusted."
    );
    assert_eq!(question.choices, ["Trust", "Decline and quit"]);

    let answers = async {
        let asked = mini.hears("sessions.open").await;
        let trust = json!({"accept": true, "digest": "d1"});
        assert_eq!(asked["params"]["answers"]["trust"], trust);
        let opened = json!({"opened": {"handle": "s1", "id": "first"}});
        mini.answers(&asked, opened).await;
    };
    let (answer, ()) = tokio::join!(far.answer_startup(true), answers);
    assert!(answer.expect("it is open").proceed);
    let step = far.startup().await.expect("there is nothing left to ask");
    assert!(matches!(step, StartupStep::Ready(_)));
}

#[tokio::test]
async fn declining_quits_or_opens_without_the_config() {
    let (link, mut mini) = There::greeted("").await;
    let far = far(link);
    let answers = async {
        let asked = mini.hears("sessions.open").await;
        mini.answers(&asked, needs_trust("d1", false)).await;
    };
    let (step, ()) = tokio::join!(far.startup(), answers);
    assert!(matches!(step, Ok(StartupStep::Ask(_))));
    let answer = far.answer_startup(false).await.expect("it is answered");
    assert!(!answer.proceed);

    let answers = async {
        let asked = mini.hears("sessions.open").await;
        mini.answers(&asked, needs_trust("d1", true)).await;
        let asked = mini.hears("sessions.open").await;
        assert_eq!(asked["params"]["answers"]["trust"]["accept"], false);
        let opened = json!({"opened": {"handle": "s1", "id": "first"}});
        mini.answers(&asked, opened).await;
    };
    let declines = async {
        let step = far.startup().await;
        assert!(matches!(step, Ok(StartupStep::Ask(_))));
        far.answer_startup(false).await
    };
    let (answer, ()) = tokio::join!(declines, answers);
    assert!(answer.expect("it is open").proceed);
    let warning = held(&far.first).warning.take().expect("it is said");
    assert!(warning.message.contains("not trusted"), "{warning:?}");
}

#[tokio::test]
async fn a_project_that_changed_meanwhile_is_not_opened() {
    let (link, mut mini) = There::greeted("").await;
    let far = far(link);
    let answers = async {
        for digest in ["d1", "d2"] {
            let asked = mini.hears("sessions.open").await;
            mini.answers(&asked, needs_trust(digest, false)).await;
        }
    };
    let accepts = async {
        let step = far.startup().await;
        assert!(matches!(step, Ok(StartupStep::Ask(_))));
        far.answer_startup(true).await
    };
    let (answer, ()) = tokio::join!(accepts, answers);
    let refused = answer.expect_err("it changed").to_string();
    assert!(refused.contains("changed while waiting"), "{refused}");
}

#[tokio::test]
async fn what_else_a_session_needs_is_said_with_what_to_do() {
    let (link, _mini) = There::greeted("").await;
    let far = far(link);
    let stored = Which::Id(SessionId::from("s7".to_owned()));
    let running = json!({"turn": false, "queued": 0, "jobs": 0});
    for (need, problem, hint) in [
        (json!({"kind": "provider"}), "no model provider", "ssh mini"),
        (
            json!({"kind": "stop_old", "version": "0.9.0", "running": running}),
            "runs in Servo 0.9.0",
            "servo session stop s7",
        ),
        (
            json!({"kind": "locked", "pid": 12}),
            "session s7 is in use by process 12 on mini",
            "try again",
        ),
    ] {
        let need = serde_json::from_value(need).expect("a need");
        let said = far.refused(&need, &stored).to_string();
        assert!(said.contains(problem) && said.contains(hint), "{said}");
    }
}

#[tokio::test]
async fn a_branch_is_asked_for_in_the_background_and_not_each_time() {
    let (link, mut mini) = There::greeted("").await;
    let far = far(link);
    let folder = Path::new("/app");
    assert_eq!(far.branch(folder), None);
    let asked = mini.hears("workspaces.branches").await;
    assert_eq!(asked["params"]["folder"], "/app");
    let found = json!({"root": "/app", "repository": true, "current": "main"});
    mini.answers(&asked, found).await;
    while far.branch(folder).is_none() {
        tokio::task::yield_now().await;
    }
    assert_eq!(far.branch(folder).as_deref(), Some("main"));
    drop(far);
    // Nothing more was asked.
    mini.hears("bye").await;
}

#[tokio::test]
async fn a_branch_is_what_it_was_once_the_connection_is_lost() {
    let (link, mut mini) = There::greeted("").await;
    let far = far(link);
    let folder = Path::new("/app");
    let known = Branch {
        name: Some("main".to_owned()),
        asked: None,
    };
    held(&far.branches).insert(folder.to_owned(), known);
    assert_eq!(far.branch(folder).as_deref(), Some("main"));
    mini.hears("workspaces.branches").await;
    drop(mini);
    while !far.is_cut_off() {
        tokio::task::yield_now().await;
    }
    // Whoever asked has heard that there is no answer.
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    assert_eq!(far.branch(folder).as_deref(), Some("main"));
}

#[tokio::test]
async fn a_session_is_not_forked_from_here() {
    let (link, _mini) = There::greeted("").await;
    let far = far(link);
    let forked = far.fork(ForkOpts::new("s1")).await;
    let said = forked.expect_err("it is refused").to_string();
    assert!(said.contains("this terminal shows mini"), "{said}");
    assert!(far.models().is_empty());
}

#[tokio::test]
async fn the_project_of_a_picked_session_is_asked_about_before_it_is_opened() {
    let (link, mut mini) = There::greeted("").await;
    let far = far(link);
    held(&far.first).asked = None;
    let step = async {
        let asked = mini.hears("folders.trust").await;
        assert_eq!(asked["params"]["path"], "/app");
        mini.answers(&asked, needs_trust("d1", true)).await;
    };
    let (step, ()) = tokio::join!(far.startup_in(Path::new("/app")), step);
    assert!(matches!(step, Ok(StartupStep::Ask(_))));
    assert!(far.answer_startup(false).await.expect("answered").proceed);
    let opens = async {
        let asked = mini.hears("sessions.open").await;
        let trust = json!({"accept": false, "digest": "d1"});
        assert_eq!(asked["params"]["answers"]["trust"], trust);
        let need = json!({"needs": {"kind": "provider"}});
        mini.answers(&asked, need).await;
    };
    let resume = ResumeOpts::new(ResumeTarget::Id("s1".to_owned()), "/app");
    let (opened, ()) = tokio::join!(far.resume(resume), opens);
    assert!(opened.is_err());
}
