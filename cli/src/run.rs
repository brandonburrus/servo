//! `servo run`: one task, no frontend, exit codes as the spec defines them.

use std::io::Read;
use std::sync::Arc;

use servo_core::{Emitter, Session, SessionSettings, Turn};
use servo_protocol::{Message, TurnReason};
use tokio_util::sync::CancellationToken;

use crate::app;
use crate::args::{Fail, RunArgs, Task};
use crate::hint;
use crate::id::session_id;
use crate::sink::{Mode, StreamSink};

/// Run one task and return the exit code it earned.
pub(crate) async fn run(args: RunArgs) -> Result<u8, Fail> {
    let RunArgs {
        task,
        events_jsonl,
        no_stream,
        quiet,
        model,
        // Answered in `main`: a resume needs the session store, which is not
        // in this build yet.
        resume: _,
    } = args;
    // The built-in provider sends `stream: false` today, so this flag cannot
    // change a request yet. It is accepted because the surface is fixed now and
    // the evals already pass it.
    let _ = no_stream;

    let task = read_task(task)?;
    let prepared = app::prepare(model.as_deref())?;
    if let Some(warning) = app::budget_warning(&prepared.prompt) {
        eprintln!("warning: {warning}");
    }
    let provider = prepared.provider()?;
    let shell = prepared.shell()?;

    let mode = if events_jsonl {
        Mode::Jsonl
    } else {
        Mode::Human { quiet }
    };
    let context = hint::Context {
        provider: prepared.config.model.provider.clone(),
        api: prepared.config.endpoint.api.clone(),
        base_url: prepared.config.endpoint.base_url.clone(),
        api_key_env: prepared.config.endpoint.api_key_env.clone(),
    };
    let sink = Arc::new(StreamSink::new(mode, context));
    let emitter = Emitter::new(sink.clone());
    let settings = SessionSettings {
        session_id: session_id().into(),
        cwd: prepared.cwd.to_string_lossy().into_owned(),
        model: prepared.config.model.id.clone(),
        provider: prepared.config.model.provider.clone(),
        api: prepared.config.endpoint.api.clone(),
        executor: prepared.config.sandbox.mode.clone(),
        servo_version: env!("CARGO_PKG_VERSION").to_owned(),
        plugins: Vec::new(),
        params: serde_json::Map::new(),
        retry: servo_core::RetryPolicy::default(),
    };
    let mut session = Session::start(
        settings,
        prepared.prompt,
        Arc::new(provider),
        shell,
        emitter,
    );

    let cancel = CancellationToken::new();
    watch_interrupt(cancel.clone());

    match session.send(&task, &cancel).await {
        Ok(turn) => {
            if !events_jsonl {
                print_answer(&session);
            }
            Ok(exit_code(turn))
        }
        Err(error) => {
            // A model failure is already on stderr as the `model.error` event;
            // anything else has not been said yet.
            if !sink.told() {
                eprintln!("error: {error}");
                eprintln!("  hint: run it again with `--events jsonl` to see the log");
            }
            Ok(1)
        }
    }
}

/// The task text, from the arguments or from stdin.
fn read_task(task: Task) -> Result<String, Fail> {
    let text = match task {
        Task::Missing => {
            return Err(Fail::new(
                "`run` needs a task",
                "pass the task, or `-` to read it from stdin",
            ));
        }
        Task::Text(text) => text,
        Task::Stdin => {
            let mut text = String::new();
            std::io::stdin()
                .read_to_string(&mut text)
                .map_err(|error| {
                    Fail::new(
                        format!("stdin could not be read: {error}"),
                        "pass the task as an argument instead",
                    )
                })?;
            text
        }
    };
    if text.trim().is_empty() {
        return Err(Fail::new(
            "the task is empty",
            "pass a task, or `-` to read it from stdin",
        ));
    }
    Ok(text)
}

/// The final assistant text, on stdout, where a script can read it.
fn print_answer(session: &Session) {
    let messages = session.messages();
    let Some(answer) = messages.iter().rev().find_map(|message| match message {
        Message::Assistant { content, .. } => Some(content.clone()),
        _ => None,
    }) else {
        return;
    };
    if !answer.is_empty() {
        println!("{answer}");
    }
}

fn exit_code(turn: Turn) -> u8 {
    match turn.reason {
        TurnReason::Completed => 0,
        TurnReason::Interrupted => 3,
        TurnReason::Error => 1,
        // A plugin stopping a turn on purpose is not a failure. Nothing can do
        // that yet: the hook seam is not built.
        TurnReason::Stopped => 0,
    }
}

/// Turn the first Ctrl-C into a cancel and the second into a hard exit.
///
/// The loop unwinds on the token, which is what gives the tool's process group
/// its chance to be signalled; a person pressing Ctrl-C twice does not want to
/// wait for that.
fn watch_interrupt(cancel: CancellationToken) {
    tokio::spawn(async move {
        let mut seen = false;
        #[cfg(unix)]
        let mut signals = {
            use tokio::signal::unix::{SignalKind, signal};
            match signal(SignalKind::interrupt()) {
                Ok(signals) => signals,
                Err(_) => return,
            }
        };
        loop {
            #[cfg(unix)]
            let arrived = signals.recv().await.is_some();
            #[cfg(not(unix))]
            let arrived = tokio::signal::ctrl_c().await.is_ok();
            if !arrived {
                return;
            }
            if seen {
                std::process::exit(3);
            }
            seen = true;
            cancel.cancel();
        }
    });
}
