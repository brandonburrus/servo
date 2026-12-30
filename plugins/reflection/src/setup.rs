//! `/reflect setup`: what the owner can set, each with what it means.

use std::sync::Arc;
use std::time::Duration;

use servo_agent_sdk::{
    Browser, BrowserCell, BrowserRow, BrowserSource, BrowserView, ConfigAdmin, ConfigApplied,
    FrontendServices, ModelRef, OpenPage, OwnChoice, OwnRequest, Page, PageAction, PageAnswer,
    PageChoice, PageField, PageKey, PagePart, PageQuestion, Result, Role, SessionHandle, Sheet,
    display_safe,
};

use crate::pass::Reflection;
use crate::settings::{Settings, micros};

/// Where the settings stand in the config. They are taken only under `experimental` until
/// reflection is released.
const PLACE: &str = "experimental.reflection";
const TITLE: &str = "Reflection";
const CRUMB: &str = "Setup";
const CHANGE: &str = "change";
const HOUR: u64 = 60 * 60;

/// One thing to set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Knob {
    Auto,
    Model,
    Every,
    Idle,
    Cost,
}

/// What an answer sets.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Set {
    To(Settings),
    /// Back to what Servo does by itself.
    Unset,
    /// One of all the models.
    AnyModel,
    /// An amount that is typed.
    Amount,
}

impl Knob {
    const ALL: [Self; 5] = [Self::Auto, Self::Model, Self::Every, Self::Idle, Self::Cost];

    fn key(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Model => "model",
            Self::Every => "every_minutes",
            Self::Idle => "idle_hours",
            Self::Cost => "day_cost",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Auto => "Reflection",
            Self::Model => "Model",
            Self::Every => "How often it looks",
            Self::Idle => "Reads a session after",
            Self::Cost => "Most it costs a day",
        }
    }

    fn about(self) -> &'static str {
        match self {
            Self::Auto => {
                "Servo reads finished sessions again in the background and learns from them. Off \
                 keeps the memories that it saved."
            }
            Self::Model => {
                "What reads your sessions. Automatic sends a session only to the provider that it \
                 already ran on, or to your own model.summarizer. A model that you choose reads \
                 all of them, so its provider gets them too."
            }
            Self::Every => {
                "While Servo is open, it looks this often for sessions to read, up to 3 each \
                 time. Looking costs nothing."
            }
            Self::Idle => {
                "A session that is read too early may still go on, and is then read once more."
            }
            Self::Cost => "Over all your projects. At the limit it waits for the next day.",
        }
    }

    /// The value that `settings` has, in words.
    fn says(self, settings: &Settings) -> String {
        match self {
            Self::Auto => if settings.auto { "On" } else { "Off" }.to_owned(),
            Self::Model => match &settings.model {
                Some(model) => display_safe(model).into_owned(),
                None => "Automatic".to_owned(),
            },
            Self::Every => match settings.every.as_secs() / 60 {
                1 => "Every minute".to_owned(),
                1440 => "Once a day".to_owned(),
                60 => "Every hour".to_owned(),
                minutes if minutes % 60 == 0 => format!("Every {} hours", minutes / 60),
                minutes => format!("Every {minutes} minutes"),
            },
            Self::Idle => match settings.idle.as_secs() / HOUR {
                1 => "1 hour without activity".to_owned(),
                24 => "1 day without activity".to_owned(),
                hours if hours % 24 == 0 => format!("{} days without activity", hours / 24),
                hours => format!("{hours} hours without activity"),
            },
            Self::Cost => format!("${:.2}", settings.day_micros as f64 / 1e6),
        }
    }

    /// The value that `settings` has, as the config takes it.
    fn written(self, settings: &Settings) -> String {
        match self {
            Self::Auto => settings.auto.to_string(),
            Self::Model => settings.model.clone().unwrap_or_default(),
            Self::Every => (settings.every.as_secs() / 60).to_string(),
            Self::Idle => (settings.idle.as_secs() / HOUR).to_string(),
            Self::Cost => (settings.day_micros as f64 / 1e6).to_string(),
        }
    }

    /// What can be chosen, and which of it `now` has.
    fn choices(self, now: &Settings) -> (Vec<(PageChoice, Set)>, usize) {
        let with = |change: &dyn Fn(&mut Settings)| {
            let mut one = now.clone();
            change(&mut one);
            one
        };
        let minutes = |minutes: u64| with(&|it| it.every = Duration::from_secs(minutes * 60));
        let hours = |hours: u64| with(&|it| it.idle = Duration::from_secs(hours * HOUR));
        let micros = |micros: u64| with(&|it| it.day_micros = micros);
        let mut values = match self {
            Self::Auto => [true, false].map(|on| with(&|it| it.auto = on)).to_vec(),
            Self::Model => Vec::new(),
            Self::Every => [15, 30, 120, 1440].map(minutes).to_vec(),
            Self::Idle => [1, 3, 24].map(hours).to_vec(),
            Self::Cost => [500_000, 1_000_000, 2_000_000, 5_000_000]
                .map(micros)
                .to_vec(),
        };
        // One that was written into the file by hand can be kept.
        if self != Self::Model && !values.contains(now) {
            values.push(now.clone());
            values.sort_by_key(|it| (it.every, it.idle, it.day_micros));
        }
        let mut start = values.iter().position(|it| it == now).unwrap_or(0);
        let mut choices: Vec<(PageChoice, Set)> = values
            .into_iter()
            .map(|it| (PageChoice::new(self.says(&it)), Set::To(it)))
            .collect();
        match self {
            Self::Model => {
                let note = "a small model of the provider that the session ran on";
                choices.push((
                    PageChoice::new("Automatic").with_note(note.to_owned()),
                    Set::Unset,
                ));
                if now.model.is_some() {
                    start = 1;
                    choices.push((PageChoice::new(self.says(now)), Set::To(now.clone())));
                }
                choices.push((PageChoice::new("Choose from all models"), Set::AnyModel));
            }
            Self::Cost => choices.push((PageChoice::new("Another amount"), Set::Amount)),
            _ => {}
        }
        (choices, start)
    }
}

