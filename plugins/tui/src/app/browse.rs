//! The cursor in the transcript: moving it, and opening, copying and finding what it is on.
//!
//! The view holds still while the cursor is there, even at the newest row: what arrives is
//! counted under it. A move that needs rows the view froze without drops them first
//! ([`Conversation::refresh_frozen`]), and the next draw settles which item the cursor is
//! on, since only it knows what the window shows.

use super::*;
use crate::view::{Hit, Mark};
use crate::words::Words;

/// Which end of an item a draw brings into the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reveal {
    /// All of it, or its first rows when it is taller than the window.
    Start,
    /// All of it, or its last rows.
    End,
}

/// The item the cursor is on, as the last draw had it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stood {
    pub(crate) item: Spot,
    /// How many of its rows are above the window, and how many below.
    pub(crate) above: usize,
    pub(crate) below: usize,
}

/// The keyboard is in the transcript.
pub(crate) struct Browse {
    /// Where the person was reading, or none when the view followed the newest row.
    back: Option<Mark>,
    stood: Option<Stood>,
    pub(crate) find: Option<Find>,
}

/// A search in the transcript.
#[derive(Default)]
pub(crate) struct Find {
    pub(crate) text: Input,
    /// Whether the words are still being written.
    pub(crate) typing: bool,
    pub(crate) words: Words,
    /// The blocks that have them, oldest first.
    hits: Vec<usize>,
    /// The one of them that the cursor is on.
    at: Option<usize>,
    /// Whether the view has to go there.
    go: bool,
    /// What was opened to show it.
    opened: Vec<Spot>,
}

impl Find {
    /// Which match the cursor is on, counted from the oldest, and how many there are.
    pub(crate) fn count(&self) -> Option<(usize, usize)> {
        let at = self.hits.binary_search(&self.at?).ok()?;
        Some((at + 1, self.hits.len()))
    }
}

/// The texts of `block` that a search looks through: first the ones it always shows.
fn texts(block: &Block) -> (Vec<&str>, Vec<&str>) {
    match block {
        Block::User { text, .. } | Block::Output(text) | Block::Note { text, .. } => {
            (vec![text], vec![])
        }
        Block::Reply {
            text, reasoning, ..
        } => (vec![text], vec![reasoning]),
        Block::Tool(tool) => (vec![&tool.description], vec![&tool.command, &tool.output]),
        Block::Skill { name } => (vec![name], vec![]),
        Block::Report { title, words, .. } => (vec![title], vec![words]),
        Block::Answer { name, answer } => (vec![name, answer], vec![]),
        Block::Pictures(shown) => {
            let said = shown
                .iter()
                .flat_map(|it| [Some(&it.name), it.caption.as_ref()]);
            (said.flatten().map(String::as_str).collect(), vec![])
        }
        Block::Models(note) => (vec![&note.said], vec![]),
        // Its line is put together, so the search asks for that itself.
        Block::Workflow(_) => (vec![], vec![]),
        Block::Warning { message, hint } => (vec![message, hint], vec![]),
        Block::Failure { problem, hint } => (vec![problem, hint], vec![]),
        Block::Turn(_) => (vec![], vec![]),
    }
}

/// Whether `block` has `words` in what it always shows, or also in what it folds away when
/// `folded` is set.
fn has_words(block: &Block, words: &Words, folded: bool) -> bool {
    if let Block::Workflow(news) = block {
        return words.are_in(&line_of(news));
    }
    let (shown, hidden) = texts(block);
    let hidden = hidden.iter().filter(|_| folded);
    shown.iter().chain(hidden).any(|text| words.are_in(text))
}

/// The line about a workflow, as the view shows it without its color.
fn line_of(news: &WorkflowNews) -> String {
    news.line().into_iter().map(|(_, text)| text).collect()
}

