//! Choosing the model that reviews commands in `auto`, and saying who is sent them with
//! it before it is chosen.

use servo_agent_plugin_sdk::CHOSEN_BY_PERMISSIONS;
use std::sync::Arc;

use servo_agent_plugin_sdk::{
    Browser, BrowserCell, BrowserColumn, BrowserRow, BrowserRowKind, BrowserSource, BrowserView,
    ConfigAdmin, ConfigApply, Error, FrontendServices, OfferedPrice, OpenPage, Page, PageAction,
    PageAnswer, PageChoice, PageField, PageKey, PagePart, PageQuestion, PermissionMode,
    PermissionReport, ProviderAdmin, ProviderSetup, Result, ReviewContext, ReviewerChoice,
    ReviewerChoices, Role, SecretValue, SessionHandle, SetupKey, Sheet,
};

use super::page::{Part, TITLE, sees};
use super::screen::{place, told};
use crate::apply::apply;
use crate::text::plain;

/// What the ids of the actions say.
mod action {
    pub(super) const USE: &str = "use";
    pub(super) const ALL: &str = "all";
}

const ALL: &str = "all models";
const CRUMB: &str = "Reviewer";

/// What choosing one needs, which not every surface has.
pub(super) struct Choosing {
    pub(super) admin: Arc<dyn ProviderAdmin>,
    pub(super) config: Arc<dyn ConfigAdmin>,
    pub(super) session: Arc<dyn SessionHandle>,
    pub(super) report: PermissionReport,
}

/// The rows of the page, and what each stands for.
struct Listed {
    rows: Vec<BrowserRow>,
    /// The place in the choices, for a row that is one.
    choices: Vec<Option<usize>>,
    sheets: Vec<Vec<PagePart>>,
}

struct Sheets(Vec<Vec<PagePart>>);

impl BrowserSource for Sheets {
    fn read(&self, row: usize, _sheet: Sheet) -> Vec<PagePart> {
        self.0.get(row).cloned().unwrap_or_default()
    }

    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let says = |part: &PagePart| match part {
            PagePart::Text { text: said, .. } | PagePart::Heading { text: said, .. } => {
                said.to_lowercase().contains(&text)
            }
            _ => false,
        };
        let rows = self.0.iter().enumerate();
        rows.filter(|(_, parts)| parts.iter().any(says))
            .map(|(row, _)| row)
            .collect()
    }
}

impl Choosing {
    /// Show the models that could review until one is chosen or the person goes back. The
    /// answer is what came of it, or `None` when nothing changed.
    pub(super) async fn run(&self, services: &dyn FrontendServices) -> Result<Option<String>> {
        let offered = self.admin.reviewers(&self.used(), None).await?;
        let listed = self.listed(&offered.choices).await;
        let page = services.open_page(listed.page()).await?;
        while let Some(act) = page.next().await {
            let at = listed
                .rows
                .iter()
                .position(|row| Some(&*row.id) == act.row());
            let chosen = at.and_then(|at| listed.choices[at]);
            let done = match (act.action.as_str(), chosen) {
                (action::USE, Some(at)) => {
                    self.choose(services, &*page, &offered, &offered.choices[at])
                        .await
                }
                (action::ALL, _) => self.any(services, &*page).await,
                _ => None,
            };
            if done.is_some() {
                return Ok(done);
            }
        }
        Ok(None)
    }

    /// The models that are sent the commands today. A reviewer that is not in use is not.
    fn used(&self) -> Vec<String> {
        let mut used = vec![self.session.model()];
        if let Some(reviewer) = &self.report.reviewer
            && (self.report.mode == PermissionMode::Auto || !reviewer.reviews.is_empty())
        {
            used.push(reviewer.model.clone());
        }
        used
    }

    fn is_current(&self, choice: &ReviewerChoice) -> bool {
        self.report.reviewer.as_ref().is_some_and(|reviewer| {
            reviewer.model == choice.model
                && choice.fallback == (reviewer.chosen_by != CHOSEN_BY_PERMISSIONS)
        })
    }

