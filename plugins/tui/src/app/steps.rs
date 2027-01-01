//! Several questions in one box, one in view at a time, and the summary after the last one.
//!
//! The question in view is a [`Question`] like any other. The rest wait in its [`Several`],
//! which moves along with whichever comes into view, so each keeps its answer and its draft.

use std::cell::{Cell, RefCell};

use ratatui::layout::Rect;
use ratatui::text::Span;

use super::grant::safe_line;
use super::*;
use crate::keymap::Scroll;
use crate::markdown::Chrome;

/// The questions that are asked together with the one in view.
pub(crate) struct Several {
    titles: Vec<String>,
    /// All but the one in view, in whose place there is nothing.
    others: Vec<Option<Box<Question>>>,
    at: usize,
    /// Whether the summary covers the question in view.
    summary: bool,
    /// The key that was pressed once to decline what has answers already, as it is written.
    pub(crate) sure: Option<String>,
}

/// One line of the summary: the title, and the answer when there is one.
pub(crate) type SummaryLine = (String, Option<String>);

impl Question {
    /// Ask `steps` one after another in the place of the question itself.
    pub(super) fn in_steps(mut self, steps: Vec<QuestionStep>) -> Self {
        if steps.is_empty() {
            return self;
        }
        let titles: Vec<String> = steps.iter().map(|step| safe_line(&step.title)).collect();
        let mut others: Vec<Option<Box<Question>>> = steps
            .into_iter()
            .map(|step| {
                let step = step.alone();
                let question = Question::new(
                    self.id.clone(),
                    step.question,
                    step.title,
                    step.choices,
                    step.multiple,
                    false,
                );
                Some(Box::new(question.with_look(step.look)))
            })
            .collect();
        let Some(mut first) = others[0].take() else {
            return self;
        };
        first.agent = self.agent.take();
        first.call_id = self.call_id.take();
        first.later = self.later;
        first.several = Some(Box::new(Several {
            titles,
            others,
            at: 0,
            summary: false,
            sure: None,
        }));
        *first
    }

    /// How many questions the box asks.
    pub(crate) fn count(&self) -> usize {
        self.several.as_ref().map_or(1, |it| it.titles.len())
    }

    /// Whether the summary is in view, and no question.
    pub(crate) fn in_summary(&self) -> bool {
        self.several.as_ref().is_some_and(|it| it.summary)
    }

    /// Where it is among the questions. The summary comes after the last.
    pub(crate) fn step(&self) -> usize {
        let several = self.several.as_ref();
        several.map_or(0, |it| it.at + usize::from(it.summary))
    }

    fn each(&self) -> impl Iterator<Item = &Question> {
        let others = self.several.iter().flat_map(|it| &it.others);
        let alone = self.several.is_none().then_some(self);
        others
            .map(|other| other.as_deref().unwrap_or(self))
            .chain(alone)
    }

    /// The titles of the questions, each with whether it has an answer.
    pub(crate) fn titles(&self) -> Vec<(&str, bool)> {
        let titles = self.several.iter().flat_map(|it| &it.titles);
        let answered = self.each().map(|question| question.taken.is_some());
        titles.map(String::as_str).zip(answered).collect()
    }

    /// How many of the questions have an answer.
    pub(crate) fn answered(&self) -> usize {
        self.each().filter(|it| it.taken.is_some()).count()
    }

    /// What the summary says of each question.
    pub(crate) fn summary(&self) -> Vec<SummaryLine> {
        let titles = self.several.iter().flat_map(|it| &it.titles);
        let answers = self.each().map(|question| match question.taken.as_ref()? {
            QuestionReply::Answered(text) => Some(safe_line(text)),
            QuestionReply::AnsweredChoices { choices, context } => {
                let with = if context.is_some() {
                    ", with context"
                } else {
                    ""
                };
                Some(format!("{}{with}", safe_line(&choices.join(", "))))
            }
            _ => None,
        });
        titles.cloned().zip(answers).collect()
    }

