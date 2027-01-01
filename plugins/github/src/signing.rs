//! Leading the owner through the sign-in, on a page that asks and goes on by itself.

use std::path::Path;
use std::time::{Duration, Instant};

use servo_agent_plugin_sdk::{
    OpenPage, PageAnswer, PageChoice, PageCode, PagePart, PageQuestion, PromptAdornmentSpan, Role,
};

use crate::account::{Account, Entering, SignInProblem};
use crate::repository::Repository;
use crate::writer::Reach;

const TITLE: &str = "Sign in to GitHub";
/// How soon GitHub is asked again whether the owner chose the repository.
const LOOK_AGAIN: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 5000 });
/// How long one waits at most between two such questions, once it takes long.
const SELDOM: Duration = Duration::from_secs(60);

pub(crate) fn say(text: impl Into<String>, role: Role) -> PromptAdornmentSpan {
    PromptAdornmentSpan::new(text, role)
}

/// Words that lead to `url`.
pub(crate) fn link(text: impl Into<String>, url: String) -> PromptAdornmentSpan {
    say(text, Role::Accent).with_link(Some(url))
}

/// An account, as it is called on GitHub.
pub(crate) fn user(login: &str) -> PromptAdornmentSpan {
    link(format!("@{login}"), format!("https://github.com/{login}"))
}

pub(crate) fn place(repository: &Repository) -> PromptAdornmentSpan {
    let Repository { host, owner, name } = repository;
    let whole = format!("{owner}/{name}");
    let url = format!("https://{host}/{whole}");
    link(whole, url)
}

/// What goes on, with the sign of it.
fn waits(words: Vec<PromptAdornmentSpan>) -> Vec<PromptAdornmentSpan> {
    let mut spans = vec![say("◔", Role::Accent).with_turning(true)];
    spans.push(say(" ", Role::Dim));
    spans.extend(words);
    spans
}

/// A question that a thing which goes on can end before it is answered.
enum Ended<T> {
    /// It went on by itself.
    ByItself(T),
    /// The owner chose the row, or left.
    ByOwner(Option<usize>),
}

/// Ask `question` until it is answered or `goes_on` is done.
async fn ask_during<T>(
    page: &dyn OpenPage,
    question: PageQuestion,
    goes_on: impl Future<Output = T>,
) -> Ended<T> {
    tokio::select! {
        biased;
        done = goes_on => Ended::ByItself(done),
        answer = page.ask(question) => Ended::ByOwner(match answer {
            Some(PageAnswer::Chosen(row)) => Some(row),
            _ => None,
        }),
    }
}

/// Have the owner enter a code on GitHub. It gives the name of their account, or nothing when
/// they left.
pub(crate) async fn enter(account: &Account, page: &dyn OpenPage) -> Option<String> {
    loop {
        let cancel = PageQuestion::new(TITLE)
            .with_choices(vec![PageChoice::new("Cancel")])
            .with_waits(waits(vec![say("Asking GitHub for a code…", Role::Dim)]));
        let begun = match ask_during(page, cancel, account.begin()).await {
            Ended::ByItself(begun) => begun,
            Ended::ByOwner(_) => return None,
        };
        let problem = match begun {
            Ok(entering) => {
                let question = the_code(&entering);
                match ask_during(page, question, account.finish(entering)).await {
                    Ended::ByItself(Ok(login)) => return Some(login),
                    Ended::ByItself(Err(problem)) => problem,
                    Ended::ByOwner(_) => return None,
                }
            }
            Err(problem) => problem,
        };
        match page.ask(failed(&problem)).await {
            Some(PageAnswer::Chosen(0)) => {}
            _ => return None,
        }
    }
}

