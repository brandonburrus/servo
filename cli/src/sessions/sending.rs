//! `servo session send <id> <message|->`: one more message for a session, from a script.

use servo_agent_core::ConfigOverride;
use servo_agent_sdk::{Error, Input, SessionDriver as _};

use super::{stopping, waiting};
use crate::args::{Fail, SendArgs};
use crate::out::Out;
use crate::run::{read_attachments, read_text, warn};
use crate::verbs::Verb;
use crate::{host, style};

/// Send what `args` says, and return once the session has it in its log.
pub(crate) fn run(args: SendArgs, verb: &Verb, overrides: Vec<ConfigOverride>) -> Result<u8, Fail> {
    // The session first: standard input can take as long as whatever writes to it.
    let id = stopping::the_one(&args.id)?;
    let view = match args.wait {
        true => Some(waiting::View::new(id.clone(), false, false, &overrides)?),
        false => None,
    };
    let text = read_text(args.message, "message", false)?;
    let input = Input::new(text)
        .with_attachments(read_attachments(&args.attach)?)
        .with_from(args.from);
    let project = verb.needs.policy()?;
    let hosts = host::for_script()?;
    let runtime = crate::driving_runtime()?;
    let sending = async {
        let reached = hosts.open_stored(id.clone(), overrides, project).await?;
        for note in &reached.notes {
            style::say(style::stderr(note));
        }
        reached.warnings.iter().for_each(warn);
        let session = reached.session;
        match args.steer {
            true => session.steer(input).await.map(drop)?,
            false => session.send(input).await.map(drop)?,
        }
        Ok(session)
    };
    let sent = crate::see_out("sending the message", || runtime.block_on(sending));
    let session = sent.map_err(|error: Error| {
        let hint = format!("servo session resume {id} shows what it has");
        Fail::read(error.message(), &hint)
    })?;
    if let Some(view) = view {
        return runtime.block_on(view.follow(&session));
    }
    // It is sent, whatever comes of this.
    let _ = runtime.block_on(session.leave());
    Out::stdout().line(style::stdout(format_args!("Sent to {id}.")))?;
    Ok(0)
}

#[cfg(test)]
mod tests;
