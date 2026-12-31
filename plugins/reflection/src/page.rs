//! What `/reflect` shows: what reflection made of the sessions that it read.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use servo_agent_sdk::{
    Browser, BrowserCell, BrowserRow, BrowserRowKind, BrowserSource, BrowserView, Memories,
    MemoryBy, Page, PageAction, PageKey, PagePart, PastSession, PromptAdornmentSpan, Role,
    SessionId, Sheet, display_safe,
};

use crate::kept::{Did, Outcome, Pass, Shown};
use crate::pass::{FILES, Reflection, Running, title};
use crate::settings::Change;
use crate::suggest::{self, Because, Does, Draft, Flow, Helper, Maker, Skill, State, Suggestion};
use crate::upkeep::Looked;

pub(crate) const SETUP: &str = "setup";
pub(crate) const UNDO: &str = "undo";
pub(crate) const OPEN: &str = "open";
pub(crate) const ACCEPT: &str = "accept";
pub(crate) const EDIT: &str = "edit";
pub(crate) const DECLINE: &str = "decline";
pub(crate) const REVIEW: &str = "review";
pub(crate) const TAKE_BACK: &str = "take-back";

/// The most accepted and declined suggestions that are listed, the latest.
const DECIDED: usize = 20;

pub(crate) type Redact = dyn Fn(&str) -> String + Send + Sync;

/// How a lesson stands now, which the owner can have changed in `/memory`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stands {
    /// The memory says it, or is gone.
    Is,
    Waits,
    NoRoom,
    Theirs,
    /// It was undone, declined, or changed.
    Was,
}

/// A suggestion as the page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Offer {
    pub(crate) suggestion: Suggestion,
    /// What it would write now. `None` for one that was decided.
    pub(crate) draft: Option<Draft>,
}

/// What a row is about.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Of {
    Reading(PastSession, &'static str),
    Lesson(PastSession, Outcome, Stands, i64),
    Session(PastSession, Pass),
    /// With the session that it is from, and what it rests on while that session is there.
    Offer(PastSession, Box<Offer>, Option<Shown>),
    /// What came of looking the project's files over, under a name in place of a session.
    Files(PastSession, Looked),
}

/// The page as it stands.
#[derive(Clone)]
pub(crate) struct Look {
    all: Vec<Of>,
    /// What today cost, and what it may.
    spent: (u64, u64),
    /// What there is to know when less was read than there is.
    held: Option<String>,
    /// How many suggestions follow once some are decided.
    later: usize,
    /// The top of the checkout, which paths are shown from.
    root: Option<PathBuf>,
    /// What the project keeps its instructions in.
    files: Option<String>,
    redact: Arc<Redact>,
}

/// How long the change that a suggestion would make is good for while nothing says that
/// something is new. To make one runs git and reads files.
const DRAFTS_LAST: Duration = Duration::from_secs(30);

/// The changes that suggestions would make, as they were last made.
pub(crate) struct Drafts {
    since: Instant,
    all: Vec<(Does, Draft)>,
}

impl Default for Drafts {
    fn default() -> Self {
        Self {
            since: Instant::now(),
            all: Vec::new(),
        }
    }
}

impl Drafts {
    /// Let go of those that are too old.
    pub(crate) fn age(&mut self) {
        if self.since.elapsed() > DRAFTS_LAST {
            *self = Self::default();
        }
    }

    async fn of(&mut self, maker: &Maker, does: &Does) -> Draft {
        if let Some((_, draft)) = self.all.iter().find(|(known, _)| known == does) {
            return draft.clone();
        }
        let draft = maker.draft(does).await;
        self.all.push((does.clone(), draft.clone()));
        draft
    }
}

/// The suggestions of a project, for the page.
#[derive(Default)]
pub(crate) struct Offers {
    pub(crate) shown: Vec<Offer>,
    pub(crate) later: usize,
    pub(crate) files: Option<String>,
}

impl Offers {
    /// What there is now, with the change that each would make.
    pub(crate) async fn read(reflection: &Reflection, maker: &Maker, drafts: &mut Drafts) -> Self {
        let (mut waits, decided): (Vec<_>, Vec<_>) = reflection
            .suggestions()
            .into_iter()
            .partition(|one| one.state == State::Waits);
        waits.sort_by_key(|one| (one.rank, one.at));
        let mut offers = Self::default();
        for suggestion in waits {
            if offers.shown.len() == suggest::MOST {
                offers.later += 1;
                continue;
            }
            let draft = drafts.of(maker, &suggestion.does).await;
            // Somebody did it already, or it holds on this branch.
            if draft != Draft::There {
                let draft = Some(draft);
                offers.shown.push(Offer { suggestion, draft });
            }
        }
        if let Some(project) = maker.project.clone().filter(|_| !offers.shown.is_empty()) {
            let find = move || suggest::in_words(&project.sources.find(&project.root));
            offers.files = tokio::task::spawn_blocking(find).await.ok().flatten();
        }
        for state in [State::Accepted, State::Declined] {
            let some = decided.iter().rev().filter(|one| one.state == state);
            offers.shown.extend(some.take(DECIDED).map(|one| Offer {
                suggestion: one.clone(),
                draft: None,
            }));
        }
        offers
    }
}

