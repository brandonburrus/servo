//! What `/memory` shows, and what the owner does there.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use servo_agent_sdk::{
    Browser, BrowserCell, BrowserRow, BrowserRowKind, BrowserSource, BrowserView, OpenPage, Page,
    PageAct, PageAction, PageAnswer, PageChoice, PageField, PageKey, PagePart, PageQuestion,
    PromptAdornment, PromptAdornmentEnv, PromptAdornmentSlot, PromptAdornmentSpan, Role, Sheet,
    home_dir, shown_path,
};
use tokio::time::MissedTickBehavior;

use crate::choose::{self, Why};
use crate::note::{ABOUT_CHARS, By, DETAILS_BYTES, Important, Note};
use crate::store::{Change, Entry, Key, Orphan, Problem, Scope, Store, Waiting};
use crate::{Memory, day, store};

/// How often the notes are read again while the page is up.
const REFRESH: Duration = Duration::from_secs(1);

const APPROVE: &str = "approve";
const DECLINE: &str = "decline";
const EDIT: &str = "edit";
const REMOVE: &str = "remove";
const UNDO: &str = "undo";
const MOVE: &str = "move";
const MARK: &str = "mark";
const OPEN: &str = "open";
const ADOPT: &str = "adopt";

pub(crate) type Redact = dyn Fn(&str) -> String + Send + Sync;

/// What the owner is told when a change could not be made.
pub(crate) fn trouble(problem: &Problem) -> String {
    match problem {
        Problem::Unknown => "It is gone already".to_owned(),
        Problem::Changed(_) => "It changed meanwhile, so look at it again".to_owned(),
        Problem::Full(_, most) => format!("There are {most} memories, which is the limit"),
        Problem::NothingBefore => "There is nothing to undo".to_owned(),
        Problem::NoProject => "No project is open".to_owned(),
        Problem::Io(error) => format!("The memories could not be read or written: {error}"),
    }
}

/// One row, and what it stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Of {
    Waits(Box<Waiting>, Option<Entry>),
    Is(Entry, Why),
    Was(Entry),
    Orphan(Orphan),
}

/// The notes as the page has them.
#[derive(Clone)]
pub(crate) struct Look {
    all: Vec<Of>,
    undoable: BTreeSet<Key>,
    project: String,
    /// How many notes there are.
    count: usize,
    titles: Arc<HashMap<String, String>>,
    redact: Arc<Redact>,
}

impl Look {
    pub(crate) fn read(
        store: &Store,
        titles: Arc<HashMap<String, String>>,
        redact: Arc<Redact>,
    ) -> Result<Self, Problem> {
        let entries = store.all()?;
        let uses = store.uses()?;
        let whys = choose::choose(&entries, &uses, store::now());
        let (undoable, removed) = store.past()?;
        let mut all = Vec::new();
        for waiting in store.waiting()? {
            let there = entries.iter().find(|entry| entry.key == waiting.key);
            all.push(Of::Waits(Box::new(waiting), there.cloned()));
        }
        let count = entries.len();
        let is = entries.into_iter().zip(whys);
        all.extend(is.map(|(entry, why)| Of::Is(entry, why)));
        all.extend(removed.into_iter().map(Of::Was));
        all.extend(store.orphans().into_iter().map(Of::Orphan));
        Ok(Self {
            all,
            undoable,
            project: store.project_name().unwrap_or_default(),
            count,
            titles,
            redact,
        })
    }

    fn says(&self, text: &str) -> String {
        (self.redact)(text)
    }

    /// The notes in words, for a surface without pages.
    pub(crate) fn text(&self) -> String {
        let is = self.all.iter().filter_map(|of| match of {
            Of::Is(entry, _) => Some(entry),
            _ => None,
        });
        let mut text = choose::grouped(is);
        let waits = self.all.iter().filter(|of| matches!(of, Of::Waits(..)));
        if let Some(said) = to_approve(waits.count()) {
            text = format!("{said}\n{text}");
        }
        match text.is_empty() {
            true => "No memories yet".to_owned(),
            false => self.says(text.trim()),
        }
    }

