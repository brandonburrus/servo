//! The page of the plugins this build has: what the rows are, what is behind each, and what
//! turning one on or off asks and says.

use servo_agent_plugin_sdk::packages::PackageListing;
use servo_agent_plugin_sdk::{
    Browser, BrowserCell, BrowserColumn, BrowserRow, BrowserRowKind, BrowserSource, BrowserView,
    PageAction, PageKey, PagePart, PluginContributionsListing, PluginListing, Role, Sheet,
};

use super::packages;
use crate::text::{listed, padded, plain};

/// What [`PageAct::action`](servo_agent_plugin_sdk::PageAct::action) calls what can be done.
pub(crate) const TURN: &str = "turn";
pub(crate) const SETTINGS: &str = "settings";

/// The columns a name has before what it does.
pub(super) const WIDE: usize = 18;

#[derive(Clone)]
pub(crate) struct Plugins {
    /// The owner's Agent Plugins, or `None` where there can be none.
    packages: Option<Vec<PackageListing>>,
    /// The ones that are on, then the ones that are off.
    plugins: Vec<PluginListing>,
    /// The keys of every setting, to say which ones each plugin reads.
    keys: Vec<String>,
}

impl Plugins {
    pub(crate) fn new(mut plugins: Vec<PluginListing>, keys: Vec<String>) -> Self {
        plugins.sort_by(|one, other| (!one.enabled, &one.id).cmp(&(!other.enabled, &other.id)));
        Self {
            packages: None,
            plugins,
            keys,
        }
    }

    pub(crate) fn with_packages(mut self, packages: Option<Vec<PackageListing>>) -> Self {
        self.packages = packages;
        self
    }

    /// The Agent Plugin of the row called `id`.
    pub(crate) fn package(&self, id: &str) -> Option<&PackageListing> {
        let name = id.strip_prefix(packages::ROW)?;
        self.packages()
            .iter()
            .find(|package| package.about.name == name)
    }

    pub(super) fn packages(&self) -> &[PackageListing] {
        self.packages.as_deref().unwrap_or_default()
    }

    /// The rows before those of the plugins: the Agent Plugins under a heading, when there
    /// are any, and the heading of the plugins.
    fn before(&self) -> usize {
        match self.packages().len() {
            0 => 1,
            count => count + 2,
        }
    }

    /// The same list, where a plugin that `before` had on and that is off now still says
    /// what it adds. A plugin that is off adds nothing that could be asked for, and one
    /// that was found by its command would otherwise be lost to that search.
    pub(crate) fn since(mut self, before: &Self) -> Self {
        for plugin in self.plugins.iter_mut().filter(|plugin| !plugin.enabled) {
            if let Some(before) = before.called(&plugin.id) {
                plugin.contributions = before.contributions.clone();
            }
        }
        self
    }

    /// The plugin of the row called `id`.
    pub(crate) fn called(&self, id: &str) -> Option<&PluginListing> {
        self.plugins.iter().find(|plugin| plugin.id == id)
    }

    /// The plugin of a row, unless it is the heading over them.
    fn plugin(&self, row: usize) -> Option<&PluginListing> {
        self.plugins.get(row.checked_sub(self.before())?)
    }

    pub(crate) fn browser(&self) -> Browser {
        let head = |name| {
            BrowserRow::new(name, BrowserCell::default(), vec![0])
                .with_kind(BrowserRowKind::Label)
                .with_sheets(Vec::new())
        };
        let mut rows = Vec::new();
        if !self.packages().is_empty() {
            rows.push(head("Agent Plugins"));
            let packages = self.packages().iter();
            rows.extend(packages.map(|package| packages::row(package).with_under(Some(0))));
        }
        let built_in = rows.len();
        rows.push(head("Built in"));
        let plugins = self.plugins.iter().map(|plugin| {
            let mark = match plugin.enabled {
                true => BrowserCell::new("✓", Role::User),
                false => BrowserCell::new("–", Role::Faint),
            };
            let does = plain(&plugin.description);
            BrowserRow::new(format!("{}{does}", padded(&plugin.id, WIDE)), mark, vec![0])
                .with_id(plugin.id.clone())
                .with_actions(self.actions(plugin))
                .with_name(Some(plugin.id.clone()))
                .with_title(Some(plugin.id.clone()))
                .with_quiet(!plugin.enabled)
                .with_under(Some(built_in))
        });
        rows.extend(plugins);
        let add = self
            .packages
            .is_some()
            .then(|| PageAction::new(packages::ADD, Some(PageKey::Letter('a')), "Add"));
        Browser::new(
            vec![BrowserView::new("Plugins", vec![0])],
            vec![BrowserColumn::new("Update")],
            rows,
        )
        .with_actions(add.into_iter().collect())
    }

