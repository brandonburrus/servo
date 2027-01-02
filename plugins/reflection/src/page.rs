//! What `/reflect` shows: what reflection made of the sessions that it read.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use servo_agent_plugin_sdk::helpers::headings::{self, Grouped};
use servo_agent_plugin_sdk::protocol::rpc::SuggestionPlace;
use servo_agent_plugin_sdk::{
    Browser, BrowserCell, BrowserRow, BrowserView, Memories, MemoryBy, Page, PageAction, PageKey,
    PagePart, PastSession, PromptAdornmentSpan, Role, SessionId, display_safe,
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
pub(crate) const PLACE: &str = "place";
pub(crate) const PULL: &str = "pull";

/// The most accepted and declined suggestions that are listed, the latest.
const DECIDED: usize = 20;

/// What takes the secrets out of a text.
pub type Redact = dyn Fn(&str) -> String + Send + Sync;

pub(crate) const HOOK_RUNS: &str = "The command runs once when the model is done, also when no file \
     changed, in the session's sandbox and for at most 30 seconds. What the model committed in that \
     turn is not changed by it.";
pub(crate) const HOOK_MAY_CHANGE: &str = "The project decides what the command does. A later change \
     to the project can change that, and Servo does not ask again.";
pub(crate) const LINE_STAYS: &str = "A model can forget a line, and a hook runs each time. The \
     line stays where it is.";
pub(crate) const FIRST_RULE: &str = "This is the first rule for commands here. Servo then also asks \
     about a command line that it cannot read.";

/// How a lesson stands now, which the owner can have changed in `/memory`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stands {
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
    /// What a new branch for it would be called, when it can go to one.
    pub(crate) branch: Option<String>,
}

/// Where an accepted suggestion goes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Goes {
    pub(crate) to: SuggestionPlace,
    /// The branch of the last accepted one, when it takes more.
    pub(crate) last: Option<String>,
    /// The branch that is checked out.
    pub(crate) open: Option<String>,
}

impl Goes {
    /// Where the next one that the owner can choose is.
    pub(crate) fn next(&self) -> SuggestionPlace {
        match (self.to, &self.last) {
            (SuggestionPlace::NewBranch, Some(_)) => SuggestionPlace::LastBranch,
            (SuggestionPlace::NewBranch | SuggestionPlace::LastBranch, _) => {
                SuggestionPlace::OpenFiles
            }
            _ => SuggestionPlace::NewBranch,
        }
    }

    /// What `Enter` does to `offer`.
    fn accepts(&self, offer: &Offer) -> &'static str {
        match (&offer.branch, self.to) {
            (None, _) => "Accept",
            (_, SuggestionPlace::NewBranch) => "Accept in a new branch",
            (_, SuggestionPlace::LastBranch) => "Accept in your last branch",
            _ => "Accept in your open files",
        }
    }

    /// Each place on a line, with a sign before the one that is chosen.
    fn parts(&self, branch: &str) -> Vec<PagePart> {
        let open = match &self.open {
            Some(open) => format!("On {open}, without a commit"),
            None => "Without a commit".to_owned(),
        };
        let places = [
            (SuggestionPlace::NewBranch, "A new branch", Some(branch)),
            (
                SuggestionPlace::LastBranch,
                "Your last branch",
                self.last.as_deref(),
            ),
            (SuggestionPlace::OpenFiles, "Your open files", Some(&*open)),
        ];
        let mut parts = vec![PagePart::heading("Where it goes")];
        parts.extend(places.into_iter().filter_map(|(to, name, more)| {
            let (sign, role, place) = match to == self.to {
                true => ("\u{203a} ", Role::Prose, Role::Accent),
                false => ("  ", Role::Dim, Role::Dim),
            };
            let more = display_safe(more?).into_owned();
            let spans = vec![
                PromptAdornmentSpan::new(sign, place),
                PromptAdornmentSpan::new(format!("{name:<18}"), role),
                PromptAdornmentSpan::new(more, place),
            ];
            Some(PagePart::Spans { spans })
        }));
        parts.push(PagePart::text(""));
        parts
    }
}

/// What a row is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Of {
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
    goes: Goes,
    redact: Arc<Redact>,
}

/// How long the change that a suggestion would make is good for while nothing says that
/// something is new. To make one runs git and reads files.
const DRAFTS_LAST: Duration = Duration::from_secs(30);