    async fn listed(&self, choices: &[ReviewerChoice]) -> Listed {
        let mut listed = Listed {
            rows: Vec::new(),
            choices: Vec::new(),
            sheets: Vec::new(),
        };
        for (name, decides) in [("Made for decisions", true), ("Your models", false)] {
            let of_these = choices.iter().enumerate();
            let of_these: Vec<_> = of_these
                .filter(|(_, choice)| choice.decides == decides)
                .collect();
            if decides && of_these.is_empty() {
                continue;
            }
            let label = BrowserRow::new(name, BrowserCell::default(), vec![0])
                .with_kind(BrowserRowKind::Label);
            let under = Some(listed.add(label, None, Vec::new()));
            for (at, choice) in of_these {
                let current = self.is_current(choice);
                let mark = match current {
                    true => BrowserCell::new("●", Role::Key),
                    false => BrowserCell::default(),
                };
                let beside = if decides {
                    plain(&choice.provider)
                } else {
                    String::new()
                };
                let mut actions = Vec::new();
                if !current {
                    actions.push(PageAction::new(action::USE, Some(PageKey::Enter), "Use"));
                }
                let row = BrowserRow::new(plain(&choice.title), mark, vec![0])
                    .with_id(format!("{} {}", choice.model, choice.fallback))
                    .with_title(Some(headed(choice)))
                    .with_cells(vec![BrowserCell::new(beside, Role::Dim)])
                    .with_under(under)
                    .with_actions(actions);
                let sheet = self.sheet(choice).await;
                listed.add(row, Some(at), sheet);
            }
            if !decides {
                let row = BrowserRow::new("All models", BrowserCell::default(), vec![0])
                    .with_id(ALL.to_owned())
                    .with_under(under)
                    .with_actions(vec![PageAction::new(
                        action::ALL,
                        Some(PageKey::Enter),
                        "Open the list",
                    )]);
                let about = "Opens the list that /model shows, to choose any model you have set \
                             up, or add a provider.";
                listed.add(row, None, vec![PagePart::text(about)]);
            }
        }
        listed
    }

    /// What there is to know of `choice` before it is chosen.
    async fn sheet(&self, choice: &ReviewerChoice) -> Vec<PagePart> {
        let model = plain(&choice.model);
        let mut sheet = vec![PagePart::text(match (choice.fallback, choice.decides) {
            (true, _) => format!("No reviewer of its own is set, so {model} reviews."),
            (_, true) => "Made for decisions. It answers yes or no, each with a probability, and \
                          writes no reasons."
                .to_owned(),
            (_, false) => {
                "An ordinary model. It answers with a reason, and takes longer.".to_owned()
            }
        })];
        sheet.push(PagePart::note(""));
        sheet.push(PagePart::field("Price", price(choice.price)));
        if let Some(cutoff) = &choice.flag_above {
            let set = self.cutoff_is_set(choice).await;
            sheet.push(PagePart::field("Flags at", flags_at(cutoff, set)));
        }
        sheet.push(PagePart::field(
            "Key",
            match &choice.setup {
                None => "set up".to_owned(),
                Some(setup) => match setup.key_env_set.first() {
                    Some(name) => format!("in ${name}"),
                    None => "needed, you add it next".to_owned(),
                },
            },
        ));
        sheet.push(PagePart::note(""));
        sheet.push(PagePart::heading("Who receives your commands"));
        sheet.push(PagePart::text(received(&choice.receives)));
        sheet.push(match choice.new_to.as_slice() {
            [] if choice.receives.is_empty() => PagePart::note("They stay on this computer"),
            [] => PagePart::note("Gets them already"),
            [one] => alert(format!("{} doesn't get them today", plain(one))),
            several => alert(format!("{} don't get them today", all_of(several))),
        });
        sheet.push(PagePart::note(""));
        let sees = sees(self.context());
        sheet.push(PagePart::note(format!(
            "What is sent is {sees}. Known secrets are removed."
        )));
        sheet
    }

    fn context(&self) -> ReviewContext {
        let reviewer = self.report.reviewer.as_ref();
        reviewer
            .map(|reviewer| reviewer.context)
            .unwrap_or_default()
    }

