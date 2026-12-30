//! `servo import` and `/import`: copying a person's own setup from other coding tools.
//!
//! Another tool's files are only read, and only once the person asks. Before that, the first
//! setup looks at which of their folders there are.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_core::{ConfigOverride, ProjectConfigPolicy};
use servo_agent_sdk::{
    IMPORT_TOOLS, ImportAdmin, ImportOffer, ImportState, ImportWhole, Result, SESSIONS_DIR,
};

use crate::app::{self, Given};
use crate::args::{Fail, ImportArgs};
use crate::manager::{failed, finished};
use crate::out::Out;
use crate::table::printable;

mod found;
mod offer;
mod rules;
mod servers;
mod starlark;
mod state;
mod writing;

use offer::{Offer, Present};
use writing::Places;

/// A tool that a setup can come from, in the order of [`IMPORT_TOOLS`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Tool {
    Claude,
    Codex,
    Cursor,
    Copilot,
    OpenCode,
    Pi,
}

impl Tool {
    const ALL: [Self; 6] = [
        Self::Claude,
        Self::Codex,
        Self::Cursor,
        Self::Copilot,
        Self::OpenCode,
        Self::Pi,
    ];

    /// What a command line calls it.
    fn word(self) -> &'static str {
        IMPORT_TOOLS[self as usize].0
    }

    fn name(self) -> &'static str {
        IMPORT_TOOLS[self as usize].1
    }

    /// Its folder below the person's home, by which it is known to be there.
    fn folder(self) -> &'static str {
        match self {
            Self::Claude => ".claude",
            Self::Codex => ".codex",
            Self::Cursor => ".cursor",
            Self::Copilot => ".copilot",
            Self::OpenCode => ".config/opencode",
            Self::Pi => ".pi/agent",
        }
    }

    fn is_in(self, home: &Path) -> bool {
        home.join(self.folder()).is_dir()
            // Claude Code keeps its servers beside the folder.
            || (self == Self::Claude && home.join(".claude.json").is_file())
    }
}

/// Finds the setups of other tools, for a surface.
#[derive(Clone)]
pub(crate) struct Admin {
    given: Given,
}

impl Admin {
    pub(crate) fn new(given: Given) -> Self {
        Self { given }
    }

    fn places(&self) -> std::result::Result<Places, Fail> {
        // The import is the person's own, so no project has a say in it.
        let sources = app::sources_at(None, ProjectConfigPolicy::UserOnly, &self.given)?;
        let homeless = || {
            Fail::new(
                "there is no home folder to look in",
                "make sure that HOME is set",
            )
        };
        let home = app::user_home(&sources.env).ok_or_else(homeless)?;
        let host = app::host_context(&sources);
        let servo_home = host.servo_home().ok_or_else(homeless)?.to_path_buf();
        Ok(Places {
            sources,
            home,
            servo_home,
            store: None,
        })
    }

    fn offer(&self, only: Option<&str>) -> std::result::Result<Offer, Fail> {
        offer(self.places()?, only, jiff::ZonedDateTime::now().date())
    }
}

fn offer(
    places: Places,
    only: Option<&str>,
    today: jiff::civil::Date,
) -> std::result::Result<Offer, Fail> {
    let tools = Tool::ALL.into_iter();
    let tools = tools.filter(|tool| only.is_none_or(|only| only == tool.word()));
    let there = tools.filter(|tool| tool.is_in(&places.home));
    let setups: Vec<_> = there.map(|tool| found::setup(tool, &places.home)).collect();
    let unreadable = |error: std::io::Error| {
        Fail::new(
            format!("AGENTS.md in the Servo home cannot be read: {error}"),
            "check its permissions",
        )
    };
    let agents = match std::fs::read_to_string(places.agents()) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(unreadable(error)),
    };
    let keys = setups.iter().flat_map(|setup| &setup.servers);
    let has_keys = keys.map(|server| server.keys()).sum::<usize>() > 0;
    // The keychain can ask the person something, so it is left alone when it isn't needed.
    let keeps_keys = has_keys && places.keeps_keys();
    let present = Present {
        configs: writing::configs(&places.sources),
        agents,
        state: state::State::read(&places.state()),
        keeps_keys,
    };
    Ok(Offer::of(&setups, present, today, places))
}

/// The tools that the first setup of Servo asks about. It reads nothing of theirs.
fn tools_to_offer(places: &Places) -> Vec<String> {
    let sessions = std::fs::read_dir(places.servo_home.join(SESSIONS_DIR));
    let used = sessions.is_ok_and(|mut sessions| {
        sessions.any(|entry| entry.is_ok_and(|entry| entry.path().is_dir()))
    });
    if used || places.state().exists() {
        return Vec::new();
    }
    let there = Tool::ALL.iter().filter(|tool| tool.is_in(&places.home));
    there.map(|tool| tool.name().to_owned()).collect()
}