    fn actions(&self, plugin: &PluginListing) -> Vec<PageAction> {
        let turn = match plugin.enabled {
            true => "Turn off",
            false => "Turn on",
        };
        let turn = PageAction::new(TURN, Some(PageKey::Enter), turn);
        let turn = (!plugin.enabled || needed(plugin).is_none()).then_some(turn);
        let settings = !self.settings(plugin).is_empty();
        let settings =
            settings.then(|| PageAction::new(SETTINGS, Some(PageKey::Letter('s')), "Settings"));
        turn.into_iter().chain(settings).collect()
    }

    /// The settings `plugin` reads, but not the one that every plugin has.
    pub(crate) fn settings(&self, plugin: &PluginListing) -> Vec<&str> {
        let own = |key: &&str| {
            let rest = key.strip_prefix(plugin.id.as_str());
            let rest = rest.and_then(|rest| rest.strip_prefix('.'));
            rest.is_some_and(|rest| rest != "hook_timeout_s" && rest != "disabled")
        };
        self.keys.iter().map(String::as_str).filter(own).collect()
    }
}

/// Why `plugin` cannot be turned off, when it cannot.
pub(crate) fn needed(plugin: &PluginListing) -> Option<&str> {
    match (&plugin.needed, plugin.required) {
        (Some(why), _) => Some(why),
        (None, true) => Some("Servo does not start without it."),
        (None, false) => None,
    }
}

fn typed(plugin: &PluginListing) -> Vec<String> {
    let commands = plugin.contributions.slash_commands.iter();
    commands.map(|command| format!("/{command}")).collect()
}

/// What goes with `plugin` when it is turned off, for the person to read first.
pub(crate) fn loses(plugin: &PluginListing) -> String {
    let typed = typed(plugin);
    let model = &plugin.contributions.commands;
    let lost = match (plugin.id.as_str(), typed.len()) {
        ("commands", _) => "You lose /plugin and /config with it. Turn it on again with \
                            servo plugin enable commands in a shell."
            .to_owned(),
        ("checkpoints", _) => {
            "/undo goes away, and nothing you change from now on is recorded.".to_owned()
        }
        (_, 0) if model.is_empty() => "This session stops using it.".to_owned(),
        (_, 0) => format!("The model loses {}.", listed(model)),
        (_, count) => {
            let go = if count == 1 { "goes" } else { "go" };
            let model = match model.is_empty() {
                true => String::new(),
                false => format!(", and the model loses {}", listed(model)),
            };
            format!("{} {go} away{model}.", listed(&typed))
        }
    };
    format!("{lost} Your settings for it are kept.")
}

impl BrowserSource for Plugins {
    fn read(&self, row: usize, _: Sheet) -> Vec<PagePart> {
        let Some(plugin) = self.plugin(row) else {
            let package = row.checked_sub(1).and_then(|at| self.packages().get(at));
            return package.map(packages::details).unwrap_or_default();
        };
        let mut parts = vec![
            PagePart::text(plain(&plugin.description)),
            PagePart::Rule,
            PagePart::field("State", if plugin.enabled { "on" } else { "off" }),
            PagePart::field("From", "Servo, built in"),
        ];
        // What one that is off would add is only known when it was on before.
        if plugin.enabled || plugin.contributions != PluginContributionsListing::default() {
            parts.push(match typed(plugin) {
                typed if typed.is_empty() => PagePart::Field {
                    name: "For you".to_owned(),
                    value: "no commands".to_owned(),
                    tone: Role::Dim,
                },
                typed => PagePart::field("For you", typed.join(", ")),
            });
            let commands = &plugin.contributions.commands;
            if !commands.is_empty() {
                parts.push(PagePart::field("For the model", commands.join(", ")));
            }
        }
        if plugin.reads_sessions {
            parts.push(PagePart::field("Reads", "this project's other sessions"));
        }
        let settings = self.settings(plugin);
        if !settings.is_empty() {
            parts.push(PagePart::field("Settings", settings.join("\n")));
        }
        if let Some(why) = needed(plugin).filter(|_| plugin.enabled) {
            parts.push(PagePart::note(why));
        }
        parts
    }

    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let says = |plugin: &PluginListing| {
            let mut said = vec![plugin.id.clone(), plugin.description.clone()];
            said.extend(typed(plugin));
            said.extend(plugin.contributions.commands.iter().cloned());
            said.extend(self.settings(plugin).into_iter().map(str::to_owned));
            said.iter().any(|said| said.to_lowercase().contains(&text))
        };
        let packages = self.packages().iter().enumerate();
        let packages = packages.filter(|(_, package)| packages::says(&package.about, &text));
        let plugins = self.plugins.iter().enumerate();
        let plugins = plugins.filter(|(_, plugin)| says(plugin));
        let packages = packages.map(|(at, _)| at + 1);
        packages
            .chain(plugins.map(|(at, _)| at + self.before()))
            .collect()
    }
}

#[cfg(test)]
mod tests;
