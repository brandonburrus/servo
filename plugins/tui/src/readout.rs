//! What the title line and the status line say, out of the templates and the programs that
//! config arranges.
//!
//! [`Facts`] is what Servo knows, read from the app once for a frame. A template turns some
//! of it into words, and a program reads all of it from its environment, so both say the
//! same of the same session.

pub(crate) mod script;

use servo_agent_plugin_sdk::palette::Role;
use servo_agent_plugin_sdk::protocol::ContextUse;
use servo_agent_plugin_sdk::{
    COST_UNITS_PER_USD, PermissionMode, Row, RowEntry, RowPart, RowTemplate, RowValue, Rows, Usage,
    display_safe, format_usd,
};

use crate::app::App;
use crate::figures::Figures;
use crate::view::{BRANCH, count, one_line};
use script::Place;

/// Words that are drawn alike.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Word {
    pub(crate) text: String,
    pub(crate) role: Role,
    /// Only a program asks for it.
    pub(crate) bold: bool,
}

impl Word {
    pub(crate) fn new(text: impl Into<String>, role: Role) -> Self {
        Self {
            text: text.into(),
            role,
            bold: false,
        }
    }
}

pub(crate) type Said = Vec<Word>;

/// The most cells a title takes of a line.
const TITLE: usize = 40;

/// From how much of a limit a figure warns, in percent.
const NEAR: u64 = 80;

/// What the session says of itself that no event does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct About {
    pub(crate) title: Option<String>,
    pub(crate) session: Option<String>,
    /// Whether its commands are confined, when it can say.
    pub(crate) sandboxed: Option<bool>,
}

/// Everything a line can show.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Facts {
    /// The folder as a person reads it, and as a program opens it.
    pub(crate) cwd: String,
    pub(crate) folder: String,
    /// The machine it is on, when that is another one.
    pub(crate) machine: Option<String>,
    pub(crate) branch: Option<String>,
    pub(crate) about: About,
    pub(crate) vim: Option<&'static str>,
    /// The provider's name, when another model reads the same without it.
    pub(crate) ahead: Option<String>,
    pub(crate) model: String,
    pub(crate) model_id: String,
    pub(crate) provider: String,
    pub(crate) effort: Option<String>,
    pub(crate) permission_mode: &'static str,
    /// Whether the mode holds only until the user writes.
    pub(crate) is_mode_held: bool,
    pub(crate) context: Option<ContextUse>,
    pub(crate) figures: Figures,
    pub(crate) usage: Option<Usage>,
    pub(crate) jobs: usize,
    pub(crate) agents: usize,
    pub(crate) busy: bool,
}

/// The first letter in capitals, as every bare label of the surface has it.
fn capital(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + chars.as_str()
    })
}

/// What the machine's sandbox is called.
fn sandbox() -> &'static str {
    match std::env::consts::OS {
        "macos" => "macOS",
        "linux" => "Linux",
        other => other,
    }
}

/// `1 job`, `2 jobs`, or nothing for none.
fn counted(count: usize, one: &str) -> Option<String> {
    match count {
        0 => None,
        1 => Some(format!("1 {one}")),
        many => Some(format!("{many} {one}s")),
    }
}

impl Facts {
    pub(crate) fn of(app: &App) -> Self {
        let (provider, _) = app.model.split_once('/').unwrap_or_default();
        let (ahead, model) = app.names.model(&app.model);
        Self {
            cwd: app.cwd.clone(),
            folder: app
                .folder()
                .map(|folder| folder.display().to_string())
                .unwrap_or_default(),
            machine: app.machine.as_ref().map(|it| it.name.clone()),
            branch: app.branch.clone(),
            about: app.about.clone(),
            vim: app.editing_label(),
            ahead: ahead.map(str::to_owned),
            model: model.to_owned(),
            model_id: app.model.clone(),
            provider: app.names.provider(provider).to_owned(),
            effort: app.effort.as_deref().map(capital),
            is_mode_held: app.is_mode_held,
            permission_mode: match app.mode {
                PermissionMode::Manual => "Manual",
                PermissionMode::Auto => "Auto",
                _ => "All",
            },
            context: app.context.clone(),
            figures: app.figures,
            usage: app.usage,
            jobs: app.background_jobs,
            agents: app.live_agents,
            busy: app.status.busy(),
        }
    }

