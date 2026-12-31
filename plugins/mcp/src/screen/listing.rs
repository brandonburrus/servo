//! What the `/mcp` page shows: the rows, and what is behind each.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use rmcp::model::Tool;
use serde_json::Value;
use servo_agent_sdk::{
    Browser, BrowserCell, BrowserColumn, BrowserRow, BrowserRowKind, BrowserSource, BrowserView,
    CommandSpec, ConfigScope, Page, PageAction, PageKey, PagePart, Role, Sheet, joined,
};

use crate::config::{Entry, ServerDef, Transport};
use crate::error::{Kind, McpError};
use crate::escape::{escape, escape_line};
use crate::offers::{Offers, PromptInfo, ResourceInfo};
use crate::prompts;
use crate::render::size_text;

/// The title of the page, which every path on it starts with.
pub(super) const TITLE: &str = "MCP servers";

/// What can be done, as [`PageAction::id`] has it.
pub(super) mod act {
    pub(crate) const ADD: &str = "add";
    pub(crate) const LOG_IN: &str = "log_in";
    pub(crate) const LOG_OUT: &str = "log_out";
    pub(crate) const TRY_AGAIN: &str = "try_again";
    pub(crate) const REVIEW: &str = "review";
    pub(crate) const TURN_ON: &str = "turn_on";
    pub(crate) const TURN_OFF: &str = "turn_off";
    pub(crate) const RESTART: &str = "restart";
    pub(crate) const REMOVE: &str = "remove";
    pub(crate) const USE: &str = "use";
    pub(crate) const VIEW: &str = "view";
}

/// How a server stands.
#[derive(Clone, Debug)]
pub(super) enum State {
    Starting,
    Ready(Arc<Vec<Tool>>),
    NeedsLogin,
    NeedsApproval,
    Failed(McpError),
    Off,
    /// It was changed, and the turn that runs still goes by what was there before.
    Changed,
}

/// Where a server is in the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Group {
    NeedsYou,
    Ready,
    Off,
}

impl Group {
    const ALL: [Self; 3] = [Self::NeedsYou, Self::Ready, Self::Off];

    fn name(self) -> &'static str {
        match self {
            Self::NeedsYou => "Needs you",
            Self::Ready => "Ready",
            Self::Off => "Off",
        }
    }
}

impl State {
    /// The group it belongs in, or `None` where it stays in the one it was in: a row does not
    /// move while its server starts.
    pub(super) fn group(&self) -> Option<Group> {
        match self {
            Self::Starting | Self::Changed => None,
            Self::Ready(_) => Some(Group::Ready),
            Self::NeedsLogin | Self::NeedsApproval | Self::Failed(_) => Some(Group::NeedsYou),
            Self::Off => Some(Group::Off),
        }
    }

    fn sign(&self) -> (&'static str, Role) {
        match self {
            Self::Ready(_) => ("✓", Role::Accent),
            Self::Starting | Self::Changed => ("◜", Role::Queued),
            Self::NeedsLogin | Self::NeedsApproval => ("!", Role::Warn),
            Self::Failed(_) => ("✗", Role::Alert),
            Self::Off => ("–", Role::Faint),
        }
    }

    fn words(&self) -> String {
        match self {
            Self::Ready(tools) if tools.len() == 1 => "1 tool".to_owned(),
            Self::Ready(tools) => format!("{} tools", tools.len()),
            Self::Starting => "Starting".to_owned(),
            Self::Changed => "Waiting for the turn to end".to_owned(),
            Self::NeedsLogin => "Needs a login".to_owned(),
            Self::NeedsApproval => "Needs approval".to_owned(),
            Self::Failed(_) => "Did not start".to_owned(),
            Self::Off => "Off".to_owned(),
        }
    }
}

/// One server, as the page shows it.
#[derive(Clone, Debug)]
pub(super) struct Shown {
    pub(super) entry: Entry,
    pub(super) state: State,
    pub(super) group: Group,
    pub(super) offers: Arc<Offers>,
    /// Whether a login is stored for it.
    pub(super) logged_in: bool,
    /// The files whose definitions of it are not used.
    pub(super) also_in: Vec<String>,
}

