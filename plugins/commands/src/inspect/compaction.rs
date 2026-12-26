//! A compaction, and the steps a summary took the place of.

use servo_agent_sdk::{
    BrowserCell, BrowserRow, COMPACTION_PURPOSE, ContextOp, EventPayload, InspectedStep, Message,
    MsgId, PagePart, Role, StepKind,
};

use super::book::{Book, Log};
use super::figures::{count, share, time, tokens};
use super::sheets::{link, toned};

/// What the model reads before a summary.
const SENT_AS: &str = "[summary of earlier context]\n";

/// What came of a compaction.
pub(super) enum Came<'a> {
    /// The summaries it put in place.
    Done(Vec<&'a str>),
    /// Why it changed nothing, and what to do about it.
    Failed(&'a str, Option<&'a str>),
    /// It was stopped, or the log is from before it said why.
    Unsaid,
}

impl<'a> Came<'a> {
    pub(super) fn of(step: &'a InspectedStep) -> Self {
        let summaries: Vec<&str> = summaries(step).map(|(_, text)| text).collect();
        if !summaries.is_empty() {
            return Self::Done(summaries);
        }
        let why = step.events.iter().find_map(|event| match &event.payload {
            EventPayload::Warning { message, hint, .. } => {
                // That it changed nothing is said above it.
                let (_, why) = message.split_once("changed nothing: ").unwrap_or_default();
                let why = if why.is_empty() { message } else { why };
                Some(Self::Failed(why, hint.as_deref()))
            }
            _ => None,
        });
        why.unwrap_or(Self::Unsaid)
    }
}

/// The messages each summary of `step` stands for, and what it says.
fn summaries(step: &InspectedStep) -> impl Iterator<Item = (&[MsgId], &str)> {
    step.events.iter().filter_map(|event| match &event.payload {
        EventPayload::ContextEdit { edit } if edit.op == ContextOp::Summarize => {
            Some((edit.msg_ids.as_slice(), edit.text.as_deref()?))
        }
        _ => None,
    })
}

/// `1 step` or `8 steps`.
fn steps(count: usize) -> String {
    super::figures::many(count as u64, "step")
}

impl Book {
    /// The rows whose place the compaction at `row` took.
    fn taken(&self, row: usize) -> Vec<usize> {
        let (log, at) = self.places[row];
        let log = &self.logs[log];
        log.steps
            .iter()
            .enumerate()
            .filter(|(_, step)| step.replaced_by == Some(at))
            .map(|(step, _)| log.from + step)
            .collect()
    }

    /// How many of `rows` are steps that no summary stood for before.
    fn own(&self, rows: &[usize]) -> usize {
        let own = |row: &&usize| {
            self.step(**row)
                .is_some_and(|(_, step)| step.kind != StepKind::Compaction)
        };
        rows.iter().filter(own).count()
    }

    /// What the list says of the compaction at `row`.
    pub(super) fn compacted(&self, row: usize, step: &InspectedStep) -> String {
        match Came::of(step) {
            Came::Done(_) => match self.own(&self.taken(row)) {
                0 => "Compacted earlier summaries".to_owned(),
                count => format!("Compacted {}", steps(count)),
            },
            _ => "Compaction".to_owned(),
        }
    }

    pub(super) fn compaction_row(
        &self,
        row: usize,
        step: &InspectedStep,
        views: Vec<usize>,
        status: &mut BrowserCell,
    ) -> BrowserRow {
        let mark = match Came::of(step) {
            Came::Done(said) => {
                let after = said.iter().map(|text| text.len()).sum::<usize>() as u64;
                let size = format!(
                    "~{} → {}",
                    count(step.replaced_bytes as u64 / 4),
                    tokens(after as usize)
                );
                *status = BrowserCell::new(size, Role::Faint);
                BrowserCell::new("▰", Role::Steer)
            }
            Came::Failed(..) => {
                *status = BrowserCell::new("Failed", Role::Alert);
                BrowserCell::new("▲", Role::Warn)
            }
            Came::Unsaid => {
                *status = BrowserCell::new("Nothing changed", Role::Faint);
                BrowserCell::new("▰", Role::Faint)
            }
        };
        BrowserRow::new(self.compacted(row, step), mark, views)
    }

