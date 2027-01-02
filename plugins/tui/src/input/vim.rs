//! Vim-style modal editing of the field: its mode, its commands, one register, undo and
//! repeat.
//!
//! What a command covers is worked out in [`motion`]; here it is carried out. The state is
//! the field's own, so a field that is put aside keeps its mode and its history, except for
//! what [`Hands`] holds, which one person has whichever field they write in.
//!
//! The history holds what each step replaced rather than copies of the field, and that is
//! collected where the text changes ([`Input::track`]): whatever edits the field in one mode
//! or the other is in a step without having to say so.

mod motion;

use std::collections::HashSet;
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard};

use self::motion::{Find, Motion, Object, Reach};
#[cfg(test)]
use super::Draft;
use super::{Clip, Input, ReadId, columns};

/// The most steps that can be undone and redone together.
const STEPS: usize = 100;

/// The most bytes that only the history and the register hold, and the most one `p` puts.
const HELD_BYTES: usize = 128 * 1024 * 1024;

/// The largest count. A longer one is this.
const MOST: usize = 9_999;

/// What a person's editing carries from one field to another: the register, and what `;`
/// and `.` repeat.
#[derive(Clone, Default)]
pub(crate) struct Hands(Arc<Mutex<Kept>>);

#[derive(Default)]
struct Kept {
    register: Clip,
    /// Whether the register holds whole lines.
    lines: bool,
    find: Option<Find>,
    change: Option<Change>,
}

impl Hands {
    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.0.lock().unwrap_or_else(|poison| poison.into_inner())
    }
}

/// One field's part of vim editing.
pub(super) struct Vim {
    hands: Hands,
    normal: bool,
    /// The command that waits for its next key.
    pending: Pending,
    /// The column `j` and `k` keep, over lines too short to have it.
    column: Option<usize>,
    /// The command that entered INSERT, when one did.
    entered: Option<Change>,
    /// What was typed in this stay in INSERT, as far as it is one stretch.
    typed: Range<usize>,
    /// What has changed since the last step.
    track: Option<Step>,
    /// Oldest first.
    undo: Vec<Step>,
    /// The one farthest from the text as it is now first.
    redo: Vec<Step>,
    /// [`HELD_BYTES`], which a test makes smaller.
    room: usize,
}

/// One change of the text: `was` stood where the `now` bytes at `at` are.
struct Step {
    at: usize,
    now: usize,
    was: Clip,
}

#[derive(Default)]
struct Pending {
    count: Option<usize>,
    /// An operator, and the count that stood before it.
    operator: Option<(Operator, Option<usize>)>,
    wait: Option<Wait>,
}

impl Pending {
    fn is_empty(&self) -> bool {
        self.count.is_none() && self.operator.is_none() && self.wait.is_none()
    }
}

/// The second key of a command of two.
#[derive(Clone, Copy)]
enum Wait {
    /// After `g`.
    Line,
    /// After `f`, or after `t`, which stops short of the character.
    Find { short: bool },
    /// After an operator and `i`, or `a`.
    Object { around: bool },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operator {
    Delete,
    Change,
    Yank,
}

/// A command, as `.` repeats it.
#[derive(Clone)]
struct Change {
    count: Option<usize>,
    act: Act,
    /// What was typed after it, when it entered INSERT.
    typed: Clip,
}

#[derive(Clone, Copy)]
enum Act {
    Enter(Place),
    Put {
        after: bool,
    },
    Operate {
        operator: Operator,
        /// The count between the operator and what it covers.
        count: Option<usize>,
        over: Over,
    },
}

/// Where a command enters INSERT.
#[derive(Clone, Copy)]
enum Place {
    Before,
    After,
    FirstCharacter,
    LineEnd,
    LineBelow,
    LineAbove,
}

/// What an operator covers.
#[derive(Clone, Copy)]
enum Over {
    /// Its own key again: whole lines from this one.
    Lines,
    Motion(Motion),
    Object(Object),
}

/// What a key in NORMAL leaves for the surface to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pressed {
    Done,
    /// `j` on the last line, or `k` on the first: a walk through the prompt history.
    Walk {
        up: bool,
        count: usize,
    },
}

