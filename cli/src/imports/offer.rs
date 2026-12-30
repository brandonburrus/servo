//! What there is to bring, against what Servo has, and writing what was chosen of it.

use std::collections::{BTreeMap, BTreeSet};

use async_trait::async_trait;
use serde_json::{Value, json};
use servo_agent_plugin_context_files::shown_lines;
use servo_agent_sdk::{
    Error, ImportOffer, ImportReport, ImportRow, ImportState, ImportWhole, Result, joined,
};

use super::found::{Counted, Instructions, Left, Setup, What};
use super::rules::Effect;
use super::servers::{Refused, Server};
use super::state::{State, copied, diff, with_copied};
use super::{Tool, writing};
use crate::manager::finished;

/// What Servo has now.
#[derive(Clone, Debug, Default)]
pub(super) struct Present {
    /// The person's own config files, the lowest first.
    pub(super) configs: Vec<Value>,
    /// The text of their `AGENTS.md`.
    pub(super) agents: Option<String>,
    pub(super) state: State,
    /// Whether a key can be stored. It is only known when there is one.
    pub(super) keeps_keys: bool,
}

impl Present {
    fn has(&self, path: &[&str]) -> bool {
        let there = |config: &Value| {
            path.iter()
                .try_fold(config, |at, key| at.get(key))
                .is_some()
        };
        self.configs.iter().any(there)
    }

    /// How much of a file of instructions the config has the model shown.
    fn limits(&self) -> [Option<usize>; 2] {
        ["max_context_read_tokens", "max_context_read_lines"].map(|key| {
            let set = |config: &Value| config.get("context_files")?.get(key)?.as_u64();
            let set = self.configs.iter().rev().find_map(set)?;
            usize::try_from(set).ok()
        })
    }
}

/// What a row brings.
#[derive(Clone, Debug)]
pub(super) enum Part {
    Nothing,
    Instructions(Tool, Instructions),
    Servers(Tool, Vec<Server>),
    Commands(Effect, Vec<String>),
}

/// The list, with what each of its rows brings.
#[derive(Clone)]
pub(super) struct Offer {
    pub(super) rows: Vec<ImportRow>,
    pub(super) parts: Vec<Part>,
    pub(super) present: Present,
    pub(super) said: Option<String>,
    /// The words of everything that can be chosen, for the next time.
    pub(super) seen: BTreeSet<String>,
    pub(super) today: jiff::civil::Date,
    pub(super) places: writing::Places,
}

const WORKS: &str = "Works already";
const NOT_COPIED: &str = "Not copied";
/// How many names a line of details has.
const NAMED: usize = 12;

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// The first of `names`, and how many more there are.
fn some_of(names: &[String]) -> String {
    match names.len() > NAMED {
        false => names.join(", "),
        true => format!(
            "{}, and {} more",
            names[..NAMED].join(", "),
            names.len() - NAMED
        ),
    }
}

/// `day`, which is written `2026-12-30`, as a person says it.
fn spoken(day: &str, today: jiff::civil::Date) -> String {
    match day.parse::<jiff::civil::Date>() {
        Ok(day) if day.year() == today.year() => day.strftime("%B %-d").to_string(),
        Ok(day) => day.strftime("%B %-d, %Y").to_string(),
        Err(_) => day.to_owned(),
    }
}

struct Listing<'a> {
    present: &'a Present,
    rows: Vec<ImportRow>,
    parts: Vec<Part>,
    seen: BTreeSet<String>,
    /// How much of what can be chosen was on no earlier list.
    news: usize,
    /// Names of what Servo has, by what they are.
    has: BTreeMap<&'static str, Vec<String>>,
}