/// How `outcome` stands, by what the notes say now.
fn stands(outcome: &Outcome, memories: &Memories) -> Stands {
    let note = memories
        .notes
        .iter()
        .find(|note| note.name == outcome.name && (outcome.did == Did::Theirs || !note.everywhere));
    if outcome.did == Did::Theirs {
        let same = note.is_some_and(|note| Some(&note.about) == outcome.was.as_ref());
        return if same { Stands::Theirs } else { Stands::Was };
    }
    let change = crate::write::change(outcome);
    if memories.waiting.contains(&change) {
        return Stands::Waits;
    }
    match (outcome.did, outcome.removed, note) {
        (Did::NoRoom, ..) => Stands::NoRoom,
        (_, true, None) => Stands::Is,
        (_, false, Some(note))
            if note.by == MemoryBy::Reflection
                && note.about == outcome.about
                && note.details == outcome.details =>
        {
            Stands::Is
        }
        _ => Stands::Was,
    }
}

impl Look {
    /// What there is of `sessions`, the newest first.
    pub(crate) fn new(
        reflection: &Reflection,
        sessions: &[PastSession],
        memories: &Memories,
        offers: Offers,
        redact: Arc<Redact>,
    ) -> Self {
        let mut all = Vec::new();
        if let Some(running) = reflection.hub.running() {
            let picked = sessions.iter().find(|it| it.id == running.session);
            all.push(reading(running, picked));
        }
        let mut read: Vec<(&PastSession, Pass)> = Vec::new();
        for session in sessions {
            let passes = reflection
                .kept
                .about(&session.id)
                .unwrap_or_default()
                .passes;
            let passes = passes.into_iter();
            read.extend(passes.map(|pass| (session, pass)));
        }
        read.sort_by_key(|(_, pass)| std::cmp::Reverse(pass.at));
        for offer in offers.shown {
            let id = &offer.suggestion.id;
            let of = read.iter().find_map(|(session, pass)| {
                let one = pass.offered.iter().find(|one| one.id == *id)?;
                Some(((*session).clone(), Some(one.from.clone())))
            });
            let (session, from) = of.unwrap_or_else(|| {
                let gone = SessionId::from(offer.suggestion.session.as_str());
                (PastSession::new(gone, None, ""), None)
            });
            all.push(Of::Offer(session, Box::new(offer), from));
        }
        // What a later pass made of a memory is what counts.
        let mut told = BTreeSet::new();
        for (session, pass) in &read {
            for outcome in &pass.outcomes {
                let stands = stands(outcome, memories);
                if stands != Stands::Was && told.insert(outcome.name.clone()) {
                    let session = (*session).clone();
                    all.push(Of::Lesson(session, outcome.clone(), stands, pass.at));
                }
            }
        }
        // A session has one row, for the last time.
        let mut told = BTreeSet::new();
        for (session, pass) in read {
            if told.insert(session.id.to_string()) {
                all.push(Of::Session(session.clone(), pass));
            }
        }
        let looked = reflection
            .kept
            .looked_over(&reflection.project)
            .unwrap_or_default();
        if looked.read > 0 && reflection.may(Change::ContextFiles) {
            let title = Some("Project instructions".to_owned());
            let name = PastSession::new(SessionId::from(FILES), title, "");
            all.push(Of::Files(name, looked));
        }
        Self {
            all,
            spent: (
                reflection.kept.spent().unwrap_or_default(),
                reflection.settings.day_micros,
            ),
            held: held(reflection),
            later: offers.later,
            root: reflection.root.clone(),
            files: offers.files,
            redact,
        }
    }

    pub(crate) fn is_same(&self, other: &Self) -> bool {
        self.all == other.all
            && self.spent == other.spent
            && self.held == other.held
            && self.files == other.files
            && self.later == other.later
    }

    fn says(&self, text: &str) -> String {
        (self.redact)(text)
    }

    /// The session that the row `id` is of.
    pub(crate) fn session(&self, id: &str) -> Option<&PastSession> {
        let of = self.all.iter().find(|of| of.id() == id)?;
        let is_there = !matches!(of, Of::Offer(_, _, None) | Of::Files(..));
        is_there.then(|| of.session())
    }

