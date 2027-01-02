//! The page of every setting there is: what the rows are, what is behind each, and what a
//! change to one takes and says.

use serde_json::Value;
use servo_agent_plugin_sdk::{
    Browser, BrowserCell, BrowserRow, BrowserRowKind, BrowserSource, BrowserView, ConfigApply,
    ConfigChange, ConfigSetting, ConfigSettingKind, PageAction, PageChoice, PageField, PageKey,
    PagePart, PageQuestion, Role, Sheet, display_safe,
};

use crate::apply::Reached;
use crate::text::{many, padded, plain};

/// Every plugin has one of these, so they stand together and not in each subject.
const HOOK_TIMEOUT: &str = ".hook_timeout_s";

/// What the settings under a name are about, in the order they are listed. A block that is
/// not here is listed after them under its own name.
const SUBJECTS: &[(&str, &[&str])] = &[
    ("Agents", &["agents"]),
    ("Automations", &["automations"]),
    ("Background jobs", &["jobs"]),
    ("Commands", &["bash"]),
    ("Compaction", &["compaction"]),
    ("Context files", &["context_files"]),
    ("Hooks", &["hooks"]),
    ("Limits", &["budgeting", "budgets"]),
    ("Logging", &["logging"]),
    ("MCP servers", &["mcp"]),
    ("Model", &["model"]),
    ("Permissions", &["permissions"]),
    ("Providers", &["providers"]),
    ("Pull requests", &["auto_merge"]),
    ("Restore points", &["checkpoints"]),
    ("Sandbox", &["sandbox"]),
    ("Sessions", &["session"]),
    ("Skills", &["skills"]),
    ("Telemetry", &["telemetry"]),
    ("Terminal", &["tui"]),
    ("Theme", &["theme"]),
    ("Trust", &["trust"]),
    ("Updates", &["update"]),
    ("Voice", &["voice"]),
    ("Worktrees", &["worktree"]),
];

/// The commands that change a setting with more help than a field gives.
const ELSEWHERE: &[(&str, &str)] = &[
    ("mcp.servers", "`/mcp` adds and changes them."),
    (
        "model.default",
        "Pick one with `/model`, which also shows prices.",
    ),
    ("permissions.", "`/permissions` shows them all together."),
    ("theme", "`/theme` shows each one as you pick it."),
];

/// Which settings a page lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    All,
    /// The ones a plugin reads, by its id.
    Plugin(String),
}

/// What a row stands for, by its place in the settings or the subjects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Line {
    Label(&'static str),
    /// A setting where the ones the person set stand together.
    Yours(usize),
    Subject(usize),
    /// A setting where it belongs.
    Setting(usize),
}

pub(crate) struct Settings {
    settings: Vec<ConfigSetting>,
    /// What each subject is called, with its settings.
    subjects: Vec<(String, Vec<usize>)>,
    lines: Vec<Line>,
}

impl Settings {
    pub(crate) fn new(mut settings: Vec<ConfigSetting>, scope: &Scope) -> Self {
        let mut lines = Vec::new();
        if let Scope::Plugin(id) = scope {
            settings.retain(|setting| block(&setting.key) == id);
            lines.extend((0..settings.len()).map(Line::Setting));
            return Self {
                settings,
                subjects: Vec::new(),
                lines,
            };
        }
        let subjects = subjects(&settings);
        let yours = |(at, setting): (usize, &ConfigSetting)| setting.set.as_ref().map(|_| at);
        let yours: Vec<usize> = settings.iter().enumerate().filter_map(yours).collect();
        if !yours.is_empty() {
            lines.push(Line::Label("Set by you"));
            lines.extend(yours.into_iter().map(Line::Yours));
        }
        lines.push(Line::Label("All settings"));
        lines.extend((0..subjects.len()).map(Line::Subject));
        for (_, within) in &subjects {
            lines.extend(within.iter().copied().map(Line::Setting));
        }
        Self {
            settings,
            subjects,
            lines,
        }
    }