impl Listing<'_> {
    fn is_again(&self) -> bool {
        !self.present.state.day.is_empty()
    }

    fn put(&mut self, row: ImportRow, part: Part) {
        self.rows.push(row);
        self.parts.push(part);
    }

    /// Whether `word` was on an earlier list. It is on this one either way.
    fn was_seen(&mut self, word: String) -> bool {
        let seen = self.present.state.seen.contains(&word);
        self.seen.insert(word);
        seen
    }

    fn instructions(&mut self, tool: Tool, found: &Instructions, texts: &[(Tool, String)]) {
        const NAME: &str = "Instructions";
        let agents = self.present.agents.as_deref().unwrap_or_default();
        let lines = plural(found.text.lines().count(), "line", "lines");
        let from = found.from.join(", ");
        let row = |state| ImportRow::new(tool.name(), NAME, state);
        if let Some((other, _)) = texts.iter().find(|(_, text)| *text == found.text) {
            if !self.is_again() {
                let note = format!("the same text as {}'s", other.name());
                self.put(row(ImportState::Works).with_note(note), Part::Nothing);
            }
            return;
        }
        let part = Part::Instructions(tool, found.clone());
        let seen = self.was_seen(format!("{} instructions", tool.word()));
        let brought = self.present.state.texts.get(tool.word());
        let mut details = vec![
            "Added to the end of ~/.servo/AGENTS.md, between two comments that name the source \
             and the day."
                .to_owned(),
        ];
        let files = files_named(&found.text);
        if !files.is_empty() && tool == Tool::Claude {
            let which = some_of(&files);
            details.push(format!("It names {which}, which is not copied along."));
        }
        match copied(agents, tool) {
            Some(now) if now == found.text => self.keeps("instructions", tool.name()),
            // Nothing changed there, so the person's changes here stand.
            Some(_) if brought == Some(&found.text) => self.keeps("instructions", tool.name()),
            Some(now) => {
                self.news += 1;
                let (changes, count) = diff(now, &found.text);
                // What the person changed here is not a change there.
                let count = brought.map_or(count, |brought| diff(brought, &found.text).1);
                let note = format!("{} changed there", plural(count, "line", "lines"));
                let warning = (brought.map(String::as_str) != Some(now)).then(|| {
                    "You changed the copied instructions in Servo. Bringing them again \
                     replaces your changes."
                        .to_owned()
                });
                let details =
                    vec!["They take the place of what came from there before.".to_owned()];
                let row = row(ImportState::Ticked)
                    .with_note(note)
                    .with_details(details)
                    .with_warning(warning)
                    .with_whole(Some(ImportWhole::Changes(changes)));
                self.put(row, part);
            }
            None if agents.contains(&found.text) => self.keeps("instructions", tool.name()),
            None => {
                let state = match seen {
                    true => ImportState::Unticked,
                    false => ImportState::Ticked,
                };
                self.news += usize::from(!seen);
                if seen {
                    details.push(match brought {
                        Some(_) => "Not ticked: you took them out of Servo.".to_owned(),
                        None => LEFT_OUT.to_owned(),
                    });
                }
                let row = row(state)
                    .with_note(format!("{from}, {lines}"))
                    .with_details(details)
                    .with_whole(Some(ImportWhole::Text(found.text.clone())));
                self.put(row, part);
            }
        }
    }

    fn keeps(&mut self, what: &'static str, name: &str) {
        self.has.entry(what).or_default().push(name.to_owned());
    }

    fn servers(&mut self, setup: &Setup, all: &[(Tool, Server)]) {
        let tool = setup.tool;
        let (mut plain, mut same) = (Vec::new(), Vec::new());
        let mut changed = Vec::new();
        let mut keyless = Vec::new();
        for server in &setup.servers {
            let others = || {
                let others = all.iter().filter(|(_, other)| other.name == server.name);
                others.filter(|(other, _)| *other != tool)
            };
            let before = all.iter().take_while(|(other, _)| *other != tool);
            let twin = before
                .filter(|(_, other)| other.is_same(server))
                .map(|(other, _)| other.name())
                .next();
            if let Some(twin) = twin {
                same.push(format!("{} of {twin}", server.name));
                continue;
            }
            if self.present.has(&["mcp", "servers", &server.name]) {
                match self.present.state.server(tool, &server.name) {
                    Some(brought) if *brought != server.shape() => {
                        changed.push(server.name.clone());
                    }
                    _ => self.keeps("servers", &server.name),
                }
                continue;
            }
            if server.keys() > 0 && !self.present.keeps_keys {
                keyless.push(Refused {
                    name: server.name.clone(),
                    why: "there is no keychain for its keys".to_owned(),
                });
                continue;
            }
            let seen = self.was_seen(format!("{} server {}", tool.word(), server.name));
            let conflict = others().any(|(_, other)| !other.is_same(server));
            let first = all.iter().find(|(_, other)| other.name == server.name);
            let is_first = first.is_some_and(|(first, _)| *first == tool);
            if !(server.off || server.limited || conflict || seen) {
                plain.push(server.clone());
                continue;
            }
            self.news += usize::from(!seen);
            let mut details = server_details(std::slice::from_ref(server));
            let mut state = ImportState::Ticked;
            let mut unticked = |why: &str| {
                state = ImportState::Unticked;
                details.push(format!("Not ticked: {why}"));
            };
            if server.off {
                unticked("it is switched off there.");
            }
            if server.limited {
                unticked("only some of its tools are used there, and Servo has all of them.");
            }
            if seen {
                unticked("you left it out last time.");
            }
            if conflict {
                match is_first {
                    true => {}
                    false => unticked("another tool has a different server of this name."),
                }
                details.push(format!("Only one server can be called {}.", server.name));
            }
            let row = ImportRow::new(tool.name(), "MCP server", state)
                .with_note(format!("{}  {}", server.name, server.target()))
                .with_details(details)
                .with_one_of(conflict.then(|| server.name.clone()));
            self.put(row, Part::Servers(tool, vec![server.clone()]));
        }
        if !plain.is_empty() {
            self.news += plain.len();
            let names: Vec<String> = plain.iter().map(|server| server.name.clone()).collect();
            let name = plural(plain.len(), "MCP server", "MCP servers");
            let row = ImportRow::new(tool.name(), name, ImportState::Ticked)
                .with_note(names.join(", "))
                .with_details(server_details(&plain));
            self.put(row, Part::Servers(tool, plain));
        }
        if !same.is_empty() && !self.is_again() {
            let name = plural(same.len(), "MCP server", "MCP servers");
            let row = ImportRow::new(tool.name(), name, ImportState::Works)
                .with_note(format!("the same as {}", same.join(", ")));
            self.put(row, Part::Nothing);
        }
        if !changed.is_empty() {
            let name = plural(changed.len(), "MCP server", "MCP servers");
            let row = ImportRow::new(tool.name(), name, ImportState::NotCopied)
                .with_note(format!("{} changed there", joined(&changed)))
                .with_details(vec![
                    "Servo keeps the one it has. Take it out with servo mcp rm to bring the new \
                     one."
                        .to_owned(),
                ]);
            self.put(row, Part::Nothing);
        }
        for Refused { name, why } in setup.refused.iter().chain(&keyless) {
            let seen = self.was_seen(format!("{} refused {name}", tool.word()));
            if self.is_again() && seen {
                continue;
            }
            let row = ImportRow::new(tool.name(), "MCP server", ImportState::NotCopied)
                .with_note(format!("{name}  {why}"));
            self.put(row, Part::Nothing);
        }
    }

    fn commands(&mut self, setup: &Setup, listed: &mut BTreeSet<(Effect, String)>) {
        let tool = setup.tool;
        for effect in Effect::ALL {
            let (mut new, mut left_out) = (Vec::new(), Vec::new());
            for (_, glob) in setup.rules.copied.iter().filter(|(of, _)| *of == effect) {
                if !listed.insert((effect, glob.clone())) {
                    continue;
                }
                if self.present.has(&["permissions", "commands", glob]) {
                    self.keeps("command rules", glob);
                    continue;
                }
                let word = format!("{} {} {glob}", tool.word(), effect.as_str());
                match self.was_seen(word) {
                    true => left_out.push(glob.clone()),
                    false => new.push(glob.clone()),
                }
            }
            self.news += new.len();
            for (globs, seen) in [(new, false), (left_out, true)] {
                if globs.is_empty() {
                    continue;
                }
                let what = effect.commands();
                let name = match effect {
                    Effect::Ask => {
                        format!("{} {what}", plural(globs.len(), "command", "commands"))
                    }
                    _ => {
                        let commands = if globs.len() == 1 {
                            "command"
                        } else {
                            "commands"
                        };
                        format!("{} {what} {commands}", globs.len())
                    }
                };
                let mut details = vec!["Added to permissions in the config.".to_owned()];
                if effect == Effect::Allow {
                    details.push(
                        "Not ticked: these would run without a question, and auto mode already \
                         covers most of them."
                            .to_owned(),
                    );
                } else if seen {
                    details.push(LEFT_OUT.to_owned());
                }
                let state = match effect {
                    Effect::Allow => ImportState::Unticked,
                    _ if seen => ImportState::Unticked,
                    _ => ImportState::Ticked,
                };
                let row = ImportRow::new(tool.name(), name, state)
                    .with_note(globs.join(", "))
                    .with_details(details)
                    .with_whole(Some(ImportWhole::Text(globs.join("\n"))));
                self.put(row, Part::Commands(effect, globs));
            }
        }
    }

    /// What needs no copy, of all the tools together.
    fn works(&mut self, setups: &[Setup]) {
        let counted: Vec<Counted> = setups
            .iter()
            .flat_map(|setup| &setup.works)
            .copied()
            .collect();
        let mut names = Vec::new();
        for one in ["skill", "agent"] {
            let kind = counted.iter().filter(|counted| counted.one == one);
            let sum = kind.clone().map(|counted| counted.count).sum();
            if let Some(first) = kind.clone().next() {
                names.push(
                    Counted {
                        count: sum,
                        ..*first
                    }
                    .text(),
                );
            }
        }
        if !names.is_empty() {
            let row = ImportRow::new(WORKS, names.join(", "), ImportState::Works)
                .with_note("read where they are".to_owned());
            self.put(row, Part::Nothing);
        }
        for (what, names) in std::mem::take(&mut self.has) {
            let (one, many) = match what {
                "instructions" => ("Instructions", "Instructions"),
                "servers" => ("MCP server", "MCP servers"),
                _ => ("Command rule", "Command rules"),
            };
            let name = if names.len() == 1 { one } else { many };
            let row = ImportRow::new(WORKS, name, ImportState::Works)
                .with_note(format!("in Servo already: {}", names.join(", ")))
                .with_details(vec!["What Servo has stays as it is.".to_owned()]);
            self.put(row, Part::Nothing);
        }
    }

    /// What stays behind, with what is the same of several tools in one row.
    fn left(&mut self, setups: &[Setup]) {
        let mut rows: Vec<(Left, Vec<(Tool, Left)>)> = Vec::new();
        for (tool, left) in setups
            .iter()
            .flat_map(|setup| setup.left.iter().map(|left| (setup.tool, left)))
        {
            let what = match &left.what {
                What::Counted(counted) => counted.one,
                What::Named(name) => name,
            };
            let seen = self.was_seen(format!("{} left {what}: {}", tool.word(), left.why));
            if self.is_again() && seen {
                continue;
            }
            let same = |(other, _): &&mut (Left, Vec<(Tool, Left)>)| {
                let kind = match (&other.what, &left.what) {
                    (What::Counted(one), What::Counted(other)) => one.one == other.one,
                    (one, other) => one == other,
                };
                kind && other.why == left.why
            };
            match rows.iter_mut().find(same) {
                Some((sum, of)) => {
                    if let (What::Counted(sum), What::Counted(more)) = (&mut sum.what, &left.what) {
                        sum.count += more.count;
                    }
                    of.push((tool, left.clone()));
                }
                None => rows.push((left.clone(), vec![(tool, left.clone())])),
            }
        }
        for (sum, of) in rows {
            let name = match &sum.what {
                What::Counted(counted) => counted.text(),
                What::Named(name) => name.clone(),
            };
            let details = of.iter().map(|(tool, left)| {
                let what = match (&left.what, left.items.is_empty()) {
                    (What::Counted(counted), true) => counted.text(),
                    (What::Named(_), true) => String::new(),
                    (_, false) => some_of(&left.items),
                };
                match what.is_empty() {
                    true => format!("From {}.", tool.name()),
                    false => format!("{}: {what}", tool.name()),
                }
            });
            let whole = of
                .iter()
                .any(|(_, left)| left.items.len() > NAMED)
                .then(|| {
                    let items = of.iter().flat_map(|(_, left)| &left.items);
                    ImportWhole::Text(items.cloned().collect::<Vec<_>>().join("\n"))
                });
            let row = ImportRow::new(NOT_COPIED, name, ImportState::NotCopied)
                .with_note(sum.why.clone())
                .with_details(details.collect())
                .with_whole(whole);
            self.put(row, Part::Nothing);
        }
    }
}

