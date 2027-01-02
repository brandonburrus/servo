//! What an empty prompt asks, and the tips an empty conversation shows.
//!
//! A tip is shown once: each new conversation has the next one that the person has not seen
//! and has no need of yet, from the first steps on. After the last it is any of them.

use std::collections::HashSet;
use std::fs;
use std::io::Write as _;
use std::path::PathBuf;

use jiff::civil::{DateTime, Weekday};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use servo_agent_plugin_sdk::palette::{Palette, Role};
use servo_agent_plugin_sdk::{Logo, NameSign, SubmitWhileRunning};

use crate::app::App;
use crate::keymap::{Context, KeyAction, Keymap};
use crate::palette_style::PaletteStyle;

const NIGHT: &[&str] = &[
    "Ready to start a midnight project?",
    "Up late. What are we building?",
    "Can't sleep? Let's fix something.",
    "One more commit before bed?",
];
const MORNING: &[&str] = &[
    "Good morning. What are we building?",
    "What should today's first commit be?",
    "Fresh start. What's first?",
    "Coffee's ready. What's the plan?",
];
const AFTERNOON: &[&str] = &[
    "Good afternoon. What are we working on?",
    "What do you want to finish today?",
    "Time for one more feature?",
];
const EVENING: &[&str] = &[
    "Good evening. What are we working on?",
    "Got an evening project in mind?",
    "One more thing before you call it a day?",
];
const WEEKEND: &[&str] = &[
    "Got a weekend project in mind?",
    "What are we building this weekend?",
    "No meetings today. What do you want to make?",
];
const ANY_TIME: &[&str] = &[
    "What do you want to build today?",
    "What are we working on?",
    "Ready to start your next project?",
    "What should we make?",
    "What's on your list?",
    "Where do we start?",
];
/// In a conversation that waits for the person.
const BETWEEN: &[&str] = &[
    "What's next?",
    "Anything to change?",
    "Where to from here?",
    "What should we look at next?",
];
/// While Servo works.
const MEANWHILE: &[&str] = &["Anything to add?", "Thought of something else?"];