/// What `c` copies of `block`, and what that is called.
fn copied(block: &Block) -> Option<(String, &'static str)> {
    let line;
    let (text, what) = match block {
        Block::Workflow(news) => {
            line = line_of(news);
            (&line, "the text")
        }
        Block::User { text, .. } => (text, "the message"),
        Block::Reply { text, .. } if !text.trim().is_empty() => (text, "the reply"),
        Block::Reply { reasoning, .. } => (reasoning, "the thought"),
        Block::Tool(tool) => {
            // The preview is only its end, and the file may be gone.
            let whole = (!tool.output_whole)
                .then_some(tool.output_path.as_deref())
                .flatten()
                .and_then(|path| read_tail(path, EXPAND));
            let output = whole.map_or_else(|| tool.output.clone(), |(text, _)| text);
            return Some(match output.trim().is_empty() {
                true => (tool.command.clone(), "the command"),
                false => (output, "the output"),
            });
        }
        Block::Report { words, .. } => (words, "the answer"),
        Block::Answer { answer, .. } => (answer, "the answer"),
        Block::Output(text) | Block::Note { text, .. } => (text, "the text"),
        Block::Models(note) => (&note.said, "the text"),
        Block::Warning { message, .. } => (message, "the warning"),
        Block::Failure { problem, .. } => (problem, "the error"),
        Block::Skill { .. } | Block::Turn(_) | Block::Pictures(_) => return None,
    };
    (!text.trim().is_empty()).then(|| (text.clone(), what))
}

impl App {
    /// Whether the keyboard is in the transcript, and not in something over it.
    pub(crate) fn browses(&self) -> bool {
        self.browse.is_some()
            && self.agents.is_none()
            && self.sessions.is_none()
            && self.aside.is_none()
    }

    /// The items that the transcript shows as it stands, oldest first.
    fn items(&self) -> Vec<Spot> {
        let (blocks, busy) = (self.blocks.all(), self.status.busy());
        let drawn = |at: usize, open: bool| {
            let open = open && self.open.has(Spot::Block(at));
            !matches!(blocks.get(at), Some(Block::Turn(_))) && crate::view::draws(blocks, at, open)
        };
        let mut items = Vec::new();
        for unit in units(blocks, self.transcript) {
            match unit {
                Unit::Block(at) => items.extend(drawn(at, true).then_some(Spot::Block(at))),
                Unit::Group { start, end } => {
                    let group = Spot::Group(start);
                    let normal = group_normal_start(blocks, busy, self.turn_start, unit);
                    let told = group_summary_stats(blocks, busy, self.turn_start, unit).is_some();
                    items.extend((normal > start && told).then_some(group));
                    let open = self.open.has(group);
                    let first = if open { start } else { normal };
                    let members = (first..end).filter(|&at| drawn(at, open));
                    items.extend(members.map(Spot::Block));
                }
            }
        }
        items
    }

    /// The line that `item` is folded into when that is open or closed over it.
    fn group_of(&self, item: Spot) -> Option<Spot> {
        let Spot::Block(at) = item else {
            return None;
        };
        let folds = self.transcript != TranscriptVerbosity::Full
            && self.blocks.get(at).is_some_and(groupable);
        folds.then(|| Spot::Group(group_start_at(self.blocks.all(), self.transcript, at)))
    }

    /// Whether there is something in `item` to open or close.
    pub(crate) fn opens(&self, item: Spot) -> bool {
        match item {
            Spot::Block(at) => self.blocks.get(at).is_some_and(expandable),
            Spot::Group(start) => {
                let blocks = self.blocks.all();
                let end = blocks
                    .numbers(start..blocks.end())
                    .find(|&at| !blocks.get(at).is_some_and(groupable))
                    .unwrap_or(blocks.end());
                unit_expandable(
                    blocks,
                    self.status.busy(),
                    self.turn_start,
                    self.transcript,
                    &self.open,
                    Unit::Group { start, end },
                )
            }
        }
    }

