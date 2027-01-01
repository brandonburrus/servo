//! The `/model` screen: every model the configured providers have, searchable, with
//! what each costs, holds, and takes, and what switching to it would cost.
//!
//! The screen changes nothing itself. It says what was chosen, and the command that
//! asked applies it. Its keys are not bindings, for the reason the `/keybinds` screen's
//! are not: once `/` starts a search every letter is text.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_plugin_sdk::palette::{Palette, Role};
use servo_agent_plugin_sdk::{
    ModelOffers, ModelPick, OfferedModel, OfferedPrice, OffersState, ProviderOffers, Unusable,
};

use crate::clicks::{Clicked, Clicks, Zone};
use crate::keybinds::{fit_spans, tail_fit};
use crate::keymap::{Context, Keymap, Scroll};
use crate::list;
use crate::palette_style::PaletteStyle;
use crate::picker;

/// The rows of the terminal the screen leaves to the surface: the title, the blank
/// row above the status line, and the status line.
const CHROME: usize = 3;

/// The rows of the box that are not the list: its two edges and the search line.
const FRAME: usize = 3;

/// The rows under the list that say more about the row the cursor is on, and the rule
/// above them.
const DETAIL: usize = 5;

/// The fewest rows the list keeps before the detail gives way for it.
const LIST_MIN: usize = 4;

/// How many models have to be left out before a row says so. One or two are listed.
const WORTH_HIDING: usize = 3;

/// How far a page key moves the cursor.
const PAGE: usize = 10;

/// What the key that leaves the effort to the model is called.
const OWN_CHOICE: &str = "model's choice";

/// What a keypress came to, for the surface that holds the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Stay,
    Close,
    Picked(ModelPick),
    /// Ask the providers again: every one's list is wanted anew.
    Refresh,
    /// Set up another provider.
    Add,
}

/// A row the cursor can be on, by what it is rather than by where it is: the list moves
/// under the cursor when it is searched or refreshed.
#[derive(Clone, Debug, PartialEq, Eq)]
enum At {
    /// `provider/model`.
    Model(String),
    /// The row that shows the rest of a provider's models.
    More(String),
    /// A provider that cannot be used now.
    Problem(String),
    Add,
}

enum Row<'a> {
    Group(&'a ProviderOffers, String),
    Blank,
    Model(&'a ProviderOffers, &'a OfferedModel),
    /// How many are hidden, or `0` when the row hides them again.
    More(&'a ProviderOffers, usize),
    Problem(&'a ProviderOffers, String),
    Add,
}

impl Row<'_> {
    /// Where the cursor is when it is on this row, or `None` for one it passes over.
    fn at(&self) -> Option<At> {
        Some(match self {
            Self::Group(..) | Self::Blank => return None,
            Self::Model(provider, model) => At::Model(name(provider, model)),
            Self::More(provider, _) => At::More(provider.name.clone()),
            Self::Problem(provider, _) => At::Problem(provider.name.clone()),
            Self::Add => At::Add,
        })
    }
}

/// Which providers are being asked again.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Asking {
    Nobody,
    Every,
    One(String),
    /// They were, and what is on screen is what they said.
    Asked,
}

pub(crate) struct Models {
    keymap: Arc<Keymap>,
    offers: ModelOffers,
    query: String,
    /// Whether what is typed goes to the search. The search is empty otherwise.
    searching: bool,
    at: At,
    /// The first row the list draws.
    first: usize,
    /// The rows the terminal has room for, set when it opens and when it is resized.
    room: usize,
    /// The providers whose every model is shown.
    open: BTreeSet<String>,
    /// The effort chosen here, by model. `None` leaves it to the model.
    efforts: BTreeMap<String, Option<String>>,
    asking: Asking,
    /// Why the providers could not be asked again.
    problem: Option<String>,
    /// Whether the host can set a provider up, which adds the last row.
    adds: bool,
    /// What a setup calls this step of it, when the screen is one. Its models are of the
    /// one provider that is being set up, so there is nobody to ask again and none in use.
    step: Option<String>,
    /// What that setup has to say of the provider.
    said: Option<String>,
    clicks: Clicks<Zone>,
}

/// The rows of the list a terminal `height` rows tall has room for.
fn room(height: usize) -> usize {
    let inner = height.saturating_sub(FRAME);
    match inner >= LIST_MIN + DETAIL {
        true => inner - DETAIL,
        false => inner.max(1),
    }
}

/// `offers` for what `before` were chosen from.
pub(crate) fn like(before: &ModelOffers, mut offers: ModelOffers) -> ModelOffers {
    if before.role.is_some() {
        offers.role.clone_from(&before.role);
        offers.current.clone_from(&before.current);
    }
    offers
}

/// `offers` without what they say of the conversation, when the model is not for it.
fn of_role(mut offers: ModelOffers) -> ModelOffers {
    if offers.role.is_some() {
        offers.default = None;
        offers.conversation_tokens = 0;
        let models = offers.providers.iter_mut().flat_map(|it| &mut it.models);
        models.for_each(|model| model.unusable = None);
    }
    offers
}