fn the_code(entering: &Entering) -> PageQuestion {
    let shown = entering.url.trim_start_matches("https://");
    let minutes = (entering.lasts.as_secs() / 60).max(1);
    let unit = if minutes == 1 { "minute" } else { "minutes" };
    PageQuestion::new(TITLE)
        .with_text(vec![PagePart::spans(vec![
            say("Enter this code on ", Role::Prose),
            link(shown, entering.url.to_owned()),
            say(":", Role::Prose),
        ])])
        .with_code(Some(PageCode::new(&entering.code).with_under(vec![
            PagePart::note(
                "Enter only a code that this window shows you. Whoever gave you another one \
                 would get to use your account.",
            ),
        ])))
        .with_choices(vec![
            PageChoice::new("Open the page").with_opens(Some(entering.url.to_owned())),
            PageChoice::new("Cancel"),
        ])
        .with_waits(waits(vec![say(
            format!("Waiting for GitHub… the code works for {minutes} {unit}"),
            Role::Dim,
        )]))
}

fn failed(problem: &SignInProblem) -> PageQuestion {
    let (says, again) = match problem {
        SignInProblem::Expired => (
            "The code ran out before it was entered".to_owned(),
            "Get a new code",
        ),
        SignInProblem::Denied => (
            "The sign-in was refused on GitHub".to_owned(),
            "Get a new code",
        ),
        SignInProblem::Unreachable => ("GitHub can't be reached".to_owned(), "Try again"),
        SignInProblem::NoStore(why) => (format!("The sign-in can't be kept: {why}"), "Try again"),
    };
    PageQuestion::new(TITLE)
        .with_text(vec![PagePart::spans(vec![
            say("▲ ", Role::Warn),
            say(says, Role::Prose),
        ])])
        .with_choices(vec![PageChoice::new(again), PageChoice::new("Cancel")])
}

/// Wait until the sign-in reaches `repository`, for as long as it takes.
pub(crate) async fn reached(account: &Account, reach: &Reach, repository: &Repository) {
    let since = Instant::now();
    loop {
        tokio::time::sleep((since.elapsed() / 10).clamp(LOOK_AGAIN, SELDOM)).await;
        if matches!(reach.look(account, repository).await, Ok(true)) {
            return;
        }
    }
}

/// Have the owner choose `repository` for Servo, unless it is already. `false` when they left.
pub(crate) async fn choose(
    account: &Account,
    login: &str,
    reach: &Reach,
    repository: &Repository,
    page: &dyn OpenPage,
) -> bool {
    // What is asked for next says why GitHub does not answer.
    if !matches!(reach.look(account, repository).await, Ok(false)) {
        return true;
    }
    let owner = &repository.owner;
    let whose = if owner.eq_ignore_ascii_case(login) {
        "Choose it on GitHub.".to_owned()
    } else {
        format!("Choose it on GitHub, or ask an owner of {owner} to.")
    };
    let question = PageQuestion::new(TITLE)
        .with_text(vec![
            PagePart::spans(vec![
                say("✓", Role::User),
                say(" Signed in as ", Role::Prose),
                user(login),
            ]),
            PagePart::text(""),
            PagePart::spans(vec![
                say("▲", Role::Warn),
                say(" Servo can't reach ", Role::Prose),
                place(repository),
                say(" yet", Role::Prose),
            ]),
            PagePart::text(whose),
        ])
        .with_choices(vec![
            PageChoice::new("Choose repositories on GitHub").with_opens(Some(account.choose_url())),
            PageChoice::new("Go on without it").with_note("uses gh, if it is signed in".to_owned()),
        ])
        .with_waits(waits(vec![
            say("Waiting for ", Role::Dim),
            place(repository),
            say("…", Role::Dim),
        ]));
    let goes_on = reached(account, reach, repository);
    !matches!(
        ask_during(page, question, goes_on).await,
        Ended::ByOwner(None)
    )
}

/// How things stand, for `/github`.
pub(crate) struct Standing {
    pub(crate) login: Option<String>,
    pub(crate) gh: Option<String>,
    /// The project's, and whether Servo's sign-in reaches it, when it is on github.com and
    /// GitHub said.
    pub(crate) repository: Option<(Repository, Option<bool>)>,
}

impl Standing {
    pub(crate) async fn of(
        account: &Account,
        folder: &Path,
        project: Option<(&Repository, &Reach)>,
    ) -> Self {
        let (login, gh) = tokio::join!(account.login(), account.gh(folder));
        let repository = match (project, &login) {
            (Some((repository, reach)), Some(_)) if repository.is_on_github() => {
                let reaches = reach.look(account, repository).await.ok();
                Some((repository.clone(), reaches))
            }
            (project, _) => project.map(|(repository, _)| (repository.clone(), None)),
        };
        Self {
            login,
            gh,
            repository,
        }
    }