    fn row(&self, of: &Of) -> BrowserRow {
        let letter = |id: &str, key: char, label: &str| {
            PageAction::new(id, Some(PageKey::Letter(key)), label)
        };
        let (name, says, mut actions) = match of {
            Of::Waits(waiting, there) => {
                let says = match (&waiting.change, there) {
                    (Change::Remove, _) => "removes it",
                    (_, Some(_)) => "replaces one",
                    (_, None) => "new",
                };
                let approve = PageAction::new(APPROVE, Some(PageKey::Enter), "Approve");
                let mut actions = vec![
                    approve.with_read_first(true),
                    letter(DECLINE, 'd', "Decline"),
                ];
                if matches!(waiting.change, Change::Save(_)) {
                    actions.push(letter(EDIT, 'e', "Edit"));
                }
                (waiting.key.name.clone(), says, actions)
            }
            Of::Is(entry, why) => {
                let important = entry.note.important.is();
                let says = match (important, why) {
                    (true, _) => "important",
                    (false, Why::NotListed) => "not listed",
                    (false, _) => "",
                };
                let mark = if important {
                    "Not important"
                } else {
                    "Important"
                };
                let shift = match entry.key.scope {
                    Scope::Project => "To every project",
                    Scope::Everywhere => "To this project",
                };
                let mut actions = vec![letter(EDIT, 'e', "Edit"), letter(REMOVE, 'd', "Remove")];
                if self.undoable.contains(&entry.key) {
                    actions.push(letter(UNDO, 'u', "Undo"));
                }
                actions.push(letter(MARK, 'i', mark));
                actions.push(letter(MOVE, 'm', shift));
                (entry.key.name.clone(), says, actions)
            }
            Of::Was(entry) => {
                let undo = letter(UNDO, 'u', "Bring back");
                (entry.key.name.clone(), "", vec![undo])
            }
            Of::Orphan(orphan) => {
                let adopt = PageAction::new(ADOPT, Some(PageKey::Enter), "Move here");
                let was = shown_path(&orphan.was, home_dir().as_deref());
                (was, "", vec![adopt])
            }
        };
        if of.session().is_some() {
            actions.push(letter(OPEN, 'o', "Open its session"));
        }
        let name = crate::note::visible(&name);
        BrowserRow::new(self.says(&name), BrowserCell::default(), vec![0])
            .with_id(of.id())
            .with_cells(vec![BrowserCell::new(says, Role::Dim)])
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
        let browser = Browser::new(vec![BrowserView::new("", vec![0])], Vec::new(), rows);
        let empty = vec![
            PagePart::text("No memories yet."),
            PagePart::text(""),
            PagePart::note(
                "Servo saves one when it learns something that a later session would need. \
                 You can also ask for it: remember that staging is on port 8443.",
            ),
        ];
        let title = match self.count {
            0 => "Memory".to_owned(),
            1 => format!("Memory · 1 memory · {}", self.project),
            many => format!("Memory · {many} memories · {}", self.project),
        };
        let source = Rows {
            look: self.clone(),
            of,
        };
        Page::browser(title, browser.with_empty(empty), source)
    }