/// Any of `lists`, the `pick`th of all their words.
fn any_of(lists: &[&[&'static str]], pick: usize) -> &'static str {
    let all: Vec<_> = lists.iter().copied().flatten().copied().collect();
    all[pick % all.len()]
}

/// What a conversation that begins `at` this time asks.
fn opener(at: DateTime, pick: usize) -> &'static str {
    let time = match at.hour() {
        5..12 => MORNING,
        12..17 => AFTERNOON,
        17..22 => EVENING,
        _ => NIGHT,
    };
    match at.weekday() {
        // Late at night is itself on a weekend too.
        Weekday::Saturday | Weekday::Sunday if time != NIGHT => any_of(&[WEEKEND, ANY_TIME], pick),
        _ => any_of(&[time, ANY_TIME], pick),
    }
}

/// What an empty prompt asks, chosen when the surface puts a session up.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Nudges {
    opener: &'static str,
    pick: usize,
}

impl Nudges {
    /// The ones of a session that is put up now.
    #[cfg(not(test))]
    pub(crate) fn now() -> Self {
        let now = jiff::ZonedDateTime::now();
        let pick = now.timestamp().as_millisecond() as usize;
        Self {
            opener: opener(now.datetime(), pick),
            pick,
        }
    }

    /// The same at any time, because two screens of a test are held against each other.
    #[cfg(test)]
    pub(crate) fn now() -> Self {
        Self {
            opener: "What's next?",
            pick: 0,
        }
    }
}

/// A tip, by the name it is remembered as.
///
/// In its words `{newline}` is the key of that action, and `{/new}` is a command, a sign or
/// a line for the shell.
#[derive(Debug)]
struct Tip {
    id: &'static str,
    says: &'static str,
}

/// What a tip calls an agent, where any other `@` is a file's.
const AN_AGENT: &str = "@name";

const fn tip(id: &'static str, says: &'static str) -> Tip {
    Tip { id, says }
}

/// The tips, from a person's first steps to what few know.
const TIPS: &[Tip] = &[
    // The first time.
    tip("help", "{/help} explains everything by topic"),
    tip("done", "Say what you want and how you will know it is done"),
    tip(
        "error",
        "Paste the error you see. It says more than a description",
    ),
    tip("explain", "New to this code? Ask Servo to explain it first"),
    tip("commands", "Type {/} to see every command"),
    tip("files", "Type {@} to put a file in your message"),
    tip("stop", "Press {cancel} to stop Servo while it works"),
    // Beginner.
    tip("goal", "State the goal, and let Servo find the steps"),
    tip("plan", "Big task? Ask for a plan first, then say go"),
    tip("check", "End with a check, such as \"then run the tests\""),
    tip(
        "new",
        "A new task goes better in a fresh conversation. Type {/new}",
    ),
    tip("shell", "Start a line with {!} to run a command yourself"),
    tip(
        "image",
        "Copy a screenshot and press {attach_clipboard} to show it",
    ),
    tip("diff", "{/diff} shows what changed"),
    tip("undo", "{/undo} puts files back to before a change"),
    tip(
        "open",
        "{browse} lets the arrow keys move through the conversation and open what is folded",
    ),
    tip(
        "steer",
        "While Servo works, {submit} steers it and {submit_alternate} queues your message",
    ),
    tip("model", "{/model} changes the model and its effort"),
    tip("resume", "{servo -r} picks up an earlier session"),
    tip("dictate", "{dictate} writes down what you say"),
    // Intermediate.
    tip(
        "keep",
        "Say what must not change, such as a public function",
    ),
    tip(
        "example",
        "Point at an example: \"write it like {@src/cart.rs}\"",
    ),
    tip(
        "correct",
        "When an answer misses, say what is wrong with it instead of asking again",
    ),
    tip(
        "number",
        "Type {#} to put a GitHub issue or PR in your message",
    ),
    tip("rules", "Rules you keep repeating belong in AGENTS.md"),
    tip(
        "background",
        "Try \"run all tests in the background, then fix what fails\"",
    ),
    tip(
        "btw",
        "{/btw} asks a side question and leaves the conversation alone",
    ),
    tip(
        "compact",
        "{/compact} makes room between two phases of a task",
    ),
    tip("fork", "{/fork} tries another way and keeps this one"),
    tip("sessions", "{sessions} shows all your sessions"),
    tip(
        "rename",
        "{/rename} gives a session a name you will find again",
    ),
    tip("detach", "{/detach} leaves, and Servo keeps working"),
    tip("inspect", "{/inspect} shows everything the model was sent"),
    tip(
        "worktree",
        "{/worktree new} gives risky work its own copy of the files",
    ),
    // Advanced.
    tip(
        "review",
        "Have an agent that did not write the change review it",
    ),
    tip(
        "designs",
        "Ask two agents for a design each, then compare them",
    ),
    tip(
        "away",
        "Give the goal, the limits and the check, then {/detach}",
    ),
    tip("skill", "Steps you explain often make a good skill"),
    tip(
        "agents",
        "{/agents start} hands off a task and reports back here",
    ),
    tip(
        "mention",
        "Name one of your agents with {@name} to give it a task",
    ),
    tip(
        "permissions",
        "{cycle_permissions} switches the permission mode",
    ),
    tip(
        "hook",
        "A hook runs your own program when Servo runs a command",
    ),
    tip(
        "budget",
        "Set a cost limit under \"budgets\" in your config",
    ),
    tip(
        "run",
        "{servo run \"your task\"} prints the answer in your shell",
    ),
    tip(
        "pipe",
        "{git diff | servo run \"review this\"} reads what you pipe in",
    ),
    tip(
        "mcp",
        "MCP servers connect Servo to tools such as your issue tracker",
    ),
    tip("keybinds", "{/keybinds} changes any key"),
    tip(
        "lines",
        "The title and status lines take any template you like",
    ),
];

/// A piece of a tip's words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Text(&'static str),
    Key(KeyAction),
    /// What is typed: a slash command, a sign, or a line for the shell.
    Typed(&'static str),
}

/// The pieces of `says`.
fn parts(says: &'static str) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut rest = says;
    while let Some((text, marked)) = rest.split_once('{') {
        let (named, after) = marked.split_once('}').unwrap_or((marked, ""));
        let key = [Context::Prompt, Context::Transcript]
            .into_iter()
            .find_map(|context| KeyAction::named(context, named));
        parts.push(Part::Text(text));
        parts.push(key.map_or(Part::Typed(named), Part::Key));
        rest = after;
    }
    parts.push(Part::Text(rest));
    parts.retain(|part| *part != Part::Text(""));
    parts
}

/// What the person has seen of the tips, and the keys they have used.
#[derive(Debug, Default)]
pub(crate) struct Tips {
    /// One name a line, only ever added to, so sessions that share it lose nothing.
    path: Option<PathBuf>,
    known: HashSet<String>,
    /// The one this conversation has, once it was chosen.
    chosen: Option<Option<&'static Tip>>,
}

impl Tips {
    /// The ones remembered at `path`. One that cannot be read has seen none.
    pub(crate) fn at(path: Option<PathBuf>) -> Self {
        let kept = path
            .as_deref()
            .and_then(|path| fs::read_to_string(path).ok());
        Self {
            known: kept
                .iter()
                .flat_map(|kept| kept.lines())
                .map(str::to_owned)
                .collect(),
            path,
            chosen: None,
        }
    }

    /// Remember `name`, here and for later sessions.
    fn learn(&mut self, name: String) {
        if self.known.contains(&name) {
            return;
        }
        if let Some(path) = &self.path {
            let kept = fs::OpenOptions::new().create(true).append(true).open(path);
            // A tip that comes back is no harm.
            let _ = kept.and_then(|mut file| file.write_all(format!("{name}\n").as_bytes()));
        }
        self.known.insert(name);
    }

    /// Whether `name` is heard of for the first time, and remember it.
    pub(crate) fn is_new(&mut self, name: &str) -> bool {
        let is_new = !self.known.contains(name);
        self.learn(name.to_owned());
        is_new
    }

    /// The key of `action` was pressed, so a tip about it says nothing new.
    pub(crate) fn pressed(&mut self, action: KeyAction) {
        let about = |tip: &Tip| parts(tip.says).contains(&Part::Key(action));
        let of_all = !matches!(action, KeyAction::Submit | KeyAction::Cancel);
        if of_all && TIPS.iter().any(about) {
            self.learn(action.to_string());
        }
    }
}

/// Whether what `part` names is there to be used.
fn works(part: Part, app: &App) -> bool {
    match part {
        Part::Text(_) => true,
        Part::Key(KeyAction::Dictate) => {
            offers(app, "voice") && app.keymap.first(KeyAction::Dictate).is_some()
        }
        Part::Key(action) => app.keymap.first(action).is_some(),
        Part::Typed(AN_AGENT) => offers(app, "agents"),
        // Until a `#` was typed nobody asked whether the project is on GitHub.
        Part::Typed("#") => app.numbers.may_be_named(),
        Part::Typed(typed) => match typed.strip_prefix('/').filter(|rest| !rest.is_empty()) {
            Some(command) => offers(app, command.split(' ').next().unwrap_or(command)),
            None => true,
        },
    }
}

/// Whether there is such a command. While a start loads nobody knows, and all but the one of
/// an optional plugin are taken to be there.
fn offers(app: &App, command: &str) -> bool {
    match app.candidates.is_empty() {
        true => command != "voice",
        false => app.candidates.iter().any(|offered| offered.name == command),
    }
}

/// Whether the person has used what `part` names, by what they typed before.
fn used(part: Part, app: &App) -> bool {
    let typed = app.history.entries();
    match part {
        Part::Text(_) => false,
        Part::Key(action) => app.tips.known.contains(&action.to_string()),
        Part::Typed("/") => typed.iter().any(|line| line.starts_with('/')),
        Part::Typed("!") => typed.iter().any(|line| line.starts_with('!')),
        Part::Typed("#") => typed.iter().any(|line| {
            line.split_whitespace()
                .any(|word| NameSign::number(word).is_some())
        }),
        // What was typed does not say which names were agents.
        Part::Typed(AN_AGENT) => false,
        Part::Typed(sign) if sign.starts_with('@') => typed
            .iter()
            .any(|line| line.starts_with('@') || line.contains(" @")),
        Part::Typed(command) if command.starts_with('/') => typed.iter().any(|line| {
            line.strip_prefix(command)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
        }),
        // Nothing here sees a shell of theirs.
        Part::Typed(_) => false,
    }
}

impl App {
    /// Take over what `from` knew. A new conversation chooses words of its own, unless
    /// nothing was said in the one before it.
    pub(crate) fn carry_tips(&mut self, from: &mut Self) {
        let chosen = from.tips.chosen.filter(|_| from.is_empty());
        if from.is_empty() {
            self.nudges = from.nudges;
        }
        self.tips = Tips {
            chosen,
            ..std::mem::take(&mut from.tips)
        };
    }

    /// What an empty prompt asks.
    pub(crate) fn nudge(&self) -> &'static str {
        let pick = self.nudges.pick.wrapping_add(self.beats.worked as usize);
        match () {
            () if self.status.busy() => any_of(&[MEANWHILE], self.nudges.pick),
            () if self.is_empty() => self.nudges.opener,
            () => any_of(&[BETWEEN], pick),
        }
    }

    /// Whether nothing was said yet.
    pub(crate) fn is_empty(&self) -> bool {
        self.blocks.is_empty() && self.older.is_none()
    }

    /// Whether the mark is behind the conversation, which is while nothing was said.
    pub(crate) fn shows_logo(&self) -> bool {
        self.logo
            && self.look.logo != Logo::Off
            && self.is_empty()
            && crate::logo::shows(&self.palette)
    }

    /// Whether the mark is there and moves, so the surface draws it again as it does.
    pub(crate) fn moves_logo(&self) -> bool {
        self.look.logo == Logo::Moving && self.shows_logo()
    }

    /// Choose the tip of a conversation that begins, right before it is drawn.
    ///
    /// One that the start chose before the commands were known makes way when it names one
    /// that is not there.
    pub(crate) fn choose_tip(&mut self) {
        // The commands arrive a moment after the first frame.
        if self.candidates.is_empty() {
            return;
        }
        let gone = |tip: &Option<&'static Tip>| tip.is_some_and(|tip| !self.can_show(tip));
        if self.tips.chosen.as_ref().is_some_and(gone) {
            self.tips.chosen = None;
        }
        self.choose_early_tip();
    }

    /// Choose the tip while the project still loads, when no command is known yet.
    pub(crate) fn choose_early_tip(&mut self) {
        if !self.look.tips || self.tips.chosen.is_some() || !self.is_empty() {
            return;
        }
        let works = |tip: &&Tip| self.can_show(tip);
        let new = |tip: &&Tip| {
            // One with two keys is still news to a person who used one of them.
            let named = parts(tip.says);
            let mut named = named
                .iter()
                .filter(|part| !matches!(part, Part::Text(_)))
                .peekable();
            let known = named.peek().is_some() && named.all(|part| used(*part, self));
            !known && !self.tips.known.contains(tip.id)
        };
        let next = TIPS.iter().filter(works).find(new).or_else(|| {
            let all: Vec<_> = TIPS.iter().filter(works).collect();
            all.get(self.nudges.pick % all.len().max(1)).copied()
        });
        self.tips.chosen = Some(next);
        if let Some(tip) = next {
            self.tips.learn(tip.id.to_owned());
        }
    }

    /// Whether what `tip` names is there to be used.
    fn can_show(&self, tip: &Tip) -> bool {
        let steers = self.submit_while_running == SubmitWhileRunning::Steer;
        (tip.id != "steer" || steers) && parts(tip.says).iter().all(|part| works(*part, self))
    }

    /// The words of the tip, for a conversation that has one.
    pub(crate) fn tip(&self) -> Option<&'static str> {
        let tip = self.tips.chosen.flatten()?;
        (self.look.tips && self.is_empty()).then_some(tip.says)
    }
}

