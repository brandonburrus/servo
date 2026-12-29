//! `servo workflow`: the workflows a session here could start.

use std::io::Write;

use servo_agent_core::ConfigOverride;
use servo_agent_plugin_workflows::{Ask, answer};

use crate::app::{host_context, load_from, require_plugin, sources_for};
use crate::args::{Fail, WorkflowArgs};
use crate::table::{Gives, column, render};
use crate::verbs::Verb;

/// Run one `servo workflow` form and return its exit status.
pub(crate) fn run(
    args: &WorkflowArgs,
    verb: &Verb,
    overrides: &[ConfigOverride],
) -> Result<u8, Fail> {
    let sources = sources_for(verb.needs, overrides)?;
    let (sources, setup, set) = load_from(&sources, verb.needs.plugin_set()?)?;
    require_plugin(&set, verb.plugin)?;

    let host = host_context(&sources);
    let support = crate::workflows::support(&setup.plugins, &host, &sources);
    let host = host.with_extension(support);
    let hint = match args.ask {
        Ask::Show(_) => {
            "servo workflow ls lists them, and servo workflow check says what is wrong with one"
        }
        _ => "servo workflow ls lists the workflows here",
    };
    let answer = crate::runtime(verb.needs)?
        .block_on(answer(&host, &args.ask, args.json, draw))
        .map_err(|error| Fail::new(error.message(), hint))?;
    let mut out = std::io::stdout().lock();
    // A reader that went away, such as `head`, is no failure of the command.
    let _ = out
        .write_all(answer.text.as_bytes())
        .and_then(|()| out.flush());
    Ok(u8::from(!answer.is_right))
}

fn draw(headers: Vec<String>, rows: Vec<Vec<String>>) -> String {
    let columns = headers.into_iter().map(|header| match header.as_str() {
        "INPUTS" | "PATH" => column(header, Gives::Wraps),
        _ => column(header, Gives::Nothing),
    });
    render(columns.collect(), rows)
}
