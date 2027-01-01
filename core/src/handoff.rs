//! Having a session's model write the message that hands its work to somebody else.
//!
//! The request is the session's next one with one message more, so the provider has nearly
//! all of it in its cache. The contract is `spec/tech/handoff.md`.

use servo_agent_plugin_sdk::protocol::connection::{HandoffDraft, HandoffTo};
use servo_agent_plugin_sdk::{Error, Event, EventPayload, HANDOFF_PURPOSE, ReplyEnd, Result};

use crate::aside::AsideSeed;
use crate::host::one_line;

/// What comes next when the owner does not say.
const WHATEVER_IS_LEFT: &str = "whatever is still left to do here";

/// The most letters of a description that the model is given.
const ABOUT_MAX: usize = 300;

/// What the model is asked. The owner approved it word for word, so a change goes to them.
fn request(next: &str, to: &HandoffTo) -> String {
    let next = match next.trim() {
        "" => WHATEVER_IS_LEFT,
        next => next,
    };
    let to = named(to);
    format!(
        "The user is handing work to someone who knows nothing about this session. Write the \
         message for them, as the user would write it.\n\n\
         It goes to: {to}\n\
         Next: {next}\n\n\
         Say what the goal is, what is done, what was decided and why, and what failed and \
         should not be tried again. Name the files that matter by path. Leave out everything \
         the next step doesn't need. Say what is unfinished or untested. End with the task.\n\n\
         Answer with the message only, in at most 1,000 words. No command can be run for it."
    )
}

fn named(to: &HandoffTo) -> String {
    let (what, name, about) = match to {
        HandoffTo::Agent { name, about } => ("agent", name, about),
        HandoffTo::Workflow { name, about } => ("workflow", name, about),
        _ => return "a new session".to_owned(),
    };
    let name = one_line(name, ABOUT_MAX);
    match one_line(about, ABOUT_MAX) {
        about if about.is_empty() => format!("the {what} {name}"),
        about => format!("the {what} {name}: {about}"),
    }
}

/// Ask a copy of the session that `seed` is of, as `committed` has it.
pub(crate) async fn write(
    seed: &AsideSeed,
    committed: &[Event],
    next: &str,
    to: &HandoffTo,
) -> Result<HandoffDraft> {
    let finished = |event: &Event| matches!(event.payload, EventPayload::TurnFinished { .. });
    if !committed.iter().any(finished) {
        return Err(Error::Invalid(
            "there is nothing to hand off yet: no turn has finished in this session".to_owned(),
        ));
    }
    let copy = seed.fork(committed, HANDOFF_PURPOSE)?;
    let answered = copy.ask_detailed(&request(next, to)).await?;
    // What the model said is scrubbed as every reply is, and it is about to be sent again.
    let text = copy.session.redact_text(answered.text.trim());
    match answered.end {
        ReplyEnd::Refused => Err(Error::Other("the model declined to write it".to_owned())),
        ReplyEnd::Interrupted => Err(Error::Other("it was interrupted".to_owned())),
        _ if text.is_empty() => Err(Error::Other("the model wrote nothing".to_owned())),
        end => Ok(HandoffDraft::new(text, end == ReplyEnd::Truncated)),
    }
}

#[cfg(test)]
mod tests;