    /// The answers to all of the questions, unless none has one.
    pub(super) fn replies(&self) -> Option<QuestionReply> {
        let replies: Vec<_> = self.each().map(|it| it.taken.clone()).collect();
        let is_one = replies.iter().any(Option::is_some);
        is_one.then_some(QuestionReply::AnsweredSteps(replies))
    }

    /// The question or the summary at `to`, with this one kept as it is.
    pub(super) fn go(mut self, to: usize) -> Self {
        self.keep_edits();
        let Some(mut several) = self.several.take() else {
            return self;
        };
        let last = several.titles.len() - 1;
        several.summary = to > last;
        several.sure = None;
        let to = to.min(last);
        let from = std::mem::replace(&mut several.at, to);
        // The person is in the box already, so what they type next is meant for it. Only what
        // answers has to wait again.
        let mut standing = std::mem::take(&mut self.standing);
        standing.wait_again();
        standing.told = false;
        let mut next = match several.others[to].take() {
            Some(mut next) => {
                next.agent = self.agent.take();
                next.call_id = self.call_id.take();
                next.later = self.later;
                self.context_focused = false;
                several.others[from] = Some(Box::new(self));
                *next
            }
            None => self,
        };
        next.blank = false;
        next.standing = standing;
        next.several = Some(several);
        next
    }

    /// Bring an answer that was given up to date with what was typed since. Which choice it
    /// takes is only changed by taking another.
    fn keep_edits(&mut self) {
        let typed = |input: &Input| {
            let text = input.draft().text;
            (!text.trim().is_empty()).then_some(text)
        };
        let answered = match self.taken.take() {
            Some(QuestionReply::Answered(_)) => typed(&self.answer).map(QuestionReply::Answered),
            Some(QuestionReply::AnsweredChoices { choices, .. }) => {
                let choices = match self.multiple {
                    true => self.picked(),
                    false => choices,
                };
                (!choices.is_empty()).then(|| QuestionReply::AnsweredChoices {
                    choices,
                    context: typed(&self.context),
                })
            }
            other => other,
        };
        self.taken = answered;
    }

    /// The choices that are ticked.
    pub(super) fn picked(&self) -> Vec<String> {
        let ticked = self.choices.iter().zip(&self.selected);
        let ticked = ticked.filter(|(_, picked)| **picked);
        ticked.map(|(choice, _)| choice.clone()).collect()
    }

    /// The answer as it stands. `None`, with a word about it in the box, when there is none.
    pub(super) fn reply(&mut self) -> Option<QuestionReply> {
        if !self.is_choice() {
            let answer = self.answer.draft().text;
            self.blank = !self.allow_blank && answer.trim().is_empty();
            if self.blank {
                return None;
            }
            return Some(match self.look.secret {
                true => QuestionReply::Secret(SecretAnswer::new(answer.trim())),
                false => QuestionReply::Answered(answer),
            });
        }
        let choices = match self.multiple {
            true => self.picked(),
            false => vec![self.choices.get(self.pick)?.clone()],
        };
        self.blank = choices.is_empty();
        if self.blank {
            return None;
        }
        let draft = self.context.draft().text;
        let context = (!draft.trim().is_empty()).then_some(draft);
        Some(QuestionReply::AnsweredChoices { choices, context })
    }

    /// What it is called on one line: its title, or its words where it has none.
    pub(crate) fn name(&self) -> String {
        if let Some(several) = &self.several {
            return several.titles.join(", ");
        }
        let words = || match self.look.markdown {
            true => safe_line(&servo_agent_plugin_sdk::question_in_brief(&self.text)),
            false => safe_line(self.text.lines().next().unwrap_or_default()),
        };
        let title = self.title.as_deref().map(safe_line);
        title.filter(|it| !it.is_empty()).unwrap_or_else(words)
    }
}