impl Input {
    /// Turn vim editing on, with what `hands` hold, or off. A field that has it already keeps
    /// its mode and its history.
    pub(crate) fn edit_with(&mut self, hands: Option<&Hands>) {
        match (hands, &mut self.vim) {
            (None, _) => self.vim = None,
            (Some(hands), Some(vim)) => vim.hands = hands.clone(),
            (Some(hands), None) => {
                self.vim = Some(Box::new(Vim {
                    hands: hands.clone(),
                    normal: false,
                    pending: Pending::default(),
                    column: None,
                    entered: None,
                    typed: self.cursor..self.cursor,
                    track: None,
                    undo: Vec::new(),
                    redo: Vec::new(),
                    room: HELD_BYTES,
                }));
            }
        }
    }

    /// Whether the field is in NORMAL. `None` with vim editing off.
    pub(crate) fn normal(&self) -> Option<bool> {
        self.vim.as_ref().map(|vim| vim.normal)
    }

    fn is_normal(&self) -> bool {
        self.normal() == Some(true)
    }

    /// Drop a command that waits for its next key. Says whether there was one.
    pub(crate) fn drop_command(&mut self) -> bool {
        let Some(vim) = &mut self.vim else {
            return false;
        };
        !std::mem::take(&mut vim.pending).is_empty()
    }

    /// Go from INSERT to NORMAL.
    pub(crate) fn leave_insert(&mut self) {
        if self.normal() != Some(false) {
            return;
        }
        self.keep_change();
        self.commit();
        if let Some(vim) = &mut self.vim {
            vim.normal = true;
        }
        if self.cursor > self.start_of_line(self.cursor)
            && let Some(before) = self.before()
        {
            self.cursor = before;
        }
        self.settle();
    }

    /// Servo itself cleared or replaced the line: the field is in INSERT, and what was done
    /// to the line that is gone cannot be undone.
    pub(crate) fn start_over(&mut self) {
        if let Some(vim) = &mut self.vim {
            vim.normal = false;
            vim.pending = Pending::default();
        }
        self.replaced();
    }

    /// Another text took the place of the line, with nothing of the old one to go back to.
    pub(super) fn replaced(&mut self) {
        self.past.clear();
        self.word_end = None;
        let cursor = self.cursor;
        if let Some(vim) = &mut self.vim {
            vim.entered = None;
            vim.typed = cursor..cursor;
            vim.track = None;
            vim.undo.clear();
            vim.redo.clear();
            self.trim();
        }
        self.settle();
    }

    /// Take what the editor made of the line, as a step of its own.
    pub(crate) fn edited(&mut self, text: String) {
        let was = self.draft();
        if self.vim.is_none() {
            let labels = std::mem::take(&mut self.labels);
            self.replace(text);
            self.labels = labels;
            return self.mark_files(was);
        }
        self.keep_change();
        self.commit();
        // Only what differs is the step's, which is where undoing it goes. What was pasted is
        // plain text now, so it differs whatever it says, and so does the label of a file until
        // it is marked again.
        let mut pasted = self.pastes.iter().filter(|paste| !paste.recalled);
        let first = pasted.next();
        let last = pasted.next_back().or(first);
        let first = first.map_or(self.text.len(), |paste| paste.range.start);
        let last = last.map_or(0, |paste| paste.range.end);
        let same = |(a, b): &(char, char)| a == b;
        let start: usize = self.text[..first]
            .chars()
            .zip(text.chars())
            .take_while(same)
            .map(|(ch, _)| ch.len_utf8())
            .sum();
        let end: usize = self.text[last.max(start)..]
            .chars()
            .rev()
            .zip(text[start..].chars().rev())
            .take_while(same)
            .map(|(ch, _)| ch.len_utf8())
            .sum();
        let (until, new) = (self.text.len() - end, &text[start..text.len() - end]);
        if start < until || !new.is_empty() {
            self.splice(start, until, new);
        }
        self.cursor = self.text.len();
        self.mark_files(was);
        self.commit();
        let cursor = self.cursor;
        if let Some(vim) = &mut self.vim {
            vim.entered = None;
            vim.typed = cursor..cursor;
        }
        self.settle();
    }