    /// The setting of the row called `id`.
    pub(crate) fn called(&self, id: &str) -> Option<&ConfigSetting> {
        let key = id.strip_prefix(YOURS).unwrap_or(id);
        self.settings.iter().find(|setting| setting.key == key)
    }

    /// The setting a row stands for, unless it is a heading or a subject.
    fn setting(&self, row: usize) -> Option<&ConfigSetting> {
        match self.lines.get(row)? {
            Line::Yours(at) | Line::Setting(at) => self.settings.get(*at),
            Line::Label(_) | Line::Subject(_) => None,
        }
    }

    pub(crate) fn browser(&self) -> Browser {
        let mut label = None;
        let mut rows = Vec::with_capacity(self.lines.len());
        for (at, line) in self.lines.iter().enumerate() {
            let row = match line {
                Line::Label(text) => {
                    label = Some(at);
                    BrowserRow::new(*text, BrowserCell::default(), vec![0])
                        .with_kind(BrowserRowKind::Label)
                        .with_sheets(Vec::new())
                }
                Line::Yours(setting) => {
                    let setting = &self.settings[*setting];
                    setting_row(setting)
                        .with_id(format!("{YOURS}{}", setting.key))
                        .with_under(label)
                }
                Line::Subject(subject) => {
                    let (name, within) = &self.subjects[*subject];
                    let count = many(within.len(), "setting");
                    let text = format!("{}{count}", padded(name, WIDE));
                    BrowserRow::new(text, BrowserCell::default(), vec![0])
                        .with_name(Some(name.clone()))
                        .with_title(Some(name.clone()))
                        .with_under(label)
                }
                Line::Setting(setting) => {
                    let row = setting_row(&self.settings[*setting]);
                    match self.subject_of(*setting) {
                        Some(subject) => row.with_within(Some(self.subject_row(subject))),
                        None => row,
                    }
                }
            };
            rows.push(row);
        }
        Browser::new(
            vec![BrowserView::new("Settings", Vec::new())],
            Vec::new(),
            rows,
        )
    }

    fn subject_of(&self, setting: usize) -> Option<usize> {
        let mut subjects = self.subjects.iter();
        subjects.position(|(_, within)| within.contains(&setting))
    }

    /// The row of a subject, or past the end when there is none.
    fn subject_row(&self, subject: usize) -> usize {
        let mut lines = self.lines.iter();
        lines
            .position(|line| *line == Line::Subject(subject))
            .unwrap_or(self.lines.len())
    }

    fn details(&self, setting: &ConfigSetting) -> Vec<PagePart> {
        let mut parts = vec![PagePart::text(plain(&setting.about))];
        let (value, tone) = match (&setting.set, &setting.default) {
            (Some(set), _) => (spelled(set), Role::Accent),
            (None, Some(default)) => (format!("{}, the default", spelled(default)), Role::Prose),
            (None, None) => ("not set".to_owned(), Role::Dim),
        };
        parts.push(PagePart::Rule);
        parts.push(PagePart::Field {
            name: "Value".to_owned(),
            value,
            tone,
        });
        if let (Some(_), Some(default)) = (&setting.set, &setting.default) {
            parts.push(PagePart::field("Default", spelled(default)));
        }
        if let ConfigSettingKind::Choice(choices) = &setting.kind {
            parts.push(PagePart::field("Choices", choices.join(", ")));
        }
        parts.push(PagePart::field("Applies", applies(setting.apply)));
        if let Some(wins) = &setting.overridden {
            parts.push(PagePart::Rule);
            parts.push(PagePart::Field {
                name: "Here".to_owned(),
                value: format!(
                    "{} sets it to {}, and that is what is used here.",
                    source(&wins.source),
                    spelled(&wins.value)
                ),
                tone: Role::Warn,
            });
        }
        let elsewhere = ELSEWHERE.iter().find(|(key, _)| {
            setting.key == *key || (key.ends_with('.') && setting.key.starts_with(key))
        });
        if let Some((_, says)) = elsewhere {
            parts.push(PagePart::note(plain(says)));
        }
        parts
    }
}