/// A resource whose text is on the page.
#[derive(Clone, Debug)]
pub(super) struct Viewed {
    pub(super) id: String,
    pub(super) text: String,
}

/// What a row is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Thing {
    Label,
    Server(usize),
    Tool(usize, usize),
    Prompt(usize, usize),
    Resource(usize, usize),
}

/// The page as it is at one moment.
#[derive(Clone)]
pub(super) struct Listing {
    servers: Vec<Shown>,
    viewed: Option<Viewed>,
    rows: Vec<(String, Thing)>,
}

impl Listing {
    /// The page of `servers`, which stand in their groups and there by name.
    pub(super) fn new(servers: BTreeMap<String, Shown>, viewed: Option<Viewed>) -> Self {
        let mut servers: Vec<Shown> = servers.into_values().collect();
        servers.sort_by_key(|server| server.group);
        let mut rows = Vec::new();
        for group in Group::ALL {
            let mut of_group = servers
                .iter()
                .enumerate()
                .filter(|(_, server)| server.group == group)
                .peekable();
            if of_group.peek().is_some() {
                rows.push((String::new(), Thing::Label));
            }
            rows.extend(of_group.map(|(at, server)| (id_of(server.name()), Thing::Server(at))));
        }
        for (at, server) in servers.iter().enumerate() {
            let State::Ready(tools) = &server.state else {
                continue;
            };
            let name = server.name();
            let tools = tools.iter().enumerate();
            let tools =
                tools.map(|(n, tool)| (format!("tool {name} {}", tool.name), Thing::Tool(at, n)));
            let prompts = server.offers.prompts.iter().enumerate();
            let prompts = prompts.map(|(n, prompt)| {
                (
                    format!("prompt {name} {}", prompt.name),
                    Thing::Prompt(at, n),
                )
            });
            let resources = server.offers.resources.iter().enumerate();
            let resources = resources.map(|(n, resource)| {
                (
                    format!("resource {name} {}", resource.uri),
                    Thing::Resource(at, n),
                )
            });
            for kind in [
                tools.collect::<Vec<_>>(),
                prompts.collect(),
                resources.collect(),
            ] {
                // A server that lists one thing twice has it once here.
                let mut seen = HashSet::new();
                if !kind.is_empty() {
                    rows.push((String::new(), Thing::Label));
                }
                rows.extend(kind.into_iter().filter(|(id, _)| seen.insert(id.clone())));
            }
        }
        Self {
            servers,
            viewed,
            rows,
        }
    }

    /// What the row with this id is.
    pub(super) fn thing(&self, id: &str) -> Option<Thing> {
        let row = self
            .rows
            .iter()
            .find(|(row, _)| row == id && !id.is_empty());
        row.map(|(_, thing)| *thing)
    }

    /// The server that `thing` is, or is of.
    pub(super) fn server(&self, thing: Thing) -> Option<&Shown> {
        match thing {
            Thing::Label => None,
            Thing::Server(at)
            | Thing::Tool(at, _)
            | Thing::Prompt(at, _)
            | Thing::Resource(at, _) => self.servers.get(at),
        }
    }

    /// What is typed for it, up to where the person goes on.
    pub(super) fn typed(&self, thing: Thing) -> Option<String> {
        let server = self.server(thing)?;
        match thing {
            Thing::Prompt(_, n) => spelled(server.name(), &server.offers.prompts[n]),
            _ => None,
        }
    }

    /// The address of a resource that can be read as it is.
    pub(super) fn readable(&self, thing: Thing) -> Option<&str> {
        let Thing::Resource(at, n) = thing else {
            return None;
        };
        let resource = &self.servers.get(at)?.offers.resources[n];
        (!resource.template).then_some(resource.uri.as_str())
    }