/// The changes that suggestions would make, as they were last made.
pub(crate) struct Drafts {
    since: Instant,
    all: Vec<(Does, Draft, Option<String>)>,
    /// The last branch and the one that is open.
    places: Option<(Option<String>, Option<String>)>,
}

impl Default for Drafts {
    fn default() -> Self {
        Self {
            since: Instant::now(),
            all: Vec::new(),
            places: None,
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

    /// The change that `does` leads to, and the new branch that it could go to.
    async fn of(
        &mut self,
        reflection: &Arc<Reflection>,
        maker: &Maker,
        does: &Does,
    ) -> (Draft, Option<String>) {
        if let Some((_, draft, branch)) = self.all.iter().find(|(known, ..)| known == does) {
            return (draft.clone(), branch.clone());
        }
        let draft = maker.draft(does).await;
        let (own, wanted) = (Arc::clone(reflection), does.clone());
        let branch = tokio::task::spawn_blocking(move || own.new_branch(&wanted));
        let branch = branch.await.ok().flatten();
        self.all.push((does.clone(), draft.clone(), branch.clone()));
        (draft, branch)
    }

    /// The branch that takes more, and the one that is open.
    async fn places(&mut self, reflection: &Arc<Reflection>) -> (Option<String>, Option<String>) {
        if self.places.is_none() {
            let own = Arc::clone(reflection);
            let look = move || (own.last_branch(), own.repository().and_then(|it| it.open()));
            self.places = tokio::task::spawn_blocking(look).await.ok();
        }
        self.places.clone().unwrap_or_default()
    }
}

/// The suggestions of a project, for the page.
#[derive(Default)]
pub(crate) struct Offers {
    pub(crate) shown: Vec<Offer>,
    pub(crate) later: usize,
    pub(crate) files: Option<String>,
    pub(crate) goes: Goes,
}

impl Offers {
    /// What there is now, with the change that each would make.
    pub(crate) async fn read(
        reflection: &Arc<Reflection>,
        maker: &Maker,
        drafts: &mut Drafts,
        to: SuggestionPlace,
    ) -> Self {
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
            let (draft, branch) = drafts.of(reflection, maker, &suggestion.does).await;
            // Somebody did it already, or it holds on this branch.
            if draft != Draft::There {
                let draft = Some(draft);
                offers.shown.push(Offer {
                    suggestion,
                    draft,
                    branch,
                });
            }
        }
        if offers.shown.iter().any(|offer| offer.branch.is_some()) {
            let (last, open) = drafts.places(reflection).await;
            // The last branch can have been merged since it was chosen.
            let is_gone = to == SuggestionPlace::LastBranch && last.is_none();
            let to = if is_gone {
                SuggestionPlace::NewBranch
            } else {
                to
            };
            offers.goes = Goes { to, last, open };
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
                branch: None,
            }));
        }
        offers
    }
}