    /// Whether the person's config says from which probability this model flags.
    async fn cutoff_is_set(&self, choice: &ReviewerChoice) -> bool {
        let Some((provider, model)) = choice.model.split_once('/') else {
            return false;
        };
        let key = format!("providers.\"{provider}\".models.\"{model}\".flag_above");
        matches!(self.config.config_get(&key).await, Ok(Some(_)))
    }

    /// Let the person choose from every model they have set up.
    async fn any(&self, services: &dyn FrontendServices, page: &dyn OpenPage) -> Option<String> {
        let current = self.report.reviewer.as_ref();
        let current = current.map(|reviewer| reviewer.model.clone());
        let mut offers = match self.session.models(false).await {
            Ok(offers) => offers,
            Err(error) => {
                page.say(&told(&error));
                return None;
            }
        };
        offers.current = current.unwrap_or_default();
        offers.role = Some(CRUMB.to_owned());
        let pick = match services.pick_model(offers).await {
            Ok(pick) => pick?,
            Err(error) => {
                page.say(&told(&error));
                return None;
            }
        };
        let offered = self.admin.reviewers(&self.used(), Some(&pick.model)).await;
        let offered = match offered {
            Ok(offered) => offered,
            Err(error) => {
                page.say(&told(&error));
                return None;
            }
        };
        let own = offered.choices.iter().filter(|it| it.model == pick.model);
        let Some(choice) = own.min_by_key(|it| it.fallback) else {
            page.say(&format!("{} is not set up here", plain(&pick.model)));
            return None;
        };
        if self.is_current(choice) {
            return None;
        }
        self.choose(services, page, &offered, choice).await
    }

    /// Make `choice` the reviewer, once the person has seen who is new to their commands and
    /// has given the key it needs.
    async fn choose(
        &self,
        services: &dyn FrontendServices,
        page: &dyn OpenPage,
        offered: &ReviewerChoices,
        choice: &ReviewerChoice,
    ) -> Option<String> {
        loop {
            if !choice.new_to.is_empty() && !self.agreed(page, choice).await {
                return None;
            }
            let done = match &choice.setup {
                Some(_) => match self.added(page, offered.keeps_keys, choice).await {
                    Step::Done(done) => Ok(done),
                    Step::Failed(error) => Err(error),
                    // One step back is what was asked before the key, if anything was.
                    Step::Back if !choice.new_to.is_empty() => continue,
                    Step::Back | Step::Leave => return None,
                },
                None => self.written(choice).await,
            };
            return match done {
                Ok(saved) => Some(self.applied(services, choice, &saved).await),
                Err(error) => {
                    page.say(&format!("It could not be saved: {}", told(&error)));
                    None
                }
            };
        }
    }

    /// Say who will be sent the commands and what of them, and ask whether that is fine.
    async fn agreed(&self, page: &dyn OpenPage, choice: &ReviewerChoice) -> bool {
        let gets = match choice.receives.as_slice() {
            [first, then @ ..] if !then.is_empty() => format!(
                "In auto mode, {} gets the following and passes it on to {}:",
                plain(first),
                all_of(then)
            ),
            _ => format!(
                "In auto mode, {} gets the following:",
                all_of(&choice.receives)
            ),
        };
        let mut text = vec![PagePart::text(gets), PagePart::note("")];
        let mut item = |said: &str| text.push(PagePart::text(format!("• {said}")));
        item("Each command that no rule decides");
        item("What you typed");
        item("Facts about the project, such as its folder and branch");
        let context = self.context();
        if context != ReviewContext::Minimal {
            item("The earlier commands, and whether they ran");
        }
        if context == ReviewContext::Scripts {
            item("The text of a script that a command runs");
        }
        text.push(PagePart::note(""));
        text.push(PagePart::note(
            "Known secrets are removed. Command output and the model's replies are never sent.",
        ));
        let go = match choice.setup {
            Some(_) => "Continue",
            None => "Use it as the reviewer",
        };
        let question = step(
            choice,
            format!("{} will receive your commands", all_of(&choice.new_to)),
        )
        .with_text(text)
        .with_choices(vec![PageChoice::new(go), PageChoice::new("Go back")]);
        matches!(page.ask(question).await, Some(PageAnswer::Chosen(0)))
    }