    /// The page, which opens on the server called `on`.
    pub(super) fn page(&self, on: Option<&str>) -> Page {
        let mut rows: Vec<BrowserRow> = Vec::with_capacity(self.rows.len());
        let mut label = None;
        let mut places = vec![0; self.servers.len()];
        for (at, (id, thing)) in self.rows.iter().enumerate() {
            if *thing == Thing::Label {
                label = Some(at);
                rows.push(self.label(at, &places));
                continue;
            }
            if let Thing::Server(server) = thing {
                places[*server] = at;
            }
            let row = self.row(*thing).with_id(id.clone()).with_under(label);
            rows.push(match thing {
                Thing::Server(_) => row,
                _ => row.with_within(self.place(*thing, &places)),
            });
        }
        let start = on.map(id_of);
        let start = start.and_then(|on| self.rows.iter().position(|(id, _)| *id == on));
        let empty = vec![
            PagePart::text("You have no MCP servers yet."),
            PagePart::text(""),
            PagePart::note(
                "A server gives the model tools for something outside your project, such as your \
                 issues or a database.",
            ),
        ];
        let add = match self.servers.is_empty() {
            true => "Add the first one",
            false => "Add",
        };
        let browser = Browser::new(
            vec![BrowserView::new("Servers", vec![0])],
            vec![BrowserColumn::new("State")],
            rows,
        )
        .with_actions(vec![PageAction::new(
            act::ADD,
            Some(PageKey::Letter('a')),
            add,
        )])
        .with_empty(empty)
        .with_start(start.unwrap_or_default());
        Page::browser(TITLE, browser, self.clone())
    }

    fn place(&self, thing: Thing, places: &[usize]) -> Option<usize> {
        match thing {
            Thing::Label | Thing::Server(_) => None,
            Thing::Tool(at, _) | Thing::Prompt(at, _) | Thing::Resource(at, _) => {
                places.get(at).copied()
            }
        }
    }

    /// The name of the group that starts at `at`, which is the kind of what follows it.
    fn label(&self, at: usize, places: &[usize]) -> BrowserRow {
        let next = self
            .rows
            .get(at + 1)
            .map_or(Thing::Label, |(_, next)| *next);
        let name = match next {
            Thing::Server(server) => self.servers[server].group.name(),
            Thing::Tool(..) => "Tools",
            Thing::Prompt(..) => "Prompts",
            Thing::Resource(..) => "Resources",
            Thing::Label => "",
        };
        BrowserRow::new(name, BrowserCell::default(), vec![0])
            .with_kind(BrowserRowKind::Label)
            .with_within(self.place(next, places))
    }

    fn row(&self, thing: Thing) -> BrowserRow {
        let Some(server) = self.server(thing) else {
            return BrowserRow::new("", BrowserCell::default(), vec![0]);
        };
        let name = match thing {
            Thing::Label | Thing::Server(_) => server.name().to_owned(),
            Thing::Tool(_, n) => server.tools()[n].name.to_string(),
            Thing::Prompt(_, n) => server.offers.prompts[n].name.clone(),
            Thing::Resource(_, n) => server.offers.resources[n].label().to_owned(),
        };
        if let Thing::Server(_) = thing {
            let (sign, tone) = server.state.sign();
            return BrowserRow::new(name, BrowserCell::new(sign, tone), vec![0])
                .with_quiet(matches!(server.state, State::Off))
                .with_cells(vec![BrowserCell::new(server.state.words(), Role::Dim)])
                .with_actions(server.actions());
        }
        let mut actions = Vec::new();
        if self.typed(thing).is_some() {
            let label = "Put in prompt";
            actions.push(PageAction::new(act::USE, Some(PageKey::Enter), label));
        }
        if self.readable(thing).is_some() {
            let label = match self.shows(thing) {
                Some(_) => "Hide",
                None => "View",
            };
            actions.push(PageAction::new(
                act::VIEW,
                Some(PageKey::Letter('v')),
                label,
            ));
        }
        BrowserRow::new(escape_line(&name), BrowserCell::default(), vec![0]).with_actions(actions)
    }

