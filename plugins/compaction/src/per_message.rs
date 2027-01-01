//! `per_message`: one summary for each stretch of work between two messages.
//!
//! What was said to the model stays word for word, and so does the reply that ended
//! each turn, because a later "yes, do the second one" points at it. What goes is
//! the work in between: the commands, their output, and the remarks along the way.

use servo_agent_plugin_sdk::{ContextEntry, MsgId, SessionOps};

use crate::compact::Job;
use crate::fit::{fitted, summarizer_budget};
use crate::view::{View, opens_or_steers};

const INSTRUCTIONS: &str = "You compress one stretch of a coding agent's work so the agent can \
keep working with less context. The agent will still see the message that asked for the work and \
the reply it ended with, and your summary in place of everything in between. Say what was done \
and what it showed: the files read or changed and what matters in them, the commands run and \
their results, the decisions made and why, what failed, and what was left open. When you are \
given the reply, do not repeat it: record what it leaves out. Long text has its middle left out \
and says so. Where a result is missing or unclear, go by what the reply says of it; where the \
work plainly shows otherwise, say what the work showed. Never state a result that neither shows. \
Keep names, paths, identifiers, and error text exactly as written. Add nothing the messages do \
not say. Be brief: a few sentences or a short list. Answer with the summary only, as plain text. \
You have no tools.";

const ASKED: &str = "The message the work followed, for context only:\n\n";
const REPLIED: &str = "The reply that came after the work, for context only:\n\n";
const WORK: &str = "The work to summarize:\n\n";

/// The most of the summarizer's budget each message around the work may take, as one
/// part in this many. Both together then leave the work about half.
const AROUND_SHARE: usize = 4;

/// Opens every summary, because the model is shown it as a user message and would
/// otherwise read its own work as something it was told.
const LEAD: &str = "What you (the assistant) did next, in place of the full record of it:\n";

/// The least work worth a request, in bytes: below this a summary is about as long
/// as what it stands for. A starting guess, not a measurement.
pub(crate) const MIN_WORK_BYTES: usize = 2 * 1024;

/// Work between two messages, with nothing in it that stays, that a summary may
/// replace.
#[derive(Debug)]
pub(crate) struct Stretch<'a> {
    /// The message the work followed, when the model is still shown it.
    asked: Option<&'a ContextEntry>,
    /// The reply its turn ended with, when there is one the model is still shown.
    replied: Option<&'a ContextEntry>,
    pub(crate) work: Vec<&'a ContextEntry>,
}

impl Stretch<'_> {
    pub(crate) fn bytes(&self) -> usize {
        self.work.iter().map(|entry| entry.bytes).sum()
    }
}

/// The stretches of work in `view` that are worth summarizing, oldest first.
pub(crate) fn stretches<'a>(view: &View<'a>) -> Vec<Stretch<'a>> {
    let mut found = Vec::new();
    let mut asked = None;
    for run in view
        .older
        .chunk_by(|a, b| opens_or_steers(a) == opens_or_steers(b))
    {
        if opens_or_steers(&run[0]) {
            asked = run.last().filter(|entry| view.shows(entry));
            continue;
        }
        // A reply that called nothing ended its turn, so it is the answer. A run
        // that ends on a call was steered or cut short, and is all work.
        let (work, replied) = match run.split_last() {
            Some((last, rest)) if !last.tool_calls => {
                (rest, Some(last).filter(|entry| view.shows(entry)))
            }
            _ => (run, None),
        };
        // A summary is shown where the first message it stands for was, so one over
        // work on both sides of something that stays would put the later work first.
        for part in work.split(|entry| view.holds_place(entry)) {
            let stretch = Stretch {
                asked,
                replied,
                work: part.iter().filter(|entry| view.is_fresh(entry)).collect(),
            };
            if stretch.bytes() >= MIN_WORK_BYTES {
                found.push(stretch);
            }
        }
    }
    found
}

/// What to ask for each of `stretches`.
///
/// # Errors
///
/// The messages could not be read.
pub(crate) async fn jobs(
    session: &dyn SessionOps,
    view: &View<'_>,
    stretches: &[Stretch<'_>],
) -> Result<Vec<Job>, String> {
    let budget = summarizer_budget(view.info);
    let mut jobs = Vec::with_capacity(stretches.len());
    for stretch in stretches {
        let mut input = String::new();
        for (heading, entry) in [(ASKED, stretch.asked), (REPLIED, stretch.replied)] {
            if let Some(entry) = entry {
                let text = read(session, std::slice::from_ref(&entry.id)).await?;
                input.push_str(heading);
                input.push_str(&fitted(text, budget.map(|budget| budget / AROUND_SHARE)));
                input.push('\n');
            }
        }
        input.push_str(WORK);
        let ids: Vec<_> = stretch.work.iter().map(|entry| entry.id.clone()).collect();
        // Only the work is cut to what is left, so no heading goes with its middle.
        let left = budget.map(|budget| budget.saturating_sub(input.len()));
        input.push_str(&fitted(read(session, &ids).await?, left));
        jobs.push(Job {
            replaced: ids.len(),
            ids,
            instructions: INSTRUCTIONS,
            input,
            lead: LEAD,
            bytes: stretch.bytes(),
            merged: 0,
            must_shrink: true,
        });
    }
    Ok(jobs)
}

async fn read(session: &dyn SessionOps, ids: &[MsgId]) -> Result<String, String> {
    session
        .context_text(ids)
        .await
        .map_err(|error| format!("the messages could not be read: {error}"))
}

#[cfg(test)]
mod tests;