fn name(provider: &ProviderOffers, model: &OfferedModel) -> String {
    format!("{}/{}", provider.name, model.id)
}

/// What the row of `model` reads: its ID when another one of the provider has its name.
fn called<'a>(provider: &ProviderOffers, model: &'a OfferedModel) -> &'a str {
    let shared = |other: &OfferedModel| other.id != model.id && other.called() == model.called();
    match provider.models.iter().any(shared) {
        true => &model.id,
        false => model.called(),
    }
}

impl Models {
    pub(crate) fn open(keymap: Arc<Keymap>, offers: ModelOffers, height: u16) -> Self {
        let offers = of_role(offers);
        let mut screen = Self {
            at: At::Model(offers.current.clone()),
            keymap,
            offers,
            query: String::new(),
            searching: false,
            first: 0,
            room: room((height as usize).saturating_sub(CHROME)),
            open: BTreeSet::new(),
            efforts: BTreeMap::new(),
            asking: Asking::Nobody,
            problem: None,
            adds: false,
            step: None,
            said: None,
            clicks: Clicks::default(),
        };
        screen.settle();
        screen
    }

    /// The same screen with a last row that sets up another provider.
    pub(crate) fn with_adding(mut self, adds: bool) -> Self {
        self.adds = adds;
        self
    }

    /// The same screen as the step of a setup that `step` names.
    pub(crate) fn for_setup(mut self, step: String, said: Option<String>) -> Self {
        self.step = Some(step);
        self.said = said;
        self
    }

    /// Whether it is a step of a setup, and so comes after another one.
    pub(crate) fn follows(&self) -> bool {
        self.step.is_some()
    }

    /// The same screen on the first model of `provider`, when it has one to choose.
    pub(crate) fn on(mut self, provider: &str) -> Self {
        let first = self.rows().iter().find_map(|row| match row {
            Row::Model(of, model) if of.name == provider && model.unusable.is_none() => row.at(),
            Row::Problem(of, _) if of.name == provider => row.at(),
            _ => None,
        });
        if let Some(first) = first {
            self.at = first;
            self.settle();
        }
        self
    }

    pub(crate) fn resize(&mut self, height: u16) {
        self.room = room((height as usize).saturating_sub(CHROME));
        self.settle();
    }

    /// Take what the providers said when they were asked again, or why nobody was.
    pub(crate) fn offered(&mut self, offers: Result<ModelOffers, String>) {
        match offers {
            Ok(offers) => {
                self.offers = of_role(like(&self.offers, offers));
                self.asking = Asking::Asked;
            }
            Err(problem) => {
                self.asking = Asking::Nobody;
                self.problem = Some(problem);
            }
        }
        self.settle();
    }

    /// Text typed or pasted into the search.
    pub(crate) fn search(&mut self, text: &str) {
        if !self.searching {
            return;
        }
        self.query
            .extend(text.chars().filter(|character| !character.is_control()));
        self.query = self.query.trim_start().to_owned();
        self.searched();
    }

    /// Start at the first model the search found, or back at the one in use without one.
    fn searched(&mut self) {
        self.first = 0;
        self.at = match self.query.is_empty() {
            true => At::Model(self.offers.current.clone()),
            false => {
                let rows = self.rows();
                let found = |usable: bool| {
                    rows.iter().find_map(|row| match row {
                        Row::Model(_, model) if !usable || model.unusable.is_none() => row.at(),
                        _ => None,
                    })
                };
                found(true).or_else(|| found(false)).unwrap_or(At::Add)
            }
        };
        self.settle();
    }

    /// Go back to the whole list, with the cursor on the model it is on now.
    fn ends_search(&mut self) {
        self.searching = false;
        if self.query.is_empty() {
            return;
        }
        let on = self
            .selected()
            .map(|(provider, model)| (provider.name.clone(), name(provider, model)));
        self.clear();
        let Some((provider, model)) = on else {
            return;
        };
        let found = At::Model(model);
        let listed = |screen: &Self| {
            screen
                .rows()
                .iter()
                .any(|row| row.at().as_ref() == Some(&found))
        };
        // It may be one of those that the row for the rest stands for.
        if !listed(self) && self.open.insert(provider.clone()) && !listed(self) {
            self.open.remove(&provider);
        }
        if listed(self) {
            self.at = found;
            self.settle();
        }
    }

    /// What the model in use reads.
    fn in_use(&self) -> String {
        let current = &self.offers.current;
        let of = |provider: &ProviderOffers| {
            let model = |model: &&OfferedModel| name(provider, model) == *current;
            let model = provider.models.iter().find(model)?;
            let called = called(provider, model);
            (called != model.id).then(|| called.to_owned())
        };
        let found = self.offers.providers.iter().find_map(of);
        found.unwrap_or_else(|| current.clone())
    }