/// The page as it stands.
fn page(settings: &Settings) -> Page {
    let rows = Knob::ALL.map(|knob| {
        let change = PageAction::new(CHANGE, Some(PageKey::Enter), "Change");
        BrowserRow::new(knob.label(), BrowserCell::default(), vec![0])
            .with_id(knob.key().to_owned())
            .with_cells(vec![BrowserCell::new(knob.says(settings), Role::Dim)])
            .with_actions(vec![change])
    });
    let views = vec![BrowserView::new("", vec![0])];
    let browser = Browser::new(views, Vec::new(), rows.to_vec());
    Page::browser(CRUMB, browser, Knobs(settings.clone()))
}

struct Knobs(Settings);

impl BrowserSource for Knobs {
    fn read(&self, row: usize, _: Sheet) -> Vec<PagePart> {
        let Some(knob) = Knob::ALL.get(row) else {
            return Vec::new();
        };
        vec![
            PagePart::text(knob.says(&self.0)),
            PagePart::text(""),
            PagePart::note(knob.about()),
        ]
    }

    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let has = |said: &str| said.to_lowercase().contains(&text);
        let knobs = Knob::ALL.iter().enumerate();
        knobs
            .filter(|(_, knob)| has(knob.label()) || has(knob.about()) || has(&knob.says(&self.0)))
            .map(|(row, _)| row)
            .collect()
    }
}

/// The settings as words, for a surface without pages.
fn words(settings: &Settings) -> String {
    let lines = Knob::ALL.map(|knob| {
        let key = format!("`{PLACE}.{}`", knob.key());
        format!("- {}: {}, {key}", knob.label(), knob.says(settings))
    });
    lines.join("\n")
}

/// Let the owner change the settings until they leave the page.
pub(crate) async fn run(
    reflection: &Reflection,
    services: &dyn FrontendServices,
    session: &Arc<dyn SessionHandle>,
) -> Result<()> {
    let mut setup = Setup {
        services,
        session,
        settings: reflection.settings.clone(),
    };
    let Some(config) = services.config() else {
        services.print(&words(&setup.settings));
        return Ok(());
    };
    let Ok(up) = services.open_page(page(&setup.settings)).await else {
        services.print(&words(&setup.settings));
        return Ok(());
    };
    while let Some(act) = up.next().await {
        let row = act.row().unwrap_or_default().to_owned();
        let Some(knob) = Knob::ALL.into_iter().find(|knob| knob.key() == row) else {
            continue;
        };
        match setup.change(up.as_ref(), config.as_ref(), knob).await {
            Ok(Some(said)) => {
                up.show(page(&setup.settings));
                up.say(&session.redact_text(&said));
            }
            Ok(None) => {}
            Err(why) => up.say(&session.redact_text(&why)),
        }
    }
    Ok(())
}