    pub(crate) fn is_open(&self, item: Spot) -> bool {
        let block = match item {
            Spot::Block(at) => self.blocks.get(at),
            Spot::Group(_) => None,
        };
        match block {
            Some(Block::Tool(tool)) => tool.expanded,
            Some(Block::Report { expanded, .. }) => *expanded,
            _ => self.open.has(item),
        }
    }

    /// Open or close `item`, and keep where it begins in the window.
    ///
    /// A command that opens reads the end of its capture, which is the part a failure is in.
    pub(crate) fn sets_open(&mut self, item: Spot, open: bool) {
        if !self.opens(item) || self.is_open(item) == open {
            return;
        }
        self.touch(item.block());
        let block = match item {
            Spot::Block(at) => self.blocks.get_mut(at),
            Spot::Group(_) => None,
        };
        match block {
            Some(Block::Tool(tool)) => {
                tool.expanded = open;
                if open
                    && !tool.output_whole
                    && let Some(path) = &tool.output_path
                    && let Some((more, read_whole)) = read_tail(path, EXPAND)
                {
                    tool.output = more;
                    tool.output_whole = read_whole;
                }
            }
            Some(Block::Report { expanded, .. }) => *expanded = open,
            _ => Arc::make_mut(&mut self.open).set(item, open),
        }
        self.reveals(item, Reveal::Start);
    }

    /// Bring `item` into the window with the next draw, moving the view no further than that.
    fn reveals(&mut self, item: Spot, reveal: Reveal) {
        self.gives_up_aim();
        self.refresh_frozen();
        self.follow = false;
        self.past_end = false;
        self.reveal = Some((item, reveal));
    }

    /// Give the keyboard to the transcript, on the newest item in view.
    pub(crate) fn begins_browsing(&mut self) {
        let Some(item) = self.newest.or_else(|| self.items().pop()) else {
            return;
        };
        self.browse = Some(Browse {
            back: (!self.follow).then(|| self.rendered.borrow().mark()),
            stood: None,
            find: None,
        });
        self.scrolls(false);
        self.cursor = Some(item);
        self.follow = false;
        self.past_end = false;
    }

    /// Give the keyboard back to the prompt, and the view to where it was.
    pub(crate) fn ends_browsing(&mut self) {
        let Some(browse) = self.browse.take() else {
            return;
        };
        self.cursor = None;
        self.reveal = None;
        match browse.back {
            None => self.resume(),
            Some(mark) => {
                self.scrolls(false);
                self.refresh_frozen();
                self.follow = false;
                self.scroll = self.rendered.borrow_mut().goes_back(mark);
            }
        }
    }

    /// Put the cursor on `item`.
    fn goes_on(&mut self, item: Spot, reveal: Reveal) {
        self.cursor = Some(item);
        self.reveals(item, reveal);
    }

    /// Where the last draw left the cursor, and that the view went where it was to go.
    pub(super) fn stands_on(&mut self, stood: Option<Stood>) {
        self.reveal = None;
        let Some(browse) = &mut self.browse else {
            return;
        };
        browse.stood = stood;
        if let Some(find) = &mut browse.find {
            find.go = false;
        }
        if let Some(stood) = stood {
            self.cursor = Some(stood.item);
        }
    }

    /// Go to the item before or after this one, or first to the rows of this one that are out
    /// of the window.
    fn step_item(&mut self, down: bool) {
        let Some(at) = self.cursor else {
            return;
        };
        let stood = self.browse.as_ref().and_then(|browse| browse.stood);
        let hidden = stood
            .filter(|stood| stood.item == at)
            .map_or(0, |stood| if down { stood.below } else { stood.above });
        if hidden > 0 {
            self.scroll_by(!down, hidden.min(self.half()));
            return;
        }
        let items = self.items();
        // One that was folded away since is where its line is.
        let now = items.iter().position(|item| *item == at).or_else(|| {
            let group = self.group_of(at)?;
            items.iter().position(|item| *item == group)
        });
        let next = match (now, down) {
            (Some(now), true) => items.get(now + 1),
            (Some(now), false) => now.checked_sub(1).and_then(|before| items.get(before)),
            (None, true) => items.iter().find(|item| item.block() >= at.block()),
            (None, false) => items.iter().rfind(|item| item.block() <= at.block()),
        };
        match (next, down) {
            (Some(&next), true) => self.goes_on(next, Reveal::Start),
            (Some(&next), false) => self.goes_on(next, Reveal::End),
            // The rows above the first one, and what arrived under the last.
            (None, _) => {
                self.scroll_by(!down, self.half());
            }
        }
    }

