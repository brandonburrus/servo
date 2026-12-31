//! The message that `/handoff` wrote, open in the prompt field until the person sends it,
//! and the list of who can get it.
//!
//! The screen sends nothing itself. It says what the person chose, and
//! [`hand_off`](crate::surface::Shared::hand_off) does it. The keys of the list are not
//! bindings, as those of the `/model` screen are not. The contract is
//! `spec/tech/handoff.md`.

use std::ops::Range;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use servo_agent_sdk::protocol::connection::HandoffTo;
use servo_agent_sdk::protocol::workflow_title;
use servo_agent_sdk::{
    HelpEntry, ModelNames, ModelOffers, OfferedModel, ProviderOffers, TakesHandoff, Unusable,
    display_safe,
};

use crate::app::modal::Aside;
use crate::clicks::{Clicked, Clicks};
use crate::input::Draft;
use crate::keymap::{Context, Keymap};
use crate::leaving::Going;
use crate::models::{self, Models};

mod draw;

pub(crate) use draw::{draw, header, line_above};

/// How many models the list has beside the one of the session. The rest are behind a row.
const OTHERS: usize = 2;

/// Who can get the message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum To {
    /// A new session on one of [`Choices::models`].
    Session(usize),
    Agent(usize),
    Workflow(usize),
}

/// A row that the cursor of the list can be on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum At {
    To(To),
    /// The row for the models that are not listed.
    More,
}

/// A model that a new session can start on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Model {
    /// As `provider/model`.
    pub(crate) id: String,
    called: String,
    about: String,
    effort: Effort,
}

/// An effort that the arrows change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Effort {
    /// What it can be, `None` being nothing that is asked for. Empty when there is nothing
    /// to choose.
    levels: Vec<Option<String>>,
    chosen: Option<String>,
    /// Whether the person chose it.
    changed: bool,
}

impl Effort {
    /// One that begins at `chosen` for something on `model`.
    fn of(model: Option<&OfferedModel>, chosen: Option<String>) -> Self {
        let known = model.and_then(|model| model.efforts.clone());
        let known = known.unwrap_or_default();
        let mut levels: Vec<Option<String>> = known.into_iter().map(Some).collect();
        // Only one that begins without a level can go back to having none.
        if !levels.is_empty() && !levels.contains(&chosen) {
            levels.insert(0, chosen.clone());
        }
        Self {
            levels,
            chosen,
            changed: false,
        }
    }

    fn turn(&mut self, up: bool) {
        let now = self.levels.iter().position(|level| *level == self.chosen);
        let next = match (now, up) {
            (Some(now), true) => now + 1,
            (Some(now), false) => now.saturating_sub(1),
            (None, _) => 0,
        };
        if let Some(level) = self.levels.get(next) {
            self.changed |= *level != self.chosen;
            self.chosen.clone_from(level);
        }
    }
}

/// An agent that was set up, or a workflow.
#[derive(Clone, Debug)]
struct Other {
    name: String,
    summary: String,
    about: String,
    takes: TakesHandoff,
    /// The heading that it stands under, below everybody else.
    group: String,
    /// Of an agent.
    effort: Effort,
}

/// Everybody who can get the message.
#[derive(Debug, Default)]
pub(crate) struct Choices {
    /// The one of the session first.
    models: Vec<Model>,
    /// How many more there are.
    more: usize,
    /// What they are chosen from.
    offers: ModelOffers,
    agents: Vec<Other>,
    workflows: Vec<Other>,
}

/// The session that hands its work off.
pub(crate) struct From {
    /// Its model, as `provider/model`.
    pub(crate) model: String,
    pub(crate) effort: Option<String>,
    pub(crate) title: Option<String>,
    /// What stays behind in it.
    pub(crate) going: Going,
}

/// `text` on one line, with nothing in it that a terminal reads.
fn plain(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    display_safe(&words.join(" ")).into_owned()
}

fn id_of(provider: &ProviderOffers, model: &OfferedModel) -> String {
    format!("{}/{}", provider.name, model.id)
}

fn usable(offers: &ModelOffers) -> impl Iterator<Item = (&ProviderOffers, &OfferedModel)> {
    offers.providers.iter().flat_map(|provider| {
        let models = provider.models.iter();
        models
            .filter(|model| model.unusable.is_none())
            .map(move |model| (provider, model))
    })
}

fn offered<'a>(offers: &'a ModelOffers, id: &str) -> Option<&'a OfferedModel> {
    let mut all = usable(offers);
    all.find(|(provider, model)| id_of(provider, model) == id)
        .map(|(_, model)| model)
}