    fn words(&self) -> Vec<String> {
        self.query
            .to_lowercase()
            .split_whitespace()
            .map(str::to_owned)
            .collect()
    }

    fn rows(&self) -> Vec<Row<'_>> {
        let words = self.words();
        let mut rows = Vec::new();
        for provider in &self.offers.providers {
            let problem = problem_of(&provider.state);
            // One that does not answer for the moment still has the models it had.
            let usable = matches!(
                provider.state,
                OffersState::Listed
                    | OffersState::FromCatalog
                    | OffersState::FromConfig
                    | OffersState::Unreachable { .. }
            );
            if !words.is_empty() {
                let found: Vec<&OfferedModel> = provider
                    .models
                    .iter()
                    .filter(|model| {
                        let (id, by) = (name(provider, model), provider.called());
                        let name = format!("{id} {by} {}", model.called()).to_lowercase();
                        usable && words.iter().all(|word| name.contains(word))
                    })
                    .collect();
                if !found.is_empty() {
                    let note = format!("{} of {}", found.len(), provider.models.len());
                    rows.push(Row::Group(provider, note));
                    rows.extend(found.into_iter().map(|model| Row::Model(provider, model)));
                }
                continue;
            }
            let note = match provider.state {
                OffersState::FromConfig if provider.models.is_empty() => {
                    "Has no model list, and your config names none"
                }
                OffersState::FromConfig => "Has no model list, so these are from your config",
                OffersState::FromCatalog => "From the public catalog",
                _ => "",
            };
            rows.push(Row::Group(provider, note.to_owned()));
            if let Some(problem) = problem {
                rows.push(Row::Problem(provider, problem));
                continue;
            }
            let all: Vec<&OfferedModel> = provider
                .models
                .iter()
                .filter(|model| {
                    model.unusable != Some(Unusable::NoTools) || self.is_named(provider, model)
                })
                .collect();
            let few: Vec<&OfferedModel> = all
                .iter()
                .copied()
                .filter(|model| model.featured || self.is_named(provider, model))
                .collect();
            let hidden = all.len() - few.len();
            let worth_hiding = hidden >= WORTH_HIDING;
            let open = self.open.contains(&provider.name);
            let shown = match worth_hiding && !open {
                true => few,
                false => all,
            };
            rows.extend(shown.into_iter().map(|model| Row::Model(provider, model)));
            if worth_hiding {
                rows.push(Row::More(provider, if open { 0 } else { hidden }));
            }
        }
        if words.is_empty() && self.adds {
            rows.push(Row::Blank);
            rows.push(Row::Add);
        }
        rows
    }

    /// Whether `model` is the one in use or the default, which is always shown.
    fn is_named(&self, provider: &ProviderOffers, model: &OfferedModel) -> bool {
        let name = name(provider, model);
        name == self.offers.current || Some(&name) == self.offers.default.as_ref()
    }

    /// Keep the cursor on a row that is there, and that row in the box.
    fn settle(&mut self) {
        let rows = self.rows();
        let stops: Vec<(usize, At)> = rows
            .iter()
            .enumerate()
            .filter_map(|(index, row)| Some((index, row.at()?)))
            .collect();
        let on = stops
            .iter()
            .find(|(_, at)| *at == self.at)
            .or_else(|| stops.first())
            .cloned();
        let total = rows.len();
        // The header over the first row of a group comes along with it.
        let top = on.as_ref().map(|(index, _)| {
            index.saturating_sub(usize::from(
                *index > 0 && matches!(rows[index - 1], Row::Group(..)),
            ))
        });
        drop(rows);
        let (Some((index, at)), Some(top)) = (on, top) else {
            self.first = 0;
            return;
        };
        self.at = at;
        if top < self.first {
            self.first = top;
        }
        if index >= self.first + self.room {
            self.first = index + 1 - self.room;
        }
        self.first = self.first.min(total.saturating_sub(self.room));
    }

    /// Move the cursor from the stop it is on to the one `to` says, of so many.
    fn go(&mut self, to: impl FnOnce(usize, usize) -> usize) {
        let stops: Vec<At> = self.rows().iter().filter_map(Row::at).collect();
        let Some(last) = stops.len().checked_sub(1) else {
            return;
        };
        let now = stops.iter().position(|at| *at == self.at).unwrap_or(0);
        self.at = stops[to(now, last).min(last)].clone();
        self.settle();
    }

    /// Move by one row. The ends meet.
    fn step_by(&mut self, down: bool) {
        self.go(|now, last| match down {
            true if now == last => 0,
            true => now + 1,
            false => now.checked_sub(1).unwrap_or(last),
        });
    }

    pub(crate) fn wheel(&mut self, down: bool) {
        self.go(|now, _| match down {
            true => now + 1,
            false => now.saturating_sub(1),
        });
    }

    /// Take a click at a cell of the screen.
    pub(crate) fn click(&mut self, x: u16, y: u16) -> Clicked {
        let row = match self.clicks.at(x, y) {
            Some((Zone::Row(row), _)) => row,
            Some((Zone::Find, _)) if !self.searching => {
                return Clicked::code(KeyCode::Char('/'));
            }
            _ => return Clicked::Missed,
        };
        match self.rows().get(row).and_then(Row::at) {
            Some(at) if at == self.at => Clicked::code(KeyCode::Enter),
            Some(at) => {
                self.at = at;
                self.settle();
                Clicked::Moved
            }
            None => Clicked::Missed,
        }
    }

    fn scroll(&mut self, scroll: Scroll) {
        let rows = scroll.rows(self.room);
        self.go(|now, _| match scroll.up {
            true => now.saturating_sub(rows),
            false => now.saturating_add(rows),
        });
    }

    /// Whether `key` takes the row the cursor is on, which one typed before the screen was
    /// there must not.
    pub(crate) fn takes_a_row(key: &KeyEvent) -> bool {
        match key.code {
            KeyCode::Enter => true,
            KeyCode::Char('s') => key.modifiers.contains(KeyModifiers::CONTROL),
            _ => false,
        }
    }

    pub(crate) fn key(&mut self, event: &KeyEvent) -> Outcome {
        let ctrl = event.modifiers.contains(KeyModifiers::CONTROL);
        let alt = event.modifiers.contains(KeyModifiers::ALT);
        self.problem = None;
        if self.asking == Asking::Asked {
            self.asking = Asking::Nobody;
        }
        let own = ctrl && matches!(event.code, KeyCode::Char('s' | 'r' | 'u' | 'c'));
        if !own
            && event.code != KeyCode::Enter
            && let Some(scroll) = self.keymap.scroll(event, Context::Transcript)
        {
            self.scroll(scroll);
            return Outcome::Stay;
        }
        match event.code {
            KeyCode::Char('c') if ctrl => return Outcome::Close,
            KeyCode::Esc if self.searching => self.ends_search(),
            KeyCode::Esc => return Outcome::Close,
            KeyCode::Char('u') if ctrl && self.searching => self.clear(),
            KeyCode::Char('s' | 'r') if ctrl && self.step.is_some() => {}
            KeyCode::Char('s') if ctrl && self.offers.role.is_some() => {}
            KeyCode::Char('s') if ctrl => return self.take(true),
            KeyCode::Char('r') if ctrl => return self.ask(Asking::Every),
            KeyCode::Enter => return self.take(false),
            KeyCode::Up => self.step_by(false),
            KeyCode::Down => self.step_by(true),
            KeyCode::Char(letter @ ('j' | 'k')) if !ctrl && !alt && !self.searching => {
                self.step_by(letter == 'j');
            }
            KeyCode::Char('/') if !self.searching => self.searching = true,
            KeyCode::PageUp => self.go(|now, _| now.saturating_sub(PAGE)),
            KeyCode::PageDown => self.go(|now, _| now + PAGE),
            KeyCode::Home => self.go(|_, _| 0),
            KeyCode::End => self.go(|_, last| last),
            KeyCode::Left => self.turn(false),
            KeyCode::Right => self.turn(true),
            KeyCode::Backspace if self.searching => {
                self.query.pop();
                self.searched();
            }
            KeyCode::Char(character) if !ctrl && !alt => {
                self.search(character.encode_utf8(&mut [0; 4]));
            }
            _ => {}
        }
        Outcome::Stay
    }

    fn clear(&mut self) {
        self.query.clear();
        self.searched();
    }

    fn ask(&mut self, asking: Asking) -> Outcome {
        // Asked once however often the key is pressed.
        if matches!(self.asking, Asking::Every | Asking::One(_)) {
            return Outcome::Stay;
        }
        self.asking = asking;
        Outcome::Refresh
    }

    /// Take the row the cursor is on, and with `save` as what new sessions start on.
    fn take(&mut self, save: bool) -> Outcome {
        match self.at.clone() {
            At::Model(_) => self.selected().map_or(Outcome::Stay, |(provider, model)| {
                if model.unusable.is_some() {
                    return Outcome::Stay;
                }
                Outcome::Picked(
                    ModelPick::new(name(provider, model))
                        .with_effort(self.effort(provider, model))
                        .with_save_default(save),
                )
            }),
            _ if save => Outcome::Stay,
            At::More(provider) => {
                if !self.open.remove(&provider) {
                    self.open.insert(provider);
                }
                self.settle();
                Outcome::Stay
            }
            At::Problem(provider) => self.ask(Asking::One(provider)),
            At::Add if self.adds && self.query.is_empty() => Outcome::Add,
            At::Add => Outcome::Stay,
        }
    }

    /// The model the cursor is on.
    fn selected(&self) -> Option<(&ProviderOffers, &OfferedModel)> {
        self.rows().into_iter().find_map(|row| match row {
            Row::Model(provider, model) if row.at().as_ref() == Some(&self.at) => {
                Some((provider, model))
            }
            _ => None,
        })
    }

    /// The effort `model` would be asked for: what was chosen here, else what it had.
    fn effort(&self, provider: &ProviderOffers, model: &OfferedModel) -> Option<String> {
        self.efforts
            .get(&name(provider, model))
            .cloned()
            .unwrap_or_else(|| model.effort.clone())
    }

    /// Move the effort of the model the cursor is on by one level.
    fn turn(&mut self, up: bool) {
        let Some((provider, model)) = self.selected() else {
            return;
        };
        let levels = levels(model);
        if self.offers.role.is_some() {
            return;
        }
        if model.unusable.is_some() || levels.is_empty() {
            return;
        }
        let effort = self.effort(provider, model);
        let now = levels.iter().position(|level| *level == effort);
        let next = match (now, up) {
            (Some(now), true) => (now + 1).min(levels.len() - 1),
            (Some(now), false) => now.saturating_sub(1),
            (None, _) => 0,
        };
        let (name, level) = (name(provider, model), levels[next].clone());
        self.efforts.insert(name, level);
    }

    /// The keys that do something for the row the cursor is on, and what. The ones a
    /// narrow terminal can do without come first.
    pub(crate) fn hints(&self) -> Vec<(&'static [&'static str], &'static str)> {
        let mut hints: Vec<(&'static [&'static str], &'static str)> = Vec::new();
        let chosen = self
            .selected()
            .filter(|(_, model)| model.unusable.is_none());
        let listed = self.step.is_none();
        if listed {
            hints.push((&["Ctrl", "R"], "Refresh"));
        }
        if let Some((provider, model)) = chosen {
            let converses = self.offers.role.is_none();
            if listed && converses {
                hints.push((&["Ctrl", "S"], "Use as default"));
            }
            if converses && !levels(model).is_empty() {
                hints.push((&["←→"], "Effort"));
            }
            hints.push((
                &["Enter"],
                match name(provider, model) == self.offers.current {
                    true => "Keep",
                    false => "Use",
                },
            ));
        }
        match &self.at {
            At::More(provider) if self.open.contains(provider) => {
                hints.push((&["Enter"], "Show fewer"));
            }
            At::More(_) => hints.push((&["Enter"], "Show all")),
            At::Problem(_) => hints.push((&["Enter"], "Try again")),
            At::Add if self.adds && self.query.is_empty() => hints.push((&["Enter"], "Add")),
            At::Add | At::Model(_) => {}
        }
        hints.push((
            &["Esc"],
            match self.searching {
                true => "End search",
                false => "Back",
            },
        ));
        hints
    }

    /// What is said at the right of a provider's name.
    fn note<'a>(&self, provider: &ProviderOffers, note: &'a str) -> &'a str {
        match &self.asking {
            Asking::Every => "Refreshing…",
            Asking::One(asked) if *asked == provider.name => "Refreshing…",
            Asking::Asked => "Refreshed",
            Asking::One(_) | Asking::Nobody => note,
        }
    }

    /// What is known about the row the cursor is on.
    fn detail(&self, inner: usize, palette: &Palette) -> Vec<Line<'static>> {
        let dim = palette.style(Role::Dim);
        let prose = palette.style(Role::Prose);
        let warn = palette.style(Role::Warn);
        let said = |text: &str, style| Line::from(Span::styled(list::fit(text, inner), style));
        if let Some(problem) = &self.problem {
            return vec![said(problem, warn)];
        }
        let rows = self.rows();
        let on = rows
            .iter()
            .find(|row| row.at().is_some_and(|at| at == self.at));
        let (provider, model) = match on {
            None | Some(Row::Group(..) | Row::Blank) => {
                return vec![said(
                    "Nothing matches. Check the spelling, or press Esc to end the search.",
                    dim,
                )];
            }
            Some(Row::Add) => {
                return vec![
                    said("Add a provider", prose),
                    said(
                        "Pick one, give its key, and come back here with its models.",
                        dim,
                    ),
                ];
            }
            Some(Row::More(provider, hidden)) => {
                let title = match hidden {
                    0 => "Show fewer".to_owned(),
                    hidden => format!("{hidden} more from {}", provider.called()),
                };
                return vec![said(&title, prose), said("A search finds these too.", dim)];
            }
            Some(Row::Problem(provider, problem)) => {
                return vec![
                    said(provider.called(), prose),
                    said(problem, palette.style(Role::Alert)),
                    said(&way_out(&provider.state), dim),
                ];
            }
            Some(Row::Model(provider, model)) => (*provider, *model),
        };
        let full = name(provider, model);
        let in_use = full == self.offers.current;
        let mut title = match model.called() == model.id {
            true => vec![Span::styled(full.clone(), prose)],
            // With what a config or a flag names it by.
            false => vec![
                Span::styled(model.called().to_owned(), prose),
                Span::styled(format!("  {full}"), dim),
            ],
        };
        if in_use {
            title.push(Span::styled("  ● In use", palette.style(Role::User)));
        }
        if Some(&full) == self.offers.default.as_ref() {
            title.push(Span::styled("  Your default", dim));
        }
        let mut lines = vec![Line::from(fit_spans(title, inner, prose))];
        let conversation = tokens(self.offers.conversation_tokens);
        match model.unusable {
            Some(Unusable::WindowTooSmall) => {
                let held = model.context_window.map(tokens).unwrap_or_default();
                lines.push(said(
                    &format!("It holds {held} tokens, and this conversation has {conversation}."),
                    warn,
                ));
                lines.push(said(
                    "Compact the conversation first, or start a new session.",
                    dim,
                ));
                return lines;
            }
            Some(_) => {
                lines.push(said(
                    "This model can't call tools, and Servo does everything through one.",
                    warn,
                ));
                return lines;
            }
            None => {}
        }
        let field = |label: &str, spans: Vec<Span<'static>>| {
            let mut line = vec![Span::styled(format!("{label:<11}"), dim)];
            line.extend(spans);
            Line::from(fit_spans(line, inner, dim))
        };
        if self.offers.role.is_none() {
            lines.push(field("Effort", self.effort_spans(provider, model, palette)));
        }
        if let Some(inputs) = &model.inputs {
            let has = |kind: &str| inputs.iter().any(|input| input == kind);
            let reads = match (has("image"), has("pdf")) {
                (true, true) => "Images and PDFs",
                (true, false) => "Images",
                (false, true) => "PDFs",
                (false, false) => "Text only",
            };
            lines.push(field("Reads", vec![Span::styled(reads, prose)]));
        }
        if !in_use && self.offers.conversation_tokens > 0 {
            let cost = model.price.map(cost_of_reading).unwrap_or_default();
            lines.push(field(
                "Switching",
                vec![Span::styled(
                    format!("Reads this conversation again, {conversation} tokens{cost}"),
                    prose,
                )],
            ));
        }
        lines
    }

    fn effort_spans(
        &self,
        provider: &ProviderOffers,
        model: &OfferedModel,
        palette: &Palette,
    ) -> Vec<Span<'static>> {
        let dim = palette.style(Role::Dim);
        let levels = levels(model);
        if levels.is_empty() {
            let said = match model.efforts {
                Some(_) => "No levels to choose",
                None => "Unknown",
            };
            return vec![Span::styled(said, dim)];
        }
        let effort = self.effort(provider, model);
        let mut spans = Vec::new();
        for level in levels {
            let chosen = level == effort;
            let said = level.unwrap_or_else(|| OWN_CHOICE.to_owned());
            // The brackets say which is chosen where the terminal shows no colour.
            spans.push(match chosen {
                true => Span::styled(
                    format!("[{said}]"),
                    palette
                        .style(Role::Prose)
                        .patch(palette.style(Role::Selected)),
                ),
                false => Span::styled(format!(" {said} "), dim),
            });
        }
        spans
    }
}

