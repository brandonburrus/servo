//! Speaking into the prompt field, with a recorded clip in place of the microphone and a
//! stand-in for the speech program.
//!
//! The helper process and everything between it and the prompt field are the real ones.
//! Linux only: there the microphone is a program on `PATH`, which a test can replace.

use std::os::unix::fs::PermissionsExt as _;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::routing::any;
use serde_json::{Value, json};

use super::*;

const CTRL_T: &str = "\u{14}";
const ENTER: &str = "\r";
const ESC: &str = "\u{1b}";

/// The lengths of the files the build names, which is all that is looked at once they are
/// in place.
const MODEL: (&str, u64) = ("nemotron-speech-streaming-en-0.6b.q8_0.gguf", 699_872_960);

struct Desk {
    scratch: tempfile::TempDir,
    mock: Mock,
    /// Serves the speech program's socket.
    _runtime: tokio::runtime::Runtime,
}

/// What the stand-in does once it hears something.
#[derive(Clone, Copy, PartialEq)]
enum Speech {
    Transcribes,
    /// It hears the first words, and then the program is gone.
    Dies,
}

impl Desk {
    fn new(speech: Speech, replies: Vec<Reply>) -> Self {
        let scratch = tempfile::TempDir::new().expect("a scratch directory");
        let home = scratch.path();
        let models = home.join(".servo/models/voice");
        let arch = std::env::consts::ARCH;
        let bin = models.join(format!("nemo-speech-0.4.0-linux-{arch}-cpu/bin"));
        std::fs::create_dir_all(&bin).expect("the program's folder");
        std::fs::File::create(models.join(MODEL.0))
            .and_then(|model| model.set_len(MODEL.1))
            .expect("a sparse model");
        // It listens where it was told to, and the test answers what comes there.
        script(
            &bin.join("nemo-speech"),
            &format!(
                "echo $$ > {home}/program.pid\n\
                 exec '{relay}' relay \"$5\" {home}/port",
                home = home.display(),
                relay = harness::binary(harness::STAND_IN).display()
            ),
        );
        let path = home.join("bin");
        std::fs::create_dir_all(&path).expect("a bin");
        script(
            &path.join("parecord"),
            &format!(
                "echo $$ > {home}/recorder.pid\n\
                 while :; do printf 'spoken words, as samples'; sleep 0.05; done",
                home = home.display()
            ),
        );
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a runtime");
        runtime.spawn(be_the_program(home.to_owned(), speech));
        Self {
            scratch,
            mock: Mock::start(replies),
            _runtime: runtime,
        }
    }

    fn open(&self) -> Surface {
        let home = self.scratch.path();
        let mut path = home.join("bin").into_os_string();
        path.push(":");
        path.push(harness::path());
        let mut surface = Surface::start_env("servo", home, home, &[], &self.mock, |command| {
            command.env("PATH", path);
        });
        surface.wait_until_ready();
        surface
    }

    /// Whether the process that wrote `name` is running.
    fn runs(&self, name: &str) -> bool {
        let pid = std::fs::read_to_string(self.scratch.path().join(name)).expect("a pid");
        std::fs::read_to_string(format!("/proc/{}/stat", pid.trim()))
            .is_ok_and(|stat| !stat.contains(") Z "))
    }
}

fn script(path: &Path, body: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).expect("a script");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("its mode");
}

async fn be_the_program(home: PathBuf, speech: Speech) {
    let of_socket = home.clone();
    let app = axum::Router::new().route(
        "/v1/audio/transcriptions/realtime",
        any(move |upgrade: WebSocketUpgrade| async move {
            upgrade.on_upgrade(move |socket| transcribe(socket, of_socket, speech))
        }),
    );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("a port");
    let port = listener.local_addr().expect("its address").port();
    // It loads its model before anyone can connect.
    let started = home.join("program.pid");
    while !started.exists() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    std::fs::write(home.join("port.part"), port.to_string()).expect("the port");
    std::fs::rename(home.join("port.part"), home.join("port")).expect("in its place");
    axum::serve(listener, app).await.expect("serves");
}