    /// The share of the context that is full, in percent.
    fn percent(&self) -> Option<u64> {
        let context = self.context.as_ref()?;
        let window = context.window.filter(|window| *window > 0)?;
        Some(context.used?.saturating_mul(100) / window)
    }

    /// `value` as a template draws it, and nothing when there is nothing to say of it.
    fn shown(&self, value: RowValue) -> Said {
        let plain = |text: Option<String>, role| -> Said {
            text.into_iter()
                .filter(|text| !text.is_empty())
                .map(|text| Word::new(text, role))
                .collect()
        };
        let dim = |text: Option<String>| plain(text, Role::Dim);
        let near = |much: bool| if much { Role::Warn } else { Role::Dim };
        let usage = self.usage;
        match value {
            RowValue::Cwd => {
                let machine = self.machine.as_ref().filter(|_| !self.cwd.is_empty());
                let machine = machine.map(|name| format!("{}:", display_safe(name)));
                let mut words = plain(machine, Role::Steer);
                words.extend(dim(Some(self.cwd.clone())));
                words
            }
            RowValue::Branch => match &self.branch {
                Some(branch) => vec![
                    Word::new(format!("{BRANCH} "), Role::Accent),
                    Word::new(branch, Role::Dim),
                ],
                None => Vec::new(),
            },
            RowValue::Title => dim(self.about.title.as_deref().map(|it| one_line(it, TITLE))),
            RowValue::Session => plain(self.about.session.clone(), Role::Faint),
            RowValue::Vim => plain(
                self.vim.map(str::to_owned),
                match self.vim {
                    Some("INSERT") => Role::User,
                    _ => Role::Accent,
                },
            ),
            RowValue::Model => {
                let mut said = plain(self.ahead.clone(), Role::Prose);
                if !said.is_empty() {
                    said.push(Word::new(" / ", Role::Dim));
                }
                said.extend(plain(Some(self.model.clone()), Role::Prose));
                said
            }
            RowValue::ModelId => plain(Some(self.model_id.clone()), Role::Prose),
            RowValue::Provider => dim(Some(self.provider.clone())),
            RowValue::Effort => dim(self.effort.clone()),
            RowValue::PermissionMode if self.is_mode_held => {
                let held = format!("{} until you write", self.permission_mode);
                plain(Some(held), Role::Warn)
            }
            RowValue::PermissionMode => dim(Some(self.permission_mode.to_owned())),
            RowValue::ContextPercent => {
                let full = self.percent();
                let role = near(full.is_some_and(|full| full >= NEAR));
                plain(full.map(|full| format!("{full}%")), role)
            }
            RowValue::ContextUsed => dim(self.context.as_ref().and_then(|it| it.used).map(count)),
            RowValue::ContextWindow => {
                dim(self.context.as_ref().and_then(|it| it.window).map(count))
            }
            RowValue::Cost => {
                let Figures {
                    cost, cost_limit, ..
                } = self.figures;
                let much = cost.zip(cost_limit).is_some_and(|(cost, limit)| {
                    u128::from(cost) * 100 >= u128::from(limit) * u128::from(NEAR)
                });
                plain(cost.map(dollars), near(much))
            }
            RowValue::DiffAdded => plain(
                self.figures.lines.map(|lines| format!("+{}", lines.added)),
                Role::User,
            ),
            RowValue::DiffRemoved => plain(
                self.figures
                    .lines
                    .map(|lines| format!("\u{2212}{}", lines.removed)),
                Role::Alert,
            ),
            RowValue::DiffFiles => dim(self.figures.lines.map(|lines| lines.files.to_string())),
            RowValue::TokensIn => dim(usage.map(|usage| count(usage.input_tokens))),
            RowValue::TokensOut => dim(usage.map(|usage| count(usage.output_tokens))),
            RowValue::TokensReasoning => dim(usage
                .and_then(|usage| usage.reasoning_tokens)
                .filter(|tokens| *tokens > 0)
                .map(count)),
            RowValue::Jobs => dim(counted(self.jobs, "job")),
            RowValue::Agents => dim(counted(self.agents, "agent")),
            RowValue::Sandbox => match self.about.sandboxed {
                Some(true) => dim(Some(format!("{} sandbox", sandbox()))),
                Some(false) => plain(Some("No sandbox".to_owned()), Role::Warn),
                None => Vec::new(),
            },
            // The keys are pieces of their own, which the line that holds them draws.
            _ => Vec::new(),
        }
    }