    /// The suggestion that the row `id` is of.
    pub(crate) fn offer(&self, id: &str) -> Option<&Offer> {
        self.all.iter().find_map(|of| match of {
            Of::Offer(_, offer, _) if of.id() == id => Some(&**offer),
            _ => None,
        })
    }

    /// The first suggestion there is to decide on.
    pub(crate) fn first_offer(&self) -> Option<&Suggestion> {
        self.all.iter().find_map(|of| match of {
            Of::Offer(_, offer, _) if offer.suggestion.state == State::Waits => {
                Some(&offer.suggestion)
            }
            _ => None,
        })
    }

    /// The memory that the row `id` is of.
    pub(crate) fn memory(&self, id: &str) -> Option<&str> {
        self.all.iter().find_map(|of| match of {
            Of::Lesson(_, outcome, ..) if of.id() == id => Some(outcome.name.as_str()),
            _ => None,
        })
    }

    fn row(&self, of: &Of) -> BrowserRow {
        let letter = |id: &str, key: char, label: &str| {
            PageAction::new(id, Some(PageKey::Letter(key)), label)
        };
        let open = letter(OPEN, 'o', "Open the session");
        let (name, says, tone, actions) = match of {
            Of::Reading(session, doing) => (title(session), *doing, Role::Dim, Vec::new()),
            Of::Lesson(_, outcome, stands, _) => {
                let (says, tone) = match stands {
                    Stands::NoRoom => ("no room yet", Role::Dim),
                    Stands::Waits if matches!(outcome.from, Shown::Ran { .. }) => {
                        match outcome.why {
                            Some(_) => ("may weaken security", Role::Warn),
                            None => ("to approve", Role::Dim),
                        }
                    }
                    Stands::Waits => ("to approve", Role::Dim),
                    Stands::Theirs => ("yours", Role::Dim),
                    _ if outcome.removed => ("removed", Role::Dim),
                    _ if outcome.was.is_some() => ("changed", Role::Dim),
                    _ => ("new", Role::Dim),
                };
                let undo = (*stands == Stands::Is).then(|| letter(UNDO, 'u', "Undo"));
                let actions = undo.into_iter().chain([open]).collect();
                (outcome.name.clone(), says, tone, actions)
            }
            Of::Offer(_, offer, from) => {
                let says = match (&offer.draft, offer.suggestion.kind()) {
                    (Some(Draft::Not(_)), _) => "has no place",
                    _ if matches!(from, Some(Shown::Again { .. })) => "again",
                    (_, Change::Permissions) => "permission",
                    (_, Change::Hooks) => "hook",
                    (_, Change::Workflows) => match &offer.suggestion.does {
                        Does::Workflow(Flow { old: Some(_), .. }) => "workflow",
                        _ => "new workflow",
                    },
                    (_, Change::Agents) => match &offer.suggestion.does {
                        Does::Agent(Helper { old: Some(_), .. }) => "agent",
                        _ => "new agent",
                    },
                    (_, Change::Skills) => match &offer.suggestion.does {
                        Does::Skill(Skill { old: Some(_), .. }) => "skill",
                        _ => "new skill",
                    },
                    (_, Change::Outside) => "ticket",
                    _ if matches!(offer.suggestion.does, Does::Remove { .. }) => "old line",
                    _ => "instructions",
                };
                let mut actions = Vec::new();
                match offer.suggestion.state {
                    State::Waits => {
                        if !matches!(offer.draft, Some(Draft::Not(_)) | None) {
                            let accept = PageAction::new(ACCEPT, Some(PageKey::Enter), "Accept");
                            actions.push(accept.with_read_first(true));
                        }
                        actions.push(letter(REVIEW, 'r', "Review together with Servo"));
                        let kind = offer.suggestion.kind();
                        if !matches!(kind, Change::Workflows | Change::Agents | Change::Skills) {
                            actions.push(letter(EDIT, 'e', "Edit"));
                        }
                        actions.push(letter(DECLINE, 'd', "Decline"));
                    }
                    State::Declined => actions.push(letter(TAKE_BACK, 'u', "Take it back")),
                    State::Accepted => {}
                }
                actions.extend(from.is_some().then_some(open));
                (offer.suggestion.says(), says, Role::Dim, actions)
            }
            Of::Files(name, looked) => {
                let says = match looked.offered.len() {
                    0 => "nothing to change".to_owned(),
                    1 => "1 suggestion".to_owned(),
                    many => format!("{many} suggestions"),
                };
                return BrowserRow::new(title(name), BrowserCell::default(), vec![0])
                    .with_id(of.id())
                    .with_cells(vec![BrowserCell::new(says, Role::Dim)]);
            }
            Of::Session(session, pass) => {
                let says = kept_count(pass);
                let row =
                    BrowserRow::new(self.says(&title(session)), BrowserCell::default(), vec![0]);
                return row
                    .with_id(of.id())
                    .with_cells(vec![BrowserCell::new(says, Role::Dim)])
                    .with_actions(vec![open]);
            }
        };
        BrowserRow::new(self.says(&name), BrowserCell::default(), vec![0])
            .with_id(of.id())
            .with_cells(vec![BrowserCell::new(says, tone)])
            .with_actions(actions)
    }