    /// The text of the resource, when it is on the page.
    pub(super) fn shows(&self, thing: Thing) -> Option<&str> {
        let viewed = self.viewed.as_ref()?;
        (self.thing(&viewed.id) == Some(thing)).then_some(viewed.text.as_str())
    }

    /// What `thing` says of itself besides its name, for finding it.
    fn about(&self, thing: Thing) -> String {
        let Some(server) = self.server(thing) else {
            return String::new();
        };
        match thing {
            Thing::Label => String::new(),
            Thing::Server(_) => server.entry.def.description.clone().unwrap_or_default(),
            Thing::Tool(_, n) => {
                let tool = &server.tools()[n];
                let title = tool.title.clone().unwrap_or_default();
                format!(
                    "{title}\n{}",
                    tool.description.as_deref().unwrap_or_default()
                )
            }
            Thing::Prompt(_, n) => {
                let prompt = &server.offers.prompts[n];
                let title = prompt.title.as_deref().unwrap_or_default();
                format!("{title}\n{}", prompt.description)
            }
            Thing::Resource(_, n) => {
                let resource = &server.offers.resources[n];
                format!(
                    "{}\n{}\n{}",
                    resource.name, resource.uri, resource.description
                )
            }
        }
    }
}

impl BrowserSource for Listing {
    fn read(&self, row: usize, _: Sheet) -> Vec<PagePart> {
        let Some((_, thing)) = self.rows.get(row) else {
            return Vec::new();
        };
        let Some(server) = self.server(*thing) else {
            return Vec::new();
        };
        match *thing {
            Thing::Label => Vec::new(),
            Thing::Server(_) => server.details(),
            Thing::Tool(_, n) => tool_details(&server.tools()[n]),
            Thing::Prompt(_, n) => prompt_details(server.name(), &server.offers.prompts[n]),
            Thing::Resource(_, n) => {
                resource_details(&server.offers.resources[n], self.shows(*thing))
            }
        }
    }

    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.trim().to_lowercase();
        let rows = self.rows.iter().enumerate();
        let says = rows.filter(|(_, (_, thing))| {
            *thing != Thing::Label
                && (self.row(*thing).text.to_lowercase().contains(&text)
                    || self.about(*thing).to_lowercase().contains(&text))
        });
        says.map(|(at, _)| at).collect()
    }
}

/// The id of the row of the server called `name`.
fn id_of(name: &str) -> String {
    format!("server {name}")
}

impl Shown {
    pub(super) fn name(&self) -> &str {
        &self.entry.def.name
    }

    pub(super) fn is_remote(&self) -> bool {
        !matches!(self.entry.def.transport, Transport::Stdio { .. })
    }

    fn tools(&self) -> &[Tool] {
        match &self.state {
            State::Ready(tools) => tools,
            _ => &[],
        }
    }

    /// What can be done to it, the most likely first.
    fn actions(&self) -> Vec<PageAction> {
        let enter = |id, label| PageAction::new(id, Some(PageKey::Enter), label);
        let more = |id, label| PageAction::new(id, None, label);
        // One of an Agent Plugin, of an editor, of `.mcp.json`, or of the config that tools share has no
        // entry that Servo may change.
        let own = self.entry.def.packaged.is_none() && !self.entry.fixed;
        let mut actions = Vec::new();
        match self.state {
            State::Off if !own => {}
            State::Changed => return actions,
            State::NeedsLogin => actions.push(enter(act::LOG_IN, "Log in")),
            State::Failed(_) => actions.push(enter(act::TRY_AGAIN, "Try again")),
            State::NeedsApproval => actions.push(enter(act::REVIEW, "Review")),
            State::Off => actions.push(enter(act::TURN_ON, "Turn on")),
            State::Ready(_) => actions.push(more(act::RESTART, "Restart")),
            State::Starting => {}
        }
        if own && !matches!(self.state, State::Off | State::NeedsApproval) {
            actions.push(more(act::TURN_OFF, "Turn off"));
        }
        if self.logged_in && !matches!(self.state, State::NeedsLogin) {
            actions.push(more(act::LOG_OUT, "Log out"));
        }
        if own {
            actions.push(more(act::REMOVE, "Remove"));
        }
        actions
    }

