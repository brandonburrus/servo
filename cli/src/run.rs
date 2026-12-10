//! `servo run`: one task, no frontend, exit codes as the spec defines them.

use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use servo_core::{
    BlobStore, Emitter, NewSession, OpenSession, Session, SessionSettings, SinkError, Turn,
};
use servo_plugin_api::Error;
use servo_protocol::{Message, TurnReason};
use tokio_util::sync::CancellationToken;

use crate::app;
use crate::args::{Fail, RunArgs, Task};
use crate::hint;
use crate::sessions;
use crate::sink::{Mode, StreamSink};

const SERVO_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Run one task and return the exit code it earned.
pub(crate) async fn run(args: RunArgs) -> Result<u8, Fail> {
    let RunArgs {
        task,
        events_jsonl,
        no_stream,
        quiet,
        model,
        resume,
    } = args;
    // The built-in provider sends `stream: false` today, so this flag cannot
    // change a request yet. It is accepted because the surface is fixed now and
    // the evals already pass it.
    let _ = no_stream;

    let task = read_task(task)?;
    let (store, cwd) = sessions::store()?;

    // The store comes first on a resume: the model the session was stored
    // against decides which endpoint this run prepares, and its log decides what
    // the session has already been told.
    let resumed = match &resume {
        Some(request) => Some(Arc::new(sessions::resume(&store, request, &cwd)?)),
        None => None,
    };
    let spec = match (model.as_deref(), resumed.as_ref()) {
        (Some(flag), _) => Some(flag.to_owned()),
        // No `-m`: the stored model answers, spelled the way config parses it,
        // so the resume reaches the endpoint that served the session.
        (None, Some(open)) => {
            let meta = open.meta();
            Some(format!("{}/{}", meta.provider, meta.model))
        }
        (None, None) => None,
    };
    let stored_cwd = resumed.as_ref().map(|open| open.meta().cwd);
    let prepared = app::prepare(
        spec.as_deref(),
        // The stored directory, so the project layers are the workspace's and not
        // wherever the resume was typed: B's config cannot change or block A.
        stored_cwd.as_deref().map(Path::new),
    )?;

    // A resumed session keeps the directory it was started in, so its prompt
    // describes that workspace and not wherever the resume was typed.
    let session_cwd = stored_cwd.unwrap_or_else(|| prepared.cwd.to_string_lossy().into_owned());
    let prompt = prepared.prompt_for(&session_cwd);
    if let Some(warning) = app::budget_warning(&prompt) {
        eprintln!("warning: {warning}");
    }

    let open = match resumed {
        Some(open) => open,
        None => Arc::new(
            store
                .create(NewSession {
                    cwd: session_cwd.clone(),
                    model: prepared.config.model.id.clone(),
                    provider: prepared.config.model.provider.clone(),
                    api: prepared.config.endpoint.api.clone(),
                    servo_version: SERVO_VERSION.to_owned(),
                })
                .map_err(sessions::fail)?,
        ),
    };

    // A torn final record is dropped rather than guessed at, but the run says so:
    // a session that quietly lost its last command is worse than a noisy one.
    if let Some(warning) = torn_log_warning(open.dropped_bytes()) {
        eprintln!("warning: {warning}");
    }

    // The executor exists before anything else that can fail. A command the
    // previous process left running is stopped here, so a prompt-storage or
    // credential failure cannot end the run and leave that command racing the
    // next session for the same files.
    let shell = prepared.shell(Path::new(&session_cwd), Some(&open))?;
    let left_behind = shell.reconcile();
    // A record that could not be reconciled names a command that may still be
    // running. The resume goes on, but the person is told rather than left with a
    // workspace something might still be writing to.
    for line in &left_behind.failed {
        eprintln!("warning: {line}");
    }
    let left_behind = left_behind.reaped;

    // The prompt is stored as well as hashed, so the one this session ran with
    // can be read back. A record pointing at a blob that was never written
    // cannot be rebuilt once the date or the directory changes, so this fails
    // before the first event is committed or any request is sent.
    store_prompt(&open, prompt.text())?;
    let provider = prepared.provider()?;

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
    let emitter = Emitter::new(open.sink(sink.clone()));
    let blobs: Arc<dyn BlobStore> = open.clone();
    let settings = SessionSettings {
        session_id: open.meta().id,
        cwd: session_cwd,
        model: prepared.config.model.id.clone(),
        provider: prepared.config.model.provider.clone(),
        api: prepared.config.endpoint.api.clone(),
        executor: prepared.config.sandbox.mode.clone(),
        servo_version: SERVO_VERSION.to_owned(),
        plugins: Vec::new(),
        params: serde_json::Map::new(),
        retry: servo_core::RetryPolicy::default(),
        blobs: Some(blobs),
    };
    let mut session = if resume.is_some() {
        Session::resume(
            settings,
            prompt,
            Arc::new(provider),
            shell,
            emitter,
            &open.log(),
            left_behind,
        )
    } else {
        Session::start(settings, prompt, Arc::new(provider), shell, emitter)
    };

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
            for line in failure_lines(sink.told(), session.log_failure().as_ref(), &error) {
                eprintln!("{line}");
            }
            Ok(1)
        }
    }
}