    /// The rows under their headings, and what each stands for.
    fn rows(&self) -> (Vec<BrowserRow>, Vec<Option<usize>>) {
        let (mut rows, mut of) = (Vec::new(), Vec::new());
        for group in Group::ALL {
            let label = rows.len();
            for (at, one) in self.all.iter().enumerate() {
                if one.group() != group {
                    continue;
                }
                if rows.len() == label {
                    let title = BrowserRow::new(group.title(), BrowserCell::default(), vec![0]);
                    rows.push(title.with_kind(BrowserRowKind::Label));
                    of.push(None);
                }
                rows.push(self.row(one).with_under(Some(label)));
                of.push(Some(at));
            }
        }
        (rows, of)
    }

    pub(crate) fn page(&self) -> Page {
        let (rows, of) = self.rows();
        let mut empty = vec![
            PagePart::text("Nothing to look at yet."),
            PagePart::text(""),
            PagePart::note(
                "When a session has rested for a few hours, Servo reads it again by itself and \
                 keeps what would have made it go better, such as something you had to correct.",
            ),
            PagePart::text(""),
            PagePart::note(
                "What it learns becomes a memory, or a suggestion for the project that you decide \
                 on here.",
            ),
        ];
        if let Some(held) = &self.held {
            let held = PromptAdornmentSpan::new(self.says(held), Role::Warn);
            empty.push(PagePart::text(""));
            empty.push(PagePart::Spans { spans: vec![held] });
        }
        let (spent, limit) = self.spent;
        let today = match spent > 0 {
            true => format!(
                "{} of {} today",
                crate::dollars(spent),
                crate::dollars(limit)
            ),
            false => String::new(),
        };
        let browser = Browser::new(vec![BrowserView::new("", vec![0])], Vec::new(), rows)
            .with_actions(vec![PageAction::new(
                SETUP,
                Some(PageKey::Letter('s')),
                "Setup",
            )])
            .with_facts(vec![BrowserCell::new(today, Role::Dim)])
            .with_empty(empty);
        let source = Rows {
            look: self.clone(),
            of,
        };
        Page::browser("Reflection", browser, source)
    }

    /// The page in words, for a surface without pages.
    pub(crate) fn text(&self) -> String {
        let mut text = String::new();
        for group in Group::ALL {
            let mut rows = self.all.iter().filter(|of| of.group() == group).peekable();
            if rows.peek().is_none() {
                continue;
            }
            text.push_str(&format!("**{}**\n", group.title()));
            for of in rows {
                let row = self.row(of);
                text.push_str(&format!("- {}: {}\n", row.text, row.cells[0].text));
            }
            text.push('\n');
        }
        match text.is_empty() {
            true => "Reflection has read no session yet".to_owned(),
            false => text.trim().to_owned(),
        }
    }

    /// What there is to read of one row.
    fn details(&self, of: &Of) -> Vec<PagePart> {
        let mut parts = Vec::new();
        let say = |parts: &mut Vec<PagePart>, text: &str| {
            parts.push(PagePart::text(self.says(text)));
        };
        match of {
            Of::Reading(session, _) => {
                let looks = match session.id.as_str() {
                    FILES => "Looks for what is out of date, doubled, or contradicts itself.",
                    _ => "Looks for what would have made this session go better.",
                };
                say(&mut parts, looks);
                parts.push(PagePart::text(""));
                parts.push(PagePart::note(
                    "It goes on in the background when you close this page.",
                ));
            }
            Of::Lesson(session, outcome, stands, at) => {
                match (outcome.removed, outcome.about.is_empty()) {
                    (true, _) => say(&mut parts, &format!("It said: {}", outcome.about)),
                    (false, _) => say(&mut parts, &outcome.about),
                }
                if !outcome.details.is_empty() {
                    parts.push(PagePart::text(""));
                    say(&mut parts, &outcome.details);
                }
                if let Some(was) = outcome.was.as_deref().filter(|_| !outcome.removed) {
                    let label = match stands {
                        Stands::Theirs => "Your memory says",
                        _ => "It said",
                    };
                    parts.push(PagePart::note(self.says(&format!("{label}: {was}"))));
                }
                if let Some(why) = outcome.why.as_deref().filter(|_| *stands != Stands::Is) {
                    parts.push(PagePart::heading("Why it waits"));
                    let why = PromptAdornmentSpan::new(self.says(why), Role::Warn);
                    parts.push(PagePart::Spans { spans: vec![why] });
                }
                self.evidence(&mut parts, &outcome.from);
                parts.push(PagePart::text(""));
                match stands {
                    Stands::Waits => {
                        parts.push(PagePart::note("Decide on it in /memory."));
                    }
                    Stands::NoRoom => parts.push(PagePart::note(
                        "Ten memories wait in /memory already. This one follows when you have \
                         decided on some.",
                    )),
                    Stands::Theirs => parts.push(PagePart::note(
                        "You wrote or edited this memory, so it was left as it is. /memory \
                         changes it.",
                    )),
                    _ => {}
                }
                let from = format!("{}, {}", title(session), day(*at));
                parts.push(PagePart::field("From", self.says(&from)));
            }
            Of::Session(_, pass) => self.pass(&mut parts, pass),
            Of::Files(_, looked) => self.looked(&mut parts, looked),
            Of::Offer(session, offer, from) => self.offered(&mut parts, session, offer, from),
        }
        parts
    }

