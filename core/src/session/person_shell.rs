//! A command a person asked the session to run, outside any turn.
//!
//! The model did not call it, so it is not a tool call: it has no assistant message
//! to pair with, no `ToolBefore` or `ToolAfter` hook sees it, and what it prints is
//! committed as `shell.finished`, which folds to a message the person says to the
//! model. It runs through the same shell manager a `bash` call does, so the
//! executor's sandbox, the environment rules, the timeout, the saved output and the
//! escalation on a refusal are all the ones a model's command gets.

use std::sync::Arc;

use servo_agent_sdk::{CallId, EventPayload, Message, MsgId, Result};
use tokio_util::sync::CancellationToken;

use super::{RedactingTap, Session, hook_output, store_error};
use crate::dispatch::CallScope;
use crate::fold::shell_message_text;
use crate::shell::ShellCall;

impl Session {
    /// Run `command` for the person to its end, and commit what it did.
    ///
    /// `started` is called once `shell.started` is in the log and before the
    /// command runs, which is what a caller that was asked to start one waits for.
    /// It is not called when the log cannot take the start, and then nothing runs.
    /// The `Err` is only ever the log failing: a command that cannot be run, fails,
    /// times out, or is interrupted is a result like any other.
    ///
    /// The person's own text is what runs; only the copy that is recorded, shown,
    /// and read by the model goes through host redaction, as it does for a model's
    /// command, so a command that needs a credential can still use it.
    pub(crate) async fn run_shell(
        &mut self,
        shell_id: &CallId,
        command: &str,
        cancel: &CancellationToken,
        started: impl FnOnce(),
    ) -> Result<()> {
        // The session is a session because something was done in it, so its first
        // record goes in ahead of this one and its start hooks have run: the pair
        // with `session.end` would otherwise be skipped for a session whose first
        // act was a command.
        self.ensure_created();
        self.announce_start().await;
        // A plugin command this one invokes reads the context from here.
        self.sync_context();

        let mut recorded = command.to_owned();
        if let Some(pass) = self.redaction.pass() {
            pass.text(&mut recorded);
        }
        self.emitter.commit(EventPayload::ShellStarted {
            shell_id: shell_id.clone(),
            command: recorded.clone(),
            timeout_s: self.shell.applied_timeout_s(None),
        });
        // No command runs without its start in the log.
        if let Some(error) = self.emitter.failure() {
            return Err(store_error(error));
        }
        started();

        // A plugin command invoked from inside this one is recorded against it.
        let _scope = self
            .settings
            .dispatcher
            .as_ref()
            .map(|dispatcher| CallScope::new(Arc::clone(dispatcher), shell_id, cancel));

        let pass = self.redaction.pass();
        let tap = RedactingTap::shell(&self.emitter, shell_id.clone(), pass.clone());
        let call = ShellCall {
            call_id: shell_id.as_str(),
            command,
            dir: None,
            timeout_s: None,
            grant: None,
        };
        let mut outcome = self
            .shell
            .run_with_redaction(call, cancel, Some(&tap), pass.as_ref())
            .await;
        let mut note = None;
        if let Ok(refused) = &outcome
            && !refused.denials.is_empty()
            && !cancel.is_cancelled()
        {
            let refused = refused.clone();
            let escalated = self.escalate(shell_id, call, refused, cancel, &tap).await;
            outcome = escalated.outcome;
            note = Some(escalated.note);
        }
        tap.finish();

        let finished = match outcome {
            Ok(outcome) => {
                let mut output = hook_output(shell_id, &outcome);
                self.keep_output(&mut output, note.as_deref());
                Finished {
                    exit_code: output.exit_code,
                    signal: output.signal,
                    timed_out: output.timed_out,
                    interrupted: output.interrupted,
                    duration_ms: output.duration_ms,
                    output_bytes: output.output_bytes,
                    output_lines: output.output_lines,
                    binary: output.binary,
                    output_path: output
                        .output_path
                        .as_ref()
                        .map(|path| path.display().to_string()),
                    output_inline: output.text,
                }
            }
            Err(error) => {
                let mut note = error.to_string();
                if let Some(pass) = self.redaction.pass() {
                    pass.text(&mut note);
                }
                Finished {
                    exit_code: None,
                    signal: None,
                    timed_out: false,
                    interrupted: false,
                    duration_ms: 0,
                    output_bytes: note.len() as u64,
                    output_lines: 1,
                    binary: false,
                    output_path: None,
                    output_inline: note,
                }
            }
        };

        // The same text the fold of the record builds, from the same fields, so a
        // resume reads what the live request carried.
        let msg_id = MsgId::from(self.mint("msg"));
        let text = shell_message_text(
            &recorded,
            finished.exit_code,
            finished.signal,
            finished.timed_out,
            finished.interrupted,
            finished.duration_ms,
            &finished.output_inline,
        );
        self.emitter.commit(EventPayload::ShellFinished {
            shell_id: shell_id.clone(),
            msg_id: msg_id.clone(),
            command: recorded,
            exit_code: finished.exit_code,
            signal: finished.signal,
            timed_out: finished.timed_out,
            interrupted: finished.interrupted,
            duration_ms: finished.duration_ms,
            output_inline: finished.output_inline,
            output_path: finished.output_path,
            output_bytes: finished.output_bytes,
            output_lines: finished.output_lines,
            binary: finished.binary,
        });
        self.logged.push(msg_id.clone());
        self.transcript.push((msg_id, Message::user(text)));
        // An edit can name the message from here, and a command reads it.
        self.sync_context();
        match self.emitter.failure() {
            Some(error) => Err(store_error(error)),
            None => Ok(()),
        }
    }
}