    /// In NORMAL, make a step of what a key or a paste changed, and put the cursor back on a
    /// character.
    pub(crate) fn settle(&mut self) {
        if !self.is_normal() {
            return;
        }
        self.commit();
        if let Some(vim) = &mut self.vim {
            vim.pending = Pending::default();
            vim.column = None;
        }
        self.rest();
    }

    /// In NORMAL the cursor is never after the last character of a line that has any.
    fn rest(&mut self) {
        if self.is_normal()
            && self.at_line_end(self.cursor)
            && self.cursor > self.start_of_line(self.cursor)
            && let Some(before) = self.before()
        {
            self.cursor = before;
        }
    }

    /// Move a cursor that went right to a line's end on to the next line, in NORMAL, where it
    /// cannot stay.
    pub(super) fn pass_line_end(&mut self) {
        if self.is_normal()
            && self.at_line_end(self.cursor)
            && self.cursor > self.start_of_line(self.cursor)
            && let Some(after) = self.after()
        {
            self.cursor = after;
        }
    }

    /// Take a plain character in NORMAL.
    pub(crate) fn press(&mut self, key: char) -> Pressed {
        let Some(vim) = &mut self.vim else {
            return Pressed::Done;
        };
        let Pending {
            count,
            operator,
            wait,
        } = std::mem::take(&mut vim.pending);
        // Until it is known to go on, the command is over: a key that means nothing drops it.
        let over = match (wait, key) {
            (Some(Wait::Line), 'g') => Over::Motion(Motion::Line { last: false }),
            (Some(Wait::Find { short }), what) => {
                let find = Find { what, short };
                vim.hands.kept().find = Some(find);
                Over::Motion(Motion::Find {
                    find,
                    back: false,
                    again: false,
                })
            }
            (Some(Wait::Object { around }), key) => match Object::of(key, around) {
                Some(object) => Over::Object(object),
                None => return Pressed::Done,
            },
            (Some(Wait::Line), _) => return Pressed::Done,
            (None, '1'..='9') | (None, '0') if key != '0' || count.is_some() => {
                let digit = key as usize - '0' as usize;
                vim.pending = Pending {
                    count: Some((count.unwrap_or(0) * 10 + digit).min(MOST)),
                    operator,
                    wait: None,
                };
                return Pressed::Done;
            }
            (None, 'g' | 'f' | 't') => {
                vim.pending = Pending {
                    count,
                    operator,
                    wait: Some(match key {
                        'g' => Wait::Line,
                        _ => Wait::Find { short: key == 't' },
                    }),
                };
                return Pressed::Done;
            }
            (None, 'i' | 'a') if operator.is_some() => {
                vim.pending = Pending {
                    count: None,
                    operator,
                    wait: Some(Wait::Object { around: key == 'a' }),
                };
                return Pressed::Done;
            }
            (None, 'd' | 'c' | 'y') => {
                let this = match key {
                    'd' => Operator::Delete,
                    'c' => Operator::Change,
                    _ => Operator::Yank,
                };
                match operator {
                    None => {
                        vim.pending.operator = Some((this, count));
                        return Pressed::Done;
                    }
                    Some((operator, _)) if operator == this => Over::Lines,
                    Some(_) => return Pressed::Done,
                }
            }
            (None, ';' | ',') => match vim.hands.kept().find {
                Some(find) => Over::Motion(Motion::Find {
                    find,
                    back: key == ',',
                    again: true,
                }),
                None => return Pressed::Done,
            },
            (None, _) => match Motion::of(key) {
                Some(motion) => Over::Motion(motion),
                None if operator.is_none() => {
                    self.command(key, count);
                    return Pressed::Done;
                }
                None => return Pressed::Done,
            },
        };
        match (operator, over) {
            (Some((operator, first)), over) => {
                let act = Act::Operate {
                    operator,
                    count,
                    over,
                };
                self.carry_out(Change {
                    count: first,
                    act,
                    typed: Clip::default(),
                });
            }
            (None, Over::Motion(motion)) => return self.travel(motion, count),
            // An object and a doubled key are only ever read after an operator.
            (None, _) => {}
        }
        Pressed::Done
    }

