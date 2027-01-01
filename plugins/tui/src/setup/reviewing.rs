//! The step of a first setup that says how commands are allowed: which model checks them, or
//! none.

use std::path::Path;

use servo_agent_plugin_sdk::{
    OfferedPrice, PermissionMode, ProviderAdmin, ProviderChecked, ProviderChoice, ProviderSetup,
    ReviewerChoice, ReviewerChoices, SetupKey, palette::Role,
};

use super::{Chosen, Gone, Step, TITLE, id_of, text_of};
use crate::app::shorten;
use crate::form::{Answer, Choice, Form};
use crate::surface::Shared;

/// The tokens that the reviewer of a short session is sent, and those of a full review.
const TOKENS: (u64, u64) = (3_500, 24_000);
/// The tokens of an answer with a reason.
const ANSWER: u64 = 150;

/// What was chosen, on top of the provider that is set up.
#[derive(Default)]
pub(super) struct Reviewing {
    /// What reviews and is not the provider's own choice of a small model. It is one of the
    /// provider that is set up.
    pub(super) reviewer: Option<String>,
    /// `None` when there was nothing to choose.
    pub(super) mode: Option<PermissionMode>,
    /// The provider of a reviewer that needs one of its own.
    pub(super) with: Option<ProviderSetup>,
    /// Who reviews, as `provider/model`.
    named: String,
    /// Who does when `with` cannot be added.
    otherwise: String,
}

impl Reviewing {
    fn by(model: &str) -> Self {
        Self {
            mode: Some(PermissionMode::Auto),
            named: model.to_owned(),
            ..Self::default()
        }
    }

    fn without(mode: PermissionMode) -> Self {
        Self {
            mode: Some(mode),
            ..Self::default()
        }
    }

    /// Go on without the reviewer that needs a provider of its own.
    pub(super) fn gives_up(&mut self) {
        self.with = None;
        self.named = std::mem::take(&mut self.otherwise);
    }

    /// What to say of it once `path` holds it.
    pub(super) fn said(&self, path: &str) -> Option<String> {
        Some(match self.mode? {
            PermissionMode::All => {
                "Commands run without a check. /permissions changes that".to_owned()
            }
            PermissionMode::Auto => format!(
                "{} checks commands. Saved in {}",
                self.named,
                shorten(Path::new(path))
            ),
            _ => "Servo asks you about commands. /permissions changes that".to_owned(),
        })
    }
}

/// One row of the step.
enum Row<'a> {
    Reviewer(&'a ReviewerChoice),
    Another,
    Without(PermissionMode),
}

impl Shared {
    /// Ask how commands are allowed, once `setup` says which model new sessions start on.
    pub(super) async fn reviewing(
        &self,
        admin: &dyn ProviderAdmin,
        choice: &ProviderChoice,
        checked: &ProviderChecked,
        setup: &ProviderSetup,
    ) -> Step<Reviewing> {
        let path = [TITLE, choice.title.as_str(), "Permissions"];
        let looking = "Looking for models that can check commands…";
        let offered = self.while_working(&path, looking, admin.first_reviewers(setup));
        // Without a choice, a session does what it does for whoever made none.
        let offered = match offered.await? {
            Ok(offered) if !offered.choices.is_empty() => offered,
            _ => return Ok(Reviewing::default()),
        };
        let main = setup.default_model.as_deref().unwrap_or_default();
        let main = format!("{}/{main}", choice.name);
        let mut rows: Vec<Row<'_>> = offered.choices.iter().map(Row::Reviewer).collect();
        if !checked.models.is_empty() {
            rows.push(Row::Another);
        }
        rows.extend([PermissionMode::Manual, PermissionMode::All].map(Row::Without));
        let mut at = 0;
        loop {
            let form = self
                .form(&path)
                .say(
                    "Before a command that could change something runs, a second model checks it. \
                     It holds back risky ones that you didn't ask for. Which model should check?",
                )
                .rows(rows.iter().map(|row| shown(row, &main, &offered)).collect())
                .at(at)
                .verb("Choose");
            let Answer::Row(row) = self.step(form).await? else {
                return Err(Gone::Back);
            };
            at = row;
            let picked = match rows.get(row) {
                Some(Row::Reviewer(reviewer)) => {
                    self.agreed(admin, &path, &offered, reviewer).await
                }
                Some(Row::Another) => self.model(choice, checked).await.map(|pick| {
                    let recommended = offered.choices.iter().find(|choice| choice.fallback);
                    let is_new = recommended.is_none_or(|choice| choice.model != pick.model);
                    Reviewing {
                        reviewer: is_new.then(|| id_of(&pick).to_owned()),
                        ..Reviewing::by(&pick.model)
                    }
                }),
                Some(Row::Without(mode)) => Ok(Reviewing::without(*mode)),
                None => return Err(Gone::Back),
            };
            match picked {
                Err(Gone::Back) => {}
                picked => return picked,
            }
        }
    }

