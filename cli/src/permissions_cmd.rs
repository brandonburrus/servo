//! `servo permissions check`: what this folder's rules would make of a command,
//! with no session.

use servo_agent_plugin_sdk::json::sorted;
use std::collections::BTreeMap;

use serde_json::{Value, json};
use servo_agent_core::{
    ConfigOverride, ExplainedPart, Explanation, PermissionPlace, explain_permissions,
    load_permissions_config, load_sandbox_config,
};
use servo_agent_plugin_sdk::{PermissionCause, PermissionMode, PermissionVerdict, PriceTable};

use crate::args::{Fail, PermissionsArgs};
use crate::out::Out;
use crate::table::{Gives, column};
use crate::verbs::Verb;
use crate::{app, plugins, sandbox, table};

pub(crate) fn run(
    args: PermissionsArgs,
    verb: &Verb,
    overrides: &[ConfigOverride],
) -> Result<u8, Fail> {
    let sources = app::sources_for(verb.needs, overrides)?;
    let mut config = load_permissions_config(&sources).map_err(app::fail_from)?;
    let setup = load_sandbox_config(&sources).map_err(app::fail_from)?;
    let set = plugins::register(
        &setup.plugins,
        &PriceTable::default(),
        &sources,
        verb.needs.plugin_set()?,
    )
    .map_err(app::fail_plugin)?;
    if set.contributions().reviewers().is_empty() {
        config.without_reviewer();
    }
    let (confined, mut writable) = sandbox::containment(&sources, &setup, &set)?;
    writable.push(std::env::temp_dir());
    // An MCP command says what a tool does only once its server is started.
    let hosted: BTreeMap<_, _> = set
        .commands()
        .iter()
        .filter(|registered| registered.plugin() != "mcp")
        .map(|registered| {
            let name = registered.spec().name.clone();
            (name, registered.command())
        })
        .collect();
    let place = PermissionPlace {
        dir: sources.cwd.clone(),
        home: app::user_home(&sources.env),
        writable,
        path: sources.env.get("PATH").map(Into::into),
        confined,
        hosted,
    };
    let found = crate::runtime(verb.needs)?
        .block_on(explain_permissions(&args.line, &config, args.mode, place));
    let mut out = Out::stdout();
    out.text(if args.json {
        format!("{}\n", sorted(as_json(&args.line, &found)))
    } else {
        crate::style::paths(&as_text(&found)).into_owned()
    })?;
    Ok(0)
}

/// The one word for a line: `allow`, `review`, `ask`, `deny`, or `unreadable`.
fn verdict(found: &Explanation) -> &'static str {
    match found.unreadable {
        Some(_) if found.verdict != PermissionVerdict::Deny => "unreadable",
        _ if found.reviewed => REVIEW,
        _ => found.verdict.as_str(),
    }
}

/// What a line comes to when the mode `auto` leaves it to the reviewer.
const REVIEW: &str = "review";

fn part_verdict(part: &ExplainedPart) -> &'static str {
    match &part.cause {
        Some(PermissionCause::Mode {
            mode: PermissionMode::Auto,
            ..
        }) if part.verdict == PermissionVerdict::Ask => REVIEW,
        _ => part.verdict.as_str(),
    }
}

/// What a part is about: the command, or the access to a file.
fn about(part: &ExplainedPart) -> String {
    match (&part.command, &part.path) {
        (Some(command), _) => command.clone(),
        (None, path) => format!(
            "{} {}",
            part.access.map_or("open", |access| access.as_str()),
            path.as_deref().unwrap_or_default()
        ),
    }
}

fn because(part: &ExplainedPart) -> String {
    let within = |source: &Option<String>| {
        source
            .as_ref()
            .map_or_else(String::new, |source| format!(" ({source})"))
    };
    match &part.cause {
        Some(PermissionCause::Entry { entry, source, .. }) => {
            format!("entry \"{entry}\"{}", within(source))
        }
        Some(PermissionCause::Mode { mode, source, .. }) => {
            format!("mode {}{}", mode.as_str(), within(source))
        }
        Some(PermissionCause::Guard { reason, .. }) => reason.clone(),
        Some(PermissionCause::Start { .. }) => "it starts work of its own".to_owned(),
        _ => "it only reads, or only touches the session".to_owned(),
    }
}

fn as_text(found: &Explanation) -> String {
    let mut text = format!("{}\n", verdict(found));
    if let Some(why) = &found.unreadable {
        text.push_str(&format!("Servo cannot read all of the command: {why}\n"));
    }
    if found.reviewed && found.plain_edit {
        text.push_str(
            "It only edits files of the project, so it runs without a review when a checkpoint \
             can take it back\n",
        );
    }
    if !found.parts.is_empty() {
        let headers = vec![
            column("VERDICT", Gives::Nothing),
            column("ON", Gives::Wraps),
            column("BECAUSE", Gives::Wraps),
        ];
        let rows = found
            .parts
            .iter()
            .map(|part| vec![part_verdict(part).to_owned(), about(part), because(part)])
            .collect();
        text.push('\n');
        text.push_str(&table::render(headers, rows));
    }
    text
}

fn as_json(line: &str, found: &Explanation) -> Value {
    let items: Vec<Value> = found
        .parts
        .iter()
        .map(|part| {
            let (entry, source) = match &part.cause {
                Some(PermissionCause::Entry { entry, source, .. }) => (Some(entry), source.clone()),
                Some(PermissionCause::Mode { source, .. }) => (None, source.clone()),
                _ => (None, None),
            };
            let mut item = json!({
                "access": part.access.map(|access| access.as_str()),
                "verdict": part_verdict(part),
                "entry": entry,
                "source": source,
            });
            match &part.command {
                Some(command) => item["command"] = json!(command),
                None => item["path"] = json!(part.path),
            }
            item
        })
        .collect();
    json!({
        "command": line,
        "verdict": verdict(found),
        "mode": found.mode.as_str(),
        "items": items,
    })
}

#[cfg(test)]
mod tests;