    /// A command of one key that is no motion.
    fn command(&mut self, key: char, count: Option<usize>) {
        let operate = |operator, motion| Act::Operate {
            operator,
            count: None,
            over: Over::Motion(motion),
        };
        let act = match key {
            'i' => Act::Enter(Place::Before),
            'a' => Act::Enter(Place::After),
            'I' => Act::Enter(Place::FirstCharacter),
            'A' => Act::Enter(Place::LineEnd),
            'o' => Act::Enter(Place::LineBelow),
            'O' => Act::Enter(Place::LineAbove),
            'p' => Act::Put { after: true },
            'P' => Act::Put { after: false },
            'x' => operate(Operator::Delete, Motion::Right),
            'D' => operate(Operator::Delete, Motion::LineEnd),
            'C' => operate(Operator::Change, Motion::LineEnd),
            'u' => return self.undo(count.unwrap_or(1)),
            '.' => return self.repeat(count),
            _ => return,
        };
        self.carry_out(Change {
            count,
            act,
            typed: Clip::default(),
        });
    }

    fn travel(&mut self, motion: Motion, count: Option<usize>) -> Pressed {
        if let Motion::Down | Motion::Up = motion {
            let up = motion == Motion::Up;
            let edge = match up {
                true => self.on_first_line(),
                false => self.on_last_line(),
            };
            if edge {
                let count = count.unwrap_or(1);
                return Pressed::Walk { up, count };
            }
        }
        let line = self.start_of_line(self.cursor);
        let kept = self.vim.as_ref().and_then(|vim| vim.column);
        let column = match motion {
            Motion::Down | Motion::Up => {
                Some(kept.unwrap_or_else(|| columns(&self.text[line..self.cursor])))
            }
            // From the end of a line they go to the end of the next, however long it is.
            Motion::LineEnd => Some(usize::MAX),
            _ => None,
        };
        if let Some(to) = self.reach(motion, count, column) {
            self.cursor = to.at;
            self.rest();
            if let Some(vim) = &mut self.vim {
                vim.column = column;
            }
        }
        Pressed::Done
    }

    /// Do what `change` says, and keep it for `.` when it changed the text.
    fn carry_out(&mut self, change: Change) {
        let enters = match change.act {
            Act::Enter(place) => {
                self.go_to(place);
                true
            }
            Act::Put { after } => {
                self.put_register(after, change.count.unwrap_or(1));
                false
            }
            Act::Operate {
                operator,
                count,
                over,
            } => self.operate(operator, [change.count, count], over),
        };
        let cursor = self.cursor;
        let Some(vim) = &mut self.vim else {
            return;
        };
        if enters {
            vim.normal = false;
            vim.column = None;
            vim.typed = cursor..cursor;
            vim.entered = Some(change);
            return;
        }
        if vim.track.is_some() {
            vim.hands.kept().change = Some(change);
        }
        self.settle();
    }

    fn go_to(&mut self, place: Place) {
        let end = self.end_of_line(self.cursor);
        self.cursor = match place {
            Place::Before => self.cursor,
            Place::After if self.cursor < end => self.after().unwrap_or(end),
            Place::After | Place::LineEnd => end,
            Place::FirstCharacter => self.first_character(self.cursor),
            Place::LineBelow => {
                self.splice(end, end, "\n");
                end + 1
            }
            Place::LineAbove => {
                let start = self.start_of_line(self.cursor);
                self.splice(start, start, "\n");
                start
            }
        };
    }