async fn transcribe(mut socket: WebSocket, home: PathBuf, speech: Speech) {
    let heard = |kind: &str, field: &str, text: &str| {
        json!({
            "type": format!("conversation.item.input_audio_transcription.{kind}"),
            field: text,
        })
    };
    let mut frames = 0;
    while let Some(Ok(message)) = socket.recv().await {
        let answers = match message {
            Message::Binary(_) => {
                frames += 1;
                match frames {
                    1 => vec![heard("completed", "transcript", "Rename the parser.")],
                    2 if speech == Speech::Dies => {
                        let pid = std::fs::read_to_string(home.join("program.pid")).expect("a pid");
                        let killed = std::process::Command::new("kill").arg(pid.trim()).status();
                        assert!(killed.expect("kill runs").success());
                        return;
                    }
                    2 => vec![heard("delta", "delta", "Then")],
                    _ => continue,
                }
            }
            Message::Text(text) => {
                let told: Value = serde_json::from_str(&text).expect("JSON");
                match told["type"].as_str() {
                    Some("input_audio_buffer.commit") => vec![
                        heard("completed", "transcript", "Then test it."),
                        json!({ "type": "input_audio_buffer.committed" }),
                    ],
                    _ => continue,
                }
            }
            _ => continue,
        };
        for answer in answers {
            let text = Message::Text(answer.to_string().into());
            if socket.send(text).await.is_err() {
                return;
            }
        }
    }
}

fn wait_for_end(desk: &Desk, surface: &Surface, name: &str) {
    wait_until(surface, &format!("{name} ends"), || !desk.runs(name));
}

/// Every file below `dir`, less what was there before anyone spoke.
/// The files in `dir`. A link is left out: those to `servo` itself take a minute to search.
fn files(dir: &Path, into: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("a directory").flatten() {
        let path = entry.path();
        let is = entry.file_type().expect("a type");
        if is.is_dir() {
            files(&path, into);
        } else if is.is_file() {
            into.push(path);
        }
    }
}

#[test]
fn spoken_words_are_written_in_the_prompt_and_only_a_later_enter_sends_them() {
    let desk = Desk::new(Speech::Transcribes, vec![agents::says("Renamed.")]);
    let mut surface = desk.open();
    surface.type_at(CTRL_T);
    surface.wait_for("Recording");
    surface.wait_for("Loading the voice model");
    surface.wait_for("Rename the parser. Then");
    surface.wait_until_gone("Loading the voice model");
    // The first one stops the recording, so the last words can be read.
    surface.type_at(ENTER);
    surface.wait_for("Rename the parser. Then test it.");
    surface.wait_until_gone("Finishing");
    wait_for_end(&desk, &surface, "recorder.pid");
    assert_eq!(desk.mock.requests().len(), 0, "nothing was sent");
    assert!(
        desk.runs("program.pid"),
        "it is kept for the next recording"
    );

    let mut kept = Vec::new();
    files(desk.scratch.path(), &mut kept);
    for file in kept {
        if file.ends_with(MODEL.0) || file.ends_with("bin/parecord") {
            continue;
        }
        let bytes = std::fs::read(&file).unwrap_or_default();
        let audio = bytes.windows(12).any(|part| part == b"spoken words");
        assert!(!audio, "{} holds audio", file.display());
    }

    surface.type_at(ENTER);
    surface.wait_for("Renamed.");
    assert_eq!(desk.mock.requests().len(), 1);

    // The helper goes with the terminal, and the speech program with the helper.
    surface.child.kill().expect("the terminal is killed");
    wait_for_end(&desk, &surface, "program.pid");
}

#[test]
fn escape_takes_out_what_was_spoken_and_keeps_what_was_typed() {
    let desk = Desk::new(Speech::Transcribes, Vec::new());
    let mut surface = desk.open();
    surface.type_at("Please");
    surface.wait_for("Please");
    surface.type_at(CTRL_T);
    surface.wait_for("Rename the parser.");
    surface.type_at(ESC);
    surface.wait_until_gone("Rename the parser.");
    surface.wait_until_gone("Recording");
    surface.wait_for("Please");
    wait_for_end(&desk, &surface, "recorder.pid");
}

#[test]
fn a_speech_program_that_dies_leaves_the_settled_words() {
    let desk = Desk::new(Speech::Dies, Vec::new());
    let mut surface = desk.open();
    surface.type_at("/voice\r");
    surface.wait_for("The speech program could not go on");
    surface.wait_for("Rename the parser.");
    surface.wait_until_gone("Recording");
    wait_for_end(&desk, &surface, "recorder.pid");
}

#[test]
fn the_first_use_asks_and_a_switched_off_plugin_has_no_command() {
    let desk = Desk::new(Speech::Transcribes, Vec::new());
    let models = desk.scratch.path().join(".servo/models");
    std::fs::remove_dir_all(&models).expect("no model");
    let mut surface = desk.open();
    surface.type_at(CTRL_T);
    surface.wait_for("Download the voice model?");
    surface.type_at(ESC);
    surface.wait_for("Voice input stays off");
    assert!(!models.exists(), "nothing was fetched");
    drop(surface);

    let config = desk.scratch.path().join(".servo/config.json");
    std::fs::write(config, r#"{"voice": {"disabled": true}}"#).expect("the config");
    let mut surface = desk.open();
    surface.type_at("/voice\r");
    surface.wait_for("there is no /voice");
}