    /// Ask for the key, try it, and add the provider with this model as the reviewer.
    async fn added(&self, page: &dyn OpenPage, keeps_keys: bool, choice: &ReviewerChoice) -> Step {
        let Some(provider) = &choice.setup else {
            return Step::Back;
        };
        let title = plain(&provider.title);
        let set = provider.key_env_set.clone();
        loop {
            let mut text = Vec::new();
            let mut field = PageField::new("");
            let asks = match keeps_keys {
                true => {
                    field = field.with_secret(true);
                    text.push(PagePart::note(
                        "It goes to this computer's keychain once everything is set up, and \
                         never to a file.",
                    ));
                    format!("Paste your key for {title}")
                }
                false => {
                    let usual = provider.key_env.first();
                    field = field.with_hint(usual.cloned().unwrap_or_default());
                    text.push(PagePart::note(
                        "Servo has no keychain to store a key in. Put the key in an environment \
                         variable and start Servo again, or name one that holds it.",
                    ));
                    format!("Which variable holds your key for {title}?")
                }
            };
            if provider.preset.as_deref() == Some("typesafe") {
                text.push(PagePart::note("You make one at console.typesafe.ai."));
            }
            let variables = set
                .iter()
                .map(|name| PageChoice::new(format!("Use ${name}")));
            let question = step(choice, asks)
                .with_text(text)
                .with_field(Some(field))
                .with_choices(variables.collect())
                .with_verb(Some("Check".to_owned()));
            let key = match page.ask(question).await {
                Some(PageAnswer::Typed(typed)) if typed.trim().is_empty() => continue,
                Some(PageAnswer::Typed(typed)) if keeps_keys => {
                    SetupKey::Given(SecretValue::new(typed.trim()))
                }
                Some(PageAnswer::Typed(typed)) => {
                    SetupKey::Env(typed.trim().trim_start_matches('$').to_owned())
                }
                Some(PageAnswer::Chosen(at)) => match set.get(at) {
                    Some(name) => SetupKey::Env(name.clone()),
                    None => continue,
                },
                _ => return Step::Back,
            };
            let (_, model) = choice.model.split_once('/').unwrap_or_default();
            let setup = ProviderSetup::new(provider.name.clone())
                .with_preset(provider.preset.clone())
                .with_key(key)
                .with_reviewer(Some(model.to_owned()));
            page.say(&format!(
                "Asking {title} for its models, which costs nothing…"
            ));
            let checked = tokio::select! {
                biased;
                checked = self.admin.check(&setup) => checked,
                // Whoever closes the page has not chosen it.
                () = closed(page) => return Step::Leave,
            };
            let Err(error) = checked else {
                return match self.admin.add(&setup).await {
                    Ok(added) => Step::Done(added.path),
                    Err(error) => Step::Failed(error),
                };
            };
            page.say("");
            let question = step(choice, format!("{title} could not be set up"))
                .with_error(Some(told(&error)))
                .with_choices(vec![
                    PageChoice::new("Give another key"),
                    PageChoice::new("Go back to the reviewers"),
                ]);
            if page.ask(question).await != Some(PageAnswer::Chosen(0)) {
                return Step::Leave;
            }
        }
    }

    /// Name `choice` in the person's config, or no reviewer when it reviews anyway. The
    /// answer is the file.
    async fn written(&self, choice: &ReviewerChoice) -> Result<String> {
        const KEY: &str = "model.permissions";
        let (config, session) = (&self.config, &self.session);
        let change = match choice.fallback {
            true => config.config_unset_for_session(session, KEY).await?,
            false => {
                config
                    .config_set_for_session(session, KEY, &choice.model)
                    .await?
            }
        };
        Ok(change.config_path.unwrap_or_default())
    }

    /// Have what was saved apply, and say how that went.
    async fn applied(
        &self,
        services: &dyn FrontendServices,
        choice: &ReviewerChoice,
        path: &str,
    ) -> String {
        let place = place(Some(path).filter(|path| !path.is_empty()));
        let model = plain(&choice.model);
        match apply(services, &self.session, ConfigApply::Reload).await {
            Err(error) => format!(
                "Saved in {place}, but this session goes on without it: {}",
                told(&error)
            ),
            Ok(_) if self.report.mode == PermissionMode::Auto => {
                format!("{model} reviews from the next command. Saved in {place}")
            }
            Ok(_) => format!("{model} reviews once you use Auto. Saved in {place}"),
        }
    }
}