    /// What there is to read of one row.
    fn details(&self, of: &Of) -> Vec<PagePart> {
        let today = day::today();
        let mut parts = Vec::new();
        match of {
            Of::Waits(waiting, there) => {
                let change = match &waiting.change {
                    Change::Save(note) => {
                        self.note(&mut parts, note);
                        Some(note)
                    }
                    Change::Remove => None,
                };
                if let Some(there) = there {
                    parts.push(PagePart::heading(match change {
                        Some(_) => "It says now",
                        None => "It would be removed. It says now",
                    }));
                    self.note(&mut parts, &there.note);
                }
                if let Some(why) = &waiting.why {
                    let why = self.says(&crate::note::visible(why));
                    let why = PromptAdornmentSpan::new(why, Role::Warn);
                    parts.push(PagePart::text(""));
                    parts.push(PagePart::Spans { spans: vec![why] });
                }
                parts.push(PagePart::text(""));
                if waiting.key.scope == Scope::Everywhere {
                    parts.push(PagePart::field("For", "every project"));
                }
                parts.push(PagePart::field("Asked by", waiting.by.said()));
                if let Some(branch) = change.and_then(|note| note.branch.as_deref()) {
                    parts.push(PagePart::field("Branch", self.says(branch)));
                }
            }
            Of::Is(entry, why) => {
                self.note(&mut parts, &entry.note);
                parts.push(PagePart::text(""));
                parts.push(match said(*why, today) {
                    Some(why) => PagePart::field("Listed", why),
                    None => PagePart::field("Not listed", "others were needed more"),
                });
                if entry.note.important == Important::Reflection {
                    let by = format!("important by {}", By::Reflection.said());
                    parts.push(PagePart::field("Marked", by));
                }
                self.origin(&mut parts, entry);
            }
            Of::Was(entry) => {
                self.note(&mut parts, &entry.note);
                parts.push(PagePart::text(""));
                parts.push(PagePart::field("Removed", day::of(entry.changed, today)));
                self.origin(&mut parts, entry);
            }
            Of::Orphan(orphan) => {
                let many = match orphan.notes {
                    1 => "1 memory belongs".to_owned(),
                    many => format!("{many} memories belong"),
                };
                parts.push(PagePart::text(format!(
                    "{many} to this folder, which is no longer there."
                )));
                parts.push(PagePart::text(""));
                parts.push(PagePart::note(
                    "If the project moved here, its memories can move too.",
                ));
            }
        }
        if let Some(session) = of.session() {
            let title = self.titles.get(session).map_or(session, String::as_str);
            parts.push(PagePart::field("From", self.says(title)));
        }
        parts
    }

    fn note(&self, parts: &mut Vec<PagePart>, note: &Note) {
        parts.push(PagePart::text(self.says(&note.about)));
        if !note.details.is_empty() {
            parts.push(PagePart::text(""));
            parts.push(PagePart::text(self.says(&note.details)));
        }
    }

    fn origin(&self, parts: &mut Vec<PagePart>, entry: &Entry) {
        let note = &entry.note;
        let by = match &note.saved {
            Some(saved) => format!(
                "by {} on {}",
                note.by.said(),
                day::written(saved, day::today())
            ),
            None => format!("by {}", note.by.said()),
        };
        parts.push(PagePart::field("Saved", self.says(&by)));
        if let Some(project) = &note.project {
            parts.push(PagePart::field("In", self.says(project)));
        }
        if let Some(branch) = &note.branch {
            parts.push(PagePart::field("Branch", self.says(branch)));
        }
    }
}