    /// Delete, change or copy what `over` covers. Says whether that enters INSERT.
    fn operate(&mut self, operator: Operator, counts: [Option<usize>; 2], over: Over) -> bool {
        let count = match counts {
            [None, None] => None,
            [first, second] => Some((first.unwrap_or(1) * second.unwrap_or(1)).min(MOST)),
        };
        let from = self.cursor;
        let (range, lines) = match over {
            Over::Lines => {
                let below = self.lines_below(from, count.unwrap_or(1) - 1);
                (from..below, true)
            }
            Over::Object(object) => match self.object(object) {
                Some(range) => (range, false),
                None => return false,
            },
            // `cw` leaves the blanks after the word, which `dw` takes.
            Over::Motion(Motion::Word) if operator == Operator::Change && !self.is_blank(from) => {
                (from..self.words_end(from, count.unwrap_or(1)), false)
            }
            Over::Motion(motion) => {
                let motion = match motion {
                    Motion::Word => Motion::WordOnLine,
                    other => other,
                };
                let Some(to) = self.reach(motion, count, None) else {
                    return false;
                };
                let end = from.max(to.at);
                let end = match to.reach {
                    Reach::Including if !self.at_line_end(end) => self.after_at(end).unwrap_or(end),
                    _ => end,
                };
                (from.min(to.at)..end, to.reach == Reach::Lines)
            }
        };
        match lines {
            true => self.operate_on_lines(operator, range),
            false => self.operate_on(operator, range),
        }
        operator == Operator::Change
    }

    fn operate_on(&mut self, operator: Operator, range: Range<usize>) {
        if range.is_empty() {
            // `ci"` between two marks with nothing in them goes there all the same.
            if operator == Operator::Change {
                self.cursor = range.start;
            }
            return;
        }
        self.fill_register(range.clone(), false);
        self.cursor = range.start;
        if operator != Operator::Yank {
            self.splice(range.start, range.end, "");
        }
    }

    fn operate_on_lines(&mut self, operator: Operator, range: Range<usize>) {
        if self.text.is_empty() {
            return;
        }
        let (start, end) = (self.start_of_line(range.start), self.end_of_line(range.end));
        self.fill_register(start..end, true);
        self.cursor = start;
        match operator {
            Operator::Yank => {}
            Operator::Change if start == end => {}
            Operator::Change => self.splice(start, end, ""),
            Operator::Delete => {
                // With its line break, or with the one before it when it is the last.
                match end < self.text.len() {
                    true => self.splice(start, end + 1, ""),
                    false => self.splice(start.saturating_sub(1), end, ""),
                }
                self.cursor = self.first_character(start.min(self.text.len()));
            }
        }
    }

    fn fill_register(&mut self, range: Range<usize>, lines: bool) {
        let clip = self.clip(range);
        if let Some(vim) = &self.vim {
            let mut kept = vim.hands.kept();
            kept.register = clip.at_rest();
            kept.lines = lines;
        }
        self.trim();
    }

    fn put_register(&mut self, after: bool, count: usize) {
        let Some(vim) = &self.vim else {
            return;
        };
        let kept = vim.hands.kept();
        let (clip, lines) = (kept.register.clone(), kept.lines);
        drop(kept);
        if clip.text.is_empty() && !lines {
            return;
        }
        // A count is one keystroke away from more text than there is memory for.
        let held = clip.pastes.iter().filter_map(|paste| paste.held.as_ref());
        let bytes = clip.text.len() + 1 + held.map(|held| held.bytes().len()).sum::<usize>();
        let count = count.min((HELD_BYTES / bytes).max(1));
        let line_break = Clip {
            text: "\n".to_owned(),
            pastes: Vec::new(),
        };
        let mut all = Clip::default();
        for _ in 0..count {
            if lines && after {
                all.push(&line_break);
            }
            all.push(&clip);
            if lines && !after {
                all.push(&line_break);
            }
        }
        let end = self.end_of_line(self.cursor);
        let at = match (lines, after) {
            (true, true) => end,
            (true, false) => self.start_of_line(self.cursor),
            (false, true) if self.cursor < end => self.after().unwrap_or(end),
            (false, _) => self.cursor,
        };
        self.put(at..at, &all);
        self.cursor = match lines {
            true => self.first_character(at + usize::from(after)),
            false => self.before_at(at + all.text.len()).unwrap_or(at),
        };
    }