/// What came of adding the provider a reviewer needs.
enum Step {
    /// It was added, in this file.
    Done(String),
    Failed(Error),
    Back,
    /// To the list, past what was asked before.
    Leave,
}

impl Listed {
    fn add(&mut self, row: BrowserRow, choice: Option<usize>, sheet: Vec<PagePart>) -> usize {
        self.rows.push(row);
        self.choices.push(choice);
        self.sheets.push(sheet);
        self.rows.len() - 1
    }

    fn page(&self) -> Page {
        let current = self.rows.iter().position(|row| !row.mark.text.is_empty());
        let first = self.rows.iter().position(|row| !row.id.is_empty());
        let views = vec![BrowserView::new("All", vec![0])];
        let columns = vec![BrowserColumn::new("Provider")];
        let browser = Browser::new(views, columns, self.rows.clone())
            .with_start(current.or(first).unwrap_or_default());
        // A surface puts what the page was opened from before its title.
        let title = way()[1..].join(" › ");
        Page::browser(title, browser, Sheets(self.sheets.clone()))
    }
}

/// Where the list is.
fn way() -> [&'static str; 3] {
    [TITLE, Part::Mode.name(), CRUMB]
}

/// A step on the way to choosing `choice`.
fn step(choice: &ReviewerChoice, title: String) -> PageQuestion {
    let way = way().into_iter().map(str::to_owned);
    PageQuestion::new(title).with_path(way.chain([plain(&choice.title)]).collect())
}

/// Done once the person has closed the page.
async fn closed(page: &dyn OpenPage) {
    while page.next().await.is_some() {}
}

/// What stands over the details of `choice`.
fn headed(choice: &ReviewerChoice) -> String {
    let (title, provider) = (plain(&choice.title), plain(&choice.provider));
    match choice.decides && choice.receives.len() > 1 {
        _ if choice.fallback => title,
        true => format!("{title}, through {provider}"),
        false => format!("{title}, from {provider}"),
    }
}

/// `names` in a sentence.
fn all_of(names: &[String]) -> String {
    let names: Vec<String> = names.iter().map(|name| plain(name)).collect();
    names.join(" and ")
}

fn received(receives: &[String]) -> String {
    match receives {
        [] => "Nobody else, because the model runs on this computer".to_owned(),
        [first, then @ ..] if !then.is_empty() => {
            format!("{}, which passes them on to {}", plain(first), all_of(then))
        }
        [one, ..] => plain(one),
    }
}

fn alert(text: String) -> PagePart {
    PagePart::Heading {
        text,
        note: None,
        tone: Role::Steer,
        counts: None,
    }
}

/// From which probability a decision model flags, and where that number is from.
pub(super) fn flags_at(cutoff: &str, set: bool) -> String {
    let from = match set {
        true => "from your config",
        false => "an estimate, not measured on this version",
    };
    format!("{} and above, {from}", plain(cutoff))
}

/// What the reviewer in use costs and who it is, for the mode it belongs to.
pub(super) fn price(price: Option<OfferedPrice>) -> String {
    let Some(price) = price else {
        return "not known".to_owned();
    };
    match (price.input_micros, price.output_micros) {
        (0, 0) => "free".to_owned(),
        (input, 0) => format!("{} per 1M tokens, answers free", dollars(input)),
        (input, output) => format!(
            "{} in and {} out per 1M tokens",
            dollars(input),
            dollars(output)
        ),
    }
}

/// An amount in millionths of a dollar, with as many digits as it has and two at least.
fn dollars(micros: u64) -> String {
    let rest = format!("{:06}", micros % 1_000_000);
    let digits = rest.trim_end_matches('0').len();
    let digits = if digits == 0 { 0 } else { digits.max(2) };
    match digits {
        0 => format!("${}", micros / 1_000_000),
        digits => format!("${}.{}", micros / 1_000_000, &rest[..digits]),
    }
}