    fn details(&self) -> Vec<PagePart> {
        let mut parts = Vec::new();
        // For whoever approves it that is one of the facts.
        let about = self.entry.def.description.as_ref();
        if let Some(about) = about.filter(|_| self.entry.approved) {
            parts.extend([PagePart::text(about.trim()), PagePart::text("")]);
        }
        let state = |text: &str, tone| field("State", text, tone);
        match &self.state {
            State::Ready(_) => {}
            State::Starting => {
                parts.extend([state("Starting", Role::Queued), PagePart::text("")]);
            }
            State::Changed => parts.extend([
                state("Changed", Role::Queued),
                PagePart::note("It applies when the turn that is running ends."),
                PagePart::text(""),
            ]),
            State::NeedsLogin => parts.extend([
                state("It needs you to log in", Role::Warn),
                PagePart::note("Servo opens your browser, and keeps the login in your keychain."),
                PagePart::text(""),
            ]),
            State::NeedsApproval => parts.extend([
                state(
                    "This project wants to use it, and you haven't approved it",
                    Role::Warn,
                ),
                PagePart::note(self.risk()),
                PagePart::text(""),
            ]),
            State::Off => parts.extend([
                state("Off", Role::Dim),
                PagePart::note("You turned it off. The model can't see it."),
                PagePart::text(""),
            ]),
            State::Failed(error) => {
                parts.extend(failure(self.name(), error));
                parts.push(PagePart::text(""));
            }
        }
        parts.extend(self.facts());
        if matches!(self.state, State::Ready(_)) {
            parts.push(PagePart::heading("Offers"));
            let tools = self.tools().iter().map(|tool| tool.name.as_ref());
            let prompts = self.offers.prompts.iter();
            let prompts = prompts.map(|prompt| prompt.name.as_str());
            let resources = self.offers.resources.iter().map(ResourceInfo::label);
            let before = parts.len();
            for (kind, names) in [
                ("Tools", tools.collect::<Vec<_>>()),
                ("Prompts", prompts.collect()),
                ("Resources", resources.collect()),
            ] {
                if !names.is_empty() {
                    let all = escape_line(&names.join(", "));
                    let said = format!("{}  {all}", names.len());
                    parts.push(field(kind, said, Role::Prose));
                }
            }
            if parts.len() == before {
                parts.push(PagePart::note("Nothing."));
            }
        }
        parts
    }

    /// What it means to let it run.
    pub(super) fn risk(&self) -> &'static str {
        match (self.is_remote(), self.entry.outside) {
            (true, _) => "It gets what the model sends it.",
            (_, false) => "It runs on your computer, with the limits of the model's commands.",
            (_, true) => "It runs on your computer with your rights, outside the sandbox.",
        }
    }

    /// What it is, for somebody who decides whether to use it.
    pub(super) fn facts(&self) -> Vec<PagePart> {
        // Whoever approves it has to see every value, since each can change what it does.
        let defined = definition(&self.entry.def, !self.entry.approved);
        let mut parts: Vec<PagePart> = defined
            .into_iter()
            .map(|(name, value)| field(&name, value, Role::Prose))
            .collect();
        let variables = self.entry.def.variables();
        if !variables.is_empty() {
            let said = format!("{} from Servo's environment", joined(&variables));
            parts.push(field("Reads", said, Role::Prose));
        }
        let used = match self.entry.scope {
            _ if self.entry.given.is_some() => "this session, from your editor",
            ConfigScope::User => "all your projects",
            _ => "this project",
        };
        parts.push(field("Used in", used, Role::Prose));
        if !self.entry.file.as_os_str().is_empty() {
            parts.push(field("File", place(&self.entry.file), Role::Prose));
        }
        for file in &self.also_in {
            let said = format!("{file}, not used in this project");
            parts.push(field("Also in", said, Role::Dim));
        }
        parts
    }
}