impl Choices {
    pub(crate) fn new(
        from: &From,
        mut offers: ModelOffers,
        agents: Vec<HelpEntry>,
        workflows: Vec<HelpEntry>,
        names: &ModelNames,
    ) -> Self {
        // A new session holds nothing yet, so every model has room for it, and none reads
        // this conversation again.
        offers.conversation_tokens = 0;
        offers.role = None;
        for model in offers.providers.iter_mut().flat_map(|it| &mut it.models) {
            model
                .unusable
                .take_if(|why| *why == Unusable::WindowTooSmall);
        }
        offers.current.clone_from(&from.model);
        // Its own model goes on as it is, however it would begin anew.
        for provider in &mut offers.providers {
            let own = from.model.strip_prefix(&*provider.name);
            let own = own.and_then(|rest| rest.strip_prefix('/'));
            let mut models = provider.models.iter_mut();
            if let Some(model) = models.find(|model| own == Some(&*model.id)) {
                model.effort.clone_from(&from.effort);
            }
        }
        let mut own = Model {
            id: from.model.clone(),
            called: names.model(&from.model).1.to_owned(),
            about: "The model of this session".to_owned(),
            effort: Effort::of(offered(&offers, &from.model), from.effort.clone()),
        };
        if let Some(model) = offered(&offers, &from.model) {
            own.called = plain(model.called());
        }
        // One of the same provider and one of another, where there are both.
        let of = from
            .model
            .split_once('/')
            .map_or("", |(provider, _)| provider);
        let rest = || {
            let featured = usable(&offers).filter(|(_, model)| model.featured);
            featured.filter(|(provider, model)| id_of(provider, model) != from.model)
        };
        let same = rest().find(|(provider, _)| provider.name == of);
        let other = rest().find(|(provider, _)| provider.name != of);
        let mut listed: Vec<Model> = Vec::new();
        for (provider, model) in same.into_iter().chain(other).chain(rest()) {
            let model = Model::offered(provider, model);
            if listed.len() < OTHERS && !listed.contains(&model) {
                listed.push(model);
            }
        }
        listed.insert(0, own);
        let more = usable(&offers)
            .filter(|(provider, model)| {
                let id = id_of(provider, model);
                !listed.iter().any(|listed| listed.id == id)
            })
            .count();
        let agent = |entry: HelpEntry| {
            let takes = entry.handoff?;
            let model = takes.model.as_deref();
            let on = offered(&offers, model.unwrap_or(&from.model));
            let effort = match takes.runs {
                Some(_) => Effort::default(),
                None => Effort::of(on, takes.effort.clone()),
            };
            let model = model.map(|id| on.map_or(names.model(id).1, OfferedModel::called));
            let about = [Some(takes.about.as_str()), model];
            let about: Vec<&str> = about
                .into_iter()
                .flatten()
                .filter(|it| !it.is_empty())
                .collect();
            Some(Other {
                about: plain(&about.join(", ")),
                name: entry.name,
                summary: plain(&entry.summary),
                takes,
                group: plain(&entry.group),
                effort,
            })
        };
        let workflow = |entry: HelpEntry| {
            let takes = entry.handoff?;
            Some(Other {
                about: plain(&takes.about),
                name: entry.name,
                summary: plain(&entry.summary),
                takes,
                group: plain(&entry.group),
                effort: Effort::default(),
            })
        };
        Self {
            agents: agents.into_iter().filter_map(agent).collect(),
            workflows: workflows.into_iter().filter_map(workflow).collect(),
            models: listed,
            more,
            offers,
        }
    }

