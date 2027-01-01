//! What the critic gets to read: what the owner asked for, the last answer, and what
//! changed in the files.

use std::fmt::Write as _;

use servo_agent_plugin_sdk::changes::AROUND;
use servo_agent_plugin_sdk::protocol::{CommandFacts, CriticFacts};
use servo_agent_plugin_sdk::{
    AgentBrief, AssistantBlock, ChangeSet, ChangeStatus, ChangeView, ChangedFile, ContentPart,
    EventPayload, FileDiff, Hunk, LineSide, OutsideText, Result, SessionHandle,
};

/// The most bytes of the owner's messages. The newest are kept.
const MOST_WORDS: usize = 32 * 1024;

/// The most bytes of one of them, which can hold a file that they pasted.
const MOST_OF_ONE: usize = 8 * 1024;

/// The most bytes of the last answer.
const MOST_ANSWER: usize = 32 * 1024;

/// The most bytes of the lines that changed. The other files are only named: the critic can
/// read them itself.
const MOST_CHANGES: usize = 64 * 1024;

/// The most files whose lines are looked at.
const MOST_FILES: usize = 200;

/// How many events of the log are read at a time.
const PAGE: usize = 512;

/// Where text was left out.
const CUT: &str = "[…]";

#[derive(Debug, Default)]
pub(super) struct Material {
    /// The owner's messages, oldest first.
    asked: Vec<String>,
    answer: Option<String>,
    changes: Option<String>,
    /// How many files those are, and the lines that were added and removed in them.
    counts: (u64, u64, u64),
}

impl Material {
    /// What it is, for the owner's conversation, given to agent `id` on `model`.
    pub(super) fn facts(&self, model: &str, id: &str) -> CommandFacts {
        let mut facts = CriticFacts::new(model, id);
        facts.answer = self.answer.is_some();
        (facts.files, facts.added, facts.removed) = self.counts;
        CommandFacts::Critic(facts)
    }

    /// What `session` has to look at now.
    ///
    /// # Errors
    ///
    /// A log that cannot be read. Changes that cannot be compared are none, as in a folder
    /// without git.
    pub(super) async fn of(session: &dyn SessionHandle) -> Result<Self> {
        let mut material = Self::default();
        material.read_log(session).await?;
        if let Some((written, counts)) = changes(session).await {
            material.changes = Some(written);
            material.counts = counts;
        }
        Ok(material)
    }

    async fn read_log(&mut self, session: &dyn SessionHandle) -> Result<()> {
        let mut before = u64::MAX;
        let mut left = MOST_WORDS;
        'pages: loop {
            let page = session.history(before, PAGE).await?;
            for event in page.events.iter().rev() {
                before = event.seq().unwrap_or(before).min(before);
                match &event.payload {
                    EventPayload::UserMessage { content, typed, .. } => {
                        let said = typed.clone().unwrap_or_else(|| text_of(content));
                        let said = cut(said.trim(), MOST_OF_ONE);
                        if said.is_empty() {
                            continue;
                        }
                        if said.len() > left {
                            self.asked.push(CUT.to_owned());
                            break 'pages;
                        }
                        left -= said.len();
                        self.asked.push(said);
                    }
                    EventPayload::ModelResponse { blocks, .. } if self.answer.is_none() => {
                        self.answer = answer(blocks).map(|answer| cut(&answer, MOST_ANSWER));
                    }
                    _ => {}
                }
            }
            if !page.more || page.events.is_empty() {
                break;
            }
        }
        self.asked.reverse();
        Ok(())
    }

    /// What the critic is told to look at: the owner's `words`, or without any what is there.
    /// `None` when there is neither.
    pub(super) fn task(&self, words: &str) -> Option<String> {
        if !words.is_empty() {
            return Some(words.to_owned());
        }
        let what = match (&self.answer, &self.changes) {
            (Some(_), Some(_)) => "the last answer and the changes of this session",
            (Some(_), None) => "the last answer",
            (None, Some(_)) => "the changes of this session",
            (None, None) => return None,
        };
        Some(format!("Look at {what}."))
    }

    /// The rest of what the critic reads, without what `session` keeps secret.
    pub(super) fn brief(&self, session: &dyn SessionHandle) -> AgentBrief {
        let asked = match self.asked.is_empty() {
            true => String::new(),
            false => format!(
                "This is what the user asked for, in their words, oldest first:\n\n{}",
                self.asked.join("\n\n")
            ),
        };
        let beside = [("answer", &self.answer), ("changes", &self.changes)];
        let beside = beside
            .into_iter()
            .filter_map(|(from, text)| Some((from, text.as_deref()?)))
            .map(|(from, text)| OutsideText::new(from, session.redact_text(text)));
        AgentBrief::new(session.redact_text(&asked), beside.collect())
    }
}

