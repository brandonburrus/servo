//! Asks the owner whether a widget may be on, with everything that it may do.

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::{QuestionLine, QuestionPage, QuestionSection};
use servo_agent_plugin_sdk::{
    QuestionReply, QuestionRequest, Result, SessionOps, WidgetColor, WidgetPiece, WidgetPlace,
    WidgetRow,
};

use crate::diff::changes;
use crate::folder::Folder;
use crate::manifest::{FILE, Manifest, Reads};

const ON: &str = "Turn it on";
const ON_WITHOUT: &str = "Turn it on without your messages";
const LOOK: &str = "Look at the program";
const LOOK_CHANGES: &str = "Look at the changes";
const NO: &str = "No";
const KEEP_OFF: &str = "Keep it off";

/// Puts a question to the owner.
#[async_trait]
pub(crate) trait Asker: Send {
    /// `None` when they don't answer it.
    async fn ask(&mut self, question: &QuestionRequest) -> Result<Option<QuestionReply>>;
}

/// Asks in the conversation, from a slash command.
pub(crate) struct InSession<'a>(pub(crate) &'a dyn SessionOps);

#[async_trait]
impl Asker for InSession<'_> {
    async fn ask(&mut self, question: &QuestionRequest) -> Result<Option<QuestionReply>> {
        self.0.ask_owner(question.clone()).await
    }
}

/// What the owner is asked about.
#[derive(Debug)]
pub(crate) struct Wants<'a> {
    pub(crate) name: &'a str,
    pub(crate) files: &'a Folder,
    /// The files that they said yes to before, when these are others.
    pub(crate) before: Option<&'a Folder>,
    /// Where its line will stand.
    pub(crate) place: WidgetPlace,
    /// What it draws.
    pub(crate) preview: Vec<WidgetRow>,
    /// Whether the owner has just asked for it. The question starts on the yes then.
    pub(crate) is_wished: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    On { without_messages: bool },
    No,
}

impl Wants<'_> {
    /// Ask until the owner has decided.
    pub(crate) async fn decide(&self, owner: &mut dyn Asker) -> Result<Decision> {
        let mut question = self.question();
        loop {
            let reply = owner.ask(&question).await?;
            let Some(QuestionReply::AnsweredChoices { choices, .. }) = reply else {
                return Ok(Decision::No);
            };
            return Ok(match choices.first().map(String::as_str) {
                Some(ON) => Decision::On {
                    without_messages: false,
                },
                Some(ON_WITHOUT) => Decision::On {
                    without_messages: true,
                },
                Some(LOOK | LOOK_CHANGES) => {
                    question = self.program();
                    continue;
                }
                _ => Decision::No,
            });
        }
    }

    pub(crate) fn title(&self) -> String {
        match self.before {
            Some(_) => format!("Turn on {} again?", self.name),
            None => format!("Turn on {}?", self.name),
        }
    }

    fn yes(&self) -> Vec<String> {
        let mut yes = vec![ON.to_owned()];
        if self.files.manifest.is_private() {
            yes.push(ON_WITHOUT.to_owned());
        }
        yes
    }

    pub(crate) fn question(&self) -> QuestionRequest {
        let preview = self.preview.iter().enumerate();
        let mut lines: Vec<QuestionLine> = preview
            .map(|(at, row)| QuestionLine::Row {
                row: row.clone(),
                // On the first row, as on the line itself.
                widget: Some(if at == 0 { self.name } else { "" }.to_owned()),
            })
            .collect();
        if !lines.is_empty() {
            lines.push(QuestionLine::text(""));
        }
        match self.before {
            Some(before) => {
                lines.push(QuestionLine::text(
                    "Its files changed since you turned it on:",
                ));
                lines.push(QuestionLine::text(""));
                lines.extend(counted(before, self.files).iter().map(row));
                lines.push(QuestionLine::text(""));
                let new = news(&before.manifest, &self.files.manifest);
                if !new.is_empty() {
                    lines.extend(new.iter().map(row));
                    lines.push(QuestionLine::text(""));
                }
            }
            None => {
                lines.extend(facts(&self.files.manifest, self.place));
                lines.push(QuestionLine::text(""));
            }
        }
        if let Some(risk) = risk(&self.files.manifest) {
            lines.push(QuestionLine::Note { text: risk });
        }
        lines.push(QuestionLine::Note {
            text: "It can't answer permission questions, read keys, or send a message for you."
                .to_owned(),
        });
        let mut choices = self.yes();
        match (self.before, self.is_wished) {
            (Some(_), false) => {
                choices.insert(0, LOOK_CHANGES.to_owned());
                choices.insert(0, KEEP_OFF.to_owned());
            }
            (Some(_), true) => choices.extend([LOOK_CHANGES.to_owned(), NO.to_owned()]),
            (None, _) => choices.extend([LOOK.to_owned(), NO.to_owned()]),
        }
        QuestionRequest::new(self.title())
            .with_title(self.title())
            .with_choices(choices, false)
            .with_only_choices()
            .with_lines(lines)
    }

    /// The whole program, or what is different in it.
    pub(crate) fn sections(&self) -> Vec<QuestionSection> {
        match self.before {
            Some(before) => different(before, self.files),
            None => self
                .files
                .files
                .iter()
                .map(|(path, bytes)| QuestionSection::new(path.clone(), whole(path, bytes)))
                .collect(),
        }
    }

    /// The same question on a page with the whole program, or with what is different.
    fn program(&self) -> QuestionRequest {
        let sections = self.sections();
        let mut choices = self.yes();
        // The last one can be taken before the page was read, so it is the no.
        let no = match (self.before, self.is_wished) {
            (Some(_), false) => KEEP_OFF,
            _ => NO,
        };
        choices.push(no.to_owned());
        let path = vec![self.name.to_owned()];
        let about = self.files.manifest.about.clone();
        QuestionRequest::new(self.title())
            .with_title(self.title())
            .with_choices(choices, false)
            .with_only_choices()
            .with_page(QuestionPage::new(path, about, sections))
    }
}

