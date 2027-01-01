//! `servo skill`: the skill catalog and loader.
//!
//! It runs over the same catalog the model's `skill` command loads from, so what a
//! person reads is byte for byte what the model would be given.

use std::io::Write;
use std::pin::Pin;
use std::task::{Context, Poll};

use servo_agent_core::{ConfigOverride, plugin_config};
use servo_agent_plugin_sdk::{CommandIo, Invocation};
use servo_agent_plugin_skills::{Audience, PLUGIN_ID, skill_command};
use tokio::io::AsyncWrite;

use crate::app::{host_context, load_from, require_plugin, sources_for};
use crate::args::{Access, Fail, SkillArgs};
use crate::table::{Gives, column, render};
use crate::verbs::Verb;

/// Who `servo skill` is answering: the model when a bash tool call ran it, and a
/// person otherwise, so the model cannot get from here what its own `skill` command
/// would refuse it.
fn audience(access: Access) -> Audience {
    match access {
        Access::AgentBash => Audience::Model,
        Access::Human => Audience::Person,
    }
}

/// Run one `servo skill` form and return its exit status.
pub(crate) fn run(
    args: SkillArgs,
    access: Access,
    verb: &Verb,
    overrides: &[ConfigOverride],
) -> Result<u8, Fail> {
    let sources = sources_for(verb.needs, overrides)?;
    let (sources, setup, set) = load_from(&sources, verb.needs.plugin_set()?)?;
    require_plugin(&set, verb.plugin)?;

    let host = host_context(&sources);
    let config = plugin_config(&setup.plugins, PLUGIN_ID, &host);
    let command = skill_command(&config, audience(access), draw).map_err(|error| {
        Fail::new(
            format!("the skills settings could not be used: {error}"),
            "check the skills entry in the config",
        )
    })?;

    let argv = match args {
        SkillArgs::Ls { json: false } => vec!["ls".to_owned()],
        SkillArgs::Ls { json: true } => vec!["ls".to_owned(), "--json".to_owned()],
        SkillArgs::Load { name } => vec!["load".to_owned(), name],
    };
    let invocation = Invocation::new(argv, host.cwd().map(Into::into).unwrap_or_default());
    let io = CommandIo::new(Immediate(std::io::stdout()), Immediate(std::io::stderr()));
    let code = crate::runtime(verb.needs)?
        .block_on(command.invoke(invocation, io))
        .map_err(|error| Fail::new(error.to_string(), "this is a bug in servo"))?;
    // A command's code reaches the shell the way any process's does: its low byte.
    Ok(code.rem_euclid(256) as u8)
}

fn draw(headers: Vec<String>, rows: Vec<Vec<String>>) -> String {
    let columns = headers.into_iter().map(|header| match header.as_str() {
        "PATH" => column(header, Gives::Wraps),
        _ => column(header, Gives::Nothing),
    });
    render(columns.collect(), rows)
}

/// A writer that puts every write on its stream before it returns.
///
/// Tokio's own stdout hands the bytes to another thread, and a process that exits
/// as soon as the command returns can leave them there.
struct Immediate<W>(W);

impl<W: Write + Unpin> AsyncWrite for Immediate<W> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let written = self.0.write(buf).and_then(|n| self.0.flush().map(|()| n));
        Poll::Ready(written)
    }

    fn poll_flush(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(self.0.flush())
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
mod tests;