/// What a command ended with, as `shell.finished` records it.
struct Finished {
    exit_code: Option<i32>,
    signal: Option<i32>,
    timed_out: bool,
    interrupted: bool,
    duration_ms: u64,
    output_inline: String,
    output_path: Option<String>,
    output_bytes: u64,
    output_lines: u64,
    binary: bool,
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use async_trait::async_trait;
    use futures::stream::BoxStream;
    use servo_agent_sdk::{
        CallId, Event, EventPayload, FinishReason, Message, ModelDelta, ModelRequest, PromptEnv,
        Provider, Redaction, Redactor, SpawnSpec, WireRequest,
    };
    use tokio_util::sync::CancellationToken;

    use crate::plugins::RedactionBoundary;
    use crate::{
        Emitter, EventSink, LocalExecutor, RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT, Session,
        SessionSettings, Shell, ShellSettings,
    };

    /// Never asked: a person's command is not a turn.
    struct NoModel;

    #[async_trait]
    impl Provider for NoModel {
        fn id(&self) -> &str {
            "chat_completions"
        }

        fn encode(&self, _: &ModelRequest) -> servo_agent_sdk::Result<WireRequest> {
            Ok(WireRequest {
                body: b"{}".to_vec(),
            })
        }

        fn encoder_version(&self) -> u32 {
            0
        }

        async fn send(
            &self,
            _: WireRequest,
            _: CancellationToken,
        ) -> servo_agent_sdk::Result<BoxStream<'static, servo_agent_sdk::Result<ModelDelta>>>
        {
            Ok(Box::pin(futures::stream::iter(vec![Ok(
                ModelDelta::Finish {
                    finish_reason: FinishReason::new(FinishReason::STOP),
                    usage: servo_agent_sdk::Usage::default(),
                },
            )])))
        }
    }

    #[derive(Default, Clone)]
    struct Keeps(Arc<Mutex<Vec<Event>>>);

    impl EventSink for Keeps {
        fn write(&self, event: Event) -> std::io::Result<()> {
            self.0.lock().expect("events").push(event);
            Ok(())
        }
    }

    impl Keeps {
        fn events(&self) -> Vec<Event> {
            self.0.lock().expect("events").clone()
        }

        fn payloads(&self) -> Vec<EventPayload> {
            self.events()
                .into_iter()
                .map(|event| event.payload)
                .collect()
        }

        /// The types of everything the sink was handed, transient events too.
        fn types(&self) -> Vec<String> {
            self.payloads()
                .iter()
                .map(|payload| {
                    serde_json::to_value(payload).expect("serializable")["type"]
                        .as_str()
                        .expect("a type")
                        .to_owned()
                })
                .collect()
        }

        fn finished(&self) -> EventPayload {
            self.payloads()
                .into_iter()
                .find(|payload| matches!(payload, EventPayload::ShellFinished { .. }))
                .expect("the command finished")
        }