    /// Do the last change again, with `count` in place of its first count when there is one.
    fn repeat(&mut self, count: Option<usize>) {
        let Some(vim) = &self.vim else {
            return;
        };
        let Some(mut change) = vim.hands.kept().change.clone() else {
            return;
        };
        if count.is_some() {
            match &mut change.act {
                Act::Operate {
                    count: second @ Some(_),
                    ..
                } if change.count.is_none() => *second = count,
                _ => change.count = count,
            }
        }
        let typed = std::mem::take(&mut change.typed);
        self.carry_out(change);
        if self.normal() == Some(false) {
            let at = self.cursor;
            if !typed.text.is_empty() {
                self.put(at..at, &typed);
                self.cursor = at + typed.text.len();
            }
            self.leave_insert();
        }
    }

    /// Keep the command that entered INSERT, with what was typed since, for `.`.
    pub(super) fn keep_change(&mut self) {
        let Some(vim) = &mut self.vim else {
            return;
        };
        let (entered, typed) = (vim.entered.take(), vim.typed.clone());
        if let Some(mut change) = entered.filter(|_| vim.track.is_some()) {
            change.typed = self.clip(typed).at_rest();
            if let Some(vim) = &self.vim {
                vim.hands.kept().change = Some(change);
            }
        }
    }

    /// Take in that the text in `range` is about to be replaced by `added` bytes.
    pub(super) fn track(&mut self, range: Range<usize>, added: usize) {
        let Some(mut vim) = self.vim.take() else {
            return;
        };
        let step = vim.track.get_or_insert_with(|| Step {
            at: range.start,
            now: 0,
            was: Clip::default(),
        });
        // The step grows to cover the range. What it takes in between is as it always was.
        if range.start < step.at {
            let mut was = self.clip(range.start..step.at);
            was.push(&step.was);
            step.was = was;
            step.now += step.at - range.start;
            step.at = range.start;
        }
        if range.end > step.at + step.now {
            step.was.push(&self.clip(step.at + step.now..range.end));
            step.now = range.end - step.at;
        }
        step.now = step.now - range.len() + added;
        vim.typed = match range.start <= vim.typed.end && range.end >= vim.typed.start {
            true => {
                let end = vim.typed.end.max(range.end) - range.len() + added;
                vim.typed.start.min(range.start)..end
            }
            // Typing that went on somewhere else.
            false => range.start..range.start + added,
        };
        self.vim = Some(vim);
    }

    /// Make a step of what has changed since the last one.
    fn commit(&mut self) {
        let Some(step) = self.vim.as_mut().and_then(|vim| vim.track.take()) else {
            return;
        };
        if self.clip(step.at..step.at + step.now) == step.was {
            return;
        }
        if let Some(vim) = &mut self.vim {
            vim.undo.push(step);
            vim.redo.clear();
        }
        self.trim();
    }

    /// Undo the last change, the one that is being typed too.
    pub(super) fn undo_step(&mut self) -> bool {
        self.keep_change();
        self.commit();
        let edits = self.edits;
        self.undo(1);
        self.edits != edits
    }

    fn undo(&mut self, count: usize) {
        self.go_through(count, |vim| (&mut vim.undo, &mut vim.redo));
    }

    /// Redo as many steps as the count that was typed says, or one.
    pub(crate) fn redo(&mut self) {
        let pending = self
            .vim
            .as_mut()
            .map(|vim| std::mem::take(&mut vim.pending));
        let Some(pending) = pending else {
            return;
        };
        if pending.operator.is_none() && pending.wait.is_none() {
            let count = pending.count.unwrap_or(1);
            self.go_through(count, |vim| (&mut vim.redo, &mut vim.undo));
        }
    }

    /// Undo `count` steps of one side of the history, each of which goes to the other.
    fn go_through(
        &mut self,
        count: usize,
        sides: impl Fn(&mut Vim) -> (&mut Vec<Step>, &mut Vec<Step>),
    ) {
        for _ in 0..count {
            let Some(step) = self.vim.as_mut().and_then(|vim| sides(vim).0.pop()) else {
                break;
            };
            let range = step.at..step.at + step.now;
            let back = Step {
                at: step.at,
                now: step.was.text.len(),
                was: self.clip(range.clone()),
            };
            // Lines that come back after another begin, to the eye, past its line break.
            let below = range.is_empty() && step.was.text.starts_with('\n');
            self.put(range, &step.was);
            self.cursor = step.at + usize::from(below);
            if let Some(vim) = &mut self.vim {
                vim.track = None;
                sides(vim).1.push(back);
            }
        }
        self.settle();
        self.trim();
    }

