use tokio::io::{AsyncWriteExt as _, DuplexStream};

use super::*;
use servo_agent_protocol::rpc::CloseSession;

/// A `servo` that a test speaks for.
struct Other {
    says: DuplexStream,
    hears: mpsc::UnboundedReceiver<String>,
}

fn connected() -> (Arc<Program>, Other) {
    let (says, output) = tokio::io::duplex(1024);
    let (out, hears) = mpsc::unbounded_channel();
    let program = Program::connected(output, out, None, None);
    (program, Other { says, hears })
}

impl Other {
    async fn hears(&mut self) -> Value {
        let line = self.hears.recv().await.expect("something is said");
        serde_json::from_str(&line).expect("JSON")
    }

    async fn says(&mut self, said: Value) {
        let line = format!("{said}\n");
        self.says.write_all(line.as_bytes()).await.expect("said");
    }
}

#[tokio::test]
async fn another_version_is_refused_with_both() {
    let [major, minor, _] = VERSION.split('.').collect::<Vec<_>>()[..] else {
        panic!("{VERSION}");
    };
    for (version, fits) in [
        (VERSION.to_owned(), true),
        (format!("{major}.{minor}.999"), true),
        (format!("{major}.999.0"), false),
    ] {
        let (program, mut other) = connected();
        let (greeted, ()) = tokio::join!(program.greet(), async {
            let id = other.hears().await["id"].clone();
            let welcome = Welcome::new(version.clone(), PathBuf::from("/home"));
            other
                .says(json!({"jsonrpc": "2.0", "id": id, "result": welcome}))
                .await;
        });
        match fits {
            true => assert_eq!(greeted, Ok(()), "{version}"),
            false => assert!(
                matches!(&greeted, Err(Error::WrongServo { found, .. }) if *found == version),
                "{greeted:?}"
            ),
        }
    }
}

#[tokio::test]
async fn an_answer_goes_to_who_asked_and_an_end_to_all() {
    let (program, mut other) = connected();
    let close = |handle: &str| {
        let program = Arc::clone(&program);
        let close = CloseSession::new(handle);
        tokio::spawn(async move { program.call(&close).await.map(drop) })
    };
    let (one, two, three) = (close("1"), close("2"), close("3"));
    let mut asked = Vec::new();
    for _ in 0..3 {
        asked.push(other.hears().await);
    }
    let id = |handle: &str| {
        let is_it = |said: &&Value| said["params"]["handle"] == handle;
        asked.iter().find(is_it).expect("it was asked")["id"].clone()
    };
    other
        .says(json!({"jsonrpc": "2.0", "id": id("2"), "error": {"code": 1, "message": "no"}}))
        .await;
    other
        .says(json!({"jsonrpc": "2.0", "id": id("1"), "result": {}}))
        .await;
    assert_eq!(one.await.expect("it ends"), Ok(()));
    let refused = two.await.expect("it ends").expect_err("refused");
    assert!(
        matches!(refused, Error::Refused { .. } | Error::Failed(_)),
        "{refused:?}"
    );

    let mut heard = program.listen("4");
    drop(other);
    assert!(matches!(three.await.expect("it ends"), Err(Error::Gone(_))));
    assert!(heard.recv().await.is_none());
    assert!(!program.is_there());
    // Nobody waits forever for one that is gone.
    let late = program.call(&CloseSession::new("5")).await;
    assert!(matches!(late, Err(Error::Gone(_))));
}

#[tokio::test]
async fn a_call_that_nobody_here_answers_is_refused() {
    let (_program, mut other) = connected();
    let asked = json!({"jsonrpc": "2.0", "id": 9, "method": "session.browser.run",
        "params": {"handle": "1", "params": {}}});
    other.says(asked).await;
    let answer = other.hears().await;
    assert_eq!(answer["id"], 9);
    assert_eq!(answer["error"]["code"], -32601);
}

#[tokio::test]
async fn a_long_message_goes_in_pieces_and_comes_in_them() {
    let (program, mut other) = connected();
    let long = "é".repeat(PIECE_SIZE);
    program.answer(&json!(1), json!({"text": long}));
    let mut joined = String::new();
    loop {
        let said = other.hears().await;
        assert_eq!(said["method"], Piece::METHOD);
        joined.push_str(said["params"]["data"].as_str().expect("data"));
        if said["params"]["last"] == true {
            break;
        }
    }
    let whole: Value = serde_json::from_str(&joined).expect("one message");
    assert_eq!(whole["result"]["text"], long);
}

#[tokio::test]
async fn what_servo_wrote_last_says_why_it_is_gone() {
    let shared = Arc::new(Shared::default());
    let (mut errors, read) = tokio::io::duplex(64);
    let keeps = tokio::spawn(keep_last_words(read, Arc::clone(&shared)));
    errors
        .write_all("x".repeat(LAST_WORDS).as_bytes())
        .await
        .expect("written");
    errors.write_all(b"error: no room").await.expect("written");
    drop(errors);
    keeps.await.expect("it ends");
    let words = locked(&shared.last_words);
    assert_eq!(words.len(), LAST_WORDS);
    assert!(words.ends_with(b"error: no room"));
}

#[tokio::test]
async fn the_environment_of_the_program_stays_here() {
    use std::os::unix::fs::PermissionsExt as _;
    let folder = tempfile::tempdir().expect("a folder");
    let servo = folder.path().join("servo");
    let script = "#!/bin/sh\nenv > \"$SERVO_HOME/seen\"\necho 'no such luck' >&2\n";
    std::fs::write(&servo, script).expect("written");
    std::fs::set_permissions(&servo, std::fs::Permissions::from_mode(0o755)).expect("set");
    let home = Arc::new(Home::kept(&folder.path().join("home")).expect("a home"));
    let started = Program::start(Some(&servo), home, None).await;
    assert!(matches!(started, Err(Error::NoServo(_))), "it has ended");
    let seen = std::fs::read_to_string(folder.path().join("home/seen")).expect("it ran");
    assert!(
        seen.contains("PATH=") && !seen.contains("CARGO_PKG_NAME"),
        "{seen}"
    );

    let home = Arc::new(Home::kept(&folder.path().join("home")).expect("a home"));
    let missing = Program::start(Some(Path::new("/no/servo")), home, None).await;
    assert!(matches!(missing, Err(Error::NoServo(why)) if why.contains("/no/servo")));
}