/// How `outcome` stands, by what the notes say now.
pub(crate) fn stands(outcome: &Outcome, memories: &Memories) -> Stands {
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
            goes: offers.goes,
            redact,
        }
    }

    pub(crate) fn is_same(&self, other: &Self) -> bool {
        self.all == other.all
            && self.spent == other.spent
            && self.held == other.held
            && self.files == other.files
            && self.goes == other.goes
            && self.later == other.later
    }

    fn says(&self, text: &str) -> String {
        (self.redact)(text)
    }

    /// Where an accepted suggestion goes.
    pub(crate) fn goes(&self) -> &Goes {
        &self.goes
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
                            let accepts = self.goes.accepts(offer);
                            let accept = PageAction::new(ACCEPT, Some(PageKey::Enter), accepts);
                            actions.push(accept.with_read_first(true));
                            if offer.branch.is_some() {
                                actions.push(letter(PLACE, 'b', "Put it elsewhere"));
                            }
                        }
                        actions.push(letter(REVIEW, 'r', "Review"));
                        let kind = offer.suggestion.kind();
                        if !matches!(kind, Change::Workflows | Change::Agents | Change::Skills) {
                            actions.push(letter(EDIT, 'e', "Edit"));
                        }
                        actions.push(letter(DECLINE, 'd', "Decline"));
                    }
                    State::Declined => actions.push(letter(TAKE_BACK, 'u', "Take it back")),
                    State::Accepted => {
                        if matches!(offer.suggestion.branch(), Some((_, None))) {
                            actions.push(letter(PULL, 'p', "Create pull request"));
                        }
                        if offer.suggestion.can_undo() {
                            actions.push(letter(TAKE_BACK, 'u', "Undo"));
                        }
                    }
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
                let says = kept_count(pass).unwrap_or_else(|| "nothing to keep".to_owned());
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

    pub(crate) fn page(&self) -> Page {
        let (rows, source) = headings::rows(self.clone(), &Group::ALL.map(Group::title));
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
        if suggestion.state == State::Accepted {
            accepted(parts, suggestion);
        }
        let mut places = match &offer.branch {
            Some(branch) => self.goes.parts(branch),
            None => Vec::new(),
        };
        if let Does::Workflow(flow) = &suggestion.does {
            parts.push(PagePart::text(self.says(&flow.about)));
            parts.append(&mut places);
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
        parts.append(&mut places);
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
            Some(Draft::Config(rule)) if rule.is_first => parts.push(warn(FIRST_RULE)),
            _ => {}
        }
        if let Does::Hook { .. } = &suggestion.does {
            parts.push(PagePart::text(HOOK_RUNS));
            parts.push(PagePart::note(HOOK_MAY_CHANGE));
            if waits && matches!(&suggestion.does, Does::Hook { from: Some(_), .. }) {
                parts.push(PagePart::note(LINE_STAYS));
            }
        }
        if let Some(before) = &suggestion.before {
            parts.push(PagePart::note("Written by the model in a review."));
            parts.push(PagePart::heading("It said before"));
            parts.push(PagePart::text(self.says(&suggest::said_before(before))));
        }
        if let Some((why, other)) = suggestion.does.why() {
            parts.push(PagePart::heading("Why"));
            parts.push(PagePart::text(self.says(&why)));
            if let Some(other) = other {
                parts.push(PagePart::text(self.says(&format!("\"{other}\""))));
            }
            let against = matches!(
                &suggestion.does,
                Does::Remove {
                    because: Because::Against(_),
                    ..
                }
            );
            if waits && against {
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
            let is_open = offer.branch.is_none() || self.goes.to == SuggestionPlace::OpenFiles;
            parts.push(PagePart::note(match (is_open, suggestion.kind()) {
                (false, _) => {
                    "It works once the branch is merged. Your open files stay as they are."
                }
                (true, Change::Workflows) => {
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

/// Where an accepted suggestion went, and what is next.
fn accepted(parts: &mut Vec<PagePart>, suggestion: &Suggestion) {
    let Some((branch, pull)) = suggestion.branch() else {
        return;
    };
    parts.push(PagePart::field("Branch", branch));
    parts.push(PagePart::field(
        "Pull request",
        match pull {
            Some(pull) => pull.url.clone(),
            None => "None yet".to_owned(),
        },
    ));
    parts.push(PagePart::field("Works", "Once the branch is merged"));
    if pull.is_none() {
        parts.push(PagePart::text(""));
        parts.push(PagePart::note(
            "Press p and Servo pushes the branch and writes the text of the pull request.",
        ));
    }
    parts.push(PagePart::text(""));
}

/// Why less was read than there is, when that is known.
fn held(reflection: &Reflection) -> Option<String> {
    match reflection.settings.auto {
        true => reflection.hub.lock().held.clone(),
        false => Some(
            "Reflection is off, so no session is read by itself. Setup turns it on, and \
             /reflect here reads the session that you are in."
                .to_owned(),
        ),
    }
}

fn reading(running: Running, picked: Option<&PastSession>) -> Of {
    // One of another project, or one that was deleted meanwhile.
    let session = picked
        .cloned()
        .unwrap_or_else(|| PastSession::new(running.session, Some(running.title), ""));
    Of::Reading(session, running.doing)
}

/// `2 memories, 1 suggestion`. `None` when nothing was kept.
pub(crate) fn kept_count(pass: &Pass) -> Option<String> {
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
    (!kept.is_empty()).then(|| kept.join(", "))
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

impl Grouped for Look {
    type One = Of;

    fn all(&self) -> &[Of] {
        &self.all
    }

    fn heading(&self, one: &Of) -> &'static str {
        one.group().title()
    }

    fn row(&self, one: &Of) -> BrowserRow {
        self.row(one)
    }

    fn details(&self, one: &Of) -> Vec<PagePart> {
        self.details(one)
    }

    fn has(&self, one: &Of, text: &str) -> bool {
        one.has(text)
    }
}

#[cfg(test)]
mod tests;