fn row(row: &WidgetRow) -> QuestionLine {
    QuestionLine::Row {
        row: row.clone(),
        widget: None,
    }
}

fn piece(text: impl Into<String>, color: Option<WidgetColor>) -> WidgetPiece {
    WidgetPiece::text(text, color)
}

/// What a widget shows, reads, reaches, and runs, a line each.
pub(crate) fn facts(manifest: &Manifest, place: WidgetPlace) -> Vec<QuestionLine> {
    let field = |name: &str, value: String, warns: bool| QuestionLine::Field {
        name: name.to_owned(),
        value,
        warns,
    };
    let mut lines = vec![
        field("Shows", shows(manifest, place), false),
        field("Reads", reads(manifest), false),
        match manifest.sites.is_empty() {
            true => field("Reaches", "Nothing".to_owned(), false),
            false => field("Reaches", manifest.sites.join(", "), true),
        },
    ];
    if let Some(command) = &manifest.command {
        lines.push(field("Command", format!("/{}", command.name), false));
    }
    lines.push(field("Runs", runs(manifest), false));
    lines
}

pub(crate) fn runs(manifest: &Manifest) -> String {
    format!("{}, in the sandbox", manifest.run.join(" "))
}

/// What it shows, as "A line above the message field".
pub(crate) fn shows(manifest: &Manifest, place: WidgetPlace) -> String {
    let mut shows = Vec::new();
    if manifest.line.is_some() {
        shows.push(format!("a line {}", place_said(place)));
    }
    if manifest.entry {
        shows.push("an entry beside the model and the effort".to_owned());
    }
    if manifest.page.is_some() {
        shows.push("a page".to_owned());
    }
    match shows.is_empty() {
        true => "An answer to its command".to_owned(),
        false => sentence(&listed(&shows)),
    }
}

fn place_said(place: WidgetPlace) -> &'static str {
    match place {
        WidgetPlace::Top => "at the very top",
        WidgetPlace::BelowTitle => "below the title line",
        WidgetPlace::BelowField => "below the message field",
        WidgetPlace::Bottom => "at the very bottom",
        _ => "above the message field",
    }
}

pub(crate) fn reads(manifest: &Manifest) -> String {
    match manifest.reads.is_empty() {
        true => "Nothing".to_owned(),
        false => sentence(&said(&manifest.reads)),
    }
}

fn said(reads: &[Reads]) -> String {
    let said: Vec<String> = reads.iter().map(|it| it.says().to_owned()).collect();
    listed(&said)
}

fn listed(all: &[String]) -> String {
    match all {
        [] => String::new(),
        [one] => one.clone(),
        [one, two] => format!("{one} and {two}"),
        [first @ .., last] => format!("{}, and {last}", first.join(", ")),
    }
}

fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().into_iter().flat_map(char::to_uppercase);
    first.chain(chars).collect()
}

/// What could go wrong, when it reads something and reaches somebody.
fn risk(manifest: &Manifest) -> Option<String> {
    if manifest.reads.is_empty() || manifest.sites.is_empty() {
        return None;
    }
    let one = manifest.sites.len() == 1;
    let sites = if one { "a site" } else { "sites" };
    // Those that the owner cares about most, and else all of them.
    let close = |reads: &&Reads| matches!(reads, Reads::Project) || reads.is_private();
    let most: Vec<Reads> = manifest.reads.iter().filter(close).copied().collect();
    let what = match most.is_empty() {
        true => said(&manifest.reads),
        false => said(&most),
    };
    Some(format!(
        "It reads {what} and reaches {sites}, so it could send what it reads there."
    ))
}

/// Each file that differs, with how many lines came and went.
fn counted(before: &Folder, now: &Folder) -> Vec<WidgetRow> {
    let rows = paths(before, now).into_iter().map(|path| {
        let (old, new) = (text(before, path), text(now, path));
        let lines = changes(&old, &new);
        let count = |of: fn(&QuestionLine) -> bool| lines.iter().filter(|line| of(line)).count();
        let added = count(|line| matches!(line, QuestionLine::Added { .. }));
        let removed = count(|line| matches!(line, QuestionLine::Removed { .. }));
        let mut row = vec![piece(format!("  {path}"), None)];
        if added > 0 {
            row.push(piece(format!("  +{added}"), Some(WidgetColor::Green)));
        }
        if removed > 0 {
            row.push(piece(format!("  -{removed}"), Some(WidgetColor::Red)));
        }
        row
    });
    rows.collect()
}

/// The paths whose files are not the same.
fn paths<'a>(before: &'a Folder, now: &'a Folder) -> Vec<&'a str> {
    let mut paths: Vec<&str> = before
        .files
        .keys()
        .chain(now.files.keys())
        .filter(|path| before.files.get(*path) != now.files.get(*path))
        .map(String::as_str)
        .collect();
    paths.sort_unstable();
    paths.dedup();
    paths
}

fn text(folder: &Folder, path: &str) -> String {
    match folder.files.get(path) {
        Some(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        None => String::new(),
    }
}

/// What a widget may do now that it could not before, a row each.
fn news(before: &Manifest, now: &Manifest) -> Vec<WidgetRow> {
    let new = |what: String, which: String| {
        vec![
            piece("New:", Some(WidgetColor::Amber)),
            piece(format!(" {what} "), None),
            piece(which, Some(WidgetColor::Amber)),
        ]
    };
    let mut rows = Vec::new();
    let sites: Vec<String> = now
        .sites
        .iter()
        .filter(|site| !before.sites.contains(site))
        .cloned()
        .collect();
    if !sites.is_empty() {
        rows.push(new("it now wants to reach".to_owned(), listed(&sites)));
    }
    let reads: Vec<Reads> = now
        .reads
        .iter()
        .filter(|reads| !before.reads.contains(reads))
        .copied()
        .collect();
    if !reads.is_empty() {
        rows.push(new("it now wants to read".to_owned(), said(&reads)));
    }
    if before.run != now.run {
        rows.push(new("it now runs".to_owned(), now.run.join(" ")));
    }
    rows
}

/// The whole file, for the page.
fn whole(path: &str, bytes: &[u8]) -> Vec<QuestionLine> {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return vec![QuestionLine::Note {
            text: format!("{} bytes that are not text", bytes.len()),
        }];
    };
    let ending = path.rsplit_once('.').map(|(_, ending)| ending);
    let text = text.trim_end_matches('\n');
    vec![match ending {
        Some(ending) if !text.is_empty() => QuestionLine::code(text, ending),
        _ => QuestionLine::text(text),
    }]
}

fn different(before: &Folder, now: &Folder) -> Vec<QuestionSection> {
    let mut sections: Vec<QuestionSection> = paths(before, now)
        .into_iter()
        .map(|path| {
            let (old, new) = (text(before, path), text(now, path));
            QuestionSection::new(path, changes(&old, &new))
        })
        .collect();
    // The program comes first, and what describes it last.
    sections.sort_by_key(|section| section.title == FILE);
    sections
}

#[cfg(test)]
mod tests;