    /// Whom the first word of `args` names, and what is left of them. Without a name it is a
    /// new session.
    ///
    /// # Errors
    ///
    /// Says that nobody has that name.
    pub(crate) fn named<'a>(&self, args: &'a str) -> Result<(To, &'a str), String> {
        let args = args.trim();
        let (first, rest) = args.split_once(char::is_whitespace).unwrap_or((args, ""));
        let is_name = |name: &str| {
            let fits = |ch: char| ch.is_alphanumeric() || matches!(ch, '-' | '_');
            !name.is_empty() && name.chars().all(fits)
        };
        let find = |of: &[Other], name: &str| of.iter().position(|other| other.name == name);
        if let Some(name) = first.strip_prefix('@').filter(|name| is_name(name)) {
            return match find(&self.agents, name) {
                Some(at) => Ok((To::Agent(at), rest.trim())),
                None => Err(format!("there is no agent called {name}")),
            };
        }
        if let Some(name) = first.strip_prefix('/').filter(|name| is_name(name)) {
            return match find(&self.workflows, name) {
                Some(at) if self.workflows[at].takes.inputs.is_empty() => Err(format!(
                    "the workflow {name} has no text input, so it cannot take a message"
                )),
                Some(at) => Ok((To::Workflow(at), rest.trim())),
                None => Err(format!("there is no workflow called {name}")),
            };
        }
        Ok((To::Session(0), args))
    }

    /// What the model that writes the message is told of `to`.
    pub(crate) fn told(&self, to: To) -> HandoffTo {
        let named = |other: &Other| (other.name.clone(), other.summary.clone());
        match to {
            To::Session(_) => HandoffTo::NewSession,
            To::Agent(at) => {
                let (name, about) = named(&self.agents[at]);
                HandoffTo::Agent { name, about }
            }
            To::Workflow(at) => {
                let (name, about) = named(&self.workflows[at]);
                HandoffTo::Workflow { name, about }
            }
        }
    }

    fn effort_of(&mut self, to: To) -> Option<&mut Effort> {
        match to {
            To::Session(at) => self.models.get_mut(at).map(|model| &mut model.effort),
            To::Agent(at) => self.agents.get_mut(at).map(|agent| &mut agent.effort),
            To::Workflow(_) => None,
        }
        .filter(|effort| !effort.levels.is_empty())
    }

    /// Every row that the cursor can be on, from the top.
    fn stops(&self) -> Vec<At> {
        let sessions = (0..self.models.len()).map(|at| At::To(To::Session(at)));
        let more = (self.more > 0).then_some(At::More);
        let agents = |apart: bool| {
            let all = self.agents.iter().enumerate();
            let these = all.filter(move |(_, agent)| agent.group.is_empty() != apart);
            these.map(|(at, _)| At::To(To::Agent(at)))
        };
        let workflows = (0..self.workflows.len()).map(|at| At::To(To::Workflow(at)));
        sessions
            .chain(more)
            .chain(agents(false))
            .chain(workflows)
            .chain(agents(true))
            .collect()
    }

    /// Whether `to` can get a message.
    fn takes(&self, to: To) -> bool {
        match to {
            To::Workflow(at) => !self.workflows[at].takes.inputs.is_empty(),
            _ => true,
        }
    }

    /// Have the list hold the model that was picked from all of them, and answer with its
    /// place.
    fn pick(&mut self, pick: &servo_agent_sdk::ModelPick) -> Option<usize> {
        let at = self.models.iter().position(|model| model.id == pick.model);
        let at = match at {
            Some(at) => at,
            None => {
                let mut all = usable(&self.offers);
                let (provider, model) =
                    all.find(|(provider, model)| id_of(provider, model) == pick.model)?;
                let model = Model::offered(provider, model);
                self.models.push(model);
                self.more = self.more.saturating_sub(1);
                self.models.len() - 1
            }
        };
        let effort = &mut self.models[at].effort;
        effort.changed |= effort.chosen != pick.effort;
        effort.chosen.clone_from(&pick.effort);
        if !effort.levels.is_empty() && !effort.levels.contains(&pick.effort) {
            effort.levels.insert(0, pick.effort.clone());
        }
        Some(at)
    }
}

impl Model {
    fn offered(provider: &ProviderOffers, model: &OfferedModel) -> Self {
        Self {
            id: id_of(provider, model),
            called: plain(model.called()),
            about: plain(provider.called()),
            effort: Effort::of(Some(model), model.effort.clone()),
        }
    }
}

/// Whom the person chose, with what whoever sends it has to know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Session {
        model: String,
        effort: Option<String>,
    },
    Agent {
        name: String,
        /// Only when they changed it.
        effort: Option<String>,
    },
    Workflow {
        name: String,
        /// The inputs of which the message fills one.
        inputs: Vec<String>,
    },
}

/// What a key came to.
#[derive(Debug)]
pub(crate) enum Outcome {
    Stay,
    /// The list is closed again.
    Closed,
}

struct List {
    at: At,
    /// Every model, when the person asked for them.
    models: Option<Box<Models>>,
    clicks: Clicks<At>,
    /// The first row that the last draw had.
    first: std::cell::Cell<usize>,
}

pub(crate) struct Screen {
    keymap: Arc<Keymap>,
    pub(crate) choices: Choices,
    to: To,
    list: Option<List>,
    /// What the message is when the screen goes up.
    draft: Draft,
    title: Option<String>,
    going: Going,
    /// Whether the model could not write all of it.
    cut_off: bool,
    /// Why it was not sent.
    problem: Option<String>,
    height: u16,
    pub(crate) aside: Aside,
}