    /// The whole change, and then what speaks for it.
    fn offered(
        &self,
        parts: &mut Vec<PagePart>,
        session: &PastSession,
        offer: &Offer,
        from: &Option<Shown>,
    ) {
        let suggestion = &offer.suggestion;
        let waits = suggestion.state == State::Waits;
        let warn = |text: &str| PagePart::Spans {
            spans: vec![PromptAdornmentSpan::new(self.says(text), Role::Warn)],
        };
        if !waits {
            parts.push(PagePart::text(self.says(&suggestion.says())));
            parts.push(PagePart::text(""));
        }
        if let Does::Workflow(flow) = &suggestion.does {
            parts.push(PagePart::text(self.says(&flow.about)));
            parts.push(PagePart::heading("Its steps"));
            parts.push(PagePart::text(self.says(&flow.outline.join("\n"))));
            parts.push(PagePart::note(
                self.says(&format!("A run may use at most {}.", flow.limits)),
            ));
        }
        if let Does::Agent(helper) = &suggestion.does {
            parts.push(PagePart::text(self.says(&helper.about)));
            parts.push(PagePart::note(match helper.read_only {
                true => "This agent changes no files.",
                false => "This agent can change files, as your permissions allow.",
            }));
        }
        if let Does::Skill(skill) = &suggestion.does {
            parts.push(PagePart::text(self.says(&skill.about)));
        }
        for edit in offer.draft.iter().flat_map(Draft::edits) {
            let inside = self.root.as_ref().map(|root| edit.file.strip_prefix(root));
            let path = match inside {
                Some(Ok(inside)) => inside,
                _ => edit.file.as_path(),
            };
            let path = display_safe(&path.to_string_lossy()).into_owned();
            parts.push(PagePart::heading(self.says(&path)));
            if edit.old.is_none() {
                parts.push(PagePart::note("A new file"));
            }
            parts.push(PagePart::Diff {
                diff: suggest::diff(&edit),
                path,
                file: None,
            });
        }
        match &offer.draft {
            Some(Draft::Not(why)) => {
                parts.push(PagePart::text(self.says(&suggestion.says())));
                parts.push(PagePart::text(""));
                parts.push(warn(why));
            }
            Some(Draft::Config(rule)) if rule.is_first => parts.push(warn(
                "This is the first rule for commands here. Servo then also asks about a command \
                 line that it cannot read.",
            )),
            _ => {}
        }
        if let Does::Hook { .. } = &suggestion.does {
            parts.push(PagePart::text(
                "The command runs once when the model is done, also when no file changed, in the \
                 session's sandbox and for at most 30 seconds. What the model committed in that \
                 turn is not changed by it.",
            ));
            parts.push(PagePart::note(
                "The project decides what the command does. A later change to the project can \
                 change that, and Servo does not ask again.",
            ));
        }
        if let Some(before) = &suggestion.before {
            parts.push(PagePart::note("Written by the model in a review."));
            parts.push(PagePart::heading("It said before"));
            parts.push(PagePart::text(self.says(&suggest::said_before(before))));
        }
        if let Does::Remove { because, .. } = &suggestion.does {
            let (why, other) = because.in_words();
            parts.push(PagePart::heading("Why"));
            parts.push(PagePart::text(self.says(&why)));
            if let Some(other) = other {
                parts.push(PagePart::text(self.says(&format!("\"{other}\""))));
            }
            if waits && matches!(because, Because::Against(_)) {
                parts.push(PagePart::note(
                    "Only one of the two can hold. If it is this one, decline.",
                ));
            }
        }
        match from {
            Some(from) => self.evidence(parts, from),
            None if suggestion.session.is_empty() => parts.push(PagePart::note(
                "It came from looking over the project's instructions, not from a session.",
            )),
            None => parts.push(PagePart::note("The session that it came from was deleted.")),
        }
        if matches!(from, Some(Shown::Reply(_))) && waits {
            parts.push(PagePart::note("Only the model said this. You did not."));
        }
        if let Some(repeated) = &suggestion.repeated {
            let heading = format!("You said it again on {}", day(repeated.on));
            parts.push(PagePart::heading(heading));
            for message in &repeated.said {
                parts.push(PagePart::text(self.says(&format!("\"{message}\""))));
            }
        }
        if let Some(note) = &suggestion.note {
            parts.push(PagePart::heading("Noted in a review"));
            parts.push(PagePart::text(self.says(note)));
        }
        parts.push(PagePart::text(""));
        if waits && let Does::Correct(fix) = &suggestion.does {
            let server = fix.command.strip_prefix("mcp-").unwrap_or(&fix.command);
            let says = format!("Servo makes this change through the {server} MCP server.");
            parts.push(PagePart::text(self.says(&says)));
            parts.push(PagePart::note(
                "It asks you once more, with the exact change, before anything is sent.",
            ));
        } else if waits {
            parts.push(PagePart::note(match suggestion.kind() {
                Change::Workflows => {
                    "You start it in /workflows. Nothing starts and nothing is committed when you \
                      accept it."
                }
                _ => "It works from the next session on, or after /reload. Nothing is committed.",
            }));
        }
        if from.is_some() {
            let from = format!("{}, {}", title(session), day(suggestion.at));
            parts.push(PagePart::field("From", self.says(&from)));
        }
        if suggestion.kind() == Change::ContextFiles && waits {
            let files = self.files.iter();
            parts.extend(files.map(|files| PagePart::field("Project", self.says(files))));
        }
        if waits && self.later > 0 {
            let later = format!("{} more, once you have decided on some", self.later);
            parts.push(PagePart::field("Later", later));
        }
    }