/// What a preview has scrolled to, and how far it can go.
#[derive(Default)]
pub(crate) struct PreviewScroll {
    /// The choice that it was scrolled for. Any other starts at its first line.
    of: usize,
    lines: usize,
    most: Cell<usize>,
    /// Where it was drawn.
    area: Cell<Rect>,
}

impl PreviewScroll {
    /// The first line in view of the preview of choice `pick`, which has `most` lines above
    /// the last ones that fit.
    pub(crate) fn first(&self, pick: usize, most: usize, area: Rect) -> usize {
        self.most.set(most);
        self.area.set(area);
        let is_same = self.of == pick;
        if is_same { self.lines.min(most) } else { 0 }
    }
}

/// How far the words of a question are scrolled in a box that is too small for them.
#[derive(Default)]
pub(crate) struct Scrolled {
    lines: usize,
    most: Cell<usize>,
    /// Where they were drawn.
    area: Cell<Rect>,
}

impl Scrolled {
    /// The first line in view, when `most` lines are above the last ones that fit in `area`.
    pub(crate) fn first(&self, most: usize, area: Rect) -> usize {
        self.most.set(most);
        self.area.set(area);
        self.lines.min(most)
    }

    /// Whether there is more than fits, and the mouse is over it.
    pub(super) fn is_at(&self, x: u16, y: u16) -> bool {
        self.most.get() > 0 && self.area.get().contains((x, y).into())
    }

    /// Scroll by `lines`, and say whether that moved anything.
    pub(crate) fn by(&mut self, down: bool, lines: usize) -> bool {
        let most = self.most.get();
        let from = self.lines.min(most);
        self.lines = match down {
            true => (from + lines).min(most),
            false => from.saturating_sub(lines),
        };
        self.lines != from
    }
}

/// One of the texts of a question.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Text {
    Words,
    /// What is said of a choice.
    Detail(usize),
    /// What a choice looks like.
    Preview(usize),
}

/// The rows of each text of a question, for the width and colors that it was drawn in last.
#[derive(Default)]
pub(crate) struct Laid(RefCell<Vec<Kept>>);

struct Kept {
    text: Text,
    width: usize,
    chrome: Chrome,
    rows: Rows,
}

type Rows = Arc<Vec<Vec<Span<'static>>>>;

impl Laid {
    pub(crate) fn of(
        &self,
        text: Text,
        width: usize,
        chrome: Chrome,
        lay: impl FnOnce() -> Vec<Vec<Span<'static>>>,
    ) -> Rows {
        let mut kept = self.0.borrow_mut();
        let at = kept.iter().position(|it| it.text == text);
        if let Some(it) = at.map(|at| &kept[at])
            && it.width == width
            && it.chrome == chrome
        {
            return Arc::clone(&it.rows);
        }
        if let Some(at) = at {
            kept.swap_remove(at);
        }
        let rows = Arc::new(lay());
        kept.push(Kept {
            text,
            width,
            chrome,
            rows: Arc::clone(&rows),
        });
        rows
    }
}

impl Question {
    /// Whether the mouse is over the preview at column `x` and row `y`.
    pub(super) fn is_preview_at(&self, x: u16, y: u16) -> bool {
        self.has_preview() && self.preview.area.get().contains((x, y).into())
    }

    /// Whether any choice shows what it looks like.
    pub(crate) fn has_preview(&self) -> bool {
        !self.in_summary() && self.look.previews.iter().any(|it| !it.trim().is_empty())
    }

    /// Scroll the question itself, when there is more of it than fits.
    pub(super) fn scroll_words(&mut self, scroll: Scroll) -> bool {
        let is_summary = self.in_summary();
        let scrolled = &mut self.scrolled;
        if is_summary || scrolled.most.get() == 0 {
            return false;
        }
        scrolled.by(!scroll.up, scroll.rows(scrolled.area.get().height as usize));
        true
    }