/// What [`PageAct::action`](servo_agent_plugin_sdk::PageAct::action) calls what can be done.
pub(crate) const CHANGE: &str = "change";
pub(crate) const DEFAULT: &str = "default";

/// What the row of a setting is called before its key where the ones the person set stand
/// together, because it has another row where it belongs.
const YOURS: &str = "yours:";

/// The columns a name has before what it is.
const WIDE: usize = 28;

fn setting_row(setting: &ConfigSetting) -> BrowserRow {
    let mark = match (&setting.overridden, &setting.set) {
        (Some(_), _) => BrowserCell::new("!", Role::Warn),
        (None, Some(_)) => BrowserCell::new("●", Role::Accent),
        (None, None) => BrowserCell::default(),
    };
    let mut actions = vec![PageAction::new(CHANGE, Some(PageKey::Enter), "Change")];
    if setting.set.is_some() {
        actions.push(PageAction::new(
            DEFAULT,
            Some(PageKey::Letter('u')),
            "Use the default",
        ));
    }
    let about = first_sentence(&setting.about);
    BrowserRow::new(
        format!("{}{about}", padded(&setting.key, WIDE)),
        mark,
        vec![0],
    )
    .with_id(setting.key.clone())
    .with_name(Some(setting.key.clone()))
    .with_title(Some(setting.key.clone()))
    .with_actions(actions)
}

/// The first part of a key.
fn block(key: &str) -> &str {
    key.split('.').next().unwrap_or(key)
}

fn subjects(settings: &[ConfigSetting]) -> Vec<(String, Vec<usize>)> {
    let mut found: Vec<(String, Vec<usize>)> = SUBJECTS
        .iter()
        .map(|(name, _)| ((*name).to_owned(), Vec::new()))
        .collect();
    let mut timeouts = Vec::new();
    for (at, setting) in settings.iter().enumerate() {
        if setting.key.ends_with(HOOK_TIMEOUT) {
            timeouts.push(at);
            continue;
        }
        let block = block(&setting.key);
        let known = SUBJECTS.iter().find(|(_, blocks)| blocks.contains(&block));
        let name = known.map_or(block, |(name, _)| *name);
        match found.iter_mut().find(|(one, _)| one == name) {
            Some((_, within)) => within.push(at),
            None => found.push((name.to_owned(), vec![at])),
        }
    }
    found.push(("Hook timeouts".to_owned(), timeouts));
    found.retain(|(_, within)| !within.is_empty());
    found
}

/// A value as a person reads it: text as it is, and anything else as JSON.
pub(crate) fn spelled(value: &Value) -> String {
    match value {
        Value::String(text) => display_safe(text).into_owned(),
        value => display_safe(&value.to_string()).into_owned(),
    }
}

fn first_sentence(about: &str) -> String {
    let about = plain(about);
    match about.split_once(". ") {
        Some((first, _)) => format!("{first}."),
        None => about,
    }
}

fn source(source: &str) -> String {
    match source {
        "-c" => "The -c that Servo was started with".to_owned(),
        file if file.ends_with(".servo.json") => "This project's .servo.json".to_owned(),
        other => display_safe(other).into_owned(),
    }
}

fn applies(apply: ConfigApply) -> &'static str {
    match apply {
        ConfigApply::NextSession => "In your next session",
        ConfigApply::Restart => "When you start Servo again",
        _ => "At once",
    }
}

/// What a person is asked for to change a setting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Edit {
    /// One of these, starting on `start`. `default` is the one that is used when nothing is
    /// set.
    Pick {
        choices: Vec<String>,
        default: Option<usize>,
        start: usize,
    },
    /// Text, starting with what it is now.
    Write(String),
}

pub(crate) fn edit(setting: &ConfigSetting) -> Edit {
    let now = setting.set.as_ref().or(setting.default.as_ref());
    let choices = match &setting.kind {
        ConfigSettingKind::Choice(choices) => choices.clone(),
        ConfigSettingKind::Switch => vec!["true".to_owned(), "false".to_owned()],
        _ => return Edit::Write(now.map(spelled).unwrap_or_default()),
    };
    let place = |value: &Value| choices.iter().position(|one| *one == spelled(value));
    Edit::Pick {
        default: setting.default.as_ref().and_then(place),
        start: now.and_then(place).unwrap_or(0),
        choices,
    }
}

