use std::os::unix::fs::PermissionsExt as _;

use tokio::io::AsyncReadExt as _;
use tokio::sync::mpsc::unbounded_channel;

use super::*;
use crate::fake::Program;

async fn listen(program: &Program, language: Option<&str>) -> (Result<(), String>, Vec<Heard>) {
    let speech = program.up(language).await;
    let (give, given) = unbounded_channel();
    let (hear, mut heard) = unbounded_channel();
    for _ in &program.words {
        give.send(Given::Samples(vec![1, -2, 3])).unwrap();
    }
    give.send(Given::End).unwrap();
    let over = speech.listen(48_000, given, hear).await;
    let mut all = Vec::new();
    while let Ok(what) = heard.try_recv() {
        all.push(what);
    }
    (over, all)
}

fn texts(heard: &[Heard]) -> Vec<(bool, &str)> {
    heard
        .iter()
        .filter_map(|what| match what {
            Heard::Ready => None,
            Heard::Partial { text, .. } => Some((false, text.as_str())),
            Heard::Settled { text, .. } => Some((true, text.as_str())),
        })
        .collect()
}

#[tokio::test]
async fn partial_words_grow_until_they_settle_and_the_end_settles_the_rest() {
    let program = Program::hearing(&["Add", "a", "test.", "Then"]);
    let (over, heard) = listen(&program, None).await;
    assert_eq!(over, Ok(()));
    assert_eq!(heard[0], Heard::Ready);
    assert_eq!(
        texts(&heard),
        [
            (false, "Add"),
            (false, "Add a"),
            (true, "Add a test."),
            (false, "Then"),
            (true, "Then"),
        ]
    );
    let got = program.got();
    assert_eq!(got[0]["type"], "session.update");
    assert_eq!(got[0]["session"]["sample_rate"], 48_000);
    assert_eq!(got[0]["session"].get("language"), None);
    assert_eq!(got[1]["samples"], 3);
}

#[tokio::test]
async fn the_multilingual_model_is_told_the_language_and_its_tags_are_taken_out() {
    let program = Program::hearing(&["Hallo", "Welt.", "<de-DE>"]);
    let (over, heard) = listen(&program, Some("de-DE")).await;
    assert_eq!(over, Ok(()));
    assert_eq!(
        texts(&heard),
        [
            (false, "Hallo"),
            (true, "Hallo Welt."),
            (false, ""),
            (true, "")
        ]
    );
    assert_eq!(program.got()[0]["session"]["language"], "de-DE");
}

#[tokio::test]
async fn what_the_program_refuses_is_passed_on() {
    let program = Program {
        refuses: true,
        ..Program::hearing(&["Add"])
    };
    let (over, _) = listen(&program, None).await;
    assert_eq!(over, Err("no more memory".to_owned()));
}

#[tokio::test]
async fn nothing_is_sent_to_a_port_that_the_started_program_does_not_listen_on() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let got = tokio::spawn(async move {
        let mut got = Vec::new();
        // Until the connection that only looks, and any after it, have closed.
        while let Ok(Ok((mut stream, _))) =
            tokio::time::timeout(Duration::from_millis(500), listener.accept()).await
        {
            let read = stream.read_to_end(&mut got);
            let _ = tokio::time::timeout(Duration::from_millis(500), read).await;
        }
        got
    });
    let mut program = tokio::process::Command::new("sleep")
        .arg("60")
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let speech = Speech::at(port, program.id().unwrap(), None);
    let (give, given) = unbounded_channel();
    let (hear, _heard) = unbounded_channel();
    give.send(Given::Samples(vec![1, -2, 3])).unwrap();
    let over = tokio::time::timeout(Duration::from_secs(5), speech.listen(48_000, given, hear))
        .await
        .expect("it gives up");
    assert_eq!(
        over,
        Err("another program answers on its port, so nothing was sent there".to_owned())
    );
    assert_eq!(got.await.unwrap(), b"");
    program.kill().await.unwrap();
}

#[test]
fn only_language_tags_are_taken_out_of_the_text() {
    for (text, kept) in [
        ("Fix it. <en-US> Now.", "Fix it. Now."),
        ("Fix it.<en-US>", "Fix it."),
        ("a Vec<T> of <b> and a < b", "a Vec<T> of <b> and a < b"),
        (" plain ", "plain"),
    ] {
        assert_eq!(words(text), kept);
    }
}

#[tokio::test]
async fn the_program_gets_its_key_in_the_environment_and_ends_with_its_handle() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("nemo-speech");
    let seen = dir.path().join("seen");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\n{{ echo \"$@\"; env; }} > {0}.part\nmv {0}.part {0}\nexec sleep 60\n",
            seen.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut recognizer = Recognizer::start(&Recipe {
        program,
        model: "/a/model.gguf".into(),
        language: None,
    })
    .unwrap();
    while !seen.exists() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let seen = std::fs::read_to_string(seen).unwrap();
    let (args, env) = seen.split_once('\n').unwrap();
    assert!(args.starts_with("serve --host 127.0.0.1 --port "), "{args}");
    assert!(args.ends_with("--asr-model /a/model.gguf"), "{args}");
    let key = env
        .lines()
        .find_map(|line| line.strip_prefix("NEMO_SPEECH_HTTP_API_KEY="))
        .expect("a key");
    assert_eq!(key.len(), 64);
    assert!(!args.contains(key));
    assert!(!env.contains("CARGO"), "nothing of ours goes along: {env}");

    assert!(recognizer.is_running());
    let pid = recognizer.child.id().unwrap();
    drop(recognizer);
    let pid = nix::unistd::Pid::from_raw(i32::try_from(pid).unwrap());
    while nix::sys::signal::kill(pid, None).is_ok() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