/// Why a note is listed. `None` when it is not.
fn said(why: Why, today: jiff::civil::Date) -> Option<String> {
    Some(match why {
        Why::AllFit => "all of them fit".to_owned(),
        Why::Yours => "yours".to_owned(),
        Why::Important => "important".to_owned(),
        Why::Lately { read: true, at } => format!("read on {}", day::of(at, today)),
        Why::Lately { read: false, at } => format!("changed on {}", day::of(at, today)),
        Why::Needed { sessions: 1, at } => {
            format!("needed in 1 session, on {}", day::of(at, today))
        }
        Why::Needed { sessions, at } => {
            format!(
                "needed in {sessions} sessions, last on {}",
                day::of(at, today)
            )
        }
        Why::New => "new".to_owned(),
        Why::Unseen => "not seen for a while".to_owned(),
        Why::NotListed => return None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Waits,
    Project,
    Everywhere,
    Removed,
    Orphans,
}

impl Group {
    const ALL: [Self; 5] = [
        Self::Waits,
        Self::Project,
        Self::Everywhere,
        Self::Removed,
        Self::Orphans,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Waits => "To approve",
            Self::Project => "This project",
            Self::Everywhere => "In every project",
            Self::Removed => "Removed",
            Self::Orphans => "From a folder that is gone",
        }
    }
}

impl Of {
    fn group(&self) -> Group {
        match self {
            Self::Waits(..) => Group::Waits,
            Self::Is(entry, _) => match entry.key.scope {
                Scope::Project => Group::Project,
                Scope::Everywhere => Group::Everywhere,
            },
            Self::Was(_) => Group::Removed,
            Self::Orphan(_) => Group::Orphans,
        }
    }

    /// A note keeps its row when it changes, so that the owner stays on it.
    fn id(&self) -> String {
        match self {
            Self::Waits(waiting, _) => format!("waits:{}", waiting.key.id()),
            Self::Is(entry, _) => format!("is:{}", entry.key.id()),
            Self::Was(entry) => format!("was:{}", entry.key.id()),
            Self::Orphan(orphan) => format!("orphan:{}", orphan.folder.display()),
        }
    }

    fn session(&self) -> Option<&str> {
        match self {
            Self::Waits(waiting, _) => waiting.session.as_deref(),
            Self::Is(entry, _) | Self::Was(entry) => entry.note.session.as_deref(),
            Self::Orphan(_) => None,
        }
    }

    /// Whether it says `text`, which is in lower case.
    fn has(&self, text: &str) -> bool {
        let note_has = |note: &Note| {
            let has = |said: &str| said.to_lowercase().contains(text);
            has(&note.about) || has(&note.details)
        };
        let named = |key: &Key| key.name.contains(text);
        match self {
            Self::Waits(waiting, there) => {
                named(&waiting.key)
                    || matches!(&waiting.change, Change::Save(note) if note_has(note))
                    || there.as_ref().is_some_and(|there| note_has(&there.note))
            }
            Self::Is(entry, _) | Self::Was(entry) => named(&entry.key) || note_has(&entry.note),
            Self::Orphan(orphan) => orphan.was.to_string_lossy().to_lowercase().contains(text),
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

/// The text of a note in the owner's editor: the fact, an empty line, and the details.
fn draft(note: &Note) -> String {
    match note.details.is_empty() {
        true => format!("{}\n", note.about),
        false => format!("{}\n\n{}\n", note.about, note.details),
    }
}

/// `text` as it came back from the editor, or what is wrong with it.
fn drafted(text: &str) -> Result<Note, String> {
    let text = text.trim();
    let (about, details) = text.split_once('\n').unwrap_or((text, ""));
    let length = about.trim().chars().count();
    if length > ABOUT_CHARS {
        return Err(format!(
            "The first line says the fact. It has {length} characters, and {ABOUT_CHARS} is the \
             most."
        ));
    }
    let note = Note::new(about, details, By::Owner);
    if note.about.is_empty() {
        return Err("The first line says the fact, and it is empty.".to_owned());
    }
    if note.details.len() > DETAILS_BYTES {
        return Err(format!(
            "What follows the first line has {} bytes, and {DETAILS_BYTES} is the most.",
            note.details.len()
        ));
    }
    Ok(note)
}

/// The page while it is up.
struct Up<'a> {
    page: Box<dyn OpenPage>,
    memory: &'a Arc<Memory>,
    look: Look,
}

/// Do what the owner asks for on `page`, which shows `look`, until they close it or want to
/// see a session, whose id this returns.
pub(crate) async fn attend(
    page: Box<dyn OpenPage>,
    memory: &Arc<Memory>,
    look: Look,
) -> Option<String> {
    let mut tick = tokio::time::interval(REFRESH);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    tick.reset();
    let mut up = Up { page, memory, look };
    loop {
        let act = tokio::select! {
            act = up.page.next() => act?,
            _ = tick.tick() => {
                up.refresh().await;
                continue;
            }
        };
        if act.action == OPEN {
            let of = up.of(&act);
            if let Some(session) = of.as_ref().and_then(Of::session) {
                return Some(session.to_owned());
            }
            continue;
        }
        if let Some(of) = up.of(&act) {
            let said = up.act(&act.action, &of).await;
            up.refresh().await;
            if let Some(said) = said {
                up.page.say(&said);
            }
        }
    }
}

impl Up<'_> {
    fn of(&self, act: &PageAct) -> Option<Of> {
        let id = act.row()?;
        self.look.all.iter().find(|of| of.id() == id).cloned()
    }

    /// Show the notes as they are now. What is up stays when they cannot be read.
    async fn refresh(&mut self) {
        let (titles, redact) = (Arc::clone(&self.look.titles), Arc::clone(&self.look.redact));
        let look = self.with(move |store| Look::read(store, titles, redact));
        let Ok(look) = look.await else {
            return;
        };
        if look.all != self.look.all || look.undoable != self.look.undoable {
            self.memory.waiting.set(&look);
            self.page.show(look.page());
            self.look = look;
        }
    }

    /// Run `work`, which waits for a lock and for the disk, where that holds up nothing.
    async fn with<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Store) -> Result<T, Problem> + Send + 'static,
    ) -> Result<T, String> {
        let memory = Arc::clone(self.memory);
        match tokio::task::spawn_blocking(move || work(&memory.store)).await {
            Ok(done) => done.map_err(|problem| trouble(&problem)),
            Err(error) => Err(format!("It stopped: {error}")),
        }
    }

    /// Do `action` to `of`, and say what came of it.
    async fn act(&mut self, action: &str, of: &Of) -> Option<String> {
        let done = match (action, of.clone()) {
            (EDIT, of) => return self.edit(&of).await,
            (APPROVE, Of::Waits(waiting, _)) => {
                let said = format!("Approved {}", waiting.key.name);
                self.with(move |store| store.settle(&waiting, true))
                    .await
                    .map(|()| said)
            }
            (DECLINE, Of::Waits(waiting, _)) => {
                let said = format!("Declined {}", waiting.key.name);
                self.with(move |store| store.settle(&waiting, false))
                    .await
                    .map(|()| said)
            }
            (REMOVE, Of::Is(entry, _)) => {
                let said = format!("Removed {}, and u brings it back", entry.key.name);
                let seen = entry.note.digest();
                self.with(move |store| store.drop(&entry.key, &seen))
                    .await
                    .map(|()| said)
            }
            (UNDO, Of::Is(entry, _) | Of::Was(entry)) => {
                let said = format!("Undid the last change to {}", entry.key.name);
                self.with(move |store| store.undo(&entry.key))
                    .await
                    .map(|()| said)
            }
            (MARK, Of::Is(entry, _)) => {
                let important = !entry.note.important.is();
                let said = match important {
                    true => format!("{} is important", entry.key.name),
                    false => format!("{} is not important", entry.key.name),
                };
                self.with(move |store| store.mark(&entry.key, important))
                    .await
                    .map(|()| said)
            }
            (MOVE, Of::Is(entry, _)) => {
                let moved = self.with(move |store| match store.shift(&entry.key) {
                    Err(Problem::Changed(Some(_))) => Ok(Err(entry.key.name)),
                    moved => moved.map(Ok),
                });
                moved.await.map(|moved| match moved {
                    Ok(key) if key.scope == Scope::Everywhere => {
                        format!("{} is for every project now", key.name)
                    }
                    Ok(key) => format!("{} is for this project now", key.name),
                    Err(name) => format!("There is another memory called {name} there"),
                })
            }
            (ADOPT, Of::Orphan(orphan)) => {
                let left = self.with(move |store| store.adopt(&orphan)).await;
                left.map(|left| match left {
                    0 => "Moved them here".to_owned(),
                    1 => "Moved them here, but 1 whose name is taken".to_owned(),
                    many => format!("Moved them here, but {many} whose names are taken"),
                })
            }
            _ => return None,
        };
        Some(done.unwrap_or_else(|why| self.look.says(&why)))
    }

    /// Have the owner edit a note, or one that waits, which makes it theirs.
    async fn edit(&self, of: &Of) -> Option<String> {
        let (key, note, mut seen) = match of {
            Of::Waits(waiting, there) => match &waiting.change {
                Change::Save(note) => (&waiting.key, note, there.as_ref()),
                Change::Remove => return None,
            },
            Of::Is(entry, _) => (&entry.key, &entry.note, Some(entry)),
            Of::Was(_) | Of::Orphan(_) => return None,
        };
        let name = &key.name;
        let before = draft(note);
        let mut text = before.clone();
        let mut newer;
        loop {
            let field = PageField::new(text.clone()).with_lines(true);
            let question = PageQuestion::new(format!("Edit {name}")).with_field(Some(field));
            let Some(PageAnswer::Typed(typed)) = self.page.ask(question).await else {
                return None;
            };
            if typed.trim() == before.trim() {
                return Some(format!("{name} is as it was"));
            }
            text = typed;
            let edited = match drafted(&text) {
                Ok(edited) => edited,
                Err(why) => match self.choose(name, &why, "Edit again").await {
                    true => continue,
                    false => return Some(format!("{name} is as it was")),
                },
            };
            let important = seen.map_or(note.important, |there| there.note.important);
            let edited = Note {
                saved: Some(day::today().to_string()),
                important,
                by: By::Owner,
                about: edited.about,
                details: edited.details,
                ..note.clone()
            };
            let digest = seen.map(|there| there.note.digest());
            let (of, change) = (key.clone(), Change::Save(edited));
            let done =
                self.with(
                    move |store| match store.change(&of, &change, digest.as_deref()) {
                        Err(Problem::Changed(there)) => Ok(Err(there)),
                        done => done.map(Ok),
                    },
                );
            match done.await {
                Ok(Ok(_)) => return Some(format!("Saved {name}, which is yours now")),
                Ok(Err(there)) => {
                    newer = there;
                    seen = newer.as_deref();
                    let why = match seen {
                        Some(there) => format!(
                            "It changed while you edited it. It says now:\n\n{}",
                            self.look.says(&draft(&there.note))
                        ),
                        None => "It was removed while you edited it.".to_owned(),
                    };
                    if !self.choose(name, &why, "Go on with yours").await {
                        return Some(format!("{name} is as it was"));
                    }
                }
                Err(why) => return Some(self.look.says(&why)),
            }
        }
    }

    /// Say `why` an edit was not taken. Whether to go on with it.
    async fn choose(&self, name: &str, why: &str, on: &str) -> bool {
        let question = PageQuestion::new(format!("{name} is not saved"))
            .with_text(vec![PagePart::text(why)])
            .with_choices(vec![PageChoice::new(on), PageChoice::new("Drop your edit")]);
        self.page.ask(question).await == Some(PageAnswer::Chosen(0))
    }
}