/// The question that changes `setting`.
pub(crate) fn question(setting: &ConfigSetting, edit: &Edit) -> PageQuestion {
    let about = vec![PagePart::note(first_sentence(&setting.about))];
    let question = PageQuestion::new(&setting.key).with_text(about);
    match edit {
        Edit::Pick {
            choices,
            default,
            start,
        } => {
            let choices = choices.iter().enumerate().map(|(at, choice)| {
                let note = if Some(at) == *default { "default" } else { "" };
                PageChoice::new(choice).with_note(note.to_owned())
            });
            question.with_choices(choices.collect()).with_start(*start)
        }
        Edit::Write(text) => question
            .with_field(Some(PageField::new(text)))
            .with_verb(Some("Save".to_owned())),
    }
}

/// `text` as the JSON that sets the setting to it, or why it is not one of its values.
///
/// This says only what can be said without the rest of the config, which is what refuses
/// anything else.
pub(crate) fn typed(kind: &ConfigSettingKind, text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Give a value, or press Esc".to_owned());
    }
    match kind {
        ConfigSettingKind::Number => match serde_json::from_str::<serde_json::Number>(text) {
            Ok(number) => Ok(number.to_string()),
            Err(_) => Err("This has to be a number".to_owned()),
        },
        ConfigSettingKind::Json => match serde_json::from_str::<Value>(text) {
            Ok(value) => Ok(value.to_string()),
            Err(error) => Err(format!("This has to be JSON: {error}")),
        },
        ConfigSettingKind::Switch => Ok(text.to_owned()),
        // Text that would also read as a number or a list stays text.
        _ => Ok(Value::from(text).to_string()),
    }
}

/// What the page says after a write. `set` is whether it set the key or took it out,
/// and `reached` when it counts, where that is known.
pub(crate) fn said(change: &ConfigChange, set: bool, reached: Option<Reached>) -> String {
    let tail = reached.map_or("", Reached::tail);
    let key = display_safe(&change.key);
    match (change.changed, set) {
        (false, true) => format!("{key} already is that"),
        (false, false) => format!("{key} already is its default"),
        (true, true) => format!("Saved {key}{}", tail),
        (true, false) => format!("{key} is back to its default{}", tail),
    }
}

impl BrowserSource for Settings {
    fn read(&self, row: usize, _: Sheet) -> Vec<PagePart> {
        if let Some(Line::Subject(subject)) = self.lines.get(row) {
            let settings = self.subjects[*subject].1.iter();
            return settings
                .map(|at| {
                    let setting = &self.settings[*at];
                    let (value, tone) = match (&setting.set, &setting.default) {
                        (Some(set), _) => (spelled(set), Role::Accent),
                        (None, Some(default)) => (spelled(default), Role::Dim),
                        (None, None) => ("not set".to_owned(), Role::Dim),
                    };
                    PagePart::Field {
                        name: setting.key.clone(),
                        value,
                        tone,
                    }
                })
                .collect();
        }
        self.setting(row)
            .map(|setting| self.details(setting))
            .unwrap_or_default()
    }

    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let says = |line: &Line| match line {
            // It is also where it belongs, and one of the two is enough.
            Line::Label(_) | Line::Yours(_) => false,
            Line::Subject(subject) => self.subjects[*subject].0.to_lowercase().contains(&text),
            Line::Setting(at) => {
                let setting = &self.settings[*at];
                let set = setting.set.as_ref().map(spelled).unwrap_or_default();
                [&setting.key, &setting.about, &set]
                    .iter()
                    .any(|said| said.to_lowercase().contains(&text))
            }
        };
        let lines = self.lines.iter().enumerate();
        lines
            .filter(|(_, line)| says(line))
            .map(|(at, _)| at)
            .collect()
    }
}

#[cfg(test)]
mod tests;