const LEFT_OUT: &str = "Not ticked: you left them out last time.";

/// The files that `text` names as `@path`, which Claude Code reads along with it.
fn files_named(text: &str) -> Vec<String> {
    let words = text.lines().flat_map(str::split_whitespace);
    let named = words.filter_map(|word| word.strip_prefix('@'));
    let files = named.filter(|name| name.contains('/') || name.ends_with(".md"));
    files.map(|name| format!("@{name}")).collect()
}

fn server_details(servers: &[Server]) -> Vec<String> {
    let keys: usize = servers.iter().map(Server::keys).sum();
    let mut said = "Added to mcp.servers in the config.".to_owned();
    match keys {
        0 => {}
        1 => said.push_str(" 1 value goes to the keychain, and the config only names it."),
        _ => said.push_str(&format!(
            " {keys} values go to the keychain, and the config only names them."
        )),
    }
    let them = if servers.len() == 1 { "it" } else { "them" };
    let mut details = vec![said, format!("New sessions start with {them}.")];
    for server in servers {
        for note in &server.notes {
            details.push(format!("{}: {note}", server.name));
        }
    }
    details
}

impl Offer {
    pub(super) fn of(
        setups: &[Setup],
        present: Present,
        today: jiff::civil::Date,
        places: writing::Places,
    ) -> Self {
        let mut listing = Listing {
            present: &present,
            rows: Vec::new(),
            parts: Vec::new(),
            seen: present.state.seen.clone(),
            news: 0,
            has: BTreeMap::new(),
        };
        let all: Vec<(Tool, Server)> = setups
            .iter()
            .flat_map(|setup| setup.servers.iter().map(|server| (setup.tool, server.clone())))
            // One without a place for its keys is not copied, so it is in nobody's way.
            .filter(|(_, server)| server.keys() == 0 || present.keeps_keys)
            .collect();
        let mut texts = Vec::new();
        let mut commands = BTreeSet::new();
        for setup in setups {
            if let Some(found) = &setup.instructions {
                listing.instructions(setup.tool, found, &texts);
                texts.push((setup.tool, found.text.clone()));
            }
            listing.servers(setup, &all);
            listing.commands(setup, &mut commands);
        }
        // A second time is about what is new.
        if !listing.is_again() {
            listing.works(setups);
        }
        listing.left(setups);
        let Listing {
            rows,
            parts,
            seen,
            news,
            ..
        } = listing;
        let said = (!present.state.day.is_empty()).then(|| {
            let day = spoken(&present.state.day, today);
            match news {
                0 => format!("Nothing is new since your import on {day}."),
                1 => format!("1 thing is new since your import on {day}."),
                _ => format!("{news} things are new since your import on {day}."),
            }
        });
        Self {
            rows,
            parts,
            said,
            seen,
            today,
            places,
            present,
        }
    }