        fn live(&self) -> String {
            self.payloads()
                .into_iter()
                .filter_map(|payload| match payload {
                    EventPayload::ShellOutput { data, .. } => Some(data),
                    _ => None,
                })
                .collect()
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "servo-person-shell-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("a scratch directory");
        path
    }

    fn session_with(shell: ShellSettings, keeps: &Keeps) -> Session {
        let cwd = shell.workspace_root.clone();
        let settings = SessionSettings {
            session_id: "sess_1".into(),
            parent_id: None,
            depth: 0,
            cwd: cwd.display().to_string(),
            model: "test".to_owned(),
            provider: "test".to_owned(),
            api: "chat_completions".to_owned(),
            executor: "none".to_owned(),
            servo_version: "0.0.0".to_owned(),
            plugins: Vec::new(),
            params: serde_json::Map::new(),
            retry: RetryPolicy::immediate(),
            blobs: None,
            providers: None,
            dispatcher: None,
            hooks: Vec::new(),
            hook_timeouts: std::collections::BTreeMap::new(),
            session_dir: None,
            reasoning: crate::config::ReasoningProfile::default(),
            reasoning_effort: None,
        };
        Session::start(
            settings,
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            Arc::new(NoModel),
            Shell::with_env(Arc::new(LocalExecutor::new()), shell, Vec::new()),
            Emitter::new(Arc::new(keeps.clone())),
        )
    }

    fn session(cwd: &Path, keeps: &Keeps) -> Session {
        session_with(ShellSettings::new(cwd), keeps)
    }

    /// Run `command` for the person to the end, and say how many times the caller
    /// was told it had started.
    async fn run(session: &mut Session, id: &str, command: &str) -> usize {
        run_until(session, id, command, &CancellationToken::new()).await
    }

    async fn run_until(
        session: &mut Session,
        id: &str,
        command: &str,
        cancel: &CancellationToken,
    ) -> usize {
        let told = std::sync::atomic::AtomicUsize::new(0);
        session
            .run_shell(&CallId::from(id), command, cancel, || {
                told.fetch_add(1, Ordering::SeqCst);
            })
            .await
            .expect("the command is recorded");
        told.load(Ordering::SeqCst)
    }

    #[tokio::test]
    async fn a_persons_command_is_recorded_streamed_and_read_by_the_model() {
        let (cwd, keeps) = (scratch("golden"), Keeps::default());
        let mut session = session(&cwd, &keeps);

        let told = run(&mut session, "shell_7", "printf 'hi\\n'").await;

        assert_eq!(told, 1, "the caller hears it started exactly once");
        let types = keeps.types();
        assert_eq!(
            types.first().map(String::as_str),
            Some("session.created"),
            "a session's first record names it, even when a command is its first act: {types:?}"
        );
        let started = types.iter().position(|kind| kind == "shell.started");
        let output = types.iter().position(|kind| kind == "shell.output");
        let finished = types.iter().position(|kind| kind == "shell.finished");
        assert!(
            started < output && output < finished && finished.is_some(),
            "{types:?}"
        );
        assert_eq!(
            keeps.live(),
            "hi\n",
            "the output was streamed as it arrived"
        );
        assert!(
            keeps
                .events()
                .iter()
                .filter(|event| matches!(event.payload, EventPayload::ShellOutput { .. }))
                .all(|event| !event.is_committed()),
            "live output is never in the log"
        );

        let EventPayload::ShellFinished {
            shell_id,
            msg_id,
            command,
            exit_code,
            signal,
            timed_out,
            interrupted,
            output_inline,
            output_bytes,
            output_lines,
            ..
        } = keeps.finished()
        else {
            unreachable!()
        };
        assert_eq!(shell_id.as_str(), "shell_7");
        assert_eq!(command, "printf 'hi\\n'");
        assert_eq!(
            (exit_code, signal, timed_out, interrupted),
            (Some(0), None, false, false)
        );
        assert_eq!(output_inline, "hi\n");
        assert_eq!((output_bytes, output_lines), (3, 1));
        assert!(
            keeps
                .events()
                .iter()
                .filter(|event| matches!(
                    event.payload,
                    EventPayload::ShellStarted { .. } | EventPayload::ShellFinished { .. }
                ))
                .all(Event::is_committed)
        );

        let messages = session.messages();
        let [Message::User { .. }] = messages.as_slice() else {
            panic!("one message: {messages:?}");
        };
        assert_eq!(
            messages[0].text(),
            crate::fold::shell_message_text(
                "printf 'hi\\n'",
                Some(0),
                None,
                false,
                false,
                duration_of(&keeps.finished()),
                "hi\n"
            ),
            "the live message is the one a fold of the record builds"
        );
        assert!(!msg_id.as_str().is_empty());
        let folded = crate::fold::fold(keeps.events().into_iter().filter(Event::is_committed));
        assert_eq!(folded.messages, messages, "a resume reads what was live");
        assert_eq!(folded.ids, [Some(msg_id)]);
    }

