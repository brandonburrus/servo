//! Leading a person through setting a provider up: which one, its key, a check that costs
//! nothing, and a model of it.
//!
//! Nothing is written before the last step, and `Esc` goes back one from any of them. What
//! a step knows is read again when it is gone back to, so nothing typed is kept but the
//! answers themselves.

use std::sync::Arc;

use servo_agent_sdk::{
    Error, ImportReport, ModelOffers, ModelPick, OfferedModel, OffersState, ProviderAdded,
    ProviderAdmin, ProviderChecked, ProviderChoice, ProviderOffers, ProviderSetUp, ProviderSetup,
    SecretValue, SetupKey,
};
use tokio::sync::{mpsc, oneshot};

use self::reviewing::{Reviewing, could_not};
use crate::app::modal::Shown;
use crate::form::{Answer, Choice, Field, Form};
use crate::importing;
use crate::models::{self, Models};
use crate::surface::Shared;

mod reviewing;

/// What it is all called, on the top edge of every step.
const TITLE: &str = "Add a provider";

/// The APIs a provider that is not built in can speak, as the config writes them.
const APIS: [(&str, &str); 5] = [
    (
        "chat_completions",
        "OpenAI Chat Completions, which most providers speak",
    ),
    ("messages", "Anthropic Messages"),
    ("responses", "OpenAI Responses"),
    ("generate_content", "Google Generate Content"),
    ("interactions", "Google Interactions"),
];

/// What the setup is for, which decides how it ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Purpose {
    /// No session can start without it: its model is what new ones start on.
    First,
    /// The session goes on, and the person says whether on a model of it.
    Asked,
    /// Its models are chosen from in the list that it was opened from.
    ForItsModels,
}

/// What a first setup brings from other tools.
enum Brings {
    /// There is nothing to ask about.
    Nothing,
    /// The person said not now.
    Later,
    Chosen(importing::Chosen),
}

/// Where to find what was put off.
const LATER: &str = "/import brings your setup from other tools whenever you like";

/// A step that was not answered.
pub(crate) enum Gone {
    Back,
    Leave,
}

pub(crate) type Step<T> = Result<T, Gone>;

/// Where a key comes from once it was asked for, and what to call that.
struct Chosen {
    choice: ProviderChoice,
    /// Whether it was typed in rather than listed.
    typed: bool,
}

impl Shared {
    /// Put one step up, and wait for its answer.
    pub(crate) async fn step(&self, form: Form) -> Step<Answer> {
        let (heard, answer) = oneshot::channel();
        let shown = Shown::Form {
            form: Box::new(form),
            typing: self.app().released,
            heard,
        };
        match self.wait_at(shown, answer).await {
            Ok(Answer::Back) => Err(Gone::Back),
            Ok(Answer::Leave) | Err(_) => Err(Gone::Leave),
            Ok(answer) => Ok(answer),
        }
    }

    /// Say `what` is under way until `work` is done, unless the person has enough of it.
    pub(crate) async fn while_working<T>(
        &self,
        path: &[&str],
        what: &str,
        work: impl Future<Output = servo_agent_sdk::Result<T>>,
    ) -> Step<servo_agent_sdk::Result<T>> {
        let form = self.form(path).say(what).busy();
        tokio::select! {
            biased;
            done = work => Ok(done),
            gone = self.step(form) => Err(gone.err().unwrap_or(Gone::Back)),
        }
    }

    pub(crate) fn form(&self, path: &[&str]) -> Form {
        Form::new(Arc::clone(&self.app().keymap), path)
    }