    pub(crate) fn is_out_of_reach(&self) -> bool {
        matches!(self.repository, Some((_, Some(false))))
    }

    /// What the page says, in a column for the names and one for the rest.
    pub(crate) fn says(&self) -> Vec<PagePart> {
        let named = |name: &str, spans: Vec<PromptAdornmentSpan>| {
            let mut line = vec![say(format!("{name:<15}"), Role::Dim)];
            line.extend(spans);
            PagePart::spans(line)
        };
        // A login that has no plain name is said to be there.
        let gh = |login: &str| match login {
            "" => say("signed in", Role::Prose),
            login => user(login),
        };
        let mut lines = vec![named(
            "Signed in as",
            match (&self.login, &self.gh) {
                (Some(login), _) => vec![user(login), say(", with Servo's sign-in", Role::Prose)],
                (None, Some(login)) => vec![gh(login), say(", with gh", Role::Prose)],
                (None, None) => vec![say("nobody", Role::Prose)],
            },
        )];
        if let Some((repository, reaches)) = &self.repository {
            let mut spans = vec![place(repository)];
            match reaches {
                Some(true) => spans.extend([
                    say("  ✓", Role::User),
                    say(" can read, push and merge", Role::Prose),
                ]),
                Some(false) => spans.extend([
                    say("  ▲", Role::Warn),
                    say(" not chosen for Servo yet", Role::Prose),
                ]),
                None => {}
            }
            lines.push(named("Repository", spans));
        }
        if self.login.is_some() {
            lines.push(named(
                "gh",
                match self.gh.as_deref() {
                    Some("") => vec![say("signed in", Role::Prose)],
                    Some(login) => vec![say("signed in as ", Role::Prose), user(login)],
                    None => vec![say("not signed in", Role::Prose)],
                },
            ));
        }
        lines
    }
}

/// What the owner does on the page of `/github`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Wants {
    SignIn,
    SignOut,
    /// To see it anew: the repository was chosen meanwhile.
    Again,
    Nothing,
}

pub(crate) async fn overview(
    standing: &Standing,
    account: &Account,
    project: Option<(&Repository, &Reach)>,
    page: &dyn OpenPage,
) -> Wants {
    let (rows, wants) = match standing.login {
        Some(_) => (
            vec![
                PageChoice::new("Choose repositories on GitHub")
                    .with_opens(Some(account.choose_url())),
                PageChoice::new("Sign out"),
            ],
            Wants::SignOut,
        ),
        None => (
            vec![
                PageChoice::new("Sign in with a code")
                    .with_note("about a minute, in your browser".to_owned()),
                PageChoice::new("Close"),
            ],
            Wants::SignIn,
        ),
    };
    let taken = match wants {
        Wants::SignIn => 0,
        _ => 1,
    };
    let question = PageQuestion::new("GitHub")
        .with_text(standing.says())
        .with_choices(rows);
    let changes = async {
        match project.filter(|_| standing.is_out_of_reach()) {
            Some((repository, reach)) => reached(account, reach, repository).await,
            None => std::future::pending().await,
        }
    };
    match ask_during(page, question, changes).await {
        Ended::ByItself(()) => Wants::Again,
        Ended::ByOwner(Some(row)) if row == taken => wants,
        Ended::ByOwner(_) => Wants::Nothing,
    }
}

/// Whether the owner means it.
pub(crate) async fn signs_out(page: &dyn OpenPage) -> bool {
    let question = PageQuestion::new("Sign out of GitHub?")
        .with_text(vec![PagePart::text(
            "Servo forgets the sign-in on this computer. Auto-Merge and mentions of issues \
             and pull requests use gh after that, if it is signed in.",
        )])
        .with_choices(vec![
            PageChoice::new("Stay signed in"),
            PageChoice::new("Sign out"),
        ]);
    page.ask(question).await == Some(PageAnswer::Chosen(1))
}

#[cfg(test)]
pub(crate) mod tests;