/// How many changes wait for the owner, for the line under the prompt. It is drawn many
/// times a second, so it is kept.
#[derive(Debug, Default)]
pub(crate) struct Waits(AtomicUsize);

impl Waits {
    /// Count what waits in `store` now.
    pub(crate) fn count(&self, store: &Store) {
        if let Ok(waiting) = store.waiting() {
            self.0.store(waiting.len(), Ordering::Relaxed);
        }
    }

    fn set(&self, look: &Look) {
        let waits = look.all.iter().filter(|of| matches!(of, Of::Waits(..)));
        self.0.store(waits.count(), Ordering::Relaxed);
    }
}

fn to_approve(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("1 memory to approve".to_owned()),
        many => Some(format!("{many} memories to approve")),
    }
}

/// `2 memories to approve, review them with /memory`, under the prompt.
pub(crate) struct ToApprove(pub(crate) Arc<Memory>);

impl PromptAdornment for ToApprove {
    fn id(&self) -> &str {
        "to-approve"
    }

    fn slot(&self) -> PromptAdornmentSlot {
        PromptAdornmentSlot::BelowLeft
    }

    fn render(&self, _: &PromptAdornmentEnv<'_>) -> Option<Vec<PromptAdornmentSpan>> {
        let count = self.0.waiting.0.load(Ordering::Relaxed);
        let said = to_approve(count)?;
        let them = if count == 1 { "it" } else { "them" };
        Some(vec![
            PromptAdornmentSpan::new(said, Role::Warn),
            PromptAdornmentSpan::new(format!(", review {them} with "), Role::Dim),
            PromptAdornmentSpan::new("/memory", Role::Accent),
        ])
    }
}

#[cfg(test)]
pub(crate) mod tests;
