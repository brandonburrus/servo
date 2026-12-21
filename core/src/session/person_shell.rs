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
            let escalated = self.escalate(call, refused, cancel, &tap, None).await;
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
            outcome: servo_agent_sdk::protocol::ExecOutcome::new(
                finished.duration_ms,
                finished.output_inline,
            )
            .with_exit_code(finished.exit_code)
            .with_signal(finished.signal)
            .with_timed_out(finished.timed_out)
            .with_interrupted(finished.interrupted)
            .with_output_path(finished.output_path)
            .with_output_bytes(finished.output_bytes)
            .with_output_lines(finished.output_lines)
            .with_binary(finished.binary),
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
mod tests;
