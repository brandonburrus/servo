//! The files of programs that run scripts by name, which a script here asks them to.

use serde_json::{Map, Value};

use super::{Beside, Found, named};

type Table = Map<String, Value>;

pub(super) fn json(text: &str) -> Option<Table> {
    table(super::json(text)?)
}

pub(super) fn toml(text: &str) -> Option<Table> {
    ::toml::from_str(text).ok()
}

pub(super) fn yaml(text: &str) -> Option<Table> {
    table(serde_saphyr::from_str(text).ok()?)
}

fn table(value: Value) -> Option<Table> {
    match value {
        Value::Object(table) => Some(table),
        _ => None,
    }
}

/// The table at `path` in `within`.
pub(super) fn at<'a>(within: &'a Table, path: &[&str]) -> Option<&'a Table> {
    let mut found = within;
    for key in path {
        found = found.get(*key)?.as_object()?;
    }
    Some(found)
}

pub(super) fn text<'a>(of: &'a Value, key: &str) -> Option<&'a str> {
    of.get(key)?.as_str()
}

fn is(of: &Value, key: &str) -> bool {
    of.get(key).and_then(Value::as_bool) == Some(true)
}

/// What is run, however a file writes it: one command, its words, or several of them.
pub(super) fn steps(value: &Value, between: &str) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(all) => {
            let all = all.iter().filter_map(|step| match step {
                Value::Object(step) => ["cmd", "task", "run", "ref", "shell", "script"]
                    .iter()
                    .find_map(|key| step.get(*key)?.as_str()),
                step => step.as_str(),
            });
            all.collect::<Vec<_>>().join(between)
        }
        _ => String::new(),
    }
}

/// What a script does: what its file says of it, or else what it runs.
fn does(of: &Value, says: &[&str], runs: &[&str]) -> String {
    if !of.is_object() {
        return steps(of, " && ");
    }
    let said = says.iter().find_map(|key| text(of, key));
    if let Some(said) = said.filter(|said| !said.trim().is_empty()) {
        return said.to_owned();
    }
    let run = runs.iter().filter_map(|key| of.get(*key));
    run.map(|value| steps(value, " && "))
        .find(|run| !run.is_empty())
        .unwrap_or_default()
}

/// Each of `all` as `program` runs it, but for those that `is_kept` leaves out.
fn each(
    all: &Table,
    program: &str,
    [says, runs]: [&[&str]; 2],
    is_kept: impl Fn(&str, &Value) -> bool,
) -> Vec<Found> {
    let all = all.iter().filter(|(name, value)| is_kept(name, value));
    all.filter_map(|(name, value)| {
        Some(Found::new(
            name,
            named(program, name)?,
            does(value, says, runs),
        ))
    })
    .collect()
}

pub(super) fn package(text: &str, beside: &Beside<'_>) -> Option<Vec<Found>> {
    let file = json(text)?;
    let asked = file.get("packageManager").and_then(Value::as_str);
    let asked = asked.and_then(|it| it.split('@').next());
    let program = match asked {
        Some("pnpm") => "pnpm run",
        Some("yarn") => "yarn run",
        Some("bun") => "bun run",
        Some("npm") => "npm run",
        _ if beside.has_above("pnpm-lock.yaml") => "pnpm run",
        _ if beside.has_above("yarn.lock") => "yarn run",
        _ if beside.has_above("bun.lock") || beside.has_above("bun.lockb") => "bun run",
        _ => "npm run",
    };
    let scripts = at(&file, &["scripts"])?;
    // `prebuild` and `postbuild` run with `build`.
    let is_hook = |name: &str| {
        let of = name
            .strip_prefix("pre")
            .or_else(|| name.strip_prefix("post"));
        of.is_some_and(|of| scripts.contains_key(of))
    };
    Some(each(scripts, program, [&[], &[]], |name, value| {
        value.is_string() && !is_hook(name)
    }))
}

pub(super) fn deno(text: &str, _: &Beside<'_>) -> Option<Vec<Found>> {
    let file = json(text)?;
    let kinds: [&[&str]; 2] = [&["description"], &["command"]];
    Some(each(at(&file, &["tasks"])?, "deno task", kinds, |_, _| {
        true
    }))
}

/// What composer runs by itself. <https://getcomposer.org/doc/articles/scripts.md>
const COMPOSER_EVENTS: &[&str] = &[
    "pre-install-cmd",
    "post-install-cmd",
    "pre-update-cmd",
    "post-update-cmd",
    "pre-status-cmd",
    "post-status-cmd",
    "pre-archive-cmd",
    "post-archive-cmd",
    "pre-autoload-dump",
    "post-autoload-dump",
    "post-root-package-install",
    "post-create-project-cmd",
    "pre-operations-exec",
    "pre-package-install",
    "post-package-install",
    "pre-package-update",
    "post-package-update",
    "pre-package-uninstall",
    "post-package-uninstall",
    "init",
    "command",
    "pre-file-download",
    "post-file-download",
    "pre-command-run",
    "pre-pool-create",
];

pub(super) fn composer(text: &str, _: &Beside<'_>) -> Option<Vec<Found>> {
    let file = json(text)?;
    let scripts = at(&file, &["scripts"])?;
    let mut all = each(scripts, "composer run", [&[], &[]], |name, _| {
        !COMPOSER_EVENTS.contains(&name)
    });
    for found in &mut all {
        let said = at(&file, &["scripts-descriptions"]).and_then(|all| all.get(&found.name));
        if let Some(said) = said.and_then(Value::as_str) {
            said.clone_into(&mut found.does);
        }
    }
    Some(all)
}