    /// The rows at `chosen` that can be brought, each once, and one of those that exclude
    /// each other.
    pub(super) fn picked(&self, chosen: &[usize]) -> Vec<usize> {
        let mut taken = BTreeSet::new();
        let chosen: BTreeSet<usize> = chosen.iter().copied().collect();
        let mut picked = Vec::new();
        for at in chosen {
            let Some(row) = self.rows.get(at).filter(|row| row.can_be_chosen()) else {
                continue;
            };
            if row.one_of.as_ref().is_none_or(|word| taken.insert(word)) {
                picked.push(at);
            }
        }
        picked
    }

    /// The person's `AGENTS.md` with the instructions of the rows at `picked`.
    pub(super) fn agents_with(&self, picked: &[usize]) -> Option<String> {
        let day = self.today.to_string();
        let mut text = self.present.agents.clone().unwrap_or_default();
        let mut any = false;
        for part in picked.iter().map(|&at| &self.parts[at]) {
            if let Part::Instructions(tool, found) = part {
                text = with_copied(&text, *tool, &found.from, &day, &found.text);
                any = true;
            }
        }
        any.then_some(text)
    }

    /// The commands of the rows at `picked`, each with the hardest of what they say.
    pub(super) fn commands_of(&self, picked: &[usize]) -> BTreeMap<String, Effect> {
        let mut commands: BTreeMap<String, Effect> = BTreeMap::new();
        for part in picked.iter().map(|&at| &self.parts[at]) {
            if let Part::Commands(effect, globs) = part {
                for glob in globs {
                    let is = commands.entry(glob.clone()).or_insert(*effect);
                    *is = (*is).max(*effect);
                }
            }
        }
        commands
    }