fn field(name: &str, value: impl Into<String>, tone: Role) -> PagePart {
    PagePart::Field {
        name: name.to_owned(),
        value: value.into(),
        tone,
    }
}

/// Everything of `def` that its approval covers, each by its name. A value that can be a secret
/// is written out only when `whole` is set, for whoever approves it.
///
/// It is made from the very JSON that the approval's digest is of. What has no words here is
/// shown by its key, so nothing that is approved can go unseen.
pub(crate) fn definition(def: &ServerDef, whole: bool) -> Vec<(String, String)> {
    let Value::Object(mut entry) = def.to_json() else {
        return Vec::new();
    };
    let mut parts = Vec::new();
    let mut say = |name: &str, value: String| parts.push((name.to_owned(), value));
    if let Some(command) = entry.remove("command") {
        let args = entry.remove("args").unwrap_or_default();
        let words = std::iter::once(&command).chain(args.as_array().into_iter().flatten());
        let words = words.map(|word| quoted(&plain(word)));
        say("Program", words.collect::<Vec<_>>().join(" "));
    }
    if let Some(cwd) = entry.remove("cwd") {
        say("Starts in", place(Path::new(&plain(&cwd))));
    }
    if let Some(env) = entry.remove("env") {
        sources("Sets", &env, |name| whole || !says_secret(name), &mut say);
    }
    if let Some(url) = entry.remove("url") {
        say("Address", escape_line(&plain(&url)));
    }
    let kind = entry.remove("type").map(|kind| plain(&kind));
    if kind.as_deref() == Some("sse") {
        say("Speaks", "the older HTTP+SSE transport".to_owned());
    }
    if entry.remove("insecure").is_some() {
        say("Allows", "plain http, which is not encrypted".to_owned());
    }
    if let Some(headers) = entry.remove("headers") {
        sources("Sends", &headers, |_| whole, &mut say);
    }
    if let Some(Value::Object(mut oauth)) = entry.remove("oauth") {
        if let Some(client) = oauth.remove("client_id") {
            let client = format!("the client {}", quoted(&plain(&client)));
            say("Logs in as", client);
        }
        if let Some(secret) = oauth.remove("client_secret") {
            say("Login key", source(&secret, whole));
        }
        if let Some(scopes) = oauth.remove("scopes") {
            let scopes = scopes.as_array().into_iter().flatten();
            let scopes: Vec<String> = scopes.map(|scope| quoted(&plain(scope))).collect();
            say("Asks for", scopes.join(", "));
        }
        if let Some(port) = oauth.remove("callback_port") {
            say("Login port", plain(&port));
        }
        for (key, value) in &oauth {
            say(
                &escape_line(&format!("oauth.{key}")),
                escape_line(&plain(value)),
            );
        }
    }
    if entry.remove("start").is_some_and(|start| start == "eager") {
        say("Starts", "when a session begins".to_owned());
    }
    if let Some(seconds) = entry.remove("timeout_s") {
        say("Call limit", format!("{} seconds", plain(&seconds)));
    }
    if let Some(about) = entry.remove("description").filter(|_| whole) {
        say("Description", escape_line(&plain(&about)));
    }
    for (key, value) in &entry {
        say(&escape_line(key), escape_line(&plain(value)));
    }
    parts
}

/// `value` as text: a string is itself, and the rest is JSON.
fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// What a value of a server is, which is written out only when it is `open`.
fn source(value: &Value, open: bool) -> String {
    match value.get("secret") {
        Some(secret) => format!("stored key {}", escape_line(&plain(secret))),
        None if open => escape_line(&plain(value)),
        None => "written in the file".to_owned(),
    }
}

/// What a server is given, each by its name. A value is shown only where `open` says that it
/// is not one to hide.
fn sources(
    name: &str,
    sources: &Value,
    open: impl Fn(&str) -> bool,
    say: &mut impl FnMut(&str, String),
) {
    let sources = sources.as_object().into_iter().flatten();
    for (at, (key, value)) in sources.enumerate() {
        let name = if at == 0 { name } else { "" };
        say(
            name,
            format!("{} {}", escape_line(key), source(value, open(key))),
        );
    }
}