    /// Go to the person's message before or after this item.
    fn step_message(&mut self, down: bool) {
        let Some(at) = self.cursor.map(Spot::block) else {
            return;
        };
        let is_message = |at: &usize| matches!(self.blocks.get(*at), Some(Block::User { .. }));
        let next = match down {
            true => (at + 1..self.blocks.end()).find(is_message),
            false => (self.blocks.start()..at).rev().find(is_message),
        };
        match next {
            Some(next) => self.goes_on(Spot::Block(next), Reveal::Start),
            None => self.goes_to_end(!down),
        }
    }

    /// Go to the first or the newest item.
    fn goes_to_end(&mut self, first: bool) {
        let items = self.items();
        let to = if first { items.first() } else { items.last() };
        if let Some(&to) = to {
            self.goes_on(to, if first { Reveal::Start } else { Reveal::End });
        }
    }

    /// Open `item`, or go to the first thing in it when it is open.
    fn steps_into(&mut self, item: Spot) {
        if !self.is_open(item) {
            return self.sets_open(item, true);
        }
        let items = self.items();
        let inside = items
            .iter()
            .skip_while(|other| **other != item)
            .nth(1)
            .filter(|_| matches!(item, Spot::Group(_)));
        if let Some(&inside) = inside {
            self.goes_on(inside, Reveal::Start);
        }
    }

    /// Close `item`, or go to the line it is folded into.
    fn steps_out(&mut self, item: Spot) {
        if self.is_open(item) {
            self.sets_open(item, false);
        } else if let Some(group) = self.group_of(item).filter(|group| self.open.has(*group)) {
            self.goes_on(group, Reveal::Start);
        }
    }

    /// A key while the keyboard is in the transcript.
    pub(super) fn browse_key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Action {
        let Some(browse) = &mut self.browse else {
            return Action::None;
        };
        if browse.find.as_ref().is_some_and(|find| find.typing) {
            self.find_key(keymap, key);
            return Action::None;
        }
        let Some(action) = keymap.browse(key) else {
            return match keymap.focus(key) {
                Some(KeyAction::Interrupt) if self.status.busy() => {
                    self.perform(KeyAction::Interrupt)
                }
                Some(KeyAction::Interrupt) => {
                    self.ends_browsing();
                    Action::None
                }
                Some(KeyAction::Follow) => {
                    self.goes_to_end(false);
                    Action::None
                }
                Some(action) if keymap.scroll(key, Context::Browse).is_some() => {
                    self.perform(action)
                }
                _ => Action::None,
            };
        };
        self.tips.pressed(action);
        match (action, self.cursor) {
            (KeyAction::BrowsePrevious, _) => self.step_item(false),
            (KeyAction::BrowseNext, _) => self.step_item(true),
            (KeyAction::BrowsePreviousMessage, _) => self.step_message(false),
            (KeyAction::BrowseNextMessage, _) => self.step_message(true),
            (KeyAction::BrowseToggle, Some(item)) => {
                let open = self.is_open(item);
                self.sets_open(item, !open);
            }
            (KeyAction::BrowseOpen, Some(item)) => self.steps_into(item),
            (KeyAction::BrowseClose, Some(item)) => self.steps_out(item),
            (KeyAction::BrowseCopy, Some(Spot::Block(at))) => {
                if let Some((text, what)) = self.blocks.get(at).and_then(copied) {
                    self.flashes(crate::flash::Lit::Item(Spot::Block(at)));
                    return Action::Copy(Copying { text, what });
                }
            }
            (KeyAction::BrowseFind, _) => {
                self.ends_find();
                if let Some(browse) = &mut self.browse {
                    browse.find = Some(Find {
                        typing: true,
                        ..Find::default()
                    });
                }
            }
            (KeyAction::BrowseNextMatch, _) => self.step_match(true),
            (KeyAction::BrowsePreviousMatch, _) => self.step_match(false),
            (KeyAction::BrowseBack, _) if self.finds() => self.ends_find(),
            (KeyAction::BrowseBack, _) => self.ends_browsing(),
            _ => {}
        }
        Action::None
    }