impl Screen {
    pub(crate) fn new(
        keymap: Arc<Keymap>,
        from: From,
        choices: Choices,
        to: To,
        written: &servo_agent_sdk::protocol::connection::HandoffDraft,
        height: u16,
    ) -> Self {
        // Nobody typed it, so nothing in it runs or names anything.
        let text = written.text.clone();
        let all: Range<usize> = 0..text.len();
        Self {
            keymap,
            choices,
            to,
            list: None,
            draft: Draft {
                pasted: vec![all],
                text,
                ..Draft::default()
            },
            title: from.title.map(|title| plain(&title)),
            going: from.going,
            cut_off: written.cut_off,
            problem: None,
            height,
            aside: Aside::default(),
        }
    }

    /// The same screen again, because `draft` could not be sent, and why when there is more
    /// to say than that the person went back.
    pub(crate) fn again(mut self, draft: Draft, problem: Option<String>) -> Self {
        self.draft = draft;
        self.problem = problem.map(|problem| plain(&problem));
        self
    }

    pub(crate) fn take_draft(&mut self) -> Draft {
        std::mem::take(&mut self.draft)
    }

    /// Whether the list is over the field.
    pub(crate) fn lists(&self) -> bool {
        self.list.is_some()
    }

    pub(crate) fn open_list(&mut self) {
        self.list = Some(List {
            at: At::To(self.to),
            models: None,
            clicks: Clicks::default(),
            first: std::cell::Cell::new(0),
        });
    }

    pub(crate) fn target(&self) -> Target {
        match self.to {
            To::Session(at) => {
                let model = &self.choices.models[at];
                Target::Session {
                    model: model.id.clone(),
                    effort: model.effort.chosen.clone(),
                }
            }
            To::Agent(at) => {
                let agent = &self.choices.agents[at];
                let effort = &agent.effort;
                Target::Agent {
                    name: agent.name.clone(),
                    effort: effort.chosen.clone().filter(|_| effort.changed),
                }
            }
            To::Workflow(at) => {
                let workflow = &self.choices.workflows[at];
                Target::Workflow {
                    name: workflow.name.clone(),
                    inputs: workflow.takes.inputs.clone(),
                }
            }
        }
    }

    pub(crate) fn resize(&mut self, height: u16) {
        self.height = height;
        if let Some(models) = self.list.as_mut().and_then(|list| list.models.as_mut()) {
            models.resize(height);
        }
    }

    /// Move the cursor from the stop it is on to the one `to` says, of so many.
    fn go(&mut self, to: impl FnOnce(usize, usize) -> usize) {
        let stops = self.choices.stops();
        if let Some(list) = &mut self.list
            && let Some(last) = stops.len().checked_sub(1)
        {
            let now = stops.iter().position(|at| *at == list.at).unwrap_or(0);
            list.at = stops[to(now, last).min(last)];
        }
    }

    /// Give `key` to the list.
    pub(crate) fn key(&mut self, key: &KeyEvent) -> Outcome {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let Some(list) = &mut self.list else {
            return Outcome::Stay;
        };
        if let Some(screen) = &mut list.models {
            match screen.key(key) {
                models::Outcome::Close => list.models = None,
                models::Outcome::Picked(pick) => {
                    if let Some(at) = self.choices.pick(&pick) {
                        self.to = To::Session(at);
                        self.list = None;
                        return Outcome::Closed;
                    }
                }
                models::Outcome::Refresh => {
                    screen.offered(Err("Run /model to ask the provider again".to_owned()))
                }
                models::Outcome::Stay | models::Outcome::Add => {}
            }
            return Outcome::Stay;
        }
        let at = list.at;
        if key.code != KeyCode::Enter
            && !ctrl
            && let Some(scroll) = self.keymap.scroll(key, Context::Transcript)
        {
            let rows = scroll.rows(usize::from(self.height));
            self.go(|now, _| match scroll.up {
                true => now.saturating_sub(rows),
                false => now.saturating_add(rows),
            });
            return Outcome::Stay;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Tab => {
                self.list = None;
                return Outcome::Closed;
            }
            KeyCode::Char('c') if ctrl => {
                self.list = None;
                return Outcome::Closed;
            }
            KeyCode::Enter => match at {
                At::More => {
                    let mut offers = self.choices.offers.clone();
                    if let To::Session(at) = self.to {
                        offers.current.clone_from(&self.choices.models[at].id);
                    }
                    let keymap = Arc::clone(&self.keymap);
                    let screen = Models::open(keymap, offers, self.height)
                        .for_setup("Hand off to a new session on".to_owned(), None);
                    if let Some(list) = &mut self.list {
                        list.models = Some(Box::new(screen));
                    }
                }
                At::To(to) if self.choices.takes(to) => {
                    self.to = to;
                    self.list = None;
                    return Outcome::Closed;
                }
                At::To(_) => {}
            },
            KeyCode::Up => self.step(false),
            KeyCode::Down => self.step(true),
            KeyCode::Char(letter @ ('j' | 'k')) if !ctrl && !alt => self.step(letter == 'j'),
            KeyCode::Home => self.go(|_, _| 0),
            KeyCode::End => self.go(|_, last| last),
            KeyCode::Left | KeyCode::Right => {
                if let At::To(to) = at
                    && let Some(effort) = self.choices.effort_of(to)
                {
                    effort.turn(key.code == KeyCode::Right);
                }
            }
            _ => {}
        }
        Outcome::Stay
    }