    pub(super) fn compaction_details(&self, row: usize, step: &InspectedStep) -> Vec<PagePart> {
        let said = match Came::of(step) {
            Came::Done(said) => said,
            Came::Failed(why, hint) => {
                let mut parts = vec![
                    PagePart::note(UNCHANGED),
                    toned("Why", Role::Warn),
                    PagePart::text(why),
                ];
                parts.extend(hint.map(|hint| PagePart::note(format!("Fix: {hint}"))));
                return parts;
            }
            Came::Unsaid => {
                return vec![
                    PagePart::note(UNCHANGED),
                    PagePart::note("It was stopped, or the log does not say why"),
                ];
            }
        };
        let taken = self.taken(row);
        let mut parts = Vec::new();
        let whole = match self.own(&taken) {
            0 => "the earlier summaries".to_owned(),
            1 => "the step".to_owned(),
            count => format!("the {count} steps"),
        };
        for (at, text) in said.iter().enumerate() {
            parts.push(match said.len() {
                1 => PagePart::note(format!("The model now gets this instead of {whole}:")),
                all => PagePart::heading(format!("Summary {} of {all}", at + 1)),
            });
            parts.push(PagePart::text(*text));
        }
        parts.push(PagePart::heading_with(
            "What it replaced",
            "no longer sent, but still here",
            Role::Prose,
        ));
        for row in taken {
            let mark = self.mark(row);
            parts.push(link(format!("{mark} {}", self.label(row)), row));
        }
        let (before, after) = (
            step.replaced_bytes,
            said.iter().map(|text| text.len()).sum(),
        );
        let whole = before.max(after) as u64;
        parts.push(PagePart::heading("Size"));
        for (name, bytes, tone) in [
            ("Before", before, Role::Faint),
            ("After", after, Role::Accent),
        ] {
            parts.push(PagePart::Bar {
                name: name.to_owned(),
                fill: vec![(0, share(bytes as u64, whole))],
                value: tokens(bytes).trim_end_matches(" tokens").to_owned(),
                tone,
            });
        }
        parts
    }

    /// What stands over the details of a step the model is not sent any more.
    pub(super) fn gone(&self, log: &Log, step: &InspectedStep) -> Option<Vec<PagePart>> {
        let by = step.replaced_by?;
        let clock = &log.steps.get(by)?.clock;
        Some(vec![
            PagePart::note("No longer sent to the model."),
            link(
                format!("A summary took its place at {clock} ›"),
                log.from + by,
            ),
        ])
    }

    /// Who `message` of a request is from, when it is a summary.
    pub(super) fn summary_of(&self, log: &Log, message: &Message) -> Option<String> {
        let Message::User { .. } = message else {
            return None;
        };
        let text = message.text();
        let said = text.strip_prefix(SENT_AS)?;
        let (ids, _) = log
            .steps
            .iter()
            .filter(|step| step.kind == StepKind::Compaction)
            .flat_map(summaries)
            .find(|(_, text)| *text == said)?;
        let count = log
            .steps
            .iter()
            .filter(|step| step.messages().any(|id| ids.contains(id)))
            .count();
        Some(format!("Summary in place of {}", steps(count)))
    }

    fn mark(&self, row: usize) -> String {
        self.row(row).mark.text
    }
}

const UNCHANGED: &str = "Nothing changed. The model still gets every message.";

/// The model and how long it took, once for however many summaries were asked for.
pub(super) fn asked(step: &InspectedStep, took: u64) -> Option<PagePart> {
    let mut models = step.events.iter().filter_map(|event| match &event.payload {
        EventPayload::ModelSideRequest { purpose, model, .. } if purpose == COMPACTION_PURPOSE => {
            Some(model)
        }
        _ => None,
    });
    let model = models.next()?;
    let took = time(took);
    let said = match models.count() {
        0 => format!("{model}, answered in {took}"),
        more => format!("{model}, {} requests in {took}", more + 1),
    };
    Some(PagePart::field("Model", said))
}