/// The text of a reply that ended its turn, when it is one.
fn answer(blocks: &[AssistantBlock]) -> Option<String> {
    let mut said = String::new();
    for block in blocks {
        match block {
            AssistantBlock::Text(block) => said.push_str(&block.text),
            AssistantBlock::ToolCall(_) => return None,
            _ => {}
        }
    }
    let said = said.trim();
    (!said.is_empty()).then(|| said.to_owned())
}

fn text_of(content: &[ContentPart]) -> String {
    let texts = content.iter().filter_map(|part| match part {
        ContentPart::Text { text } => Some(text.as_str()),
        _ => None,
    });
    texts.collect::<Vec<_>>().join("\n")
}

/// The start of `text`, with a mark where it was cut.
fn cut(text: &str, most: usize) -> String {
    if text.len() <= most {
        return text.to_owned();
    }
    let kept = &text[..text.floor_char_boundary(most)];
    format!("{kept}\n{CUT}")
}

/// What the session changed, or what is not committed where nobody keeps what it changed.
async fn changes(session: &dyn SessionHandle) -> Option<(String, (u64, u64, u64))> {
    let views = session.change_views().await.ok()?;
    let view = [ChangeView::Session, ChangeView::Uncommitted];
    let view = view.into_iter().find(|view| views.contains(view))?;
    let set = session.changes(&view).await.ok()?;
    if set.files.is_empty() {
        return None;
    }
    let lines = set.files.iter().filter_map(|file| file.counts);
    let (added, removed) = lines.fold((0, 0), |(added, removed), counts| {
        (added + counts.added, removed + counts.removed)
    });
    let counts = (set.files.len() as u64, added, removed);
    Some((written(session, &set).await, counts))
}

/// The files of `set` as a unified diff. Those past the limits are named after it.
async fn written(session: &dyn SessionHandle, set: &ChangeSet) -> String {
    let mut diff = String::new();
    let mut named = Vec::new();
    for (at, file) in set.files.iter().enumerate() {
        let lines = match at < MOST_FILES && diff.len() < MOST_CHANGES {
            true => session.file_changes(set, at, AROUND).await.ok(),
            false => None,
        };
        let shown = lines.as_ref().and_then(|lines| patch(file, lines));
        match shown.filter(|shown| diff.len() + shown.len() <= MOST_CHANGES) {
            Some(shown) => diff.push_str(&shown),
            None => named.push(file),
        }
    }
    if !named.is_empty() {
        if !diff.is_empty() {
            diff.push('\n');
        }
        for file in named {
            let _ = writeln!(diff, "{}", stat(file));
        }
    }
    diff.truncate(diff.trim_end_matches('\n').len());
    diff
}

/// One file as a patch has it. `None` for one that has no lines to compare.
fn patch(file: &ChangedFile, lines: &FileDiff) -> Option<String> {
    let FileDiff::Hunks { hunks } = lines else {
        return None;
    };
    let was = file.renamed_from.as_ref().unwrap_or(&file.path);
    let (before, after) = match file.status {
        ChangeStatus::Added => ("/dev/null".to_owned(), format!("b/{}", file.path)),
        ChangeStatus::Deleted => (format!("a/{was}"), "/dev/null".to_owned()),
        _ => (format!("a/{was}"), format!("b/{}", file.path)),
    };
    let mut patch = format!("--- {before}\n+++ {after}\n");
    for hunk in hunks {
        write_hunk(&mut patch, hunk);
    }
    Some(patch)
}

fn write_hunk(patch: &mut String, hunk: &Hunk) {
    let on = |side: LineSide| {
        let lines = hunk.lines.iter();
        lines
            .filter(|line| line.side == side || line.side == LineSide::Both)
            .count()
    };
    let (before, after) = (on(LineSide::Before), on(LineSide::After));
    let _ = write!(
        patch,
        "@@ -{},{before} +{},{after} @@",
        hunk.before, hunk.after
    );
    let under = if hunk.under.is_empty() { "" } else { " " };
    let _ = writeln!(patch, "{under}{}", hunk.under);
    for line in &hunk.lines {
        let mark = match line.side {
            LineSide::Before => '-',
            LineSide::After => '+',
            _ => ' ',
        };
        let _ = writeln!(patch, "{mark}{}", line.text);
    }
}

/// A file by its name and how much of it changed.
fn stat(file: &ChangedFile) -> String {
    let counts = match file.counts {
        Some(counts) => format!(" | +{} -{}", counts.added, counts.removed),
        None => String::new(),
    };
    format!("{}{counts}", file.path)
}