    /// Scroll the preview by `lines`. Says whether it has more than fits.
    pub(super) fn scroll_preview(&mut self, down: bool, lines: usize) -> bool {
        let most = self.preview.most.get();
        if !self.has_preview() || most == 0 {
            return false;
        }
        let at = match self.preview.of == self.pick {
            true => self.preview.lines.min(most),
            false => 0,
        };
        self.preview.of = self.pick;
        self.preview.lines = match down {
            true => (at + lines).min(most),
            false => at.saturating_sub(lines),
        };
        true
    }
}

impl App {
    /// A key that only a box with several questions has, or one with a preview. `None` when it
    /// is for the question itself.
    pub(super) fn step_key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Option<Action> {
        let settled = self.question.as_ref()?.standing.settled();
        let action = keymap.question(key);
        let question = self.question.as_mut()?;
        if question.has_preview()
            && !question.context_focused
            && let Some(down) = match action {
                Some(KeyAction::ScrollHalfPageUp) => Some(false),
                Some(KeyAction::ScrollHalfPageDown) => Some(true),
                _ => match (key.code, key.modifiers) {
                    (KeyCode::Up, KeyModifiers::SHIFT) => Some(false),
                    (KeyCode::Down, KeyModifiers::SHIFT) => Some(true),
                    _ => None,
                },
            }
            && question.scroll_preview(down, PREVIEW_STEP)
        {
            return Some(Action::None);
        }
        question.several.as_ref()?;
        let submits = matches!(
            action,
            Some(KeyAction::QuestionSubmit | KeyAction::SubmitAlternate)
        );
        if submits && (!settled || key.kind == KeyEventKind::Repeat) {
            // A key that is held down would take every answer and send them.
            question.standing.wait_again();
            return Some(Action::None);
        }
        let at = question.step();
        let input = match question.is_choice() {
            true => question.context_focused.then_some(&question.context),
            false => Some(&question.answer),
        };
        let input = input.filter(|_| !question.in_summary());
        let caret = input.map(|it| (it.cursor() == 0, it.cursor() == it.text().len()));
        let (starts, ends) = caret.unwrap_or((true, true));
        match action {
            Some(KeyAction::CursorLeft) if starts => {
                if at > 0 {
                    self.go_to_step(at - 1);
                }
            }
            Some(KeyAction::CursorRight) if ends => {
                if at < question.count() {
                    self.go_to_step(at + 1);
                }
            }
            _ if question.in_summary() && !submits && !refuses(action) => {}
            _ => return None,
        }
        Some(Action::None)
    }

    /// Show the question at `to`, or the summary after the last.
    pub(super) fn go_to_step(&mut self, to: usize) {
        if let Some(question) = self.question.take() {
            self.question = Some(question.go(to));
        }
    }

    /// Whether `key` has to be pressed once more, because it would throw answers away.
    pub(super) fn asks_twice(&mut self, key: &KeyEvent) -> bool {
        let Some(question) = &mut self.question else {
            return false;
        };
        if question.answered() == 0 {
            return false;
        }
        let Some(several) = &mut question.several else {
            return false;
        };
        let pressed = crate::keymap::Key::of(key).caps().join("+");
        // Held down, it counts once.
        let is_again = several.sure.as_ref() == Some(&pressed);
        let sure = is_again && key.kind != KeyEventKind::Repeat;
        several.sure = Some(pressed);
        !sure
    }
}

/// How far a key scrolls a preview.
const PREVIEW_STEP: usize = 4;

/// Whether `action` ends a question without an answer.
pub(super) fn refuses(action: Option<KeyAction>) -> bool {
    matches!(
        action,
        Some(
            KeyAction::QuestionDecline
                | KeyAction::QuestionRefuse
                | KeyAction::Cancel
                | KeyAction::Interrupt
        )
    )
}

#[cfg(test)]
mod tests;