    /// Give up the place that was held for `read` in what can be undone and redone as well,
    /// where `new` goes. In the text it was at `place`, if it was still there.
    pub(super) fn land_in_history(
        &mut self,
        read: ReadId,
        new: &Clip,
        place: Option<Range<usize>>,
    ) {
        let Some(vim) = &mut self.vim else {
            return;
        };
        if let Some(place) = &place {
            let moved = |at: usize| match at {
                at if at <= place.start => at,
                at if at < place.end => place.start + new.text.len(),
                at => at - place.len() + new.text.len(),
            };
            vim.typed = moved(vim.typed.start)..moved(vim.typed.end);
        }
        land_in(&mut vim.redo, read, new, place.clone());
        // What changed since the last step is one that is not finished.
        let is_open = vim.track.is_some();
        vim.undo.extend(vim.track.take());
        let steps = vim.undo.len();
        land_in(&mut vim.undo, read, new, place);
        if is_open && (steps == 0 || !vim.undo.is_empty()) {
            vim.track = vim.undo.pop();
        }
        self.trim();
    }

    /// Drop what the history has no room for: the steps farthest from the text as it is now,
    /// and only then what `.` and the register hold.
    fn trim(&mut self) {
        let Some(vim) = &mut self.vim else {
            return;
        };
        let shown: HashSet<*const u8> = self
            .pastes
            .iter()
            .filter_map(|paste| paste.held.as_ref().map(|held| held.bytes().as_ptr()))
            .collect();
        let mut kept = vim.hands.kept();
        loop {
            // A paste counts once, however many steps name it, and not while the field has it.
            let mut counted = shown.clone();
            let steps = vim.undo.iter().chain(&vim.redo).map(|step| &step.was);
            let change = kept.change.as_ref().map(|change| &change.typed);
            let bytes: usize = steps
                .chain(change)
                .chain([&kept.register])
                .map(|clip| {
                    let held = clip.pastes.iter().filter_map(|paste| paste.held.as_ref());
                    let held = held.filter(|held| counted.insert(held.bytes().as_ptr()));
                    clip.text.len() + held.map(|held| held.bytes().len()).sum::<usize>()
                })
                .sum();
            let full = bytes > vim.room;
            if !full && vim.undo.len() + vim.redo.len() <= STEPS {
                break;
            }
            if vim.undo.len() >= vim.redo.len() && !vim.undo.is_empty() {
                vim.undo.remove(0);
            } else if !vim.redo.is_empty() {
                vim.redo.remove(0);
            } else if kept.change.take().is_none() {
                kept.register = Clip::default();
                kept.lines = false;
                break;
            }
        }
    }
}

/// Put `new` where the place of `read` is in each of `steps`, whose last one is nearest to the
/// text. In the text it was at `place`.
///
/// Every step has its place in the text as that was right after it, so the place is followed
/// from one to the next. Those that change a part of it are of no use any more, nor is what is
/// behind them.
fn land_in(steps: &mut Vec<Step>, read: ReadId, new: &Clip, mut place: Option<Range<usize>>) {
    for nth in (0..steps.len()).rev() {
        let step = &mut steps[nth];
        let (from, to, was) = (step.at, step.at + step.now, step.was.text.len());
        let found = step.was.land(read, new);
        let found = found.map(|found| from + found.start..from + found.end);
        place = match place {
            None => found,
            Some(before) if before.end <= from => {
                step.at = from - before.len() + new.text.len();
                Some(before)
            }
            Some(after) if after.start >= to => {
                Some(after.start - step.now + was..after.end - step.now + was)
            }
            Some(within) if from <= within.start && within.end <= to => {
                step.now = step.now - within.len() + new.text.len();
                found
            }
            Some(_) => {
                steps.drain(..=nth);
                return;
            }
        };
    }
}

#[cfg(test)]
mod tests;
