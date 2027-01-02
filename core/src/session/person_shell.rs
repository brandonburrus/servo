//! A command a person asked the session to run, outside any turn.
//!
//! The model did not call it, so it is not a tool call: it has no assistant message
//! to pair with, no `ToolBefore` or `ToolAfter` hook sees it, and what it prints is
//! committed as `shell.finished`, which folds to a message the person says to the
//! model. It runs through the same shell manager a `bash` call does, so the
//! executor's sandbox, the environment rules, the timeout, the saved output and the
//! escalation on a refusal are all the ones a model's command gets. The one thing
//! it does not get is the agent marker: a person may run what an agent may not, and
//! the redaction on the way out is what keeps the model from reading a secret.
//!
//! A line that names `servo secret get` under a sandbox is asked about before it
//! runs. The sandbox would refuse the read, and in a pipeline that refusal is not
//! the line's status, so the next program would be handed nothing.

use servo_agent_plugin_sdk::{
    ApprovalDecision, CallId, CommittedPayload, Escalation, EventPayload, FileAccess, Grant, MsgId,
    Result,
};
use tokio_util::sync::CancellationToken;

use super::escalation::Watch;
use super::{RedactingTap, Session, hook_output, store_error};
use crate::dispatch::CallScope;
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
        self.emitter.commit(CommittedPayload::ShellStarted {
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
        let scope = self
            .settings
            .dispatcher
            .as_ref()
            .map(|dispatcher| CallScope::for_owner(dispatcher, shell_id, cancel));

        let shell = self.shell.for_person();
        let mut note = None;
        let mut grant = None;
        let mut withheld = None;
        let reads_a_secret = shell.posture().sandboxed
            && self
                .settings
                .dispatcher
                .as_ref()
                .and_then(|dispatcher| dispatcher.program())
                .is_some_and(|program| names_secret_get(command, program));
        if reads_a_secret {
            // Nothing has run, so there is no status and nothing was refused.
            let ask = Escalation::new(None, Vec::new(), None);
            let (decision, refusal) = {
                let read_only = self.place().read_only;
                self.decide(shell_id.as_str(), ask, read_only, cancel).await
            };
            if decision == ApprovalDecision::AllowUnsandboxed
                && !cancel.is_cancelled()
                && self.emitter.failure().is_none()
            {
                grant = Some(Grant::Unsandboxed);
                note = Some("[This line reads a secret, so it ran with no sandbox.]".to_owned());
            } else {
                withheld = Some(format!(
                    "Not run: this line reads a secret, which the sandbox blocks, and running it \
                     with no sandbox was {refusal}."
                ));
            }
        }

        let pass = self.redaction.pass();
        let tap = RedactingTap::shell(&self.emitter, shell_id.clone(), pass.clone());
        // What the owner typed is theirs to run, so no file entry stops it.
        let call = ShellCall {
            files: Some(&FileAccess::Unrestricted),
            env: scope.as_ref().map(CallScope::env).unwrap_or_default(),
            root: scope.as_ref().map(CallScope::root),
            ..ShellCall::new(shell_id.as_str(), command)
        };
        let mut outcome = match withheld {
            Some(why) => Err(why),
            None => {
                let call = ShellCall {
                    grant: grant.as_ref(),
                    ..call
                };
                shell
                    .run_with_redaction(call, cancel, Some(&tap), pass.as_ref())
                    .await
                    .map_err(|error| error.to_string())
            }
        };
        if let Ok(refused) = &outcome
            && !refused.status.success()
            && !refused.denials.is_empty()
            && !cancel.is_cancelled()
        {
            let refused = refused.clone();
            let denials = refused.denials.clone();
            let watch = Watch {
                shell: &shell,
                cancel,
                live: &tap,
                clock: None,
                named: None,
                scope: scope.as_ref(),
            };
            let escalated = self.escalate(call, refused, &denials, false, watch).await;
            outcome = escalated.outcome.map_err(|error| error.to_string());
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
            Err(mut note) => {
                if let Some(pass) = self.redaction.pass() {
                    pass.text(&mut note);
                }
                Finished {
                    exit_code: None,
                    signal: None,
                    timed_out: false,
                    interrupted: cancel.is_cancelled(),
                    duration_ms: 0,
                    output_bytes: note.len() as u64,
                    output_lines: 1,
                    binary: false,
                    output_path: None,
                    output_inline: note,
                }
            }
        };

        let payload = CommittedPayload::ShellFinished {
            shell_id: shell_id.clone(),
            msg_id: MsgId::from(self.mint("msg")),
            command: recorded,
            outcome: servo_agent_plugin_sdk::protocol::ExecOutcome::new(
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
        };
        self.emitter.commit(payload.clone());
        self.transcript.apply(&EventPayload::from(payload));
        // An edit can name the message from here, and a command reads it.
        self.sync_context();
        match self.emitter.failure() {
            Some(error) => Err(store_error(error)),
            None => Ok(()),
        }
    }
}

/// Whether `command` names `<program> secret get`. It reads words and not shell,
/// so a call made from a script, a variable, or an alias is missed, and text that
/// only mentions one is taken for it, which costs a question.
fn names_secret_get(command: &str, program: &str) -> bool {
    commands_of(command).iter().any(|words| {
        let named = words.iter().enumerate().any(|(at, word)| {
            word.rsplit('/').next() == Some(program)
                && words[at + 1..]
                    .iter()
                    // The program's own settings come before its command.
                    .skip_while(|word| word.starts_with('-') || word.contains('='))
                    .take(2)
                    .eq(["secret", "get"])
        });
        // A quoted word can hold a command of its own, as with `sh -c`. It is
        // shorter than the line it came from, so this ends.
        named
            || words.iter().any(|word| {
                word.contains(|c: char| c.is_whitespace() || ENDS_A_COMMAND.contains(&c))
                    && names_secret_get(word, program)
            })
    })
}

/// The characters that end one command and start another.
const ENDS_A_COMMAND: [char; 9] = ['\n', ';', '|', '&', '(', ')', '<', '>', '`'];

/// The words of each command on `line`, their quotes taken off.
fn commands_of(line: &str) -> Vec<Vec<String>> {
    let mut commands = Vec::new();
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut characters = line.chars();
    while let Some(next) = characters.next() {
        match (quote, next) {
            (Some(open), _) if next == open => quote = None,
            (None | Some('"'), '\\') => {
                // A backslash before a new line joins the two.
                if let Some(escaped) = characters.next().filter(|escaped| *escaped != '\n') {
                    word.get_or_insert_default().push(escaped);
                }
            }
            (None, '\'' | '"') => {
                quote = Some(next);
                word.get_or_insert_default();
            }
            (None, _) if ENDS_A_COMMAND.contains(&next) => {
                words.extend(word.take());
                commands.push(std::mem::take(&mut words));
            }
            (None, _) if next.is_whitespace() => words.extend(word.take()),
            _ => word.get_or_insert_default().push(next),
        }
    }
    words.extend(word);
    commands.push(words);
    commands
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