/// What the effort of `model` can be, `None` being its own choice. Empty when it takes no
/// level, or nobody says which.
fn levels(model: &OfferedModel) -> Vec<Option<String>> {
    match model.efforts.as_deref() {
        None | Some([]) => Vec::new(),
        Some(efforts) => std::iter::once(None)
            .chain(efforts.iter().cloned().map(Some))
            .collect(),
    }
}

/// Why a provider cannot be used now, for the one row that stands for it.
fn problem_of(state: &OffersState) -> Option<String> {
    Some(match state {
        OffersState::KeyMissing { key } => match key.strip_prefix('$') {
            Some(variable) => format!("{variable} is not set"),
            None => "No key is stored".to_owned(),
        },
        OffersState::KeyRefused { key } => match key.strip_prefix('$') {
            Some(variable) => format!("{variable} was refused"),
            None => "The stored key was refused".to_owned(),
        },
        OffersState::NotRunning { address } => format!("Not running at {address}"),
        OffersState::Unreachable { why } => why.clone(),
        _ => return None,
    })
}

/// What to do about it.
fn way_out(state: &OffersState) -> String {
    match state {
        OffersState::KeyMissing { key } | OffersState::KeyRefused { key } => {
            match key.strip_prefix('$') {
                Some(_) => "Set the variable to a working key and restart Servo.".to_owned(),
                None => format!(
                    "Run servo secret set {key} to store a working key, then press Enter to try again."
                ),
            }
        }
        OffersState::NotRunning { .. } => {
            "Start the server, then press Enter to try again.".to_owned()
        }
        _ => "Press Enter to try again.".to_owned(),
    }
}

