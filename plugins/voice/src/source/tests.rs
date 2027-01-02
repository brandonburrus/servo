use std::path::Path;

use super::*;
use crate::download::Artifact;
use crate::models::{Kit, Model};
use crate::settings::Settings;
use crate::setup::ModelStatus;
use servo_agent_plugin_sdk::StatusContribution as _;

fn kit() -> Kit {
    let file = |name: &str| Artifact {
        name: name.to_owned(),
        url: String::new(),
        bytes: 0,
        sha256: String::new(),
        archive: false,
    };
    Kit {
        program: file("program"),
        model: Model {
            name: "a model",
            license: "a license",
            page: "a page",
            file: file("model"),
        },
    }
}

/// A source whose helper is `script`, which reads orders and writes reports.
fn voice(home: &Path, script: &str) -> Voice {
    let setup = Setup::new(Settings::default(), Some(kit()), home.to_owned());
    let launch = Launch {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        servo_home: home.to_owned(),
        holder: None,
    };
    Voice::new(Arc::new(setup), Some(launch))
}

async fn all(recording: &mut Recording) -> Vec<DictationEvent> {
    let mut events = Vec::new();
    while let Some(event) = recording.next().await {
        events.push(event);
    }
    events
}

#[tokio::test]
async fn one_helper_does_one_recording_after_another_and_stops_when_asked() {
    let home = tempfile::tempdir().unwrap();
    let voice = voice(
        home.path(),
        r#"echo started >> "$SERVO_HOME/starts"
           n=0
           while read -r order; do
             echo "$order" >> "$SERVO_HOME/orders"
             case "$order" in
               *start*) n=$((n + 1))
                 echo '{"say":"alive"}'
                 echo '{"say":"partial","recording":99,"text":"of another"}'
                 echo "{\"say\":\"partial\",\"recording\":$n,\"text\":\"Ad\"}" ;;
               *stop*)
                 echo "{\"say\":\"settled\",\"recording\":$n,\"text\":\"Add\"}"
                 echo "{\"say\":\"over\",\"recording\":$n}" ;;
             esac
           done"#,
    );
    for _ in 0..2 {
        let mut recording = voice.start().unwrap();
        assert_eq!(
            recording.next().await,
            Some(DictationEvent::Partial("Ad".to_owned()))
        );
        recording.stop();
        assert_eq!(
            all(&mut recording).await,
            [DictationEvent::Settled("Add".to_owned())]
        );
    }
    let read = |name: &str| std::fs::read_to_string(home.path().join(name)).unwrap();
    assert_eq!(read("starts"), "started\n");
    assert_eq!(
        read("orders").lines().next().unwrap(),
        r#"{"do":"start","recording":1,"language":"en","limit_s":300}"#
    );
}

#[tokio::test]
async fn the_status_says_that_the_model_loads_until_it_has() {
    let home = tempfile::tempdir().unwrap();
    let voice = voice(
        home.path(),
        r#"read -r order
           while [ ! -e "$SERVO_HOME/loaded" ]; do echo '{"say":"alive"}'; sleep 0.05; done
           echo '{"say":"ready","recording":1}'
           echo '{"say":"partial","recording":1,"text":"Add"}'
           read -r order"#,
    );
    let status = ModelStatus(Arc::clone(&voice.setup));
    let mut recording = voice.start().unwrap();
    assert_eq!(
        status.status(),
        None,
        "a model that is loaded needs no words"
    );
    let said = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match status.status() {
                Some(said) => break said,
                None => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
    });
    let said = said.await.expect("it is said");
    assert!(said.starts_with("Loading the voice model"), "{said}");
    std::fs::write(home.path().join("loaded"), "").unwrap();
    assert_eq!(
        recording.next().await,
        Some(DictationEvent::Partial("Add".to_owned()))
    );
    assert_eq!(status.status(), None);
}

#[tokio::test]
async fn dropping_a_recording_cancels_it() {
    let home = tempfile::tempdir().unwrap();
    let voice = voice(
        home.path(),
        r#"while read -r order; do
             echo '{"say":"partial","recording":1,"text":"Ad"}'
             case "$order" in *cancel*) echo "$order" > "$SERVO_HOME/cancelled" ;; esac
           done"#,
    );
    let mut recording = voice.start().unwrap();
    recording.next().await.unwrap();
    drop(recording);
    while !home.path().join("cancelled").exists() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn a_helper_that_ends_keeps_what_was_settled_and_the_next_recording_starts_another() {
    let home = tempfile::tempdir().unwrap();
    let voice = voice(
        home.path(),
        r#"read -r order
           echo '{"say":"settled","recording":1,"text":"Add"}'"#,
    );
    for _ in 0..2 {
        let events = all(&mut voice.start().unwrap()).await;
        assert_eq!(events[0], DictationEvent::Settled("Add".to_owned()));
        let DictationEvent::Failed(why) = &events[1] else {
            panic!("{events:?}");
        };
        assert_eq!(why.message, "Voice input stopped unexpectedly");
    }
}

#[tokio::test]
async fn a_helper_that_ended_idle_is_replaced_without_a_word() {
    let home = tempfile::tempdir().unwrap();
    let voice = voice(
        home.path(),
        r#"read -r order
           echo '{"say":"settled","recording":1,"text":"Add"}'
           echo '{"say":"over","recording":1}'"#,
    );
    for _ in 0..3 {
        assert_eq!(
            all(&mut voice.start().unwrap()).await,
            [DictationEvent::Settled("Add".to_owned())]
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn a_helper_that_hangs_is_killed_with_what_it_started() {
    let home = tempfile::tempdir().unwrap();
    let voice = voice(
        home.path(),
        r#"sleep 60 & echo $! > "$SERVO_HOME/child"; wait"#,
    );
    let events = all(&mut voice.start().unwrap()).await;
    let [DictationEvent::Failed(why)] = &events[..] else {
        panic!("{events:?}");
    };
    assert_eq!(why.message, "Voice input stopped answering");
    let child = std::fs::read_to_string(home.path().join("child")).unwrap();
    let stat = format!("/proc/{}/stat", child.trim());
    if cfg!(target_os = "linux") {
        // Gone, or dead and waiting for its parent to look.
        while std::fs::read_to_string(&stat).is_ok_and(|stat| !stat.contains(") Z ")) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

#[tokio::test]
async fn setting_up_comes_first_where_there_is_something_to_set_up() {
    let home = tempfile::tempdir().unwrap();
    let voice = voice(home.path(), "");
    assert_eq!(Dictation::setup(&voice).as_deref(), Some("/voice"));
    std::fs::write(home.path().join("program"), "").unwrap();
    std::fs::write(home.path().join("model"), "").unwrap();
    assert_eq!(Dictation::setup(&voice), None);

    let setup = Setup::new(Settings::default(), None, home.path().to_owned());
    let voice = Voice::new(Arc::new(setup), None);
    assert_eq!(Dictation::setup(&voice), None);
    assert!(voice.start().is_err());
}