    pub(super) fn servers_of(&self, picked: &[usize]) -> Vec<&Server> {
        let parts = picked.iter().map(|&at| &self.parts[at]);
        let servers = parts.filter_map(|part| match part {
            Part::Servers(_, servers) => Some(servers),
            _ => None,
        });
        servers.flatten().collect()
    }

    /// The edits of the config that bring `commands` and `servers`.
    pub(super) fn edits(
        commands: &BTreeMap<String, Effect>,
        servers: &[(String, Value)],
    ) -> Vec<(Vec<String>, Value)> {
        let key = |path: [&str; 3]| path.map(str::to_owned).to_vec();
        let servers = servers
            .iter()
            .map(|(name, entry)| (key(["mcp", "servers", name]), entry.clone()));
        let commands = commands.iter().map(|(glob, effect)| {
            let path = key(["permissions", "commands", glob]);
            (path, json!(effect.as_str()))
        });
        servers.chain(commands).collect()
    }
}

#[async_trait]
impl ImportOffer for Offer {
    fn rows(&self) -> &[ImportRow] {
        &self.rows
    }

    fn said(&self) -> Option<String> {
        self.said.clone()
    }

    fn warning(&self, chosen: &[usize]) -> Option<String> {
        let text = self.agents_with(&self.picked(chosen))?;
        let [tokens, lines] = self.present.limits();
        let (shown, total) = shown_lines(&text, tokens, lines);
        (shown < total).then(|| {
            format!(
                "~/.servo/AGENTS.md would have {total} lines, and the model sees the first \
                 {shown}."
            )
        })
    }

    async fn bring(&self, chosen: &[usize]) -> Result<ImportReport> {
        let offer = self.clone();
        let picked = self.picked(chosen);
        let work = tokio::task::spawn_blocking(move || {
            writing::bring(&offer, &picked)
                .map_err(|fail| Error::Other(format!("{}; {}", fail.message(), fail.hint())))
        });
        finished("the import", work).await
    }
}
