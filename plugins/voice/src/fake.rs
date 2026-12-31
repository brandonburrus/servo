//! A stand-in for NVIDIA's speech program: it hears one word in every frame of samples.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::get;
use serde_json::{Value, json};

use crate::recognizer::{PATH, Speech};

#[derive(Clone, Default)]
pub(crate) struct Program {
    /// What it was told and given, in order: JSON as it came, and samples as `{"samples": n}`.
    pub(crate) got: Arc<Mutex<Vec<Value>>>,
    /// The words it hears, one a frame. It settles them at one that ends in a full stop.
    pub(crate) words: Vec<&'static str>,
    /// Whether it says nothing once it was given the end.
    pub(crate) hangs: bool,
    /// Whether it refuses samples.
    pub(crate) refuses: bool,
    /// How long it loads before anyone can connect.
    pub(crate) loads: Duration,
}

impl Program {
    pub(crate) fn hearing(words: &[&'static str]) -> Self {
        Self {
            words: words.to_vec(),
            ..Self::default()
        }
    }

    pub(crate) fn got(&self) -> Vec<Value> {
        self.got.lock().unwrap().clone()
    }

    pub(crate) async fn up(&self, language: Option<&str>) -> Speech {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = Router::new()
            .route(PATH, get(open))
            .with_state(self.clone());
        let loads = self.loads;
        if loads.is_zero() {
            tokio::spawn(async move { axum::serve(listener, app).await });
        } else {
            drop(listener);
            tokio::spawn(async move {
                tokio::time::sleep(loads).await;
                let listener = tokio::net::TcpListener::bind(address).await.unwrap();
                axum::serve(listener, app).await
            });
        }
        // It listens in this process, so this is the program that has to own the port.
        Speech::at(address.port(), std::process::id(), language.map(Into::into))
    }
}

async fn open(
    State(program): State<Program>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    assert_eq!(headers["authorization"], "Bearer a key");
    upgrade.on_upgrade(|socket| talk(program, socket))
}

async fn talk(program: Program, mut socket: WebSocket) {
    let said = |kind: &str, text: &str, samples: usize| {
        let name = format!("conversation.item.input_audio_transcription.{kind}");
        let field = match kind {
            "delta" => "delta",
            _ => "transcript",
        };
        let seconds = samples as f64 / 16_000.0;
        json!({ "type": name, field: text, "audio_processed": seconds })
    };
    let mut words = program.words.iter();
    let (mut open, mut samples) = (String::new(), 0);
    let _ = tell(&mut socket, json!({ "type": "session.created" })).await;
    while let Some(Ok(message)) = socket.recv().await {
        let sent = match message {
            Message::Binary(bytes) if program.refuses => {
                samples += bytes.len() / 2;
                tell(
                    &mut socket,
                    json!({ "type": "error", "error": { "message": "no more memory" } }),
                )
                .await
            }
            Message::Binary(bytes) => {
                samples += bytes.len() / 2;
                program
                    .got
                    .lock()
                    .unwrap()
                    .push(json!({ "samples": bytes.len() / 2 }));
                let Some(word) = words.next() else { continue };
                let delta = match open.is_empty() {
                    true => (*word).to_owned(),
                    false => format!(" {word}"),
                };
                open.push_str(&delta);
                match word.ends_with('.') {
                    true => {
                        let text = std::mem::take(&mut open);
                        tell(&mut socket, said("completed", &text, samples)).await
                    }
                    false => tell(&mut socket, said("delta", &delta, samples)).await,
                }
            }
            Message::Text(text) => {
                let told: Value = serde_json::from_str(&text).unwrap();
                let end = told["type"] == "input_audio_buffer.commit";
                program.got.lock().unwrap().push(told);
                match end {
                    true if program.hangs => Ok(()),
                    true => {
                        let text = std::mem::take(&mut open);
                        let _ = tell(&mut socket, said("completed", &text, samples)).await;
                        tell(
                            &mut socket,
                            json!({ "type": "input_audio_buffer.committed" }),
                        )
                        .await
                    }
                    false => tell(&mut socket, json!({ "type": "session.updated" })).await,
                }
            }
            _ => continue,
        };
        if sent.is_err() {
            return;
        }
    }
}

async fn tell(socket: &mut WebSocket, value: Value) -> Result<(), axum::Error> {
    socket.send(Message::Text(value.to_string().into())).await
}