    /// Lead the person through setting a provider up. `None` when they left, which has
    /// written nothing.
    pub(crate) async fn set_up(
        &self,
        admin: &dyn ProviderAdmin,
        purpose: Purpose,
    ) -> servo_agent_sdk::Result<Option<ProviderSetUp>> {
        let looking = "Looking at what is set up, and for servers on this machine…";
        let looked = self
            .while_working(&[TITLE], looking, async {
                let taken = admin.providers().await?;
                Ok((admin.choices().await?, taken))
            })
            .await;
        let (choices, taken) = match looked {
            Ok(looked) => looked?,
            Err(_) => return Ok(None),
        };
        let taken: Vec<String> = taken.into_iter().map(|provider| provider.name).collect();
        let mut at = None;
        loop {
            let row = match self.which(&choices.providers, purpose, at).await {
                Ok(row) => row,
                Err(_) => return Ok(None),
            };
            at = Some(row);
            let listed = choices.providers.get(row).cloned();
            let done = async {
                let chosen = match listed {
                    Some(choice) => Chosen {
                        choice: self.addressed(choice).await?,
                        typed: false,
                    },
                    None => self.other(&choices.providers, &taken).await?,
                };
                self.keyed(admin, &chosen, choices.keeps_keys, purpose)
                    .await
            };
            match done.await {
                Ok(set_up) => return Ok(Some(set_up)),
                Err(Gone::Back) => {}
                Err(Gone::Leave) => return Ok(None),
            }
        }
    }

    /// Which provider: a row of `choices`, or the one after the last for another address.
    async fn which(
        &self,
        choices: &[ProviderChoice],
        purpose: Purpose,
        at: Option<usize>,
    ) -> Step<usize> {
        let mut rows: Vec<Choice> = choices.iter().map(listed).collect();
        rows.push(Choice::new("Another address").note("Any server that speaks one of the APIs"));
        // What needs nothing more than a yes is where the cursor starts.
        let ready = choices
            .iter()
            .position(|choice| !choice.untested && !choice.key_env_set.is_empty())
            .or_else(|| choices.iter().position(|choice| choice.running));
        let mut form = self.form(&[TITLE]);
        if purpose == Purpose::First {
            form =
                form.say("Servo needs a provider to get its answers from. Which one do you use?");
        }
        let untested = choices.iter().filter(|choice| choice.untested).count();
        if untested > 0 {
            form = form.hint(format!(
                "Searching also finds {untested} more from the public models.dev catalog."
            ));
        }
        let form = form
            .field(Field::Search, "")
            .rows(rows)
            .at(at.or(ready).unwrap_or(0))
            .verb("Choose");
        match self.step(form).await? {
            Answer::Row(row) => Ok(row),
            _ => Err(Gone::Back),
        }
    }

