//! The messages between Servo and the program.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::Deserialize;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::io::{
    AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _,
};
use tokio::io::{BufReader, DuplexStream};
use tokio::sync::{mpsc, oneshot};

use super::adds::Plugin;
use super::session::Session;
use crate::protocol::connection::{CancelCommand, RunCommand, RunHook};
use crate::protocol::plugins::{
    ActOnCanvas, Ask, AskProvider, CANCEL, CloseSandbox, ConnectProvider, HAPPENED, Happened,
    ListProviderModels, OpenSandbox, RunSlashCommand, StartCanvas, StopCanvas, StopInSandbox,
};
use crate::{CancellationToken, Error, Result, RpcError};

/// How much a pipe takes before whoever writes to it waits.
const HELD: usize = 64 * 1024;

pub(super) type FromServo = DuplexStream;

/// A message of Servo's.
#[derive(Debug, Deserialize)]
pub(super) struct Heard {
    #[serde(default)]
    id: Value,
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    params: Value,
    #[serde(default)]
    result: Value,
    #[serde(default)]
    error: Option<RpcError>,
}

#[derive(Debug)]
pub(super) struct Connection {
    out: mpsc::UnboundedSender<String>,
    /// Those that wait for an answer. `None` once nothing more comes.
    waiting: Mutex<Option<HashMap<u64, oneshot::Sender<Result<Value>>>>>,
    last: AtomicU64,
}

pub(super) fn locked<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `input` and `output` for a runtime, with a thread for each, which needs nothing of it.
pub(super) fn pipes(mut input: File, mut output: File) -> io::Result<(DuplexStream, DuplexStream)> {
    let runtime = tokio::runtime::Handle::current();
    let (mut to_program, from_servo) = tokio::io::duplex(HELD);
    let (to_servo, mut from_program) = tokio::io::duplex(HELD);
    let held = runtime.clone();
    std::thread::Builder::new().spawn(move || {
        let mut part = vec![0; HELD];
        while let Ok(read @ 1..) = input.read(&mut part) {
            if held.block_on(to_program.write_all(&part[..read])).is_err() {
                break;
            }
        }
    })?;
    std::thread::Builder::new().spawn(move || {
        let mut part = vec![0; HELD];
        while let Ok(read @ 1..) = runtime.block_on(from_program.read(&mut part)) {
            if output.write_all(&part[..read]).is_err() {
                break;
            }
        }
    })?;
    Ok((from_servo, to_servo))
}