    /// Move by one row. The ends meet.
    fn step(&mut self, down: bool) {
        self.go(|now, last| match down {
            true if now == last => 0,
            true => now + 1,
            false => now.checked_sub(1).unwrap_or(last),
        });
    }

    pub(crate) fn paste(&mut self, text: &str) {
        if let Some(models) = self.list.as_mut().and_then(|list| list.models.as_mut()) {
            models.search(text);
        }
    }

    pub(crate) fn wheel(&mut self, down: bool) {
        if let Some(models) = self.list.as_mut().and_then(|list| list.models.as_mut()) {
            return models.wheel(down);
        }
        self.go(|now, _| match down {
            true => now + 1,
            false => now.saturating_sub(1),
        });
    }

    pub(crate) fn click(&mut self, x: u16, y: u16) -> Clicked {
        let Some(list) = &mut self.list else {
            return Clicked::Missed;
        };
        if let Some(models) = &mut list.models {
            return models.click(x, y);
        }
        match list.clicks.at(x, y) {
            Some((at, _)) if at == list.at => Clicked::code(KeyCode::Enter),
            Some((at, _)) => {
                list.at = at;
                Clicked::Moved
            }
            None => Clicked::Missed,
        }
    }

    /// The keys worth teaching: of the field, or of the list over it.
    pub(crate) fn hints(&self) -> Vec<(&'static [&'static str], &'static str)> {
        let Some(list) = &self.list else {
            return vec![
                (&["Enter"], "Send"),
                (&["Tab"], "Hand off to"),
                (&["Esc"], "Go back"),
            ];
        };
        if let Some(models) = &list.models {
            return models.hints();
        }
        let mut hints: Vec<(&'static [&'static str], &'static str)> = Vec::new();
        let levels = match list.at {
            At::To(To::Session(at)) => &self.choices.models[at].effort.levels[..],
            At::To(To::Agent(at)) => &self.choices.agents[at].effort.levels[..],
            _ => &[],
        };
        if !levels.is_empty() {
            hints.push((&["←→"], "Effort"));
        }
        match list.at {
            At::More => hints.push((&["Enter"], "List them")),
            At::To(to) if self.choices.takes(to) => hints.push((&["Enter"], "Choose")),
            At::To(_) => {}
        }
        hints.push((&["Esc"], "Back"));
        hints
    }
}

/// What a workflow is called, with its mark.
fn workflow_name(name: &str) -> String {
    format!("❯ {}", workflow_title(&display_safe(name)))
}

/// The line that starts the workflow `name` with `message` as its `input`, after `/workflows`.
pub(crate) fn start_workflow(name: &str, input: &str, message: &str) -> String {
    let message = message.replace('\\', "\\\\").replace('"', "\\\"");
    format!("start {name} {input}=\"{message}\"")
}

/// The line that starts the agent `name` with `message` as its task.
pub(crate) fn start_agent(name: &str, effort: Option<&str>, message: &str) -> String {
    let effort = effort.map(|effort| format!(" --effort {effort}"));
    let effort = effort.unwrap_or_default();
    format!(
        "/{} start --agent {name}{effort} -- {message}",
        crate::commands::AGENTS
    )
}

/// Which bytes of `words`, a part of `line`, are in `keyed`, which are bytes of `line`.
pub(crate) fn keyed_in(line: &str, words: &str, keyed: &[Range<usize>]) -> Vec<Range<usize>> {
    let start = (words.as_ptr() as usize).checked_sub(line.as_ptr() as usize);
    let Some(start) = start.filter(|start| start + words.len() <= line.len()) else {
        return Vec::new();
    };
    let within = |range: &Range<usize>| {
        let from = range.start.max(start) - start;
        let to = range.end.min(start + words.len()).saturating_sub(start);
        (from < to).then_some(from..to)
    };
    keyed.iter().filter_map(within).collect()
}

#[cfg(test)]
mod tests;
