//! The settings to tick, alone or beside the pull requests they are for.

use servo_agent_sdk::{
    Browser, BrowserCell, BrowserSource, BrowserView, FormItem, FormLevel, FormSwitch,
    FrontendServices, GitHubRepository, GithubState, OpenPage, Page, PageAnswer, PageChoice,
    PageForm, PagePart, PageQuestion, PromptAdornmentSpan, Result, Role, Sheet,
};

use crate::pull::Pull;
use crate::settings::{Merge, Settings};

pub(crate) const NAME: &str = "Auto-Merge";

/// A page with nothing on it, for a question that has the whole of it.
struct Nothing;

impl BrowserSource for Nothing {
    fn read(&self, _row: usize, _sheet: Sheet) -> Vec<PagePart> {
        Vec::new()
    }

    fn find(&self, _text: &str) -> Vec<usize> {
        Vec::new()
    }
}

/// Open a page to ask on.
pub(crate) async fn empty(services: &dyn FrontendServices) -> Result<Box<dyn OpenPage>> {
    let browser = Browser::new(
        vec![BrowserView::new("", Vec::new())],
        Vec::new(),
        Vec::new(),
    );
    services
        .open_page(Page::browser(NAME, browser, Nothing))
        .await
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

/// The settings as a form.
fn form(settings: Settings, gh: bool) -> PageForm {
    let posts = if gh {
        ""
    } else {
        ". Needs gh, which is not installed"
    };
    let switches = vec![
        FormSwitch::new("Fix merge conflicts", settings.conflicts),
        FormSwitch::new("Fix failed checks", settings.ci),
        FormSwitch::new("Fix review comments", settings.comments),
        FormSwitch::new(
            format!("Resolve a comment once it's fixed{posts}"),
            settings.resolve,
        )
        .with_under(Some(2)),
        FormSwitch::new(
            format!("Reply with what was done (posts as you){posts}"),
            settings.reply,
        )
        .with_under(Some(2)),
    ];
    let levels = Merge::ALL.map(|merge| {
        let level = FormLevel::new(merge.name(), merge.tone(), merge.note());
        match merge {
            Merge::Auto => level.with_also(
                "It still asks if it resolved a person's comment",
                vec![2, 3],
            ),
            _ => level,
        }
    });
    let at = Merge::ALL.iter().position(|merge| *merge == settings.merge);
    PageForm::new(switches).with_levels("Merge", levels.to_vec(), at.unwrap_or(0))
}

fn filled(on: &[bool], level: usize) -> Settings {
    let on = |at: usize| on.get(at).copied().unwrap_or(false);
    Settings {
        conflicts: on(0),
        ci: on(1),
        comments: on(2),
        resolve: on(3),
        reply: on(4),
        merge: Merge::ALL.get(level).copied().unwrap_or_default(),
    }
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