    /// Take `reviewer`, once the person has seen who is new to their commands and has given
    /// the key it needs.
    async fn agreed(
        &self,
        admin: &dyn ProviderAdmin,
        path: &[&str],
        offered: &ReviewerChoices,
        reviewer: &ReviewerChoice,
    ) -> Step<Reviewing> {
        let (_, id) = reviewer.model.split_once('/').unwrap_or_default();
        let path = [path, &[reviewer.title.as_str()]].concat();
        loop {
            if !reviewer.new_to.is_empty() {
                match self.step(self.tells(&path, reviewer)).await? {
                    Answer::Row(0) => {}
                    _ => return Err(Gone::Back),
                }
            }
            let mut reviewing = Reviewing::by(&reviewer.model);
            let Some(provider) = &reviewer.setup else {
                reviewing.reviewer = (!reviewer.fallback).then(|| id.to_owned());
                return Ok(reviewing);
            };
            let small = offered.choices.iter().find(|choice| choice.fallback);
            reviewing.otherwise = small.map(|it| it.model.clone()).unwrap_or_default();
            let with = ProviderSetup::new(&provider.name)
                .with_preset(provider.preset.clone())
                .with_reviewer(Some(id.to_owned()));
            match self
                .second(admin, &path, provider, offered.keeps_keys, with)
                .await
            {
                Ok(with) => {
                    reviewing.with = Some(with);
                    return Ok(reviewing);
                }
                Err(Gone::Back) if !reviewer.new_to.is_empty() => {}
                Err(gone) => return Err(gone),
            }
        }
    }

    /// The key of the provider that only reviews, and the check of it.
    async fn second(
        &self,
        admin: &dyn ProviderAdmin,
        path: &[&str],
        provider: &ProviderChoice,
        keeps_keys: bool,
        mut with: ProviderSetup,
    ) -> Step<ProviderSetup> {
        let chosen = Chosen {
            choice: provider.clone(),
            typed: false,
        };
        loop {
            let at = [path, &["Key"]].concat();
            with.key = self
                .key(&at, &chosen, keeps_keys)
                .await?
                .unwrap_or(SetupKey::None);
            let at = [path, &["Check"]].concat();
            match self.asked(admin, &at, &provider.title, &with).await {
                Ok(_) => return Ok(with),
                Err(Gone::Back) => {}
                Err(gone) => return Err(gone),
            }
        }
    }

    /// What is sent to whom, before it is.
    fn tells(&self, path: &[&str], reviewer: &ReviewerChoice) -> Form {
        let gets = match reviewer.receives.as_slice() {
            [first, then @ ..] if !then.is_empty() => format!(
                "{first} gets the following and passes it on to {}:",
                then.join(" and ")
            ),
            receives => format!("{} gets the following:", receives.join(" and ")),
        };
        let go = match reviewer.setup {
            Some(_) => "Continue",
            None => "Use it",
        };
        self.form(path)
            .warn(format!(
                "{} will receive your commands",
                reviewer.new_to.join(" and ")
            ))
            .say(gets)
            .item("Each command that no rule decides")
            .item("What you typed")
            .item("Facts about the project, such as its folder and branch")
            .item("The earlier commands, and whether they ran")
            .hint(
                "Known secrets are removed. Command output and the model's replies are never sent.",
            )
            .rows(vec![Choice::new(go), Choice::new("Go back")])
            .verb("Choose")
    }
}