    /// What `c` copies here, if anything.
    pub(crate) fn copies(&self, item: Spot) -> bool {
        match item {
            Spot::Block(at) => self
                .blocks
                .get(at)
                .is_some_and(|block| !matches!(block, Block::Skill { .. } | Block::Turn(_))),
            Spot::Group(_) => false,
        }
    }

    /// Take a click on what the last draw showed at `hit`. Says whether anything changed.
    pub(super) fn click_transcript(&mut self, hit: Hit) -> bool {
        match hit {
            Hit::Item(item) | Hit::Words(item) => {
                let on = self.browse.is_some() && self.cursor != Some(item);
                if on {
                    self.goes_on(item, Reveal::Start);
                }
                let opens = matches!(hit, Hit::Item(_)) && self.opens(item);
                if opens {
                    let open = self.is_open(item);
                    self.sets_open(item, !open);
                }
                on || opens
            }
            Hit::Message(at) => {
                if self.browse.is_some() {
                    self.cursor = Some(Spot::Block(at));
                }
                self.reveals(Spot::Block(at), Reveal::Start);
                true
            }
            // It is copied before a click comes here.
            Hit::Code { .. } => false,
            Hit::Newest if self.browse.is_some() => {
                self.goes_to_end(false);
                true
            }
            Hit::Newest => {
                self.resume();
                true
            }
        }
    }

    // Finding.

    fn find(&mut self) -> Option<&mut Find> {
        self.browse.as_mut()?.find.as_mut()
    }

    fn finds(&self) -> bool {
        self.browse
            .as_ref()
            .is_some_and(|browse| browse.find.is_some())
    }

    /// Whether what is looked for may be in a page that is not loaded yet.
    pub(crate) fn finds_older(&self) -> bool {
        let find = self.browse.as_ref().and_then(|browse| browse.find.as_ref());
        self.older.is_some() && find.is_some_and(|find| !find.words.is_empty())
    }