    fn duration_of(payload: &EventPayload) -> u64 {
        match payload {
            EventPayload::ShellFinished { duration_ms, .. } => *duration_ms,
            other => panic!("not a result: {other:?}"),
        }
    }

    /// The command runs the way a `bash` call does, marker included: its output
    /// reaches the model, so the rule that keeps an agent out of a person's
    /// surfaces applies to it too.
    #[tokio::test]
    async fn the_command_runs_with_the_bash_tools_environment() {
        let (cwd, keeps) = (scratch("env"), Keeps::default());
        let mut session = session(&cwd, &keeps);

        run(
            &mut session,
            "shell_1",
            "printf '%s|%s|' \"$SERVO_BASH\" \"$TERM\"; cat; pwd",
        )
        .await;

        let EventPayload::ShellFinished {
            output_inline,
            exit_code,
            ..
        } = keeps.finished()
        else {
            unreachable!()
        };
        let here = cwd.canonicalize().expect("the scratch directory");
        assert_eq!(
            output_inline,
            format!("1|dumb|{}\n", here.display()),
            "the marker, a dumb terminal, an empty stdin that ends at once, and the workspace"
        );
        assert_eq!(exit_code, Some(0));
    }

    #[tokio::test]
    async fn a_failing_command_records_its_exit_code_and_the_model_reads_it() {
        let (cwd, keeps) = (scratch("nonzero"), Keeps::default());
        let mut session = session(&cwd, &keeps);

        run(&mut session, "shell_1", "echo broke >&2; exit 3").await;

        let EventPayload::ShellFinished {
            exit_code,
            output_inline,
            interrupted,
            ..
        } = keeps.finished()
        else {
            unreachable!()
        };
        assert_eq!((exit_code, interrupted), (Some(3), false));
        assert_eq!(output_inline, "broke\n");
        let read = session.messages()[0].text();
        assert!(
            read.starts_with("<shell command=\"echo broke &gt;&amp;2; exit 3\">\nexit=3 ")
                && read.ends_with("s\nbroke\n</shell>"),
            "{read}"
        );
    }

    /// The bash tool's default budget applies, and a command that outlives it is
    /// stopped and says so.
    #[tokio::test]
    async fn a_command_that_outlives_the_timeout_is_stopped_and_says_so() {
        let (cwd, keeps) = (scratch("timeout"), Keeps::default());
        let mut settings = ShellSettings::new(&cwd);
        settings.default_timeout_s = 1;
        settings.grace = Duration::from_millis(100);
        let mut session = session_with(settings, &keeps);

        run(&mut session, "shell_1", "sleep 30").await;

        let started = keeps
            .payloads()
            .into_iter()
            .find_map(|payload| match payload {
                EventPayload::ShellStarted { timeout_s, .. } => Some(timeout_s),
                _ => None,
            });
        assert_eq!(started, Some(1), "the budget in force is the one recorded");
        let EventPayload::ShellFinished {
            timed_out,
            interrupted,
            duration_ms,
            ..
        } = keeps.finished()
        else {
            unreachable!()
        };
        assert!(timed_out && !interrupted);
        assert!(duration_ms < 10_000, "{duration_ms}");
        assert!(session.messages()[0].text().contains(" timeout "));
    }

