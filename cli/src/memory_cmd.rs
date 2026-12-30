//! `servo memory`: the memories of the project here, and those for every project.

use std::io::Write;

use servo_agent_core::ConfigOverride;
use servo_agent_plugin_memory::Memories;

use crate::app::{host_context, load_from, require_plugin, sources_for};
use crate::args::{Fail, MemoryArgs};
use crate::out::Out;
use crate::table::{Gives, column, printable, printable_json, printable_lines, render};
use crate::verbs::Verb;

fn unknown(name: &str) -> Fail {
    Fail::new(
        format!("there is no memory called {}", printable(name)),
        "servo memory ls lists them",
    )
    .exiting(1)
}

fn troubled(problem: String) -> Fail {
    Fail::new(
        problem,
        "check that the folder plugins/memory in the Servo home can be read",
    )
    .exiting(1)
}

pub(crate) fn run(args: MemoryArgs, verb: &Verb, overrides: &[ConfigOverride]) -> Result<(), Fail> {
    let sources = sources_for(verb.needs, overrides)?;
    let (sources, _, set) = load_from(&sources, verb.needs.plugin_set()?)?;
    require_plugin(&set, verb.plugin)?;
    let memories = Memories::open(&host_context(&sources)).ok_or_else(|| {
        Fail::new(
            "this project is not trusted, so it has no memories",
            "run servo trust grant here to trust it",
        )
        .exiting(1)
    })?;
    answer(args, &memories, &mut Out::stdout())
}

/// Do what `args` ask of `memories`, and print it to `out`.
fn answer(args: MemoryArgs, memories: &Memories, out: &mut Out<impl Write>) -> Result<(), Fail> {
    match args {
        MemoryArgs::Ls { json } => {
            let listed = memories.list().map_err(troubled)?;
            if json {
                return out.line(printed(&serde_json::json!({ "memories": listed })));
            }
            if listed.is_empty() {
                return out.line("no memories yet");
            }
            let rows = listed.into_iter().map(|memory| {
                let place = if memory.everywhere {
                    "every project"
                } else {
                    "this project"
                };
                vec![
                    printable(&memory.name),
                    place.to_owned(),
                    printable(memory.saved.as_deref().unwrap_or("-")),
                    printable(&memory.about),
                ]
            });
            let columns = vec![
                column("NAME", Gives::End),
                column("FOR", Gives::Nothing).extra(),
                column("SAVED", Gives::Nothing).extra(),
                column("ABOUT", Gives::Title),
            ];
            out.text(render(columns, rows.collect()))
        }
        MemoryArgs::Show {
            name,
            everywhere,
            json,
        } => {
            let shown = memories.show(&name, everywhere).map_err(troubled)?;
            let (memory, text) = shown.ok_or_else(|| unknown(&name))?;
            match json {
                true => out.line(printed(&serde_json::json!({ "memory": memory }))),
                false => out.text(printable_lines(&text)),
            }
        }
        MemoryArgs::Search { text, json } => {
            let (found, lines) = memories.search(&text).map_err(troubled)?;
            match (json, found.is_empty()) {
                (true, _) => out.line(printed(&serde_json::json!({ "memories": found }))),
                (false, true) => out.line(format!("no memory has {}", printable(&text))),
                (false, false) => out.text(printable_lines(&lines)),
            }
        }
        MemoryArgs::Rm {
            name,
            everywhere,
            json,
        } => {
            let removed = memories.remove(&name, everywhere).map_err(troubled)?;
            let memory = removed.ok_or_else(|| unknown(&name))?;
            match json {
                true => out.line(printed(&serde_json::json!({ "removed": memory }))),
                false => out.line(format!(
                    "removed {}; /memory in a session can bring it back",
                    printable(&memory.name)
                )),
            }
        }
    }
}

/// `value` as one versioned object.
fn printed(value: &serde_json::Value) -> String {
    let mut whole = serde_json::json!({ "schema_version": 1 });
    if let (Some(whole), Some(value)) = (whole.as_object_mut(), value.as_object()) {
        whole.extend(value.clone());
    }
    printable_json(whole.to_string())
}

#[cfg(test)]
mod tests;
