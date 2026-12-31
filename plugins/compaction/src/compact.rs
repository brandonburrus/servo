//! Compacting a session: ask the summarizer for what is to stand in for older
//! messages, and commit a `context.edit` for each answer.

use std::time::Duration;

use futures::StreamExt as _;
use servo_agent_sdk::{
    COMPACTION_PURPOSE, ContextEdit, HookOutcome, HookPayload, HookPoint, MsgId, ReplyEnd,
    SessionOps, SummarizerRequest,
};
use tokio::time::Instant;

use crate::activity::Activity;
use crate::strategy::{Choice, Strategy};
use crate::view::View;
use crate::{full_window, per_message};

/// How many summaries are asked for at once. A starting guess: enough to shorten a
/// first compaction of a long session, few enough not to trip a rate limit.
const AT_ONCE: usize = 4;

/// What asked for a compaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Trigger {
    /// The person ran `/compact`.
    Manual,
    /// The auto-compaction turn-start hook asked for it.
    Auto,
}

impl Trigger {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Auto => "auto",
        }
    }
}

/// How to compact.
pub(crate) struct Run<'a> {
    pub(crate) trigger: Trigger,
    pub(crate) choice: Choice,
    /// When to stop waiting for summaries. The ones that arrived are still used.
    pub(crate) deadline: Option<Instant>,
    /// Held as running while summaries are waited for.
    pub(crate) activity: &'a Activity,
    /// Called once there is something to do and nothing has refused it, before the
    /// first summary is asked for.
    pub(crate) started: &'a (dyn Fn() + Send + Sync),
    /// Called with what was done as soon as it is, before the `post_compaction` hook
    /// runs: from here on a wait that is given up on has changed something.
    pub(crate) finished: &'a (dyn Fn(&Compacted) + Send + Sync),
}

/// How long past the deadline the `post_compaction` hook may take. It is told of
/// something already done, so giving up on it loses nothing, and with the summaries'
/// 90 seconds it stays inside the time the plugin asks the host for.
const POST_HOOK_GRACE: Duration = Duration::from_secs(20);

/// One summary to ask for, and the messages it will stand in for.
#[derive(Debug)]
pub(crate) struct Job {
    /// The messages the edit names, in transcript order.
    pub(crate) ids: Vec<MsgId>,
    pub(crate) instructions: &'static str,
    pub(crate) input: String,
    /// Put before the answer, in the text the model is shown.
    pub(crate) lead: &'static str,
    /// Bytes the replaced messages and summaries add to what the model is shown.
    pub(crate) bytes: usize,
    /// How many messages not yet summarized the summary stands in for.
    pub(crate) replaced: usize,
    /// How many earlier summaries it folds in.
    pub(crate) merged: usize,
    /// Refuse a summary no smaller than what it replaces.
    pub(crate) must_shrink: bool,
}

/// What a compaction did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// There was nothing the strategy could replace.
    Nothing(Strategy),
    /// A `pre_compaction` hook blocked the compaction before anything was read or
    /// summarized.
    Blocked {
        /// Why, as the hook stated it.
        reason: String,
    },
    /// Older messages were replaced by summaries, as `Run::finished` was told.
    Compacted(Compacted),
}

/// What was replaced, and what that did to the size of the context.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Compacted {
    /// How many messages not yet summarized the summaries stand in for.
    pub(crate) replaced: usize,
    /// How many older messages did not fit what the summarizer can be given.
    pub(crate) left: usize,
    /// How many stretches of work got no summary and stay as they were.
    pub(crate) failed: usize,
    /// The conversation was folded in because summarizing the work alone would not
    /// have made enough room.
    pub(crate) folded: bool,
    /// How big the context was, in tokens, and whether that was measured.
    pub(crate) before: (u64, bool),
    /// How big it is now. Always an estimate: the next reply measures it.
    pub(crate) after: u64,
}