    /// `choice` with its whole address, which one from the catalog may leave to the person,
    /// and with their yes to it.
    async fn addressed(&self, mut choice: ProviderChoice) -> Step<ProviderChoice> {
        if !choice.untested {
            return Ok(choice);
        }
        let title = choice.title.clone();
        let path = [TITLE, title.as_str(), "Address"];
        // One that starts with a blank is all blank as far as the host goes.
        if choice.base_url.is_empty() || choice.base_url.starts_with("${") {
            choice.base_url = self
                .address(
                    &path,
                    &format!("Where is {title}? The catalog does not say."),
                )
                .await?;
        }
        while let Some((before, name, after)) = blank(&choice.base_url) {
            let (before, name, after) = (before.to_owned(), name.to_owned(), after.to_owned());
            let mut problem = None;
            let value = loop {
                let mut form = self
                    .form(&path)
                    .say(format!(
                        "Its address is {} and needs your {name}.",
                        choice.base_url
                    ))
                    .field(Field::Text("Value"), "");
                if let Some(problem) = problem {
                    form = form.alert(problem);
                }
                let Answer::Typed(value) = self.step(form).await? else {
                    continue;
                };
                // It becomes part of a host or a path, and must not become another one.
                if value
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || "-_.".contains(character))
                {
                    break value;
                }
                problem = Some("Use only letters, digits, dots, dashes, and underscores.");
            };
            choice.base_url = format!("{before}{value}{after}");
            // It has gone into the address, so it is not what holds the key.
            choice.key_env.retain(|variable| *variable != name);
            choice.key_env_set.retain(|variable| *variable != name);
        }
        let form = self
            .form(&path)
            .say(format!("Your key for {title} will be sent to:"))
            .say(choice.base_url.clone())
            .hint(
                "The address comes from the public models.dev catalog. Check that it is the \
                 right one.",
            )
            .rows(vec![Choice::new("It is right"), Choice::new("Go back")])
            .verb("Choose");
        match self.step(form).await? {
            Answer::Row(0) => Ok(choice),
            _ => Err(Gone::Back),
        }
    }

    async fn address(&self, path: &[&str], asked: &str) -> Step<String> {
        let mut problem = None;
        let mut text = String::new();
        loop {
            let mut form = self
                .form(path)
                .say(asked)
                .hint("Give the whole address its API is at, such as https://api.example.com/v1.");
            if let Some(problem) = problem {
                form = form.alert(problem);
            }
            let Answer::Typed(typed) = self.step(form.field(Field::Text("URL"), &text)).await?
            else {
                continue;
            };
            if host(&typed).is_some() {
                return Ok(typed);
            }
            problem = Some("Start it with https://, or http:// for a server on your own network.");
            text = typed;
        }
    }

    /// A provider that is not listed: its address, the API it speaks, and a name.
    async fn other(&self, listed: &[ProviderChoice], taken: &[String]) -> Step<Chosen> {
        let another = "Another address";
        let url = self
            .address(&[TITLE, another], "Where is the provider?")
            .await?;
        // One that is listed has all of this settled already.
        let same = |choice: &&ProviderChoice| {
            choice.preset.is_some()
                && choice.base_url.trim_end_matches('/') == url.trim_end_matches('/')
        };
        if let Some(known) = listed.iter().find(same) {
            return Ok(Chosen {
                choice: known.clone(),
                typed: false,
            });
        }
        let form = self
            .form(&[TITLE, another, "API"])
            .say("Which API does it speak?")
            .rows(
                APIS.iter()
                    .map(|(name, said)| Choice::new(*name).note(*said))
                    .collect(),
            )
            .verb("Choose");
        let Answer::Row(api) = self.step(form).await? else {
            return Err(Gone::Back);
        };
        let mut problem = None;
        let mut text = free_name(&url, taken, listed);
        let name = loop {
            let mut form = self
                .form(&[TITLE, another, "Name"])
                .say("What should it be called? Its models are written as name/model.");
            if let Some(problem) = problem.take() {
                form = form.alert(problem);
            }
            let Answer::Typed(name) = self.step(form.field(Field::Text("Name"), &text)).await?
            else {
                continue;
            };
            if taken.contains(&name) {
                problem = Some(format!("There is already a provider called {name}."));
            } else if !name
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || "-_.".contains(character))
            {
                problem =
                    Some("Use only letters, digits, dots, dashes, and underscores.".to_owned());
            } else {
                break name;
            }
            text = name;
        };
        let choice = ProviderChoice::new(name.clone(), name)
            .with_base_url(url)
            .with_api(Some(APIS[api].0.to_owned()));
        Ok(Chosen {
            choice,
            typed: true,
        })
    }

    /// The key, the check, and what comes after them.
    async fn keyed(
        &self,
        admin: &dyn ProviderAdmin,
        chosen: &Chosen,
        keeps_keys: bool,
        purpose: Purpose,
    ) -> Step<ProviderSetUp> {
        let choice = &chosen.choice;
        loop {
            let mut setup = ProviderSetup::new(&choice.name)
                .with_preset(choice.preset.clone())
                .with_api(choice.api.clone());
            if choice.preset.is_none() {
                setup.base_url = Some(choice.base_url.clone());
            }
            if asks_key(choice) {
                let path = [TITLE, choice.title.as_str(), "Key"];
                match self.key(&path, chosen, keeps_keys).await? {
                    Some(key) => setup.key = key,
                    // A server of one's own that asks for no key is set up as the one that
                    // is built in without one.
                    None => {
                        setup.preset = Some("llamacpp".to_owned());
                        setup.api = None;
                    }
                }
            }
            match self.checked(admin, choice, setup, purpose).await {
                Ok(done) => return Ok(done),
                Err(Gone::Back) if asks_key(choice) => {}
                Err(gone) => return Err(gone),
            }
        }
    }

    /// Where the key comes from. `None` is a server that wants none.
    async fn key(
        &self,
        path: &[&str],
        chosen: &Chosen,
        keeps_keys: bool,
    ) -> Step<Option<SetupKey>> {
        let choice = &chosen.choice;
        let set = &choice.key_env_set;
        let mut form = self.form(path);
        let usual = choice.key_env.join(" or ");
        form = match (keeps_keys, set.is_empty()) {
            (true, true) => form.say(format!("Paste your key for {}.", choice.title)),
            (true, false) => form.say(format!(
                "Use the key that is in your environment, or paste another one for {}.",
                choice.title
            )),
            (false, false) => form.say("Which variable holds the key?"),
            (false, true) => form.say(match usual.is_empty() {
                true => "Servo has no keychain to store a key in, so the key has to be in an \
                         environment variable. Type the variable's name."
                    .to_owned(),
                false => format!(
                    "Servo has no keychain to store a key in. Put the key in {usual} and start \
                     Servo again, or type the name of a variable that holds it."
                ),
            }),
        };
        if keeps_keys {
            form = form
                .hint("A pasted key goes to this computer's keychain once everything is set up, and never to a file.")
                .field(Field::Secret("Key"), "");
        } else {
            form = form.field(Field::Text("Variable"), "");
        }
        let mut rows: Vec<Choice> = set
            .iter()
            .map(|name| Choice::new(format!("Use ${name}")).note("Set").good())
            .collect();
        let keyless = chosen.typed && choice.api.as_deref() == Some(APIS[0].0);
        if keyless {
            rows.push(Choice::new("It needs no key"));
        }
        match self.step(form.rows(rows).verb("Check")).await? {
            Answer::Typed(typed) if keeps_keys => {
                Ok(Some(SetupKey::Given(SecretValue::new(typed))))
            }
            Answer::Typed(typed) => {
                let name = typed.trim_start_matches('$');
                Ok(Some(SetupKey::Env(name.to_owned())))
            }
            Answer::Row(row) => Ok(set.get(row).cloned().map(SetupKey::Env)),
            _ => Err(Gone::Back),
        }
    }

    /// Ask the provider that `setup` describes for its models, until it answers or the person
    /// goes on without that.
    async fn asked(
        &self,
        admin: &dyn ProviderAdmin,
        path: &[&str],
        title: &str,
        setup: &ProviderSetup,
    ) -> Step<ProviderChecked> {
        let checking = format!("Asking {title} for its models, which costs nothing…");
        loop {
            let problem = match self
                .while_working(path, &checking, admin.check(setup))
                .await?
            {
                Ok(checked) => return Ok(checked),
                Err(problem) => text_of(&problem),
            };
            let form = self
                .form(path)
                .alert(problem)
                .rows(vec![
                    Choice::new("Try again"),
                    Choice::new("Go back"),
                    Choice::new("Continue without checking"),
                ])
                .verb("Choose");
            match self.step(form).await? {
                Answer::Row(0) => {}
                Answer::Row(2) => return Ok(ProviderChecked::default()),
                _ => return Err(Gone::Back),
            }
        }
    }

    /// Check the key, choose a model, and write it all down.
    async fn checked(
        &self,
        admin: &dyn ProviderAdmin,
        choice: &ProviderChoice,
        mut setup: ProviderSetup,
        purpose: Purpose,
    ) -> Step<ProviderSetUp> {
        let title = choice.title.as_str();
        let checked = self
            .asked(admin, &[TITLE, title, "Check"], title, &setup)
            .await?;
        let mut reviewing = Reviewing::default();
        let model = loop {
            if purpose == Purpose::ForItsModels {
                break None;
            }
            let pick = self.model(choice, &checked).await?;
            if purpose == Purpose::First {
                setup.default_model = Some(id_of(&pick).to_owned());
                setup.default_effort = pick.effort.clone();
                match self.reviewing(admin, choice, &checked, &setup).await {
                    Ok(chosen) => reviewing = chosen,
                    Err(Gone::Back) => continue,
                    Err(gone) => return Err(gone),
                }
                break Some(pick);
            }
            let picked = |model: &&OfferedModel| model.id == id_of(&pick);
            let known = checked.models.iter().find(picked);
            let called = known.map_or(pick.model.as_str(), OfferedModel::called);
            let form = self
                .form(&[TITLE, title, "Model", "Use"])
                .say(format!("When should Servo use {called}?"))
                .rows(vec![
                    Choice::new("In this session, and in new ones"),
                    Choice::new("In this session"),
                    Choice::new("Not now").note("Choose it later with /model"),
                ])
                .verb("Choose");
            match self.step(form).await {
                Ok(Answer::Row(0)) => {
                    setup.default_model = Some(id_of(&pick).to_owned());
                    setup.default_effort = pick.effort.clone();
                    break Some(pick.with_save_default(true));
                }
                Ok(Answer::Row(1)) => break Some(pick),
                Ok(_) => break None,
                Err(Gone::Back) => {}
                Err(gone) => return Err(gone),
            }
        };
        let brings = match purpose {
            Purpose::First => self.first_import().await?,
            _ => Brings::Nothing,
        };
        setup.reviewer = reviewing.reviewer.clone();
        setup.permissions = reviewing.mode;
        let path = [TITLE, title, "Save"];
        let added = loop {
            let problem = match self.written(admin, &path, &setup).await {
                Ok(added) => break added,
                Err(problem) => text_of(&problem),
            };
            let form = self
                .form(&path)
                .alert(problem)
                .rows(vec![Choice::new("Try again"), Choice::new("Go back")])
                .verb("Choose");
            match self.step(form).await? {
                Answer::Row(0) => {}
                _ => return Err(Gone::Back),
            }
        };
        // The first one is written, so there is no way back from here.
        while let Some(with) = reviewing.with.clone() {
            let Err(problem) = self.written(admin, &path, &with).await else {
                break;
            };
            let form = self
                .form(&path)
                .alert(could_not(&problem))
                .rows(vec![
                    Choice::new("Try again"),
                    Choice::new("Go on without it"),
                ])
                .verb("Choose");
            match self.step(form).await {
                Ok(Answer::Row(0)) => {}
                _ => reviewing.gives_up(),
            }
        }
        let mut said: Vec<String> = reviewing.said(&added.path).into_iter().collect();
        match brings {
            Brings::Nothing => {}
            Brings::Later => said.push(LATER.to_owned()),
            Brings::Chosen(chosen) => {
                if let Some(report) = self.first_brought(&chosen).await {
                    said.push(report.text());
                }
            }
        }
        let said = (!said.is_empty()).then(|| said.join("\n"));
        Ok(ProviderSetUp::new(added.name, model).with_said(said))
    }

    /// Ask once whether to bring the setups of other tools, when there are any.
    async fn first_import(&self) -> Step<Brings> {
        let Some(imports) = self.imports() else {
            return Ok(Brings::Nothing);
        };
        // Nobody asked for this, so what goes wrong with it is not said.
        let tools = imports.first_offer().await.unwrap_or_default();
        if tools.is_empty() {
            return Ok(Brings::Nothing);
        }
        let path = [TITLE, "Your setup"];
        let chosen = self.offered(&path, &*imports, &tools).await?;
        Ok(chosen.map_or(Brings::Later, Brings::Chosen))
    }

    /// Bring what was chosen, until it works or the person goes on without it.
    async fn first_brought(&self, chosen: &importing::Chosen) -> Option<ImportReport> {
        let path = [TITLE, "Your setup"];
        loop {
            let problem = match self.brought(&path, chosen).await {
                Ok(report) => return Some(report),
                Err(problem) => text_of(&problem),
            };
            let form = self
                .form(&path)
                .alert(problem)
                .rows(vec![
                    Choice::new("Try again"),
                    Choice::new("Go on without it"),
                ])
                .verb("Choose");
            match self.step(form).await {
                Ok(Answer::Row(0)) => {}
                _ => return None,
            }
        }
    }

    /// Write `setup` down. It is seen through even when the person has enough of it: the key
    /// may be stored.
    async fn written(
        &self,
        admin: &dyn ProviderAdmin,
        path: &[&str],
        setup: &ProviderSetup,
    ) -> servo_agent_sdk::Result<ProviderAdded> {
        self.seen_through(path, "Writing it to your config…", admin.add(setup))
            .await
    }

    /// Say `what` is under way until `work` is done, whatever the person presses.
    pub(crate) async fn seen_through<T>(
        &self,
        path: &[&str],
        what: &str,
        work: impl Future<Output = servo_agent_sdk::Result<T>>,
    ) -> servo_agent_sdk::Result<T> {
        let form = self.form(path).say(what).busy();
        tokio::select! {
            biased;
            done = work => done,
            () = async {
                let _ = self.step(form).await;
                std::future::pending().await
            } => unreachable!("it waits for ever"),
        }
    }

    /// Which of its models, in the list `/model` draws, or by its id when none is known.
    async fn model(&self, choice: &ProviderChoice, checked: &ProviderChecked) -> Step<ModelPick> {
        let (name, title) = (&choice.name, &choice.title);
        let path = [TITLE, title, "Model"];
        if checked.models.is_empty() {
            let mut form = self.form(&path).say(format!(
                "{title} lists no models. Type the id of the one to use."
            ));
            if let Some(note) = &checked.note {
                form = form.hint(note);
            }
            return match self.step(form.field(Field::Text("Model"), "")).await? {
                Answer::Typed(id) => Ok(ModelPick::new(format!("{name}/{id}"))),
                _ => Err(Gone::Back),
            };
        }
        let offers = ModelOffers::new(
            "",
            vec![
                ProviderOffers::new(name, OffersState::Listed, checked.models.clone())
                    .with_display_name(Some(title.clone())),
            ],
        );
        let (heard, mut keys) = mpsc::unbounded_channel();
        let shown = {
            let height = self.height();
            let app = self.app();
            let screen = Models::open(Arc::clone(&app.keymap), offers, height)
                .for_setup(path.join(" › "), checked.note.clone());
            Shown::Models {
                screen: Box::new(screen),
                typing: app.released,
                heard,
            }
        };
        match self.wait_at(shown, async { keys.recv().await }).await {
            Some(models::Outcome::Picked(pick)) => Ok(pick),
            _ => Err(Gone::Back),
        }
    }
}