impl Connection {
    /// What Servo asks comes out of the second, which ends with the connection.
    pub(super) fn start(
        input: impl AsyncRead + Send + Unpin + 'static,
        mut output: impl AsyncWrite + Send + Unpin + 'static,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<Heard>) {
        let (out, mut lines) = mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            while let Some(line) = lines.recv().await {
                if output.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        let connection = Arc::new(Self {
            out,
            waiting: Mutex::new(Some(HashMap::new())),
            last: AtomicU64::new(0),
        });
        let (tell, heard) = mpsc::unbounded_channel();
        let held = Arc::clone(&connection);
        tokio::spawn(async move {
            let mut input = BufReader::new(input);
            let mut line = Vec::new();
            while let Ok(1..) = input.read_until(b'\n', &mut line).await {
                // What is no message cannot be answered either.
                if let Ok(said) = serde_json::from_slice::<Heard>(&line) {
                    held.take(said, &tell);
                }
                line.clear();
            }
            // Whoever waits for an answer gets none.
            locked(&held.waiting).take();
        });
        (connection, heard)
    }

    fn take(&self, said: Heard, tell: &mpsc::UnboundedSender<Heard>) {
        if said.method.is_some() {
            let _ = tell.send(said);
            return;
        }
        let number = said.id.as_u64().unwrap_or_default();
        let mut waiting = locked(&self.waiting);
        let waits = waiting.as_mut().and_then(|it| it.remove(&number));
        drop(waiting);
        if let Some(waits) = waits {
            let _ = waits.send(match said.error {
                Some(error) => Err(Error::Other(error.message)),
                None => Ok(said.result),
            });
        }
    }

    fn say(&self, message: &Value) {
        let _ = self.out.send(format!("{message}\n"));
    }

    /// Say something that Servo does not answer.
    pub(super) fn tell(&self, method: &str, params: &Value) {
        self.say(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    pub(super) async fn ask<A: Ask>(&self, asked: A) -> Result<A::Reply> {
        let number = self.last.fetch_add(1, Ordering::Relaxed) + 1;
        let (answer, answered) = oneshot::channel();
        let over = || Error::NotAvailable("the session is over".to_owned());
        let params = serde_json::to_value(asked).map_err(|it| Error::Invalid(it.to_string()))?;
        match locked(&self.waiting).as_mut() {
            Some(waiting) => waiting.insert(number, answer),
            None => return Err(over()),
        };
        self.say(&json!({
            "jsonrpc": "2.0", "id": number, "method": A::METHOD, "params": params,
        }));
        let result = answered.await.map_err(|_| over())??;
        serde_json::from_value(result).map_err(|error| Error::Decode(error.to_string()))
    }

    fn answer(&self, id: &Value, answer: std::result::Result<Value, String>) {
        let mut message = json!({ "jsonrpc": "2.0", "id": id });
        match answer {
            Ok(result) => message["result"] = result,
            Err(why) => message["error"] = json!({ "code": -32000, "message": why }),
        }
        self.say(&message);
    }
}

type Work = Pin<Box<dyn Future<Output = std::result::Result<Value, String>> + Send>>;

/// Answer what Servo asks until it is done with this program.
pub(super) async fn serve(
    mut heard: mpsc::UnboundedReceiver<Heard>,
    session: Session,
    plugin: Plugin,
) {
    let plugin = Arc::new(plugin);
    let running: Arc<Mutex<HashMap<u64, CancellationToken>>> = Arc::default();
    let all = CancellationToken::new();
    while let Some(said) = heard.recv().await {
        let Some(method) = said.method else { continue };
        if method == HAPPENED {
            if let Ok(happened) = serde_json::from_value::<Happened>(said.params) {
                session.happened(&happened);
            }
            continue;
        }
        if method == CANCEL {
            if let Ok(CancelCommand { call, .. }) = serde_json::from_value(said.params)
                && let Some(stop) = locked(&running).get(&call)
            {
                stop.cancel();
            }
            continue;
        }
        // Slash commands have numbers of their own, and are not canceled.
        let call = match &*method {
            RunSlashCommand::METHOD => None,
            _ => said.params["call"].as_u64(),
        };
        let stop = all.child_token();
        if let Some(call) = call {
            locked(&running).insert(call, stop.clone());
        }
        let work = work(&method, said.params, &session, &plugin);
        let (session, running) = (session.clone(), Arc::clone(&running));
        tokio::spawn(async move {
            // A task of its own, so that a panic ends only this.
            let mut doing = tokio::spawn(work);
            let answer = tokio::select! {
                done = &mut doing => done.unwrap_or_else(|_| Err("the plugin failed".to_owned())),
                () = stop.cancelled() => {
                    doing.abort();
                    Err("it was stopped".to_owned())
                }
            };
            if let Some(call) = call {
                locked(&running).remove(&call);
            }
            match answer {
                // Servo does not wait for what has no id.
                Err(why) if said.id.is_null() => {
                    let _ = session.log(format!("{method}: {why}")).await;
                }
                _ if said.id.is_null() => {}
                answer => session.connection().answer(&said.id, answer),
            }
        });
    }
    all.cancel();
    plugin.inside.close_all().await;
    session.over();
}

/// What answers the request `method`.
fn work(method: &str, params: Value, session: &Session, plugin: &Arc<Plugin>) -> Work {
    let (session, plugin) = (session.clone(), Arc::clone(plugin));
    match method {
        RunCommand::METHOD => read(
            params,
            |it| async move { plugin.run_tool(it, session).await },
        ),
        RunHook::METHOD => read(
            params,
            |it| async move { plugin.run_hook(it, session).await },
        ),
        RunSlashCommand::METHOD => {
            read(
                params,
                |it| async move { plugin.run_command(it, session).await },
            )
        }
        StartCanvas::METHOD => read(
            params,
            |it| async move { plugin.open_canvas(it, session).await },
        ),
        ActOnCanvas::METHOD => read(params, |it| async move {
            plugin.act_on_canvas(it, session).await
        }),
        StopCanvas::METHOD => read(params, |it| async move {
            plugin.close_canvas(it, session).await
        }),
        AskProvider::METHOD => read(params, |it: AskProvider| async move {
            plugin.provider(&it.api)?.run_ask(it, session).await
        }),
        ConnectProvider::METHOD => read(params, |it: ConnectProvider| async move {
            plugin.provider(&it.api)?.run_connect(it).await
        }),
        ListProviderModels::METHOD => read(params, |it: ListProviderModels| async move {
            plugin.provider(&it.api)?.run_models(it).await
        }),
        OpenSandbox::METHOD => read(params, |it: OpenSandbox| async move {
            let opening = plugin.sandbox(&it.mode)?.start(it.at);
            plugin.inside.open(it.sandbox, opening).await
        }),
        StopInSandbox::METHOD => read(params, |it| async move { plugin.inside.stop(it).await }),
        CloseSandbox::METHOD => read(params, |it: CloseSandbox| async move {
            plugin.inside.close(it.sandbox).await
        }),
        other => {
            let why = format!("the plugin has no {other}");
            Box::pin(async move { Err(why) })
        }
    }
}

fn read<A, Fut, T>(params: Value, run: impl FnOnce(A) -> Fut) -> Work
where
    A: Ask,
    Fut: Future<Output = std::result::Result<T, String>> + Send + 'static,
    T: Serialize + 'static,
{
    match serde_json::from_value(params) {
        Ok(asked) => {
            let running = run(asked);
            Box::pin(async move {
                serde_json::to_value(running.await?).map_err(|error| error.to_string())
            })
        }
        Err(error) => Box::pin(async move { Err(error.to_string()) }),
    }
}