/// Whether the name of a variable says that its value is a secret.
fn says_secret(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    [
        "KEY",
        "TOKEN",
        "SECRET",
        "PASS",
        "AUTH",
        "CREDENTIAL",
        "URL",
        "DSN",
    ]
    .iter()
    .any(|word| name.contains(word))
}

fn quoted(word: &str) -> String {
    let word = escape_line(word);
    match word.is_empty() || word.contains(char::is_whitespace) {
        true => format!("\"{word}\""),
        false => word,
    }
}

/// `file` as a person writes it.
pub(crate) fn place(file: &Path) -> String {
    let home = servo_agent_sdk::home_dir();
    escape_line(&servo_agent_sdk::shown_path(file, home.as_deref()))
}

/// All that is known of why a server did not start, with what it wrote.
fn failure(server: &str, error: &McpError) -> Vec<PagePart> {
    let (problem, wrote) = match error.problem().split_once("it wrote:\n") {
        Some((problem, wrote)) => (problem.trim_end_matches([';', ' ']), Some(wrote)),
        None => (error.problem(), None),
    };
    let mut parts = vec![field("State", "Did not start", Role::Alert)];
    // The page says already which server it is and that it did not start.
    let known = format!("mcp server {server} could not be reached: ");
    let why = problem.strip_prefix(&known).unwrap_or(problem);
    // Which of its pipes broke first is chance, and says nothing to a person.
    let ended = ["connection closed", "Broken pipe"];
    let why = match ended.iter().any(|said| why.contains(said)) {
        true if wrote.is_some() => "it ended before it answered",
        _ => why,
    };
    let mut letters = why.chars();
    let first = letters.next().map(|first| first.to_uppercase().to_string());
    let why = first.unwrap_or_default() + letters.as_str();
    parts.push(PagePart::text(why));
    if let Some(wrote) = wrote {
        parts.extend([
            PagePart::note("It wrote:"),
            PagePart::Output {
                text: wrote.to_owned(),
            },
        ]);
    }
    // The others only say to look at what is here already.
    if matches!(error.kind(), Kind::MissingSecret | Kind::Config) {
        parts.push(PagePart::note(error.hint()));
    }
    parts
}

fn tool_details(tool: &Tool) -> Vec<PagePart> {
    let mut parts = described(tool.description.as_deref().unwrap_or_default());
    let tags = tool.annotations.as_ref();
    let changes = match (
        tags.and_then(|tags| tags.read_only_hint),
        tags.and_then(|tags| tags.destructive_hint),
    ) {
        (Some(true), _) => "nothing, the server says",
        (Some(false), _) | (_, Some(true)) => "yes, the server says it can change things",
        _ => "the server doesn't say",
    };
    parts.push(field("Changes", changes, Role::Prose));
    let properties = tool
        .input_schema
        .get("properties")
        .and_then(Value::as_object);
    let required = tool.input_schema.get("required").and_then(Value::as_array);
    let needed = |name: &str| {
        required.is_some_and(|names| names.iter().any(|needed| needed.as_str() == Some(name)))
    };
    parts.push(PagePart::heading("Takes"));
    let Some(properties) = properties.filter(|properties| !properties.is_empty()) else {
        parts.push(PagePart::note("Nothing."));
        return parts;
    };
    // A JSON object keeps its order in some builds and not in others.
    let mut properties: Vec<_> = properties.iter().collect();
    properties.sort_unstable_by_key(|(name, _)| *name);
    for (name, schema) in properties {
        let about = schema.get("description").and_then(Value::as_str);
        let kind = kind_of(schema);
        parts.push(taken(name, &kind, needed(name), about.unwrap_or_default()));
    }
    parts
}