/// What the config calls the model that was picked, without its provider.
fn id_of(pick: &ModelPick) -> &str {
    pick.model.split_once('/').map_or("", |(_, id)| id)
}

/// An error as the setup shows it, without the kind of error it is.
pub(crate) fn text_of(error: &Error) -> String {
    match error {
        Error::Other(text) | Error::Invalid(text) => format!("✗ {text}"),
        error => format!("✗ {error}"),
    }
}

/// Whether setting `choice` up includes a key.
fn asks_key(choice: &ProviderChoice) -> bool {
    !choice.local && !choice.signs_in
}

/// The row of a provider that can be chosen.
fn listed(choice: &ProviderChoice) -> Choice {
    let mut row = match choice.title.to_lowercase() == choice.name {
        true => Choice::new(&choice.title),
        false => Choice::new(format!("{} ({})", choice.title, choice.name)),
    };
    if choice.untested {
        row = row.note("From models.dev").searched();
    } else if choice.running {
        row = row.note("Running").good();
    } else if choice.local {
        row = row.note("Not running");
    } else if choice.signs_in {
        row = row.note("Uses its own sign-in");
    } else if let Some(name) = choice.key_env_set.first() {
        row = row.note(format!("{name} is set")).good();
    }
    row
}

/// The first `${NAME}` of an address, with what is before and after it.
fn blank(url: &str) -> Option<(&str, &str, &str)> {
    let (before, rest) = url.split_once("${")?;
    let (name, after) = rest.split_once('}')?;
    Some((before, name, after))
}