struct Setup<'a> {
    services: &'a dyn FrontendServices,
    session: &'a Arc<dyn SessionHandle>,
    /// As they are saved.
    settings: Settings,
}

type Said<T> = std::result::Result<T, String>;

impl Setup<'_> {
    /// Ask for a new value of `knob` and save it. Says what was done, or nothing when the owner
    /// went back.
    async fn change(
        &mut self,
        page: &dyn OpenPage,
        config: &dyn ConfigAdmin,
        knob: Knob,
    ) -> Said<Option<String>> {
        let (mut choices, start) = knob.choices(&self.settings);
        let path = [TITLE, CRUMB, knob.label()].map(str::to_owned).to_vec();
        let labels = choices.iter().map(|(choice, _)| choice.clone()).collect();
        let question = PageQuestion::new(knob.label())
            .with_text(vec![PagePart::note(knob.about())])
            .with_choices(labels)
            .with_start(start)
            .with_path(path.clone());
        let Some(PageAnswer::Chosen(at)) = page.ask(question).await else {
            return Ok(None);
        };
        if at >= choices.len() {
            return Ok(None);
        }
        let mut to = self.settings.clone();
        match choices.swap_remove(at).1 {
            Set::To(value) => to = value,
            Set::Unset => to.model = None,
            Set::AnyModel => match self.any_model().await? {
                Some(model) => to.model = Some(model),
                None => return Ok(None),
            },
            Set::Amount => match amount(page, path).await {
                Some(micros) => to.day_micros = micros,
                None => return Ok(None),
            },
        }
        if to == self.settings {
            return Ok(None);
        }
        let key = format!("{PLACE}.{}", knob.key());
        let saved = match (knob, &to.model) {
            (Knob::Model, None) => config.config_unset_for_session(self.session, &key).await,
            _ => {
                let value = knob.written(&to);
                config
                    .config_set_for_session(self.session, &key, &value)
                    .await
            }
        };
        saved.map_err(|error| format!("It could not be saved: {error}"))?;
        self.settings = to;
        Ok(Some(match self.session.apply_config().await {
            Ok(ConfigApplied::Now(_)) => {
                if let Some(surfaces) = self.services.surfaces()
                    && let Some(commands) = surfaces.slash_commands(self.session)
                {
                    self.services.replace_slash_commands(commands);
                }
                "Saved for all your projects".to_owned()
            }
            Ok(_) => "Saved for all your projects, and used here when this turn ends".to_owned(),
            Err(error) => format!("Saved, but this session goes on without it: {error}"),
        }))
    }

    /// A model from the list that `/model` shows, that reflection could use.
    async fn any_model(&self) -> Said<Option<String>> {
        let said = |error: servo_agent_sdk::Error| error.to_string();
        let mut offers = self.session.models(false).await.map_err(said)?;
        offers.current = self.settings.model.clone().unwrap_or_default();
        offers.role = Some(TITLE.to_owned());
        let Some(pick) = self.services.pick_model(offers).await.map_err(said)? else {
            return Ok(None);
        };
        let choice = OwnChoice::Named(pick.model.clone());
        let model = self.session.own_model(&choice).map_err(said)?;
        let ModelRef { model: name, .. } = model.model();
        match model.most(&OwnRequest::new("reflection", "", "")) {
            Some(_) => Ok(Some(pick.model)),
            None => Err(format!(
                "The price of {name} is not known, so the daily limit could not hold"
            )),
        }
    }
}

/// Have the owner type an amount of dollars.
async fn amount(page: &dyn OpenPage, path: Vec<String>) -> Option<u64> {
    let mut error = None;
    let mut typed = String::new();
    loop {
        let question = PageQuestion::new("How many US dollars a day at most?")
            .with_path(path.clone())
            .with_field(Some(PageField::new(&typed).with_hint("1.50".to_owned())))
            .with_error(error.take());
        let Some(PageAnswer::Typed(text)) = page.ask(question).await else {
            return None;
        };
        let number = text.trim().trim_start_matches('$').trim().parse();
        match number.ok().and_then(micros) {
            Some(micros) => return Some(micros),
            None => error = Some("This has to be an amount, such as 1.50".to_owned()),
        }
        typed = text;
    }
}

#[cfg(test)]
mod tests;