/// A thing that a tool or a prompt takes.
fn taken(name: &str, kind: &str, needed: bool, about: &str) -> PagePart {
    let mut said = match (kind, needed) {
        ("", true) => "needed".to_owned(),
        ("", false) => String::new(),
        (kind, true) => format!("{kind}, needed"),
        (kind, false) => kind.to_owned(),
    };
    let about = escape(about.trim());
    if !about.is_empty() {
        if !said.is_empty() {
            said.push_str(". ");
        }
        said.push_str(&about);
    }
    field(&escape_line(name), said, Role::Prose)
}

/// What a property holds, in words.
fn kind_of(schema: &Value) -> String {
    if let Some(choices) = schema.get("enum").and_then(Value::as_array) {
        let choices = choices.iter().map(|choice| match choice {
            Value::String(text) => escape_line(text),
            other => other.to_string(),
        });
        return format!("one of {}", choices.collect::<Vec<_>>().join(", "));
    }
    let word = |kind: &str| match kind {
        "string" => "text",
        "integer" => "whole number",
        "number" => "number",
        "boolean" => "true or false",
        "array" => "list",
        "object" => "object",
        _ => "",
    };
    match schema.get("type") {
        Some(Value::String(kind)) if kind == "array" => {
            match schema
                .get("items")
                .map(kind_of)
                .unwrap_or_default()
                .as_str()
            {
                "" => "list".to_owned(),
                of => format!("list of {of}"),
            }
        }
        Some(Value::String(kind)) => word(kind).to_owned(),
        Some(Value::Array(kinds)) => {
            let kinds = kinds.iter().filter_map(Value::as_str).map(word);
            let kinds: Vec<&str> = kinds.filter(|kind| !kind.is_empty()).collect();
            kinds.join(" or ")
        }
        _ => String::new(),
    }
}

/// What a server says of something, and the line after it.
fn described(text: &str) -> Vec<PagePart> {
    match text.trim() {
        "" => Vec::new(),
        text => vec![PagePart::text(escape(text)), PagePart::text("")],
    }
}

/// The line that starts a prompt, when it can be typed.
fn spelled(server: &str, prompt: &PromptInfo) -> Option<String> {
    let name = prompts::spelling(server, &prompt.name);
    CommandSpec::is_valid_sourced_spelling(&name).then(|| format!("/{name} "))
}

fn prompt_details(server: &str, prompt: &PromptInfo) -> Vec<PagePart> {
    let about = match prompt.description.trim() {
        "" => prompt.title.as_deref().unwrap_or_default(),
        about => about,
    };
    let mut parts = described(about);
    if let Some(line) = spelled(server, prompt) {
        let line = format!("{line}{}", prompts::takes(&prompt.arguments));
        parts.push(field("You type", line.trim_end(), Role::Accent));
    }
    parts.push(field(
        "Sends",
        "a message that the server writes. You see all of it in the transcript.",
        Role::Prose,
    ));
    if !prompt.arguments.is_empty() {
        parts.push(PagePart::heading("Takes"));
        let arguments = prompt.arguments.iter();
        parts.extend(arguments.map(|argument| {
            let kind = if argument.required { "" } else { "optional" };
            taken(
                &argument.name,
                kind,
                argument.required,
                &argument.description,
            )
        }));
    }
    parts
}

fn resource_details(resource: &ResourceInfo, text: Option<&str>) -> Vec<PagePart> {
    let mut parts = described(&resource.description);
    parts.push(field("Address", escape_line(&resource.uri), Role::Prose));
    let kind = resource.mime_type.as_deref().map(escape_line);
    let size = resource.size.map(|size| size_text(size as usize));
    let kind: Vec<String> = kind.into_iter().chain(size).collect();
    if !kind.is_empty() {
        parts.push(field("Type", kind.join(", "), Role::Prose));
    }
    if resource.template {
        parts.push(PagePart::text(""));
        parts.push(PagePart::note(
            "It stands for many: the model fills in the parts in braces.",
        ));
    }
    if let Some(text) = text {
        parts.push(PagePart::heading("Contents"));
        parts.push(PagePart::text(text));
    }
    parts
}

#[cfg(test)]
mod tests;