/// A number of tokens as a person says it: `950`, `142K`, `1M`.
fn tokens(count: u64) -> String {
    match count {
        0..1_000 => count.to_string(),
        1_000..999_500 => format!("{}K", (count + 500) / 1_000),
        _ => {
            let tenths = (count + 50_000) / 100_000;
            match tenths % 10 {
                0 => format!("{}M", tenths / 10),
                tenth => format!("{}.{tenth}M", tenths / 10),
            }
        }
    }
}

/// Millionths of a dollar as a price: `$4`, `$1.25`, `$0.003`.
fn dollars(micros: u64) -> String {
    if micros.is_multiple_of(1_000_000) {
        return format!("${}", micros / 1_000_000);
    }
    if micros < 10_000 {
        return format!("$0.{}", format!("{micros:06}").trim_end_matches('0'));
    }
    let cents = (micros + 5_000) / 10_000;
    format!("${}.{:02}", cents / 100, cents % 100)
}

fn is_free(price: OfferedPrice) -> bool {
    price.input_micros == 0 && price.output_micros == 0
}

fn price_text(price: OfferedPrice) -> String {
    match is_free(price) {
        true => "Free".to_owned(),
        false => format!(
            "{} / {}",
            dollars(price.input_micros),
            dollars(price.output_micros)
        ),
    }
}

