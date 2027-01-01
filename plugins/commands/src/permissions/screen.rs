//! What the person does on the page of `/permissions`.

use std::sync::Arc;

use servo_agent_plugin_sdk::{
    ConfigAdmin, ConfigApply, Error, FrontendServices, NoticeKind, OpenPage, PageAct, PageAnswer,
    PageChoice, PageField, PagePart, PagePreview, PageQuestion, PermissionAccess, PermissionMode,
    PermissionPattern, PermissionVerdict, ProviderAdmin, Result, SessionHandle,
};

use super::page::{Facts, Item, Part, Shown, TITLE, action};
use super::reviewer::Choosing;
use super::rule::{Owned, typed};
use super::words::{VERDICTS, choice, mode};
use super::{check, choose, forget, words};
use crate::apply::apply;
use crate::text::plain;

/// What a new rule can be about: what it is called, an example, what to ask for it, and an
/// example to type.
const ABOUT: [(&str, &str, &str, &str, Option<PermissionAccess>); 3] = [
    (
        "Running a command",
        "Such as git push",
        "Which command?",
        "npm run deploy",
        None,
    ),
    (
        "Reading a file or folder",
        "Such as .env",
        "Which file or folder?",
        ".env",
        Some(PermissionAccess::Read),
    ),
    (
        "Changing a file or folder",
        "Such as migrations/",
        "Which file or folder?",
        "migrations/",
        Some(PermissionAccess::Write),
    ),
];

/// Show the page on `part`, and do what the person does there until they close it.
pub(crate) async fn open(
    part: Part,
    services: &dyn FrontendServices,
    session: Arc<dyn SessionHandle>,
) -> Result<()> {
    let config = services.config();
    let admin = services.providers();
    let mut facts = read(&*session, config.as_deref()).await;
    facts.reviewers = admin.is_some();
    if facts.report.is_none() && facts.posture.is_none() {
        services.done();
        let said = "This session has no permissions to report.";
        services.notice(NoticeKind::Feedback, said);
        return Ok(());
    }
    let shown = Shown::of(&facts);
    let page = services.open_page(shown.page(Shown::part(part))).await?;
    let mut screen = Screen {
        services,
        page,
        session,
        config,
        admin,
        facts,
        shown,
    };
    while let Some(act) = screen.page.next().await {
        if act.action == action::REVIEWER {
            screen.reviewer(services).await;
        } else {
            screen.act(&act).await;
        }
    }
    // It was looked at, and what was changed there was said there.
    services.done();
    Ok(())
}

/// Read what the page shows. What a session cannot say is left out.
async fn read(session: &dyn SessionHandle, config: Option<&dyn ConfigAdmin>) -> Facts {
    let approvals = session.snapshot().await;
    Facts {
        report: session.permissions().await.ok(),
        posture: session.sandbox(),
        reruns: session.approval_report(),
        approvals: approvals.map_or_else(|_| Vec::new(), |snapshot| snapshot.approvals),
        owned: match config {
            Some(config) => Owned::read(config).await.ok(),
            None => None,
        },
        reviewers: false,
    }
}

struct Screen<'a> {
    services: &'a dyn FrontendServices,
    page: Box<dyn OpenPage>,
    session: Arc<dyn SessionHandle>,
    config: Option<Arc<dyn ConfigAdmin>>,
    admin: Option<Arc<dyn ProviderAdmin>>,
    facts: Facts,
    shown: Shown,
}