/// `row` as the step shows it, where new sessions start on `main`.
fn shown(row: &Row<'_>, main: &str, offered: &ReviewerChoices) -> Choice {
    match row {
        Row::Reviewer(reviewer) => {
            let id = reviewer.model.split_once('/').map_or("", |(_, id)| id);
            let label = match (reviewer.decides, &reviewer.setup) {
                (true, Some(_)) => format!("{} from {}", reviewer.title, reviewer.provider),
                (true, None) => format!("{}, with this key", reviewer.title),
                _ if reviewer.model == main => format!("{id}, your main model"),
                _ => id.to_owned(),
            };
            let price = reviewer.price.map(per_100);
            let from = price.map(|(low, _)| match low {
                0 => "free".to_owned(),
                low => format!("from {} per 100", money(low)),
            });
            let mut choice = Choice::new(label);
            choice = match (reviewer.fallback, from) {
                (true, Some(from)) => choice.note(format!("Recommended, {from}")).good(),
                (true, None) => choice.note("Recommended").good(),
                (false, from) => choice.note(from.unwrap_or_default()),
            };
            choice
                .brief(if reviewer.fallback { "Recommended" } else { "" })
                .detail("Cost", costs(price), Role::Prose)
                .detail(
                    "Time",
                    takes(reviewer, reviewer.model == main, offered.sandboxed),
                    Role::Prose,
                )
                .detail(
                    "Sent to",
                    sent_to(reviewer),
                    match reviewer.new_to.is_empty() {
                        true => Role::Prose,
                        false => Role::Warn,
                    },
                )
                .detail(
                    "Key",
                    match reviewer.setup {
                        Some(_) => "Needs its own, which you add next",
                        None => "",
                    },
                    Role::Prose,
                )
        }
        Row::Another => Choice::new("Another model").detail(
            "",
            "Opens the list of models that this provider offers.",
            Role::Prose,
        ),
        Row::Without(PermissionMode::All) => Choice::new("Run everything").detail(
            "",
            "Nothing is checked, and nobody is asked. This is how Servo worked until now.",
            Role::Prose,
        ),
        Row::Without(_) => Choice::new("Ask me about each command")
            .under("Without a model")
            .detail(
                "",
                "You are asked before any command that could change something. Commands that only \
                 read run at once.",
                Role::Prose,
            ),
    }
}

/// What 100 checks cost at least and at most, in millionths of a dollar.
fn per_100(price: OfferedPrice) -> (u64, u64) {
    let of = |tokens: u64| {
        (tokens * price.input_micros + ANSWER * price.output_micros).saturating_mul(100) / 1_000_000
    };
    (of(TOKENS.0), of(TOKENS.1))
}

fn costs(price: Option<(u64, u64)>) -> String {
    match price {
        None => "Not known".to_owned(),
        Some((0, 0)) => "Nothing".to_owned(),
        Some((low, high)) => {
            format!(
                "About {} to {} for 100 checks",
                money(low),
                money(high.max(low))
            )
        }
    }
}

/// An amount in millionths of a dollar as one says it: `4¢`, `$1.70`, `$10`.
fn money(micros: u64) -> String {
    let cents = (micros + 5_000) / 10_000;
    match cents {
        0 => "1¢".to_owned(),
        1..100 => format!("{cents}¢"),
        100..500 => format!("${}.{:02}", cents / 100, cents % 100),
        _ => format!("${}", (cents + 50) / 100),
    }
}

/// How long it takes, and what it is not asked about.
fn takes(reviewer: &ReviewerChoice, main: bool, sandboxed: bool) -> String {
    let time = if reviewer.receives.is_empty() {
        "Depends on this computer. Work waits while it checks"
    } else if reviewer.decides {
        "Up to about a second for each check"
    } else if main {
        "A few seconds for each check"
    } else {
        "A second or two for each check"
    };
    let rest = match sandboxed {
        true => "Reading files and ordinary edits in your project aren't checked.",
        false => "Without a sandbox, edits are checked too. Commands that only read aren't.",
    };
    format!("{time}. {rest}")
}

fn sent_to(reviewer: &ReviewerChoice) -> String {
    let (receives, new) = (reviewer.receives.as_slice(), reviewer.new_to.join(" and "));
    match (receives, new.is_empty()) {
        ([], _) => "Nobody. They stay on this computer".to_owned(),
        ([one], true) => format!("{one}, which gets them already"),
        (several, true) => format!("{}, as with your main model", several.join(" and ")),
        ([one], false) => format!("{one}, which doesn't get them today"),
        ([first, then @ ..], false) => format!(
            "{first}, which passes them on to {}. {new} doesn't get them today",
            then.join(" and ")
        ),
    }
}

/// Why the second provider could not be added, for the step that says so.
pub(super) fn could_not(error: &servo_agent_plugin_sdk::Error) -> String {
    format!(
        "Your provider is set up, but the model that checks commands is not. {}",
        text_of(error)
    )
}