    /// What they did more than once, on which days, and what they typed the last time.
    fn by_hand(&self, parts: &mut Vec<PagePart>, what: &str, days: &[i64], said: &[String]) {
        let mut days: Vec<String> = days.iter().map(|at| day(*at)).collect();
        days.dedup();
        let says = format!("{what}, on {}", days.join(" and "));
        parts.push(PagePart::text(self.says(&says)));
        for message in said {
            parts.push(PagePart::text(self.says(&format!("\"{message}\""))));
        }
    }

    fn evidence(&self, parts: &mut Vec<PagePart>, from: &Shown) {
        match from {
            Shown::Said(messages) => {
                parts.push(PagePart::heading("You said"));
                for message in messages {
                    parts.push(PagePart::text(self.says(&format!("\"{message}\""))));
                }
            }
            Shown::Ran { failed, passed } => {
                parts.push(PagePart::heading("What ran"));
                parts.push(PagePart::text(self.says(failed)));
                parts.push(PagePart::note("failed"));
                parts.push(PagePart::text(self.says(passed)));
                parts.push(PagePart::note("passed"));
            }
            Shown::Directed {
                what,
                days,
                said,
                agents,
            } => {
                parts.push(PagePart::heading("What you did by hand"));
                self.by_hand(parts, what, days, said);
                parts.push(PagePart::note(match agents {
                    0 => {
                        "A model wrote the workflow from what you typed and the commands that \
                          passed."
                    }
                    _ => {
                        "A model wrote the workflow from what you typed, the commands that \
                          passed, and what the session's model told its agents."
                    }
                }));
            }
            Shown::Asked { what, days, said } => {
                parts.push(PagePart::heading("You asked for it by hand"));
                self.by_hand(parts, what, days, said);
                parts.push(PagePart::note(
                    "A model wrote the definition from what you typed, and from what the \
                      session's model told that agent.",
                ));
            }
            Shown::Job {
                what,
                days,
                commands,
            } => {
                parts.push(PagePart::heading("The model did it more than once"));
                self.by_hand(parts, what, days, &[]);
                parts.push(PagePart::heading("What ran the last time"));
                parts.push(PagePart::text(self.says(&commands.join("\n"))));
                parts.push(PagePart::note(
                    "A model wrote the skill from these commands, those of the time before, and \
                      what you had typed.",
                ));
            }
            Shown::Again {
                rule,
                file,
                since,
                on,
                ran,
                said,
            } => {
                parts.push(PagePart::heading("Why"));
                let place = match (file, since) {
                    (Some(file), Some(since)) => {
                        format!("{file} has said this since {}", day(*since))
                    }
                    _ => "A memory says this".to_owned(),
                };
                let on = day(*on);
                parts.push(PagePart::text(self.says(&format!(
                    "{place}, and you had to say it again on {on}. A question stops it where a \
                     line did not."
                ))));
                parts.push(PagePart::text(self.says(&format!("\"{rule}\""))));
                parts.push(PagePart::heading("What ran"));
                parts.push(PagePart::text(self.says(ran)));
                parts.push(PagePart::heading("You said"));
                for message in said {
                    parts.push(PagePart::text(self.says(&format!("\"{message}\""))));
                }
            }
            Shown::Agreed { asked, said } => {
                parts.push(PagePart::heading("The model asked"));
                parts.push(PagePart::text(self.says(&format!("\"{asked}\""))));
                parts.push(PagePart::heading("You said"));
                for message in said {
                    parts.push(PagePart::text(self.says(&format!("\"{message}\""))));
                }
            }
            Shown::Reply(reply) => {
                parts.push(PagePart::heading("The model said"));
                parts.push(PagePart::text(self.says(reply)));
            }
        }
    }

