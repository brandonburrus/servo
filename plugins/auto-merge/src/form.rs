//! The settings to tick, alone or beside the pull requests they are for.

use servo_agent_plugin_sdk::{
    BrowserCell, FormItem, FormLevel, FormSwitch, FrontendServices, GitHubRepository, GithubState,
    OpenPage, Page, PageAnswer, PageChoice, PageForm, PagePart, PageQuestion, PromptAdornmentSpan,
    Result, Role,
};

use crate::pull::Pull;
use crate::settings::{Merge, Settings, Switch};

pub(crate) const NAME: &str = "Auto-Merge";

/// Open a page to ask on.
pub(crate) async fn empty(services: &dyn FrontendServices) -> Result<Box<dyn OpenPage>> {
    services.open_page(Page::empty(NAME)).await
}

/// Whether the owner signs in, before Servo can do anything for `pull` in `repository`.
pub(crate) fn sign_in(pull: Option<Pull>, repository: &GitHubRepository) -> PageQuestion {
    let say = |text: &str| PromptAdornmentSpan::new(text, Role::Prose);
    let place = PromptAdornmentSpan::new(repository.to_string(), Role::Accent)
        .with_link(Some(repository.url()));
    let what = match pull {
        Some(pull) => vec![
            say("Auto-Merge pushes fixes to "),
            PromptAdornmentSpan::new(format!("#{}", pull.number), pull.state.role())
                .with_link(Some(repository.pull_url(pull.number))),
            say(" in "),
            place,
            say(" and merges it."),
        ],
        None => vec![
            say("Auto-Merge pushes fixes to your pull requests in "),
            place,
            say(" and merges them."),
        ],
    };
    PageQuestion::new(NAME)
        .with_text(vec![
            PagePart::text("Sign in to GitHub first?"),
            PagePart::text(""),
            PagePart::spans(what),
            PagePart::text("Servo needs your permission on GitHub for that."),
        ])
        .with_choices(vec![
            PageChoice::new("Sign in with a code")
                .with_note("about a minute, in your browser".to_owned()),
            PageChoice::new("Use gh instead")
                .with_note("run gh auth login, then /auto-merge".to_owned()),
            PageChoice::new("Not now"),
        ])
}

/// The switches in the order that the form has them.
const SWITCHES: [Switch; Switch::ALL.len()] = [
    Switch::Ci,
    Switch::Comments,
    Switch::Conflicts,
    Switch::Resolve,
    Switch::Reply,
];

/// The settings as a form.
fn form(settings: Settings, gh: bool) -> PageForm {
    let posts = if gh {
        ""
    } else {
        ". Needs gh, which is not installed"
    };
    let switches = SWITCHES.map(|switch| {
        let label = match switch {
            Switch::Ci => "Wake it for failed checks".to_owned(),
            Switch::Comments => "Wake it for review comments".to_owned(),
            Switch::Conflicts => "Wake it for merge conflicts and an outdated branch".to_owned(),
            Switch::Resolve => format!("Let it resolve comments{posts}"),
            Switch::Reply => format!("Let it reply to comments (posts as you){posts}"),
        };
        FormSwitch::new(label, settings.has(switch))
    });
    let levels = Merge::ALL.map(|merge| {
        let level = FormLevel::new(merge.name(), merge.tone(), merge.note());
        match merge {
            Merge::Auto => level.with_also(
                "It still asks if the model resolved a person's comment",
                SWITCHES
                    .iter()
                    .position(|one| *one == Switch::Resolve)
                    .into_iter()
                    .collect(),
            ),
            _ => level,
        }
    });
    let at = Merge::ALL.iter().position(|merge| *merge == settings.merge);
    PageForm::new(switches.to_vec()).with_levels("Merge", levels.to_vec(), at.unwrap_or(0))
}

fn filled(on: &[bool], level: usize) -> Settings {
    let mut settings = Settings {
        merge: Merge::ALL.get(level).copied().unwrap_or_default(),
        ..Settings::NOTHING
    };
    for (switch, on) in SWITCHES.into_iter().zip(on) {
        settings.set(switch, *on);
    }
    settings
}

/// Which settings are asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum For {
    /// Those that every pull request starts with, for the first time.
    First,
    Defaults,
    One(u64),
}

/// Ask for settings, starting with `settings`. `None` when the owner went back.
pub(crate) async fn settings(
    page: &dyn OpenPage,
    settings: Settings,
    what: For,
    gh: bool,
) -> Option<Settings> {
    let (name, verb) = match what {
        For::First => ("First time".to_owned(), "Save and start".to_owned()),
        For::Defaults => ("Your defaults".to_owned(), "Save".to_owned()),
        For::One(number) => (format!("#{number}"), format!("Use for #{number}")),
    };
    let text = match what {
        For::First => vec![PagePart::note(
            "Choose once. This becomes your default, and /auto-merge configure changes it.",
        )],
        _ => Vec::new(),
    };
    let question = PageQuestion::new("")
        .with_path(vec![NAME.to_owned(), name])
        .with_text(text)
        .with_verb(Some(verb))
        .with_form(Some(form(settings, gh)));
    match page.ask(question).await? {
        PageAnswer::Filled(chosen) => Some(filled(&chosen.on, chosen.level)),
        _ => None,
    }
}

/// Ask which of `pulls` to take care of, and how. Each comes with whether it is picked, and
/// what there is to know of it.
pub(crate) async fn choose(
    page: &dyn OpenPage,
    pulls: &[(Pull, bool, String)],
    settings: Settings,
    gh: bool,
) -> Option<(Vec<u64>, Settings)> {
    let items = pulls.iter().map(|(pull, picked, note)| {
        let name = BrowserCell::new(format!("#{}", pull.number), pull.state.role());
        FormItem::new(name, pull.title.clone())
            .with_note(note.clone())
            .with_picked(*picked)
    });
    let form = form(settings, gh)
        .with_items(items.collect())
        .with_note("For what you pick here. Your defaults stay as they are.".to_owned());
    let question = PageQuestion::new("")
        .with_path(vec![NAME.to_owned(), "Which pull requests?".to_owned()])
        .with_verb(Some("Start".to_owned()))
        .with_form(Some(form));
    let PageAnswer::Filled(chosen) = page.ask(question).await? else {
        return None;
    };
    let numbers = chosen
        .picked
        .iter()
        .filter_map(|at| pulls.get(*at))
        .map(|(pull, ..)| pull.number)
        .collect();
    Some((numbers, filled(&chosen.on, chosen.level)))
}

/// What there is to know of `pull` where it can be picked.
pub(crate) fn note(pull: &Pull, current: Option<&String>) -> String {
    if Some(&pull.branch) == current {
        "the current branch".to_owned()
    } else if pull.state == GithubState::Draft {
        "a draft".to_owned()
    } else {
        crate::pull::line(&pull.branch, 40)
    }
}

#[cfg(test)]
mod tests;
