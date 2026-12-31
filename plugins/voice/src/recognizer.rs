//! NVIDIA's speech program, which turns samples into text.
//!
//! It is a server, so it is given a port on the loopback address and a key that only this
//! process knows. Its WebSocket takes samples and answers with text. Neither the key nor a
//! sample is sent before the program is seen to be the one that listens on that port.

mod listener;

use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use futures::{SinkExt as _, StreamExt as _};
use serde::Deserialize;
use serde_json::json;
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;
use tokio_tungstenite::tungstenite::{Bytes, Error as SocketError, Message};

/// How often a program that is still loading its model is tried again.
const TRY_AGAIN: Duration = Duration::from_millis(50);

/// How long it may take to load its model.
const LOADING: Duration = Duration::from_secs(60);

/// Where the program takes its WebSocket.
pub(crate) const PATH: &str = "/v1/audio/transcriptions/realtime";

/// The variables of ours the program sees: what it needs to run, and nothing else that
/// could set it up in another way.
const KEPT: [&str; 4] = ["PATH", "HOME", "TMPDIR", "USER"];

/// What to run, and with which model.
#[derive(Clone, Debug)]
pub(crate) struct Recipe {
    pub(crate) program: PathBuf,
    pub(crate) model: PathBuf,
    /// What is spoken, for a model that takes it.
    pub(crate) language: Option<String>,
}

/// The program, running. Dropping it ends it.
#[derive(Debug)]
pub(crate) struct Recognizer {
    child: Child,
    speech: Speech,
}

/// Where the program listens, and how to be let in.
#[derive(Clone, Debug)]
pub(crate) struct Speech {
    port: u16,
    /// The process that was started, which has to be the one that listens there.
    program: u32,
    key: String,
    language: Option<String>,
}

/// What the program is given.
#[derive(Debug)]
pub(crate) enum Given {
    Samples(Vec<i16>),
    /// Nothing more was said.
    End,
}

/// What the program heard.
#[derive(Debug, PartialEq)]
pub(crate) enum Heard {
    /// The model is loaded, and takes samples.
    Ready,
    /// The words since the last settled ones, all of them.
    Partial {
        text: String,
        until_s: f64,
    },
    Settled {
        text: String,
        until_s: f64,
    },
}

impl Recognizer {
    pub(crate) fn start(recipe: &Recipe) -> Result<Self, String> {
        let port = free_port().map_err(|error| format!("no port is free: {error}"))?;
        let key = key()?;
        let mut command = Command::new(&recipe.program);
        command
            .args(["serve", "--host", "127.0.0.1", "--port"])
            .arg(port.to_string())
            .args(["--no-ui", "--endpointing", "--asr-model"])
            .arg(&recipe.model)
            .env_clear()
            .envs(KEPT.iter().filter_map(|name| {
                let value = std::env::var_os(name)?;
                Some((name, value))
            }))
            // Not an argument, which every user of the machine can read.
            .env("NEMO_SPEECH_HTTP_API_KEY", &key)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let child = command.spawn().map_err(|error| error.to_string())?;
        let started = child.id().ok_or_else(|| "it ended".to_owned())?;
        Ok(Self {
            child,
            speech: Speech {
                port,
                program: started,
                key,
                language: recipe.language.clone(),
            },
        })
    }

    pub(crate) fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub(crate) fn speech(&self) -> Speech {
        self.speech.clone()
    }
}

/// A port nobody listens on. Another program can take it before ours does, which is why
/// [`Speech`] looks at who listens there.
fn free_port() -> std::io::Result<u16> {
    Ok(std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port())
}

fn key() -> Result<String, String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|error| error.to_string())?;
    Ok(crate::download::hex(&bytes))
}

/// What the program sends. It sends more than this, which nothing here needs.
#[derive(Deserialize)]
struct Event {
    r#type: String,
    #[serde(default)]
    delta: String,
    #[serde(default)]
    transcript: String,
    #[serde(default)]
    audio_processed: f64,
    #[serde(default)]
    error: Option<Refusal>,
}

#[derive(Deserialize)]
struct Refusal {
    #[serde(default)]
    message: String,
}

impl Speech {
    #[cfg(test)]
    pub(crate) fn at(port: u16, program: u32, language: Option<String>) -> Self {
        Self {
            port,
            program,
            key: "a key".to_owned(),
            language,
        }
    }