pub(super) fn taskfile(text: &str, _: &Beside<'_>) -> Option<Vec<Found>> {
    let file = yaml(text)?;
    let kinds: [&[&str]; 2] = [&["desc", "summary"], &["cmd", "cmds", "deps"]];
    Some(each(
        at(&file, &["tasks"])?,
        "task",
        kinds,
        |name, value| {
            // `*` stands for what the person types there.
            !is(value, "internal") && !name.contains('*')
        },
    ))
}

pub(super) fn mise(text: &str, _: &Beside<'_>) -> Option<Vec<Found>> {
    let file = toml(text)?;
    let kinds: [&[&str]; 2] = [&["description"], &["run", "depends"]];
    Some(each(
        at(&file, &["tasks"])?,
        "mise run",
        kinds,
        |_, value| !is(value, "hide"),
    ))
}

/// One file of a folder such as `mise-tasks`, whose name is the script's. What it says of itself is
/// in comments such as `#MISE description="Build it"`.
pub(super) fn mise_file(text: &str, beside: &Beside<'_>) -> Option<Vec<Found>> {
    // One that no program runs is only beside the others, such as a README.
    if !text.starts_with("#!") {
        return None;
    }
    let (_, name) = beside
        .path
        .split_once("mise-tasks/")
        .or_else(|| beside.path.split_once("tasks/"))?;
    let name = name.replace('/', ":");
    let name = name.strip_suffix(":_default").unwrap_or(&name);
    let mut said = String::new();
    for line in text.lines().take(50) {
        let comment = line.trim_start_matches(['#', '/', '-', ' ', '[']);
        let Some(line) = comment
            .strip_prefix("MISE]")
            .or_else(|| comment.strip_prefix("MISE"))
        else {
            continue;
        };
        if let Some(line) = toml(line) {
            let line = Value::Object(line);
            if is(&line, "hide") {
                return None;
            }
            if let Some(it) = self::text(&line, "description") {
                it.clone_into(&mut said);
            }
        }
    }
    if said.is_empty() {
        beside.path.clone_into(&mut said);
    }
    Some(vec![Found::new(name, named("mise run", name)?, said)])
}

fn pixi_tasks(file: &Table) -> Vec<Found> {
    let kinds: [&[&str]; 2] = [&["description"], &["cmd", "depends-on", "depends_on"]];
    let features = at(file, &["feature"]).into_iter().flat_map(Table::values);
    let own = features.filter_map(|it| it.get("tasks")?.as_object());
    let all = at(file, &["tasks"]).into_iter().chain(own);
    let all = all.flat_map(|tasks| {
        each(tasks, "pixi run", kinds, |name, _| {
            // Pixi lists none that begins so either.
            !name.starts_with('_')
        })
    });
    let mut known = std::collections::HashSet::new();
    all.filter(|it| known.insert(it.name.clone())).collect()
}

pub(super) fn pixi(text: &str, _: &Beside<'_>) -> Option<Vec<Found>> {
    Some(pixi_tasks(&toml(text)?))
}

pub(super) fn pyproject(text: &str, beside: &Beside<'_>) -> Option<Vec<Found>> {
    let file = toml(text)?;
    let tool = at(&file, &["tool"])?;
    // Poe and taskipy are in the environment of the project, which these go into.
    let into = match () {
        () if beside.has_above("uv.lock") => "uv run ",
        () if beside.has_above("poetry.lock") => "poetry run ",
        () if beside.has_above("pdm.lock") => "pdm run ",
        () => "",
    };
    let is_open = |name: &str, _: &Value| !name.starts_with('_');
    let mut all = Vec::new();
    if let Some(tasks) = at(tool, &["poe", "tasks"]) {
        let kinds: [&[&str]; 2] = [
            &["help"],
            &["cmd", "shell", "script", "sequence", "ref", "expr"],
        ];
        all.extend(each(tasks, &format!("{into}poe"), kinds, is_open));
    }
    if let Some(tasks) = at(tool, &["pdm", "scripts"]) {
        let kinds: [&[&str]; 2] = [&["help"], &["cmd", "shell", "call", "composite"]];
        all.extend(each(tasks, "pdm run", kinds, is_open));
    }
    for (environment, of) in at(tool, &["hatch", "envs"]).into_iter().flatten() {
        let Some(tasks) = of.get("scripts").and_then(Value::as_object) else {
            continue;
        };
        for mut found in each(tasks, "hatch run", [&[], &[]], is_open) {
            if environment != "default" {
                found.name = format!("{environment}:{}", found.name);
                let Some(command) = named("hatch run", &found.name) else {
                    continue;
                };
                found.command = command;
            }
            all.push(found);
        }
    }
    if let Some(tasks) = at(tool, &["taskipy", "tasks"]) {
        let program = format!("{into}task");
        all.extend(each(tasks, &program, [&["help"], &["cmd"]], is_open));
    }
    if let Some(pixi) = at(tool, &["pixi"]) {
        all.extend(pixi_tasks(pixi));
    }
    Some(all)
}

pub(super) fn cargo(text: &str, _: &Beside<'_>) -> Option<Vec<Found>> {
    let file = toml(text)?;
    let aliases = at(&file, &["alias"])?.iter();
    let all = aliases.filter_map(|(name, value)| {
        let does = format!("cargo {}", steps(value, " "));
        Some(Found::new(name, named("cargo", name)?, does))
    });
    Some(all.collect())
}

pub(super) fn cargo_make(text: &str, _: &Beside<'_>) -> Option<Vec<Found>> {
    let file = toml(text)?;
    let kinds: [&[&str]; 2] = [&["description"], &["script", "command", "dependencies"]];
    Some(each(
        at(&file, &["tasks"])?,
        "cargo make",
        kinds,
        |_, value| !is(value, "private") && !is(value, "disabled"),
    ))
}