/// The host of an address that a provider can be at.
fn host(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    if rest.chars().any(char::is_whitespace) {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    let host = match host.strip_prefix('[') {
        Some(host) => host.split(']').next()?,
        None => host.split(':').next()?,
    };
    (!host.is_empty()).then_some(host)
}

/// What a provider at `url` could be called: the part of its host that names it, with a
/// number behind it when that is taken.
fn free_name(url: &str, taken: &[String], listed: &[ProviderChoice]) -> String {
    let host = host(url).unwrap_or_default();
    let is_address = host
        .chars()
        .all(|character| character.is_ascii_digit() || character == '.' || character == ':');
    let base = match is_address || host == "localhost" {
        true => "local",
        // The domain without its ending: `example` of `api.example.com`.
        false => host.rsplit('.').nth(1).unwrap_or(host),
    };
    let base: String = base
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || "-_".contains(*character))
        .collect();
    let base = if base.is_empty() {
        "provider".to_owned()
    } else {
        base
    };
    let is_free =
        |name: &String| !taken.contains(name) && !listed.iter().any(|choice| choice.name == *name);
    std::iter::once(base.clone())
        .chain((2..).map(|count| format!("{base}-{count}")))
        .find(is_free)
        .unwrap_or(base)
}

#[cfg(test)]
pub(crate) mod tests;
