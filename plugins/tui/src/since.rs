//! Where the person was when they went to another window, and what came after that.

use crate::app::{App, Block, BlocksRef, Opened, Spot, Unit};
use crate::view::draws;

/// The first block of what came while the person was in another window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Since {
    pub(crate) block: usize,
    /// When they left, on their own clock.
    pub(crate) hour: i8,
    pub(crate) minute: i8,
}

impl Since {
    pub(crate) fn label(self) -> String {
        format!("New since {:02}:{:02}", self.hour, self.minute)
    }

    /// The same at the first unit of `layout` that came and has rows to stand over. The line
    /// that ends a turn alone is no news, and with nothing above there is nothing to part from.
    pub(crate) fn standing(
        self,
        blocks: BlocksRef<'_>,
        layout: &[Unit],
        open: &Opened,
    ) -> Option<Self> {
        let first = layout.partition_point(|unit| unit.start() < self.block);
        if first == 0 {
            return None;
        }
        let unit = layout[first..].iter().find(|unit| match unit {
            Unit::Group { .. } => true,
            Unit::Block(at) => {
                !matches!(blocks.get(*at), Some(Block::Turn(_)))
                    && draws(blocks, *at, open.has(Spot::Block(*at)))
            }
        })?;
        Some(Self {
            block: unit.start(),
            ..self
        })
    }
}

impl App {
    /// The person went to another window.
    pub(crate) fn looks_away(&mut self) {
        self.passing.looks(false);
        self.pointer = None;
        let now = jiff::ZonedDateTime::now();
        self.since = Some(Since {
            block: self.blocks.end(),
            hour: now.hour(),
            minute: now.minute(),
        });
    }

    /// The person is back.
    pub(crate) fn looks_back(&mut self) {
        self.passing.looks(true);
        let end = self.blocks.end();
        self.since.take_if(|since| since.block >= end);
    }
}

#[cfg(test)]
mod tests {
    use servo_agent_plugin_sdk::{StreamItem, TranscriptVerbosity, TurnReason};

    use super::*;
    use crate::app::log::{Log, frame, opened};

    /// A person who left after one turn, and what came until they looked again.
    fn left(came: impl FnOnce(&mut Log)) -> App {
        let mut log = Log::default();
        log.turn("a question")
            .reply(None, "An answer.", &[])
            .turn_ends("a question", TurnReason::Completed);
        let seen = log.next();
        let mut app = opened(log.from(1), TranscriptVerbosity::Condensed);
        frame(&mut app, 60, 24);
        app.looks_away();
        if let Some(since) = &mut app.since {
            (since.hour, since.minute) = (9, 5);
        }
        came(&mut log);
        for event in log.from(seen).events {
            app.apply(StreamItem::Event {
                event: Box::new(event),
                queued_at_unix_us: None,
            });
        }
        app
    }

    fn labels(app: &mut App) -> Vec<(usize, String)> {
        let rows = frame(app, 60, 24).into_iter().enumerate();
        rows.filter(|(_, row)| row.contains("New since")).collect()
    }

    #[test]
    fn a_label_stands_over_the_first_of_what_came() {
        let mut app = left(|log| {
            log.turn("another").reply(None, "More.", &[]);
        });
        app.looks_back();
        let labels = labels(&mut app);
        let [(at, label)] = &labels[..] else {
            panic!("one label: {labels:?}");
        };
        assert!(label.contains("─ New since 09:05 ─"), "{label}");
        let (left, right) = label.trim().split_once(" New since 09:05 ").unwrap();
        assert!(left.chars().count().abs_diff(right.chars().count()) <= 1);
        let rows = frame(&mut app, 60, 24);
        assert_eq!(rows[at - 1].trim(), "");
        assert_eq!(rows[at + 1].trim(), "");
        assert!(rows[at + 2].contains("another"), "{rows:#?}");
    }

    #[test]
    fn nothing_is_new_when_nothing_came_or_only_the_turn_ended() {
        let mut app = left(|_| {});
        app.looks_back();
        assert_eq!(app.since, None);
        assert!(labels(&mut app).is_empty());

        let mut app = left(|log| {
            log.turn_ends("a question", TurnReason::Completed);
        });
        app.looks_back();
        assert!(labels(&mut app).is_empty());
    }

    #[test]
    fn the_label_goes_when_the_person_sends_something() {
        let mut app = left(|log| {
            log.turn("another").reply(None, "More.", &[]);
        });
        app.looks_back();
        assert_eq!(labels(&mut app).len(), 1);
        app.recall("go on");
        assert!(labels(&mut app).is_empty());
    }

    /// The rows an item has, for clicks and the cursor, move down with it.
    #[test]
    fn what_stands_under_the_label_is_still_found() {
        let mut app = left(|log| {
            log.reply(None, "More words.", &[]);
        });
        let rows = frame(&mut app, 60, 24);
        let row = rows.iter().position(|row| row.contains("More words."));
        let label = rows.iter().position(|row| row.contains("New since"));
        let (row, label) = (row.unwrap(), label.unwrap());
        let item = |app: &App, row: usize| app.hits.at(2, row as u16);
        assert!(item(&app, row).is_some());
        assert_eq!(item(&app, label), None);
    }
}