/// What to say when a turn failed.
///
/// A log failure outranks the model's, and is said even when the frontend already
/// rendered the model error: a reply that was not recorded is the thing the
/// person can still act on, and silence about it makes the session look saved.
fn failure_lines(told: bool, log_failure: Option<&SinkError>, error: &Error) -> Vec<String> {
    if let Some(failure) = log_failure {
        return vec![
            format!("error: the session log could not be written: {failure}"),
            "  hint: check that the session directory is writable, then run it again".to_owned(),
        ];
    }
    if told {
        return Vec::new();
    }
    vec![
        format!("error: {error}"),
        "  hint: run it again with `--events jsonl` to see the log".to_owned(),
    ]
}

/// Store the prompt this run will send, or refuse to run.
///
/// The log records the prompt's hash, so a prompt that is not stored leaves a
/// record that cannot be resolved or reproduced later. Failing here leaves the
/// session with no committed event, which is a session that never started.
fn store_prompt(open: &OpenSession, prompt: &str) -> Result<(), Fail> {
    open.write_blob(prompt.as_bytes())
        .map(|_| ())
        .map_err(|error| {
            Fail::new(
                format!("the system prompt could not be stored: {error}"),
                format!(
                    "check that {} is writable, then run it again",
                    open.dir().display()
                ),
            )
        })
}

/// What to say about a log whose last record did not parse.
///
/// A torn final record is dropped rather than guessed at, but the run says so: a
/// session that quietly lost its last command is worse than a noisy one.
fn torn_log_warning(dropped: u64) -> Option<String> {
    (dropped > 0)
        .then(|| format!("{dropped} bytes at the end of the log were incomplete and were dropped"))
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

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io;

    use servo_core::{BLOBS_DIR, NewSession, SessionStore, SinkError};
    use servo_plugin_api::Error;

    use super::{failure_lines, store_prompt, torn_log_warning};

    /// The sink already showed the model error; the storage failure still has to
    /// be named, because it is the one that changes what the log holds.
    #[test]
    fn a_latched_log_failure_is_reported_distinctly_from_a_model_error() {
        let failure = SinkError::new(io::ErrorKind::StorageFull, "no space left on device");
        let error = Error::Other("the model failed".to_owned());

        let lines = failure_lines(true, Some(&failure), &error);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[0].contains("the session log could not be written"),
            "{lines:?}"
        );
        assert!(lines[0].contains("no space left on device"), "{lines:?}");
        assert!(!lines[0].contains("the model failed"), "{lines:?}");

        // Without a log failure, a model error the sink already rendered is not
        // repeated, and one it did not render still is.
        assert!(failure_lines(true, None, &error).is_empty());
        let lines = failure_lines(false, None, &error);
        assert!(lines[0].contains("the model failed"), "{lines:?}");
    }

    #[test]
    fn a_whole_log_says_nothing() {
        assert_eq!(torn_log_warning(0), None);
    }

    #[test]
    fn a_torn_tail_is_reported_with_what_it_cost() {
        let warning = torn_log_warning(17).expect("a warning");
        assert!(warning.starts_with("17 bytes"), "{warning}");
        assert!(warning.contains("dropped"), "{warning}");
    }

    /// A session whose blob directory a regular file occupies, so no prompt can
    /// be stored in it.
    fn open_with_a_blocked_blob_dir() -> (tempfile::TempDir, servo_core::OpenSession) {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        let open = store
            .create(NewSession {
                cwd: dir.path().to_string_lossy().into_owned(),
                model: "gpt-5".to_owned(),
                provider: "openai".to_owned(),
                api: "chat-completions".to_owned(),
                servo_version: "0.1.0".to_owned(),
            })
            .expect("a session");
        let blobs = open.dir().join(BLOBS_DIR);
        if blobs.is_dir() {
            fs::remove_dir_all(&blobs).expect("remove the blob directory");
        }
        fs::write(&blobs, b"not a directory").expect("block the blob path");
        (dir, open)
    }

    #[test]
    fn a_prompt_that_cannot_be_stored_fails_the_run() {
        let (_dir, open) = open_with_a_blocked_blob_dir();
        let error =
            store_prompt(&open, "the system prompt").expect_err("the blob cannot be written");
        assert!(
            error
                .to_string()
                .contains("system prompt could not be stored"),
            "{error}"
        );
    }

    #[test]
    fn a_stored_prompt_reads_back() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path());
        let open = store
            .create(NewSession {
                cwd: dir.path().to_string_lossy().into_owned(),
                model: "gpt-5".to_owned(),
                provider: "openai".to_owned(),
                api: "chat-completions".to_owned(),
                servo_version: "0.1.0".to_owned(),
            })
            .expect("a session");
        store_prompt(&open, "the system prompt").expect("stored");
        let stored = fs::read_dir(open.dir().join(BLOBS_DIR))
            .expect("the blob directory")
            .next()
            .expect("one blob")
            .expect("a blob entry");
        assert_eq!(
            fs::read(stored.path()).expect("the blob"),
            b"the system prompt"
        );
    }
}