impl Outcome {
    /// What to tell the person, in a sentence or two.
    pub(crate) fn describe(&self) -> String {
        match self {
            Self::Nothing(Strategy::PerMessage) => {
                "nothing to compact: there is no more work between your earlier messages to \
                 summarize. /compact full folds the conversation itself into one summary"
                    .to_owned()
            }
            Self::Nothing(Strategy::FullWindow) => {
                "nothing to compact: everything before the last turn is already summarized, \
                 dropped, or pinned"
                    .to_owned()
            }
            Self::Blocked { reason } => {
                format!("compaction was blocked by a hook: {reason}")
            }
            Self::Compacted(done) => done.describe(),
        }
    }
}

impl Compacted {
    pub(crate) fn describe(&self) -> String {
        let (before, measured) = self.before;
        let about = if measured { "" } else { "~" };
        let mut said = format!(
            "Compaction complete, compacted {about}{} tokens down to ~{} tokens across {}.",
            grouped(before),
            grouped(self.after),
            counted(self.replaced, "message", "messages"),
        );
        if self.folded {
            said.push_str(
                " Your earlier messages were folded into the summary to make enough room.",
            );
        }
        if self.failed > 0 {
            said.push_str(&format!(
                " {} could not be summarized and {} as before.",
                counted(self.failed, "stretch of work", "stretches of work"),
                if self.failed == 1 { "stays" } else { "stay" },
            ));
        }
        if self.left > 0 {
            said.push_str(&format!(
                " {} did not fit the summarizer's window and {} as before; compact again to \
                 summarize {}.",
                counted(self.left, "older message", "older messages"),
                if self.left == 1 { "stays" } else { "stay" },
                if self.left == 1 { "it" } else { "them" },
            ));
        }
        said
    }
}

fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// `101009` as `101,009`.
fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// Replace what `run` allows of everything before the last turn.
///
/// The last turn stays as it is, and so do pinned messages. Nothing is committed
/// until every summary has arrived or been given up on, so dropping this future
/// before then leaves the session exactly as it was, and so does a run in which no
/// summary could be had.
///
/// # Errors
///
/// A one-line reason: the context could not be read, no summary could be had, or
/// the session refused the edit.
pub(crate) async fn compact(session: &dyn SessionOps, run: Run<'_>) -> Result<Outcome, String> {
    let info = session
        .context()
        .await
        .map_err(|error| format!("the context could not be read: {error}"))?;
    let asked_for = match run.choice {
        Choice::Named(strategy) | Choice::Configured { strategy, .. } => strategy,
    };
    let Some(view) = View::of(&info) else {
        return Ok(Outcome::Nothing(asked_for));
    };
    let stretches = per_message::stretches(&view);
    let work_bytes = stretches.iter().map(per_message::Stretch::bytes).sum();
    let strategy = run.choice.settle(&view, work_bytes);
    let empty = match strategy {
        Strategy::PerMessage => stretches.is_empty(),
        Strategy::FullWindow => !view.older.iter().any(|entry| view.is_fresh(entry)),
    };
    if empty {
        return Ok(Outcome::Nothing(strategy));
    }

    let mut pre = HookPayload::new(HookPoint::PreCompaction);
    pre.trigger = Some(run.trigger.as_str().to_owned());
    pre.tokens_before = info.last_input_tokens;
    let asked = session.fire_hook(pre);
    let answer = match run.deadline {
        // The same time the summaries have, so that a slow handler does not run into
        // the host's limit, which would turn the hook off for the session.
        Some(deadline) => tokio::time::timeout_at(deadline, asked)
            .await
            .map_err(|_| "the pre_compaction hook did not finish in time".to_owned())?,
        None => asked.await,
    };
    if let HookOutcome::Block { reason } = answer {
        return Ok(Outcome::Blocked { reason });
    }
    let running = run.activity.begin();
    (run.started)();

    let (jobs, left) = match strategy {
        Strategy::PerMessage => (per_message::jobs(session, &view, &stretches).await?, 0),
        Strategy::FullWindow => match full_window::job(session, &view).await? {
            Some((job, left)) => (vec![job], left),
            None => return Ok(Outcome::Nothing(strategy)),
        },
    };
    let asking: Vec<_> = jobs
        .iter()
        .enumerate()
        .map(|(at, job)| async move { (at, ask(session, job, run.deadline).await) })
        .collect();
    // As each is answered the next is asked, so one that stalls holds up no other.
    let mut answers: Vec<(usize, Result<String, String>)> = futures::stream::iter(asking)
        .buffer_unordered(AT_ONCE)
        .collect()
        .await;
    answers.sort_unstable_by_key(|(at, _)| *at);

    let (mut replaced, mut merged, mut removed_bytes, mut summary_bytes) = (0, 0, 0, 0);
    let mut failures = Vec::new();
    for (job, (_, answer)) in jobs.iter().zip(answers) {
        let applied = match answer {
            Ok(summary) => {
                let bytes = summary.len();
                session
                    .edit_context(ContextEdit::summarize(job.ids.clone(), summary))
                    .await
                    .map(|()| bytes)
                    .map_err(|error| format!("the summary could not be applied: {error}"))
            }
            Err(reason) => Err(reason),
        };
        match applied {
            Ok(bytes) => {
                replaced += job.replaced;
                merged += job.merged;
                removed_bytes += job.bytes;
                summary_bytes += bytes;
            }
            Err(reason) => failures.push(reason),
        }
    }
    if failures.len() == jobs.len() {
        return Err(failures.swap_remove(0));
    }

    let before = view.tokens();
    let done = Compacted {
        replaced,
        left,
        failed: failures.len(),
        folded: strategy != asked_for,
        before,
        after: view.without(before.0, removed_bytes.saturating_sub(summary_bytes)),
    };
    drop(running);
    (run.finished)(&done);
    let mut post = HookPayload::new(HookPoint::PostCompaction);
    post.trigger = Some(run.trigger.as_str().to_owned());
    post.replaced = Some(replaced as u64);
    post.merged = Some(merged as u64);
    post.removed_bytes = Some(removed_bytes as u64);
    post.summary_bytes = Some(summary_bytes as u64);
    post.tokens_before = info.last_input_tokens;
    post.prompt_cache = Some(info.prompt_cache);
    let told = session.fire_hook(post);
    match run.deadline {
        // It only observes, so what it would have answered is not missed.
        Some(deadline) => {
            let _ = tokio::time::timeout_at(deadline + POST_HOOK_GRACE, told).await;
        }
        None => {
            told.await;
        }
    }
    Ok(Outcome::Compacted(done))
}

/// Ask for one summary, and refuse anything that is not one.
async fn ask(
    session: &dyn SessionOps,
    job: &Job,
    deadline: Option<Instant>,
) -> Result<String, String> {
    let asking = session.ask_summarizer(SummarizerRequest::new(
        COMPACTION_PURPOSE,
        job.instructions,
        job.input.as_str(),
    ));
    let reply = match deadline {
        Some(deadline) => tokio::time::timeout_at(deadline, asking)
            .await
            .map_err(|_| "the summarizer did not finish in time".to_owned())?,
        None => asking.await,
    }
    .map_err(|error| format!("the summarizer failed: {error}"))?;
    match reply.end {
        ReplyEnd::Complete => {}
        ReplyEnd::Refused => {
            return Err(
                "the summarizer refused, or the endpoint's content filter ended its answer, \
                 so it is not a summary"
                    .to_owned(),
            );
        }
        ReplyEnd::Truncated => {
            return Err(
                "the summarizer's answer was cut off at its output limit, so it is not a summary"
                    .to_owned(),
            );
        }
        _ => {
            return Err("the summarizer was interrupted before it finished".to_owned());
        }
    }
    let answer = reply.text.trim();
    if answer.is_empty() {
        return Err("the summarizer answered with nothing".to_owned());
    }
    let summary = format!("{}{answer}", job.lead);
    if job.must_shrink && summary.len() >= job.bytes {
        return Err("the summary was no shorter than the work it would replace".to_owned());
    }
    Ok(summary)
}

#[cfg(test)]
pub(crate) mod tests;