/// Draw the tip that says `says` on the last row of `area`, under the marks of a
/// conversation. One with no room for all of it is left out.
pub(crate) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    says: &'static str,
    palette: &Palette,
    keymap: &Keymap,
) {
    let mut spans = vec![
        Span::raw("  "),
        Span::styled("⟡", palette.style(Role::Accent)),
        Span::styled(" Tip: ", palette.style(Role::Dim)),
    ];
    spans.extend(parts(says).into_iter().map(|part| match part {
        Part::Text(text) => Span::styled(text, palette.style(Role::Dim)),
        Part::Key(action) => {
            let keys = keymap.first(action).map(|key| key.caps().join("+"));
            Span::styled(keys.unwrap_or_default(), palette.style(Role::Prose))
        }
        Part::Typed(typed) => {
            let role = match typed.chars().next() {
                Some('@') if typed == AN_AGENT => Role::Agent,
                Some('@') => Role::Steer,
                Some('#') => Role::GithubOpen,
                Some('!') => Role::Shell,
                _ => Role::Accent,
            };
            Span::styled(typed, palette.style(role))
        }
    }));
    let line = Line::from(spans);
    if area.height == 0 || line.width() > area.width as usize {
        return;
    }
    let row = Rect {
        y: area.bottom() - 1,
        height: 1,
        ..area
    };
    frame.render_widget(Paragraph::new(line), row);
}

#[cfg(test)]
mod tests;