    /// The match that the view goes to, or is at.
    pub(super) fn found(&self) -> Option<Aimed<'_>> {
        let find = self.browse.as_ref()?.find.as_ref()?;
        Some(Aimed {
            block: find.at?,
            words: &find.words,
            go: find.go,
        })
    }

    /// A key while the words are being written. They are looked for with each letter.
    fn find_key(&mut self, keymap: &Keymap, key: &KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let Some(find) = self.find() else {
            return;
        };
        let before = find.text.text().to_owned();
        match key.code {
            KeyCode::Enter if find.at.is_some() => {
                find.typing = false;
                return;
            }
            KeyCode::Enter | KeyCode::Esc => return self.ends_find(),
            _ if keymap.focus(key) == Some(KeyAction::Interrupt) => return self.ends_find(),
            KeyCode::Char('u') if ctrl => find.text.clear(),
            KeyCode::Char(_) if alt && keymap.focus(key).is_none() => return,
            _ => find.text.edit_line(keymap, key),
        }
        self.looks_for(&before);
    }

    /// Put pasted text in the search. Says whether one is being written.
    pub(super) fn find_paste(&mut self, pasted: &str) -> bool {
        let Some(find) = self.find().filter(|find| find.typing) else {
            return false;
        };
        let line: String = pasted
            .chars()
            .map(|ch| if ch.is_control() { ' ' } else { ch })
            .collect();
        let before = find.text.text().to_owned();
        find.text.insert(&line);
        self.looks_for(&before);
        true
    }

    /// Look for what the search says now, which said `before` until this key.
    fn looks_for(&mut self, before: &str) {
        let Some(find) = self.find().filter(|find| find.text.text() != before) else {
            return;
        };
        let words = Words::phrase(find.text.text());
        // What had fewer letters in it is all that can have more.
        let within = (!find.words.is_empty() && find.text.text().starts_with(before))
            .then(|| std::mem::take(&mut find.hits));
        let same = find.words == words;
        find.words = words;
        self.reads(within);
        if !same {
            let newest = self.find().and_then(|find| find.hits.last().copied());
            self.goes_to_match(newest);
        }
    }

    /// Look through the blocks `within`, or through all of them.
    fn reads(&mut self, within: Option<Vec<usize>>) {
        let Some(find) = self.browse.as_ref().and_then(|browse| browse.find.as_ref()) else {
            return;
        };
        let words = &find.words;
        let has = |at: &usize| {
            let block = self.blocks.get(*at);
            block.is_some_and(|block| has_words(block, words, true))
        };
        let hits: Vec<usize> = match within {
            _ if words.is_empty() => Vec::new(),
            Some(within) => within.into_iter().filter(has).collect(),
            None => (self.blocks.start()..self.blocks.end())
                .filter(has)
                .collect(),
        };
        if let Some(find) = self.find() {
            find.hits = hits;
        }
    }

    /// Go to the match at the block `to`, and close what was opened to show the last one.
    fn goes_to_match(&mut self, to: Option<usize>) {
        let Some(find) = self.find() else {
            return;
        };
        find.at = to;
        let words = find.words.clone();
        let before = std::mem::take(&mut find.opened);
        let mut wanted = Vec::new();
        if let Some(at) = to {
            let item = Spot::Block(at);
            wanted.extend(
                self.group_of(item)
                    .filter(|group| before.contains(group) || !self.items().contains(&item)),
            );
            let block = self.blocks.get(at);
            let shown = block.is_some_and(|block| has_words(block, &words, false));
            wanted.extend((!shown).then_some(item));
        }
        for item in before.iter().filter(|item| !wanted.contains(item)) {
            self.sets_open(*item, false);
        }
        let mut opened = Vec::new();
        for item in wanted {
            // What was open before the search stays the person's.
            if before.contains(&item) || !self.is_open(item) {
                opened.push(item);
            }
            self.sets_open(item, true);
        }
        if let Some(at) = to {
            self.goes_on(Spot::Block(at), Reveal::Start);
        }
        if let Some(find) = self.find() {
            find.opened = opened;
            find.go = to.is_some();
        }
    }

    /// Go to the match after or before this one, round the ends.
    fn step_match(&mut self, down: bool) {
        // What was said since the words were written counts too.
        self.reads(None);
        let Some(find) = self.find().filter(|find| !find.hits.is_empty()) else {
            return;
        };
        let (hits, at) = (&find.hits, find.at.unwrap_or(usize::MAX));
        let next = match down {
            true => hits.iter().find(|hit| **hit > at).or(hits.first()),
            false => hits.iter().rfind(|hit| **hit < at).or(hits.last()),
        };
        let next = next.copied();
        self.goes_to_match(next);
        self.flashes(crate::flash::Lit::Match);
    }

    /// End the search. What it opened to show the match that the cursor is on stays open.
    fn ends_find(&mut self) {
        if let Some(browse) = &mut self.browse {
            browse.find = None;
        }
    }

    /// Look through a page that came, for a search that is on.
    pub(super) fn finds_more(&mut self) {
        if !self.finds() {
            return;
        }
        self.reads(None);
        if let Some(find) = self.find()
            && find.at.is_none()
            && let Some(newest) = find.hits.last().copied()
        {
            self.goes_to_match(Some(newest));
        }
    }
}

#[cfg(test)]
mod tests;