    fn looked(&self, parts: &mut Vec<PagePart>, looked: &Looked) {
        parts.push(PagePart::field("Read", day_and_time(looked.read)));
        if let Some(cost) = looked.cost_micros {
            parts.push(PagePart::field("Cost", crate::dollars(cost)));
        }
        parts.push(PagePart::field("Model", self.says(&looked.model)));
        parts.push(PagePart::heading("What came of it"));
        for offered in &looked.offered {
            let says = format!("It suggested: {offered}");
            parts.push(PagePart::text(self.says(&says)));
        }
        if looked.offered.is_empty() {
            parts.push(PagePart::text("Nothing that should be taken out."));
        }
        for path in &looked.long {
            let says = format!("{path} is longer than Servo reads, so its end is not loaded.");
            let says = PromptAdornmentSpan::new(self.says(&says), Role::Warn);
            parts.push(PagePart::Spans { spans: vec![says] });
        }
        parts.push(PagePart::text(""));
        parts.push(PagePart::note(
            "It looks again when they have changed, at most once a week.",
        ));
    }

    fn pass(&self, parts: &mut Vec<PagePart>, pass: &Pass) {
        parts.push(PagePart::field("Read", day_and_time(pass.at)));
        if let Some(cost) = pass.cost_micros {
            parts.push(PagePart::field("Cost", crate::dollars(cost)));
        }
        parts.push(PagePart::field("Model", self.says(&pass.model)));
        parts.push(PagePart::heading("What came of it"));
        for outcome in &pass.outcomes {
            let name = &outcome.name;
            let came = match (outcome.did, outcome.removed, outcome.was.is_some()) {
                (Did::Made, true, _) => format!("{name} was removed"),
                (Did::Made, _, true) => format!("{name} was changed"),
                (Did::Made, ..) => format!("{name} was saved"),
                (Did::Waits, ..) => format!("{name} was left for you in /memory"),
                (Did::NoRoom, ..) => format!("{name} has no room in /memory yet"),
                (Did::Theirs, ..) => format!("{name} is yours, so it was left as it is"),
            };
            parts.push(PagePart::text(self.says(&came)));
        }
        for offered in &pass.offered {
            let says = format!("It suggested: {}", offered.says);
            parts.push(PagePart::text(self.says(&says)));
        }
        if pass.outcomes.is_empty() && pass.offered.is_empty() {
            parts.push(PagePart::text("Nothing that a later session would need."));
        }
        if !pass.dropped.is_empty() {
            parts.push(PagePart::text(""));
        }
        for dropped in &pass.dropped {
            parts.push(PagePart::note(dropped));
        }
    }
}

/// Why less was read than there is, when that is known.
fn held(reflection: &Reflection) -> Option<String> {
    match reflection.settings.auto {
        true => reflection.hub.lock().held.clone(),
        false => Some("Reflection is off, so no session is read. Setup turns it on.".to_owned()),
    }
}

fn reading(running: Running, picked: Option<&PastSession>) -> Of {
    // One of another project, or one that was deleted meanwhile.
    let session = picked
        .cloned()
        .unwrap_or_else(|| PastSession::new(running.session, Some(running.title), ""));
    Of::Reading(session, running.doing)
}

/// `2 memories, 1 suggestion`, for the row of a session.
fn kept_count(pass: &Pass) -> String {
    let theirs = |outcome: &&Outcome| outcome.did != Did::Theirs;
    let counted = |count: usize, one: &str, many: &str| match count {
        0 => None,
        1 => Some(format!("1 {one}")),
        count => Some(format!("{count} {many}")),
    };
    let notes = pass.outcomes.iter().filter(theirs).count();
    let kept = [
        counted(notes, "memory", "memories"),
        counted(pass.offered.len(), "suggestion", "suggestions"),
    ];
    let kept: Vec<String> = kept.into_iter().flatten().collect();
    match kept.is_empty() {
        true => "nothing to keep".to_owned(),
        false => kept.join(", "),
    }
}