fn cost_of_reading(price: OfferedPrice) -> String {
    match price.conversation_micros {
        _ if is_free(price) => ", free".to_owned(),
        0..5_000 => ", less than 1 cent".to_owned(),
        5_000..15_000 => ", about 1 cent".to_owned(),
        micros => {
            let cents = (micros + 5_000) / 10_000;
            format!(", about ${}.{:02}", cents / 100, cents % 100)
        }
    }
}

/// `id` with the parts the search found marked.
fn marked(name: &str, room: usize, words: &[String], palette: &Palette) -> Vec<Span<'static>> {
    let shown = list::fit(name, room);
    let prose = palette.style(Role::Prose);
    // Names are ASCII as a rule. In one that is not, a place found in the lowered text may not be one
    // in the text itself, so nothing is marked.
    if !shown.trim_end_matches('…').is_ascii() {
        return vec![Span::styled(shown, prose)];
    }
    let lowered = shown.to_ascii_lowercase();
    let mut hit = vec![false; shown.len()];
    for word in words {
        if let Some(at) = lowered.find(word.as_str()) {
            hit[at..at + word.len()].fill(true);
        }
    }
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut run = String::new();
    let mut inside = false;
    let accent = palette.style(Role::Accent);
    for (at, character) in shown.char_indices() {
        if hit[at] != inside && !run.is_empty() {
            let style = if inside { accent } else { prose };
            spans.push(Span::styled(std::mem::take(&mut run), style));
        }
        inside = hit[at];
        run.push(character);
    }
    spans.push(Span::styled(run, if inside { accent } else { prose }));
    spans
}