    /// An interrupt stops the process group and the record says a person stopped
    /// it, not that it failed.
    #[tokio::test]
    async fn an_interrupt_stops_the_command_and_records_it_as_interrupted() {
        let (cwd, keeps) = (scratch("interrupt"), Keeps::default());
        let mut session = session(&cwd, &keeps);
        let cancel = CancellationToken::new();

        let (_, ()) = tokio::join!(
            run_until(&mut session, "shell_1", "echo begun; sleep 30", &cancel),
            async {
                while !keeps.live().contains("begun") {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                cancel.cancel();
            }
        );

        let EventPayload::ShellFinished {
            interrupted,
            timed_out,
            duration_ms,
            output_inline,
            ..
        } = keeps.finished()
        else {
            unreachable!()
        };
        assert!(interrupted && !timed_out);
        assert!(duration_ms < 10_000, "{duration_ms}");
        assert_eq!(
            output_inline, "begun\n",
            "what it printed before it stopped"
        );
        assert!(
            session.messages()[0]
                .text()
                .contains("interrupted by user\nbegun"),
            "{:?}",
            session.messages()
        );
    }

    /// What the command printed that did not fit is saved where a `bash` call's
    /// would be, under the same numbering, so a path the model is given never
    /// names another result's file.
    #[tokio::test]
    async fn a_long_output_is_saved_under_the_bash_numbering() {
        let (cwd, keeps) = (scratch("spill"), Keeps::default());
        let outputs = cwd.join("outputs");
        let mut settings = ShellSettings::new(&cwd);
        settings.outputs_dir = Some(outputs.clone());
        settings.session_dir = Some(cwd.clone());
        settings.inline_output_lines = 3;
        let mut session = session_with(settings, &keeps);

        run(&mut session, "shell_1", "seq 1 50").await;
        run(&mut session, "shell_2", "seq 1 60").await;

        let paths: Vec<String> = keeps
            .payloads()
            .into_iter()
            .filter_map(|payload| match payload {
                EventPayload::ShellFinished {
                    output_path: Some(path),
                    ..
                } => Some(path),
                _ => None,
            })
            .collect();
        assert_eq!(
            paths,
            [
                outputs.join("bash-1.txt").display().to_string(),
                outputs.join("bash-2.txt").display().to_string()
            ]
        );
        assert!(
            std::fs::read_to_string(outputs.join("bash-1.txt"))
                .expect("the saved output")
                .ends_with("50\n")
        );
        assert!(
            session.messages()[0]
                .text()
                .contains("full output: $SESSION/outputs/bash-1.txt"),
            "{:?}",
            session.messages()[0].text()
        );
    }

    /// A secret in what the person typed, or in what the command printed, reaches
    /// neither the log, the live broadcast, nor the model; the command itself still
    /// runs with what was typed.
    struct Masks;

    impl Redactor for Masks {
        fn id(&self) -> &str {
            "masks"
        }

        fn redact(&self, text: &str, _: &[String]) -> Redaction {
            Redaction {
                count: text.matches("hunter2").count(),
                text: text.replace("hunter2", "[redacted]"),
            }
        }
    }

    #[tokio::test]
    async fn the_command_and_its_output_are_redacted_everywhere_they_are_kept_or_shown() {
        let (cwd, keeps) = (scratch("redact"), Keeps::default());
        let mut session = session(&cwd, &keeps);
        session.set_redaction(RedactionBoundary::new(Some(Arc::new(Masks)), None));

        run(
            &mut session,
            "shell_1",
            "echo hunter2 > made.txt; cat made.txt",
        )
        .await;

        let shown = format!("{:?} {:?}", keeps.payloads(), session.messages());
        assert!(!shown.contains("hunter2"), "{shown}");
        assert!(shown.contains("echo [redacted] > made.txt"), "{shown}");
        assert_eq!(keeps.live(), "[redacted]\n");
        assert_eq!(
            std::fs::read_to_string(cwd.join("made.txt")).expect("the command ran"),
            "hunter2\n",
            "the command ran as it was typed"
        );
    }

    #[tokio::test]
    async fn a_spilled_output_is_redacted_too() {
        let (cwd, keeps) = (scratch("redact-spill"), Keeps::default());
        let outputs = cwd.join("outputs");
        let mut settings = ShellSettings::new(&cwd);
        settings.outputs_dir = Some(outputs.clone());
        settings.inline_output_lines = 2;
        let mut session = session_with(settings, &keeps);
        session.set_redaction(RedactionBoundary::new(Some(Arc::new(Masks)), None));

        run(
            &mut session,
            "shell_1",
            "for i in $(seq 1 10); do echo hunter2 $i; done",
        )
        .await;

        let saved = std::fs::read_to_string(outputs.join("bash-1.txt"))
            .expect("the spilled output was written");
        assert!(!saved.contains("hunter2"), "{saved}");
        assert!(saved.contains("[redacted]"), "{saved}");
        assert!(
            format!("{:?}", keeps.payloads()).contains("bash-1.txt"),
            "{:?}",
            keeps.payloads()
        );
    }

    #[tokio::test]
    async fn the_piece_that_triggers_a_spill_is_redacted_in_the_saved_file() {
        let (cwd, keeps) = (scratch("redact-trigger"), Keeps::default());
        let outputs = cwd.join("outputs");
        let mut settings = ShellSettings::new(&cwd);
        settings.outputs_dir = Some(outputs.clone());
        settings.inline_output_lines = 1;
        let mut session = session_with(settings, &keeps);
        session.set_redaction(RedactionBoundary::new(Some(Arc::new(Masks)), None));

        run(
            &mut session,
            "shell_1",
            "echo safe; echo hunter2; echo tail",
        )
        .await;

        let saved = std::fs::read_to_string(outputs.join("bash-1.txt"))
            .expect("the spilled output was written");
        assert!(!saved.contains("hunter2"), "{saved}");
        assert!(saved.contains("[redacted]"), "{saved}");
        assert!(saved.contains("safe"), "{saved}");
        assert!(saved.contains("tail"), "{saved}");
        assert!(!format!("{:?}", session.messages()).contains("hunter2"));
    }

    /// A secret split across two pieces of live output is not shown by the piece
    /// that completes it.
    #[tokio::test]
    async fn a_secret_split_across_live_pieces_is_not_shown() {
        struct Splits;
        impl Redactor for Splits {
            fn id(&self) -> &str {
                "splits"
            }
            fn redact(&self, text: &str, _: &[String]) -> Redaction {
                Redaction {
                    count: text.matches("hunter2").count(),
                    text: text.replace("hunter2", "[redacted]"),
                }
            }
            fn redact_stream(
                &self,
                text: &str,
                known: &[String],
            ) -> servo_agent_sdk::StreamRedaction {
                // Holds back a tail that could still become the secret.
                let keep = (1.."hunter2".len())
                    .rev()
                    .find(|n| text.len() >= *n && "hunter2".starts_with(&text[text.len() - n..]))
                    .unwrap_or(0);
                let safe = &text[..text.len() - keep];
                servo_agent_sdk::StreamRedaction {
                    text: self.redact(safe, known).text,
                    consumed: safe.len(),
                }
            }
        }

        let (cwd, keeps) = (scratch("split"), Keeps::default());
        let mut session = session(&cwd, &keeps);
        session.set_redaction(RedactionBoundary::new(Some(Arc::new(Splits)), None));

        run(
            &mut session,
            "shell_1",
            "printf 'hunt'; sleep 0.3; printf 'er2 done\\n'",
        )
        .await;

        assert_eq!(keeps.live(), "[redacted] done\n");
    }

    /// A command that cannot be run at all still ends: the person is told why and
    /// so is the model, and nothing is left open in the log.
    #[tokio::test]
    async fn a_command_that_cannot_be_run_ends_with_the_reason() {
        let (cwd, keeps) = (scratch("nodir"), Keeps::default());
        let mut session = session(&cwd, &keeps);
        std::fs::remove_dir_all(&cwd).expect("the workspace goes away");

        run(&mut session, "shell_1", "echo never").await;

        let EventPayload::ShellFinished {
            exit_code,
            output_inline,
            interrupted,
            ..
        } = keeps.finished()
        else {
            unreachable!()
        };
        assert_eq!((exit_code, interrupted), (None, false));
        assert!(
            output_inline.contains("is not a directory, so the command did not run"),
            "{output_inline}"
        );
        assert!(session.messages()[0].text().contains("not a directory"));
    }

    /// The reason a command could not run can name a path, and a path can hold a
    /// secret: it is redacted like anything else the person or the model reads.
    #[tokio::test]
    async fn the_reason_a_command_could_not_run_is_redacted() {
        let (cwd, keeps) = (scratch("hunter2"), Keeps::default());
        let mut session = session(&cwd, &keeps);
        session.set_redaction(RedactionBoundary::new(Some(Arc::new(Masks)), None));
        std::fs::remove_dir_all(&cwd).expect("the workspace goes away");

        run(&mut session, "shell_1", "echo never").await;

        let EventPayload::ShellFinished { output_inline, .. } = keeps.finished() else {
            unreachable!()
        };
        assert!(output_inline.contains("[redacted]"), "{output_inline}");
        assert!(!output_inline.contains("hunter2"), "{output_inline}");
    }

    /// A result the log cannot take is a failure the caller is told about: the
    /// command ran, and the log is the session.
    #[tokio::test]
    async fn a_result_the_log_cannot_take_is_reported() {
        struct Refuses;
        impl EventSink for Refuses {
            fn write(&self, event: Event) -> std::io::Result<()> {
                if matches!(event.payload, EventPayload::ShellFinished { .. }) {
                    return Err(std::io::Error::other("the log is full"));
                }
                Ok(())
            }
        }
        let cwd = scratch("lost");
        let mut session = session(&cwd, &Keeps::default());
        session.emitter = Emitter::new(Arc::new(Refuses));
        let told = AtomicBool::new(false);

        let error = session
            .run_shell(
                &CallId::from("shell_1"),
                "echo hi",
                &CancellationToken::new(),
                || told.store(true, Ordering::SeqCst),
            )
            .await
            .expect_err("the result was lost");

        assert!(error.to_string().contains("the log is full"), "{error}");
        assert!(told.load(Ordering::SeqCst), "it had started");
    }

    /// A log that cannot take the start never lets the command run, and the caller
    /// is not told it started.
    #[tokio::test]
    async fn a_start_the_log_cannot_take_is_not_run_or_announced() {
        struct Refuses;
        impl EventSink for Refuses {
            fn write(&self, event: Event) -> std::io::Result<()> {
                if matches!(event.payload, EventPayload::ShellStarted { .. }) {
                    return Err(std::io::Error::other("the log is full"));
                }
                Ok(())
            }
        }
        let cwd = scratch("refused");
        let mut session = session(&cwd, &Keeps::default());
        session.emitter = Emitter::new(Arc::new(Refuses));
        let told = AtomicBool::new(false);

        let error = session
            .run_shell(
                &CallId::from("shell_1"),
                "touch ran.txt",
                &CancellationToken::new(),
                || told.store(true, Ordering::SeqCst),
            )
            .await
            .expect_err("the start was lost");

        assert!(error.to_string().contains("the log is full"), "{error}");
        assert!(!told.load(Ordering::SeqCst));
        assert!(!cwd.join("ran.txt").exists(), "nothing ran");
        assert!(session.messages().is_empty());
    }

    /// `SpawnSpec` is what the executor is handed: the command is the person's own
    /// text, run by `bash -c`, with a null stdin.
    #[tokio::test]
    async fn the_executor_is_handed_the_command_as_typed() {
        use servo_agent_sdk::{ExecChild, Executor, ExecutorInfo};
        struct Spy(Mutex<Vec<SpawnSpec>>);
        impl Executor for Spy {
            fn id(&self) -> &str {
                "spy"
            }
            fn info(&self) -> ExecutorInfo {
                ExecutorInfo::new(false, "spy")
            }
            fn spawn(&self, spec: SpawnSpec) -> servo_agent_sdk::Result<Box<dyn ExecChild>> {
                self.0.lock().expect("specs").push(spec.clone());
                LocalExecutor::new().spawn(spec)
            }
        }
        let (cwd, keeps) = (scratch("spy"), Keeps::default());
        let spy = Arc::new(Spy(Mutex::default()));
        let mut session = session(&cwd, &keeps);
        session.shell = Shell::with_env(
            Arc::clone(&spy) as Arc<dyn Executor>,
            ShellSettings::new(&cwd),
            Vec::new(),
        );

        run(&mut session, "shell_9", "ls -la").await;

        let specs = spy.0.lock().expect("specs").clone();
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].program, "bash");
        assert_eq!(specs[0].args, ["-c", "ls -la"]);
        assert_eq!(specs[0].command_id.as_deref(), Some("shell_9"));
        assert!(specs[0].grant.is_none());
    }
}