    /// Give the program `samples` at `rate`, and pass on what it hears, until it has
    /// settled everything it was given.
    pub(crate) async fn listen(
        self,
        rate: u32,
        mut samples: UnboundedReceiver<Given>,
        heard: UnboundedSender<Heard>,
    ) -> Result<(), String> {
        let socket = tokio::time::timeout(LOADING, self.connect())
            .await
            .map_err(|_| "the model took too long to load".to_owned())??;
        let (mut to, mut from) = socket.split();
        let mut session = json!({ "sample_rate": rate, "automatic_punctuation": true });
        if let Some(language) = self.language {
            session["language"] = language.into();
        }
        let update = json!({ "type": "session.update", "session": session });
        to.send(Message::text(update.to_string()))
            .await
            .map_err(said)?;
        let _ = heard.send(Heard::Ready);
        let give = async {
            while let Some(given) = samples.recv().await {
                let (message, last) = match given {
                    Given::Samples(samples) => (
                        Message::Binary(
                            samples
                                .iter()
                                .flat_map(|sample| sample.to_le_bytes())
                                .collect::<Bytes>(),
                        ),
                        false,
                    ),
                    Given::End => (
                        Message::text(json!({ "type": "input_audio_buffer.commit" }).to_string()),
                        true,
                    ),
                };
                to.send(message).await.map_err(said)?;
                if last {
                    break;
                }
            }
            // The answer to the last of it ends the conversation, not this.
            std::future::pending::<Result<(), String>>().await
        };
        let take = async {
            let mut partial = String::new();
            while let Some(message) = from.next().await {
                let Message::Text(text) = message.map_err(said)? else {
                    continue;
                };
                let event: Event = serde_json::from_str(&text).map_err(|error| {
                    format!("the speech program said something unexpected: {error}")
                })?;
                let until_s = event.audio_processed;
                match event.r#type.as_str() {
                    "conversation.item.input_audio_transcription.delta" => {
                        partial.push_str(&event.delta);
                        let _ = heard.send(Heard::Partial {
                            text: words(&partial),
                            until_s,
                        });
                    }
                    "conversation.item.input_audio_transcription.completed" => {
                        partial.clear();
                        let _ = heard.send(Heard::Settled {
                            text: words(&event.transcript),
                            until_s,
                        });
                    }
                    "input_audio_buffer.committed" => return Ok(()),
                    "error" => {
                        return Err(event.error.map(|error| error.message).unwrap_or_default());
                    }
                    _ => {}
                }
            }
            Err("the speech program closed the connection".to_owned())
        };
        tokio::select! {
            ended = give => ended,
            ended = take => ended,
        }
    }

    /// Connect, waiting for a program that is still loading.
    async fn connect(&self) -> Result<tokio_tungstenite::WebSocketStream<TcpStream>, String> {
        loop {
            let stream = self.reach().await?;
            let mut request = format!("ws://127.0.0.1:{}{PATH}", self.port)
                .into_client_request()
                .map_err(said)?;
            let bearer = HeaderValue::from_str(&format!("Bearer {}", self.key))
                .map_err(|error| error.to_string())?;
            request.headers_mut().insert(AUTHORIZATION, bearer);
            match tokio_tungstenite::client_async(request, stream).await {
                Ok((socket, _)) => return Ok(socket),
                Err(SocketError::Io(_)) => tokio::time::sleep(TRY_AGAIN).await,
                Err(error) => return Err(said(error)),
            }
        }
    }

    /// A connection to the program, once something answers there.
    async fn reach(&self) -> Result<TcpStream, String> {
        loop {
            if self.dial().await.is_some() {
                // Looked at before and after connecting, so that the connection that is
                // used was made while the program listened.
                self.check().await?;
                if let Some(stream) = self.dial().await {
                    self.check().await?;
                    return Ok(stream);
                }
            }
            tokio::time::sleep(TRY_AGAIN).await;
        }
    }

    async fn dial(&self) -> Option<TcpStream> {
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port))
            .await
            .ok()?;
        // With nobody listening, a connection can be made to itself.
        let itself = stream.local_addr().ok()? == stream.peer_addr().ok()?;
        (!itself).then_some(stream)
    }

    async fn check(&self) -> Result<(), String> {
        match listener::listens(self.program, self.port).await {
            Ok(true) => Ok(()),
            Ok(false) => {
                Err("another program answers on its port, so nothing was sent there".to_owned())
            }
            Err(error) => Err(format!(
                "who listens on its port cannot be seen, so nothing was sent there: {error}"
            )),
        }
    }
}

#[expect(clippy::needless_pass_by_value, reason = "it is what `map_err` takes")]
fn said(error: SocketError) -> String {
    error.to_string()
}

/// `text` without the language tag that the multilingual model puts after a sentence, such
/// as `<en-US>`, and without the space around it.
fn words(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        let (before, tagged) = rest.split_at(at);
        kept.push_str(before);
        match tagged.find('>') {
            Some(end) if is_language(&tagged[1..end]) => {
                rest = &tagged[end + 1..];
                if kept.ends_with(' ') {
                    rest = rest.trim_start();
                }
            }
            _ => {
                kept.push('<');
                rest = &tagged[1..];
            }
        }
    }
    kept.push_str(rest);
    kept.trim().to_owned()
}

/// Whether `name` is written like `en-US`.
fn is_language(name: &str) -> bool {
    name.split_once('-').is_some_and(|(language, region)| {
        (2..=3).contains(&language.len())
            && language.bytes().all(|byte| byte.is_ascii_lowercase())
            && region.len() == 2
            && region.bytes().all(|byte| byte.is_ascii_uppercase())
    })
}

#[cfg(test)]
mod tests;