/// What to say when there is nothing on the list.
fn nothing(only: Option<&str>) -> String {
    let names: Vec<&str> = IMPORT_TOOLS
        .iter()
        .filter(|(word, _)| only.is_none_or(|only| only == *word))
        .map(|(_, name)| *name)
        .collect();
    let names = match &names[..] {
        [rest @ .., last] if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        names => names.join(""),
    };
    format!("No setup of {names} was found on this computer.")
}

#[async_trait]
impl ImportAdmin for Admin {
    async fn first_offer(&self) -> Result<Vec<String>> {
        let admin = self.clone();
        let work = tokio::task::spawn_blocking(move || {
            Ok(tools_to_offer(&admin.places().map_err(failed)?))
        });
        finished("the look for other tools", work).await
    }

    async fn look(&self, only: Option<&str>) -> Result<Arc<dyn ImportOffer>> {
        let (admin, only) = (self.clone(), only.map(str::to_owned));
        let work = tokio::task::spawn_blocking(move || {
            let only = only.as_deref();
            let mut offer = admin.offer(only).map_err(failed)?;
            if offer.rows.is_empty() && offer.said.is_none() {
                offer.said = Some(nothing(only));
            }
            Ok(Arc::new(offer) as Arc<dyn ImportOffer>)
        });
        finished("the look at the other tools", work).await
    }
}

/// `servo import` without a screen: print the list, or take what is ticked on it.
pub(crate) fn run(
    args: &ImportArgs,
    overrides: &[ConfigOverride],
) -> std::result::Result<(), Fail> {
    let only = args.only.as_deref();
    let offer = Admin::new(overrides.into()).offer(only)?;
    let mut out = Out::stdout();
    if offer.rows.is_empty() {
        let said = offer.said.unwrap_or_else(|| nothing(only));
        return out.line(said);
    }
    if !args.yes {
        return out.line(printed(&offer).trim_end());
    }
    // Nobody is there to say that their changes can go.
    let rows = offer.rows.iter().enumerate();
    let (kept, ticked): (Vec<_>, Vec<_>) = rows
        .filter(|(_, row)| row.state == ImportState::Ticked)
        .partition(|(_, row)| row.warning.is_some());
    let ticked: Vec<usize> = ticked.into_iter().map(|(at, _)| at).collect();
    if let Some(warning) = offer.warning(&ticked) {
        out.line(warning)?;
    }
    let report = writing::bring(&offer, &offer.picked(&ticked))?;
    out.line(match report.brought {
        0 => "Nothing new is ticked, so nothing was written.".to_owned(),
        _ => report.text(),
    })?;
    for (_, row) in kept {
        out.line(format!(
            "{} of {} were not brought, because you changed them in Servo. servo import shows \
             the changes.",
            row.name, row.under
        ))?;
    }
    Ok(())
}

/// The whole list, for a person or a file.
fn printed(offer: &Offer) -> String {
    let mut text = String::new();
    if let Some(said) = &offer.said {
        text.push_str(&format!("{said}\n\n"));
    }
    let mut under = "";
    for row in &offer.rows {
        if row.under != under {
            if !under.is_empty() {
                text.push('\n');
            }
            under = &row.under;
            text.push_str(&format!("{under}\n"));
        }
        let mark = match row.state {
            ImportState::Ticked => "[x]",
            ImportState::Unticked => "[ ]",
            ImportState::Works => " ✓ ",
            _ => " - ",
        };
        text.push_str(&format!(
            "  {mark} {}  {}\n",
            printable(&row.name),
            printable(&row.note)
        ));
        for said in row.warning.iter().chain(&row.details) {
            text.push_str(&format!("        {}\n", printable(said)));
        }
        // The names of commands are all in the note.
        if let (ImportState::NotCopied, Some(ImportWhole::Text(whole))) = (row.state, &row.whole) {
            for line in whole.lines() {
                text.push_str(&format!("          {}\n", printable(line)));
            }
        }
    }
    text.push_str(
        "\n[x] is what --yes brings. Nothing was written, and the other tools' files are never \
         changed.\n",
    );
    text
}

/// Why a surface cannot do this here.
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
pub(crate) fn no_screen() -> Fail {
    Fail::new(
        "servo import shows its list in a terminal, and there is none here",
        "use --dry-run to print the list, or --yes to bring what is ticked on it",
    )
}

#[cfg(test)]
mod tests;