/// The cells a context window is drawn in.
const WINDOW: usize = 5;

/// The fewest cells a model's name keeps before the columns beside it give way.
const NAME_MIN: usize = 24;

/// Draw the screen over `area`: the band between the title and the status row.
///
/// Returns where the search's caret goes, while it has the keyboard.
pub(crate) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    screen: &Models,
    palette: &Palette,
) -> Option<(u16, u16)> {
    let height = area.height as usize;
    if area.width < 12 || height < FRAME + 1 {
        return None;
    }
    frame.render_widget(Clear, area);
    frame.buffer_mut().set_style(area, palette.page_style());
    let width = area.width as usize;
    let inner = width.saturating_sub(4);
    let dim = palette.style(Role::Dim);
    let faint = palette.style(Role::Faint);
    let prose = palette.style(Role::Prose);

    let mut lines: Vec<Line<'static>> = Vec::with_capacity(height);
    let (title, right) = match &screen.step {
        Some(step) => (step.as_str(), screen.said.clone().unwrap_or_default()),
        None => (
            screen.offers.role.as_deref().unwrap_or("Models"),
            match screen.offers.current.as_str() {
                "" => String::new(),
                _ => format!("In use: {}", screen.in_use()),
            },
        ),
    };
    let title = list::fit(title, width.saturating_sub(5));
    let right = list::fit(&right, width.saturating_sub(list::cells(&title) + 7));
    let right = match right.is_empty() {
        true => Vec::new(),
        false => vec![Span::styled(format!(" {right} "), dim)],
    };
    lines.push(picker::seam(
        '╭',
        '╮',
        vec![Span::styled(format!(" {title} "), prose)],
        right,
        width,
        palette,
    ));
    let typed = tail_fit(&screen.query, inner.saturating_sub(1));
    let caret = list::cells(&typed);
    let search = match (screen.searching, screen.query.is_empty()) {
        (false, _) => Span::styled("/ to search", faint),
        (true, true) => Span::styled("Type a provider or a model", faint),
        (true, false) => Span::styled(typed, prose),
    };
    lines.push(list::row(width, vec![search], Vec::new(), false, palette));

    screen.clicks.clear();
    screen.clicks.add_row(area, 1, Zone::Find);
    let rows = screen.rows();
    let detailed = height - FRAME >= LIST_MIN + DETAIL;
    let room = room(height);
    // The rows the cursor scrolled to, pulled up when the frame is shorter than the
    // terminal last said, so that the cursor's own row is never cut off.
    let picked = rows
        .iter()
        .position(|row| row.at().is_some_and(|at| at == screen.at));
    let mut first = screen.first.min(rows.len().saturating_sub(room));
    if let Some(picked) = picked
        && picked >= first + room
    {
        first = picked + 1 - room;
    }
    let price_cells = rows
        .iter()
        .filter_map(|row| match row {
            Row::Model(_, model) => Some(list::cells(&price_text(model.price?))),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    let words = screen.words();
    for (index, row) in rows.iter().enumerate().skip(first).take(room) {
        let (left, right) = match row {
            Row::Blank => (Vec::new(), Vec::new()),
            Row::Group(provider, note) => {
                let note = screen.note(provider, note);
                let room = inner.saturating_sub(list::cells(provider.called()) + list::GAP);
                (
                    vec![Span::styled(list::fit(provider.called(), inner), dim)],
                    vec![Span::styled(list::fit(note, room), faint)],
                )
            }
            Row::More(_, hidden) => {
                let said = match hidden {
                    0 => "Show fewer".to_owned(),
                    hidden => format!("{hidden} more"),
                };
                (vec![Span::styled(format!("  {said}"), dim)], Vec::new())
            }
            Row::Problem(_, problem) => (
                vec![Span::styled(
                    list::fit(&format!("✗ {problem}"), inner),
                    palette.style(Role::Alert),
                )],
                Vec::new(),
            ),
            Row::Add => (vec![Span::styled("+ Add a provider", dim)], Vec::new()),
            Row::Model(provider, model) => {
                let mark = match name(provider, model) == screen.offers.current {
                    true => Span::styled("● ", palette.style(Role::User)),
                    false => Span::raw("  "),
                };
                let right = match model.unusable {
                    Some(Unusable::WindowTooSmall) => "Window too small".to_owned(),
                    Some(_) => "Can't call tools".to_owned(),
                    None => {
                        let window = model.context_window.map(tokens).unwrap_or_default();
                        let price = model.price.map(price_text).unwrap_or_default();
                        let window = format!("{window:>WINDOW$}");
                        let priced = format!("{window}  {price:>price_cells$}");
                        [priced, window]
                            .into_iter()
                            .find(|said| list::cells(said) + list::GAP + NAME_MIN <= inner)
                            .unwrap_or_default()
                    }
                };
                let room = inner.saturating_sub(2 + list::GAP + list::cells(&right));
                let mut left = vec![mark];
                left.extend(match model.unusable {
                    Some(_) => vec![Span::styled(list::fit(called(provider, model), room), dim)],
                    None => marked(called(provider, model), room, &words, palette),
                });
                (left, vec![Span::styled(right, dim)])
            }
        };
        screen.clicks.add_row(area, lines.len(), Zone::Row(index));
        lines.push(list::row(
            width,
            left,
            right,
            Some(index) == picked,
            palette,
        ));
    }
    let list_end = 2 + room;
    while lines.len() < list_end {
        lines.push(list::row(width, Vec::new(), Vec::new(), false, palette));
    }
    if detailed {
        lines.push(picker::seam(
            '├',
            '┤',
            Vec::new(),
            Vec::new(),
            width,
            palette,
        ));
        let mut detail = screen.detail(inner, palette);
        detail.resize(DETAIL - 1, Line::default());
        for line in detail {
            lines.push(list::row(width, line.spans, Vec::new(), false, palette));
        }
    }
    let total = rows.len();
    let said = match screen.query.is_empty() {
        true => "Prices: in / out per 1M tokens".to_owned(),
        false => {
            let found = rows
                .iter()
                .filter(|row| matches!(row, Row::Model(..)))
                .count();
            format!("{found} match{}", if found == 1 { "" } else { "es" })
        }
    };
    let last = (first + room).min(total);
    let range = (total > room).then(|| format!(" {}–{last} of {total} ", first + 1));
    let behind = range.map_or_else(Vec::new, |range| vec![Span::styled(range, faint)]);
    let spent: usize = behind.iter().map(Span::width).sum();
    let ahead = match list::cells(&said) + spent + 6 <= width {
        true => vec![Span::styled(format!(" {said} "), faint)],
        false => Vec::new(),
    };
    lines.push(picker::seam('╰', '╯', ahead, behind, width, palette));
    frame.render_widget(Paragraph::new(lines), area);
    screen
        .searching
        .then_some((area.x + 2 + caret as u16, area.y + 1))
}

#[cfg(test)]
mod tests;