    /// `value` as a program reads it: numbers without units, and nothing when unknown.
    fn raw(&self, value: RowValue) -> String {
        let number = |number: Option<u64>| number.map(|n| n.to_string()).unwrap_or_default();
        let text = |text: &Option<String>| text.clone().unwrap_or_default();
        let lines = self.figures.lines;
        match value {
            RowValue::Cwd => self.folder.clone(),
            RowValue::Branch => text(&self.branch),
            RowValue::Title => text(&self.about.title),
            RowValue::Session => text(&self.about.session),
            RowValue::Vim => self.vim.unwrap_or_default().to_owned(),
            RowValue::Model => self.model.clone(),
            RowValue::ModelId => self.model_id.clone(),
            RowValue::Provider => self.provider.clone(),
            RowValue::Effort => text(&self.effort),
            RowValue::PermissionMode => self.permission_mode.to_owned(),
            RowValue::ContextPercent => number(self.percent()),
            RowValue::ContextUsed => number(self.context.as_ref().and_then(|it| it.used)),
            RowValue::ContextWindow => number(self.context.as_ref().and_then(|it| it.window)),
            RowValue::Cost => self
                .figures
                .cost
                .map(|cost| format!("{:.4}", cost as f64 / COST_UNITS_PER_USD))
                .unwrap_or_default(),
            RowValue::DiffAdded => number(lines.map(|lines| lines.added)),
            RowValue::DiffRemoved => number(lines.map(|lines| lines.removed)),
            RowValue::DiffFiles => number(lines.map(|lines| lines.files as u64)),
            RowValue::TokensIn => number(self.usage.map(|usage| usage.input_tokens)),
            RowValue::TokensOut => number(self.usage.map(|usage| usage.output_tokens)),
            RowValue::TokensReasoning => {
                number(self.usage.and_then(|usage| usage.reasoning_tokens))
            }
            RowValue::Jobs => self.jobs.to_string(),
            RowValue::Agents => self.agents.to_string(),
            RowValue::Sandbox => match self.about.sandboxed {
                Some(true) => sandbox().to_owned(),
                Some(false) => "none".to_owned(),
                None => String::new(),
            },
            _ => String::new(),
        }
    }
}

/// A cost in cents, which is all of it that is worth reading at a glance.
pub(crate) fn dollars(units: u64) -> String {
    let usd = units as f64 / COST_UNITS_PER_USD;
    if units > 0 && usd < 0.01 {
        return "<$0.01".to_owned();
    }
    if usd < 1.0 {
        return format!("${usd:.2}");
    }
    format_usd(usd)
}