impl Screen<'_> {
    async fn act(&mut self, act: &PageAct) {
        let item = self.shown.item(act.row()).cloned();
        match (act.action.as_str(), item) {
            (action::ADD, _) => self.add().await,
            (action::CHECK, _) => self.check().await,
            (action::USE, Some(Item::Mode(mode))) => self.set_mode(mode, false).await,
            (action::DEFAULT, Some(Item::Mode(mode))) => self.set_mode(mode, true).await,
            (action::CHANGE, Some(Item::Rule { entry, own: true })) => {
                self.change(&entry.pattern, entry.verdict).await;
            }
            (action::CHANGE, Some(Item::Answer(pattern))) => self.settle(&pattern).await,
            (action::CHANGE, Some(Item::Grant { port, .. })) => self.forget_grant(port).await,
            (action::MAKE, Some(Item::Review(review))) => {
                if let Some(glob) = review.suggested {
                    self.make(PermissionPattern::command(glob)).await;
                }
            }
            _ => {}
        }
    }

    /// Show the page as things are now, on the owner's rule for `pattern` if there is one.
    async fn refresh(&mut self, pattern: Option<&PermissionPattern>) {
        self.facts = read(&*self.session, self.config.as_deref()).await;
        self.facts.reviewers = self.admin.is_some();
        self.shown = Shown::of(&self.facts);
        let start = pattern.and_then(|pattern| self.shown.rule(pattern));
        self.page.show(self.shown.page(start.unwrap_or_default()));
    }

    /// Choose the model that reviews, on a page of its own.
    async fn reviewer(&mut self, services: &dyn FrontendServices) {
        let (Some(admin), Some(config), Some(report)) =
            (&self.admin, &self.config, &self.facts.report)
        else {
            return;
        };
        let choosing = Choosing {
            admin: Arc::clone(admin),
            config: Arc::clone(config),
            session: Arc::clone(&self.session),
            report: report.clone(),
        };
        match choosing.run(services).await {
            Ok(Some(said)) => {
                self.refresh(None).await;
                self.page.say(&said);
            }
            Ok(None) => {}
            Err(error) => self.page.say(&told(&error)),
        }
    }

    async fn set_mode(&mut self, to: PermissionMode, default: bool) {
        let name = mode(to).0;
        if let Err(warning) = choose(&*self.session, to).await {
            self.page.say(&capital(&warning.message));
            return;
        }
        let mut said = format!("{name} for this session, from the next command");
        if let Some(config) = self.config.as_ref().filter(|_| default) {
            let saved = config
                .config_set_for_session(&self.session, "permissions.mode", to.as_str())
                .await;
            said = match saved {
                Ok(_) => format!("{name} for this session, and saved as your default"),
                Err(error) => format!(
                    "{name} for this session. It could not be saved as your default: {}",
                    told(&error)
                ),
            };
        }
        self.refresh(None).await;
        self.page.say(&said);
    }

    /// Change or remove a rule the owner has.
    async fn change(&mut self, pattern: &PermissionPattern, now: PermissionVerdict) {
        let choices = VERDICTS.iter().map(|verdict| {
            let note = if *verdict == now { "now" } else { "" };
            PageChoice::new(choice(*verdict)).with_note(note.to_owned())
        });
        let choices = choices.chain([PageChoice::new("Remove the rule")]);
        let start = VERDICTS.iter().position(|verdict| *verdict == now);
        let menu = PageQuestion::new("")
            .with_choices(choices.collect())
            .with_start(start.unwrap_or_default());
        let Some(PageAnswer::Chosen(chosen)) = self.page.ask(menu).await else {
            return;
        };
        self.write(pattern, VERDICTS.get(chosen).copied()).await;
    }

    /// Take back a local port grant for this session or this project.
    async fn forget_grant(&mut self, port: u16) {
        let gone = forget(&*self.session, Some(&port.to_string())).await;
        self.refresh(None).await;
        self.page.say(&match gone {
            Ok(_) => format!("Taken back the grant for port {port}"),
            Err(warning) => capital(&warning.message),
        });
    }

    /// Keep or take back what was allowed for this session.
    async fn settle(&mut self, pattern: &PermissionPattern) {
        let mut choices = vec![PageChoice::new("Take it back")];
        if self.config.is_some() {
            choices.insert(0, PageChoice::new("Keep it for good"));
        }
        let keeps = choices.len() == 2;
        let menu = PageQuestion::new("").with_choices(choices);
        let Some(PageAnswer::Chosen(chosen)) = self.page.ask(menu).await else {
            return;
        };
        if keeps && chosen == 0 {
            if self.write(pattern, Some(PermissionVerdict::Allow)).await {
                // The rule has its place now. Where this fails the answer only stays too.
                let _ = forget(&*self.session, Some(&pattern.pattern)).await;
                self.refresh(Some(pattern)).await;
            }
            return;
        }
        let gone = forget(&*self.session, Some(&pattern.pattern)).await;
        self.refresh(None).await;
        self.page.say(&match gone {
            Ok(_) => format!(
                "Taken back. {} is decided anew from the next command",
                plain(&pattern.pattern)
            ),
            Err(warning) => capital(&warning.message),
        });
    }

    /// Make a rule for a command that was reviewed.
    async fn make(&mut self, pattern: PermissionPattern) {
        let glob = plain(&pattern.pattern);
        let choices = VERDICTS
            .iter()
            .map(|verdict| PageChoice::new(choice(*verdict)));
        let question = PageQuestion::new("Make a rule")
            .with_text(vec![PagePart::note(format!(
                "For {glob} and anything after it, from now on:"
            ))])
            .with_choices(choices.collect())
            .with_start(1);
        if let Some(PageAnswer::Chosen(chosen)) = self.page.ask(question).await
            && let Some(verdict) = VERDICTS.get(chosen)
        {
            self.write(&pattern, Some(*verdict)).await;
        }
    }

    /// Add a rule in three steps. `Esc` goes back one.
    async fn add(&mut self) {
        let path = || [TITLE, Part::Rules.name(), "Add a rule"].map(str::to_owned);
        let step = |title: &str| PageQuestion::new(title).with_path(path().to_vec());
        let mut kind = 0;
        loop {
            let choices = ABOUT
                .iter()
                .map(|(name, such, ..)| PageChoice::new(*name).with_note((*such).to_owned()));
            let question = step("What is the rule about?")
                .with_choices(choices.collect())
                .with_start(kind);
            let Some(PageAnswer::Chosen(chosen)) = self.page.ask(question).await else {
                return;
            };
            let Some(&(_, _, asks, example, access)) = ABOUT.get(chosen) else {
                return;
            };
            kind = chosen;
            let help = match access {
                None => {
                    "It covers the command with anything after it. * stands for any characters, \
                     as in git push*--force."
                }
                Some(_) => "A name covers it anywhere in the project. End a folder with /.",
            };
            let (mut text, mut error) = (String::new(), None);
            loop {
                let question = step(asks)
                    .with_text(vec![PagePart::note(help)])
                    .with_field(Some(
                        PageField::new(text.clone()).with_hint(example.to_owned()),
                    ))
                    .with_error(error.take())
                    .with_verb(Some("Next".to_owned()));
                let Some(PageAnswer::Typed(said)) = self.page.ask(question).await else {
                    break;
                };
                text = said;
                let pattern = match self.new_rule(&text, access) {
                    Ok(pattern) => pattern,
                    Err(why) => {
                        error = Some(why);
                        continue;
                    }
                };
                let choices = VERDICTS.iter().map(|verdict| {
                    let note = match verdict {
                        PermissionVerdict::Deny => "No mode and no answer allows it",
                        _ => "",
                    };
                    PageChoice::new(choice(*verdict)).with_note(note.to_owned())
                });
                let question = step(&match access {
                    None => format!("What should happen to {}?", plain(&pattern.pattern)),
                    Some(_) => "What should happen?".to_owned(),
                })
                .with_choices(choices.collect())
                .with_start(1)
                .with_verb(Some("Save".to_owned()));
                let Some(PageAnswer::Chosen(chosen)) = self.page.ask(question).await else {
                    continue;
                };
                self.write(&pattern, VERDICTS.get(chosen).copied()).await;
                return;
            }
        }
    }

    /// The pattern `text` means, or why there can be no new rule for it.
    fn new_rule(
        &self,
        text: &str,
        access: Option<PermissionAccess>,
    ) -> std::result::Result<PermissionPattern, String> {
        if text.trim().is_empty() {
            return Err("Say what the rule is about".to_owned());
        }
        let pattern = typed(text, access).map_err(|error| told(&error))?;
        let owned = self.facts.owned.as_ref();
        if owned.is_some_and(|owned| owned.has(&pattern)) {
            return Err("There is already a rule for this. Change that one instead".to_owned());
        }
        Ok(pattern)
    }

    /// Say what would happen to a command while it is typed. Nothing of it is run.
    async fn check(&self) {
        let session = Arc::clone(&self.session);
        let runtime = tokio::runtime::Handle::current();
        let preview = PagePreview::new(move |line: &str| {
            if line.trim().is_empty() {
                return Vec::new();
            }
            // A surface asks for this from a thread that may wait.
            match runtime.block_on(session.check_permissions(line)) {
                Ok(check) => check::said(&check),
                Err(error) => vec![PagePart::note(told(&error))],
            }
        });
        let mut text = String::new();
        loop {
            let field = PageField::new(text)
                .with_hint("Type or paste a command. It isn't run".to_owned())
                .with_preview(Some(preview.clone()));
            let question = PageQuestion::new("What would happen to this command?")
                .with_path([TITLE, "Check a command"].map(str::to_owned).to_vec())
                .with_field(Some(field))
                .with_verb(Some("Check".to_owned()));
            match self.page.ask(question).await {
                Some(PageAnswer::Typed(line)) => text = line,
                _ => return,
            }
        }
    }

    /// Save what the owner's config says of `pattern`, have it apply, and show it. Says
    /// whether it was saved.
    async fn write(
        &mut self,
        pattern: &PermissionPattern,
        verdict: Option<PermissionVerdict>,
    ) -> bool {
        let (Some(config), Some(owned)) = (self.config.clone(), self.facts.owned.clone()) else {
            return false;
        };
        let written = owned.write(&*config, &self.session, pattern, verdict).await;
        let change = match written {
            Ok(change) => change,
            Err(error) => {
                self.page
                    .say(&format!("It could not be saved: {}", told(&error)));
                return false;
            }
        };
        let applied = apply(self.services, &self.session, ConfigApply::Reload).await;
        self.refresh(verdict.map(|_| pattern)).await;
        let place = place(change.config_path.as_deref());
        let said = match (applied, verdict) {
            (Err(error), _) => format!(
                "Saved in {place}, but this session goes on without it: {}",
                told(&error)
            ),
            (Ok(_), Some(_)) => {
                format!("Saved in {place}. It applies from the next command")
            }
            (Ok(_), None) => format!("Removed from {place}. It applies from the next command"),
        };
        self.page.say(&said);
        true
    }
}

pub(super) fn place(path: Option<&str>) -> String {
    path.map_or_else(|| "your config".to_owned(), words::file)
}

/// An error without the prefix its kind prints, as the start of a sentence.
pub(super) fn told(error: &Error) -> String {
    match error {
        Error::Invalid(problem) => capital(&plain(problem)),
        other => capital(&plain(&other.to_string())),
    }
}

fn capital(text: &str) -> String {
    let mut rest = text.chars();
    let first = rest.next().into_iter().flat_map(char::to_uppercase);
    first.chain(rest).collect()
}