fn formatted(at: i64, format: &str, of_another_year: &str) -> String {
    let Ok(at) = Timestamp::from_second(at) else {
        return "an unknown day".to_owned();
    };
    let at = at.to_zoned_datetime(TimeZone::system());
    let is_this_year = at.year() == jiff::ZonedDateTime::now().year();
    at.strftime(if is_this_year {
        format
    } else {
        of_another_year
    })
    .to_string()
}

pub(crate) fn day(at: i64) -> String {
    formatted(at, "%b %-d", "%b %-d, %Y")
}

fn day_and_time(at: i64) -> String {
    formatted(at, "%b %-d at %H:%M", "%b %-d, %Y at %H:%M")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Reading,
    Decide,
    Accepted,
    Again,
    Changed,
    Waits,
    Theirs,
    Declined,
    Files,
    Sessions,
}

impl Group {
    const ALL: [Self; 10] = [
        Self::Reading,
        Self::Decide,
        Self::Accepted,
        Self::Again,
        Self::Changed,
        Self::Waits,
        Self::Theirs,
        Self::Declined,
        Self::Files,
        Self::Sessions,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Reading => "Reading",
            Self::Decide => "To decide",
            Self::Accepted => "Accepted",
            Self::Again => "Did not help",
            Self::Declined => "Declined",
            Self::Changed => "Memory it changed",
            Self::Waits => "Waits in /memory",
            Self::Theirs => "Speaks against a memory of yours",
            Self::Files => "Files it looked over",
            Self::Sessions => "Sessions it read",
        }
    }
}

impl Of {
    fn group(&self) -> Group {
        match self {
            Self::Reading(..) => Group::Reading,
            Self::Lesson(_, _, Stands::Waits | Stands::NoRoom, _) => Group::Waits,
            Self::Lesson(_, _, Stands::Theirs, _) => Group::Theirs,
            Self::Lesson(..) => Group::Changed,
            Self::Session(..) => Group::Sessions,
            Self::Files(..) => Group::Files,
            Self::Offer(_, offer, _) => match offer.suggestion.state {
                State::Waits => Group::Decide,
                State::Accepted if offer.suggestion.repeated.is_some() => Group::Again,
                State::Accepted => Group::Accepted,
                State::Declined => Group::Declined,
            },
        }
    }

    fn id(&self) -> String {
        match self {
            Self::Reading(session, _) => format!("reading:{}", session.id),
            Self::Lesson(_, outcome, ..) => format!("memory:{}", outcome.name),
            Self::Session(session, _) => format!("session:{}", session.id),
            Self::Files(..) => "files".to_owned(),
            Self::Offer(_, offer, _) => format!("suggestion:{}", offer.suggestion.id),
        }
    }

    fn session(&self) -> &PastSession {
        let (Self::Reading(session, _)
        | Self::Lesson(session, ..)
        | Self::Session(session, _)
        | Self::Files(session, _)
        | Self::Offer(session, ..)) = self;
        session
    }

    /// Whether it says `text`, which is in lower case.
    fn has(&self, text: &str) -> bool {
        let has = |said: &str| said.to_lowercase().contains(text);
        match self {
            Self::Lesson(session, outcome, ..) => {
                has(&outcome.name)
                    || has(&outcome.about)
                    || has(&outcome.details)
                    || has(&title(session))
            }
            Self::Reading(session, _) | Self::Session(session, _) | Self::Files(session, _) => {
                has(&title(session))
            }
            Self::Offer(session, offer, _) => has(&offer.suggestion.says()) || has(&title(session)),
        }
    }
}

struct Rows {
    look: Look,
    /// What each row stands for. A heading has nothing.
    of: Vec<Option<usize>>,
}

impl BrowserSource for Rows {
    fn read(&self, row: usize, _: Sheet) -> Vec<PagePart> {
        let at = self.of.get(row).copied().flatten();
        let of = at.and_then(|at| self.look.all.get(at));
        of.map_or_else(Vec::new, |of| self.look.details(of))
    }

    fn find(&self, text: &str) -> Vec<usize> {
        let text = text.to_lowercase();
        let says = |row: &usize| {
            let at = self.of.get(*row).copied().flatten();
            at.is_some_and(|at| self.look.all[at].has(&text))
        };
        (0..self.of.len()).filter(says).collect()
    }
}

#[cfg(test)]
mod tests;