/// The words of `template`, or nothing when it holds values and none has anything to say.
fn filled(template: &RowTemplate, facts: &Facts) -> Said {
    let mut said: Said = Vec::new();
    let mut values = false;
    let mut spoke = false;
    // After a value that says nothing, the space before it would stand beside the one
    // after it.
    let mut skipped = false;
    for part in template.parts() {
        match part {
            RowPart::Text(text) => {
                let open = said.last().is_none_or(|word| word.text.ends_with(' '));
                let text = match text.strip_prefix(' ') {
                    Some(rest) if skipped && open => rest,
                    _ => text,
                };
                if !text.is_empty() {
                    said.push(Word::new(text, Role::Dim));
                }
                skipped = false;
            }
            RowPart::Value(value, role) => {
                values = true;
                let shown = facts.shown(*value);
                skipped = shown.is_empty();
                spoke |= !skipped;
                said.extend(shown.into_iter().map(|word| Word {
                    role: role.unwrap_or(word.role),
                    ..word
                }));
            }
            _ => {}
        }
    }
    if values && !spoke {
        return Vec::new();
    }
    if let Some(word) = said.last_mut() {
        word.text.truncate(word.text.trim_end().len());
    }
    said.retain(|word| !word.text.is_empty());
    said
}

/// One of the two lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Which {
    Title,
    Status,
}

impl Which {
    pub(crate) const BOTH: [Self; 2] = [Self::Title, Self::Status];

    /// What config calls it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Title => "titleline",
            Self::Status => "statusline",
        }
    }

    pub(crate) fn of(self, rows: &Rows) -> &Row {
        match self {
            Self::Title => &rows.titleline,
            Self::Status => &rows.statusline,
        }
    }
}

/// One list of a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Group {
    Left,
    Center,
    Right,
}

/// A piece of a line, drawn or left out whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Item {
    Said(Said),
    /// Where the keys that work now go, each a piece of its own.
    Hints,
}

/// A line with its values filled in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Filled {
    pub(crate) left: Vec<Item>,
    pub(crate) center: Vec<Item>,
    pub(crate) right: Vec<Item>,
}

impl Filled {
    /// Whether it shows the keys.
    pub(crate) fn teaches(&self) -> bool {
        [&self.left, &self.center, &self.right]
            .into_iter()
            .flatten()
            .any(|item| *item == Item::Hints)
    }
}

/// What `which` line shows.
pub(crate) fn fill(which: Which, rows: &Rows, facts: &Facts, printed: &script::Printed) -> Filled {
    let row = match which.of(rows) {
        Row::Script(_) => match printed.line(Place::whole(which)) {
            Some(said) => {
                return Filled {
                    left: vec![Item::Said(said.clone())],
                    ..Filled::default()
                };
            }
            // It has printed nothing yet, or it does not work.
            None => &Rows::default(),
        },
        Row::Parts { .. } => rows,
        _ => &Rows::default(),
    };
    let Row::Parts {
        left,
        center,
        right,
    } = which.of(row)
    else {
        return Filled::default();
    };
    let group = |group, entries: &[RowEntry]| -> Vec<Item> {
        entries
            .iter()
            .enumerate()
            .filter_map(|(at, entry)| match entry {
                RowEntry::Template(template)
                    if matches!(template.parts(), [RowPart::Value(RowValue::Hints, _)]) =>
                {
                    Some(Item::Hints)
                }
                RowEntry::Template(template) => Some(Item::Said(filled(template, facts))),
                RowEntry::Script(_) => printed
                    .line(Place::entry(which, group, at))
                    .cloned()
                    .map(Item::Said),
                _ => None,
            })
            .filter(|item| !matches!(item, Item::Said(said) if said.is_empty()))
            .collect()
    };
    Filled {
        left: group(Group::Left, left),
        center: group(Group::Center, center),
        right: group(Group::Right, right),
    }
}

/// Whether one of the two lines shows `value`, or a program reads it.
pub(crate) fn wants(rows: &Rows, values: &[RowValue]) -> bool {
    Which::BOTH.into_iter().any(|which| {
        let row = which.of(rows);
        let shows = |entry: &RowEntry| match entry {
            RowEntry::Template(template) => template
                .parts()
                .iter()
                .any(|part| matches!(part, RowPart::Value(value, _) if values.contains(value))),
            _ => false,
        };
        row.scripts().next().is_some()
            || matches!(row, Row::Parts { left, center, right }
                if [left, center, right].into_iter().flatten().any(shows))
    })
}

#[cfg(test)]
mod tests;
