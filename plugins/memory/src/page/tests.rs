use std::collections::VecDeque;
use std::path::Path;
use std::sync::Mutex;

use async_trait::async_trait;
use servo_agent_plugin_sdk::PageContent;
use tempfile::TempDir;

use servo_agent_plugin_sdk::{BrowserRowKind, Sheet};

use super::*;
use crate::state::Sessions;

pub(crate) fn memory(home: &TempDir) -> Arc<Memory> {
    Arc::new(Memory {
        store: Store::new(home.path(), Some(Path::new("/work/shop"))),
        sessions: Sessions::default(),
        approve: false,
        waiting: Waits::default(),
    })
}

fn here(name: &str) -> Key {
    Key::new(Scope::Project, name)
}

pub(crate) fn note(about: &str, details: &str) -> Note {
    Note {
        saved: Some("2026-12-27".into()),
        session: Some("sess_1".into()),
        branch: Some("fix/port".into()),
        ..Note::new(about, details, By::Model)
    }
}

pub(crate) fn save(memory: &Memory, key: &Key, note: Note) {
    let there = memory.store.find(&key.name, Some(key.scope)).unwrap();
    let seen = there.map(|entry| entry.note.digest());
    memory
        .store
        .change(key, &Change::Save(note), seen.as_deref())
        .unwrap();
}

fn look(memory: &Memory) -> Look {
    let titles = HashMap::from([("sess_1".to_owned(), "Swap the proxy".to_owned())]);
    let redact: Arc<Redact> = Arc::new(|text: &str| text.replace("hunter2", "[redacted]"));
    Look::read(&memory.store, Arc::new(titles), redact).unwrap()
}

/// Each row of `page` with its cell and its actions, and a heading by itself.
pub(crate) fn rows(page: &Page) -> Vec<String> {
    let PageContent::Browser { browser, .. } = &page.content else {
        panic!("it is a page to look through");
    };
    let row = |row: &BrowserRow| match row.kind {
        BrowserRowKind::Label => row.text.clone(),
        _ => {
            let does: Vec<&str> = row.actions.iter().map(|does| does.label.as_str()).collect();
            format!(
                "- {} | {} | {}",
                row.text,
                row.cells[0].text,
                does.join(", ")
            )
        }
    };
    browser.rows.iter().map(row).collect()
}

/// What stands beside the row `text` of `look`, a line for each part.
fn beside(look: &Look, id: &str) -> Vec<String> {
    let of = look.all.iter().find(|of| of.id() == id).expect("the row");
    let parts = look.details(of).into_iter();
    parts
        .map(|part| match part {
            PagePart::Text { text, .. } | PagePart::Note { text } => text,
            PagePart::Heading { text, .. } => format!("# {text}"),
            PagePart::Field { name, value, .. } => format!("{name}: {value}"),
            other => panic!("{other:?}"),
        })
        .collect()
}

/// An owner who does what a test says, in order, and then closes the page.
#[derive(Clone, Default)]
pub(crate) struct Person(Arc<Script>);

#[derive(Default)]
struct Script {
    acts: Mutex<VecDeque<PageAct>>,
    answers: Mutex<VecDeque<Answers>>,
    asked: Mutex<Vec<String>>,
    said: Mutex<Vec<String>>,
}

type Answers = Box<dyn FnOnce(PageQuestion) -> Option<PageAnswer> + Send>;

impl Person {
    pub(crate) fn does(self, action: &str, row: &str) -> Self {
        let act = PageAct::new(action, vec![row.to_owned()]);
        self.0.acts.lock().unwrap().push_back(act);
        self
    }

    fn answers(
        self,
        answer: impl FnOnce(PageQuestion) -> Option<PageAnswer> + Send + 'static,
    ) -> Self {
        self.0.answers.lock().unwrap().push_back(Box::new(answer));
        self
    }

    /// Leaves `text` in the editor.
    fn types(self, text: &str) -> Self {
        let text = text.to_owned();
        self.answers(move |_| Some(PageAnswer::Typed(text)))
    }

    fn picks(self, choice: usize) -> Self {
        self.answers(move |_| Some(PageAnswer::Chosen(choice)))
    }

    /// What the page said when it was all done.
    async fn at(self, memory: &Arc<Memory>) -> Vec<String> {
        let page = Box::new(self.clone());
        assert_eq!(attend(page, memory, look(memory)).await, None);
        let said = self.0.said.lock().unwrap().clone();
        assert!(self.0.answers.lock().unwrap().is_empty(), "{said:?}");
        said
    }

    fn asked(&self) -> Vec<String> {
        self.0.asked.lock().unwrap().clone()
    }
}

#[async_trait]
impl OpenPage for Person {
    async fn next(&self) -> Option<PageAct> {
        self.0.acts.lock().unwrap().pop_front()
    }

    async fn ask(&self, question: PageQuestion) -> Option<PageAnswer> {
        let text = question.text.iter().map(|part| match part {
            PagePart::Text { text, .. } => text.clone(),
            other => panic!("{other:?}"),
        });
        let asked = format!("{}: {}", question.title, text.collect::<String>());
        self.0.asked.lock().unwrap().push(asked);
        let answer = self.0.answers.lock().unwrap().pop_front();
        answer.expect("an answer")(question)
    }

    fn show(&self, _: Page) {}

    fn say(&self, text: &str) {
        self.0.said.lock().unwrap().push(text.to_owned());
    }
}

fn text_of(memory: &Memory, name: &str) -> String {
    let there = memory.store.find(name, None).unwrap();
    there.map_or_else(|| "gone".to_owned(), |entry| draft(&entry.note))
}

#[test]
fn the_page_has_what_waits_first_and_what_was_removed_last() {
    let home = tempfile::tempdir().unwrap();
    let memory = memory(&home);
    let empty = look(&memory);
    assert!(rows(&empty.page()).is_empty());
    assert_eq!(
        (empty.page().title.as_str(), empty.text().as_str()),
        ("Memory", "No memories yet")
    );

    save(&memory, &here("port"), note("Staging is on port 8080", ""));
    save(&memory, &here("old"), note("Not any more", ""));
    let short = Key::new(Scope::Everywhere, "short");
    save(&memory, &short, note("Likes short replies", ""));
    let store = &memory.store;
    let seen = note("Not any more", "").digest();
    store
        .change(&here("old"), &Change::Remove, Some(&seen))
        .unwrap();
    store.mark(&short, true).unwrap();
    let change = Change::Save(note(
        "Staging is on port 8443",
        "The proxy moved.\n\nTwice.",
    ));
    let seen = note("Staging is on port 8080", "").digest();
    store.wait(&here("port"), &change, Some(&seen)).unwrap();
    let new = Change::Save(note("A new one", ""));
    store
        .wait(&Key::new(Scope::Everywhere, "fresh"), &new, None)
        .unwrap();

    let look = look(&memory);
    let page = look.page();
    assert_eq!(page.title, "Memory");
    let PageContent::Browser { browser, .. } = page.content else {
        panic!("it is no page to look through");
    };
    assert_eq!(browser.facts[0].text, "2 memories · shop");
    assert_eq!(
        rows(&look.page()),
        [
            "To approve",
            "- port | replaces one | Approve, Decline, Edit, Open its session",
            "- fresh | new | Approve, Decline, Edit, Open its session",
            "This project",
            "- port |  | Edit, Remove, Undo, Important, To every project, Open its session",
            "In every project",
            "- short | important | Edit, Remove, Undo, Not important, To this project, Open its session",
            "Removed",
            "- old |  | Bring back, Open its session",
        ]
    );
    assert_eq!(
        beside(&look, "waits:port"),
        [
            "Staging is on port 8443",
            "",
            "The proxy moved.\n\nTwice.",
            "# It says now",
            "Staging is on port 8080",
            "",
            "Asked by: the model",
            "Branch: fix/port",
            "From: Swap the proxy",
        ]
    );
    assert!(beside(&look, "waits:everywhere/fresh").contains(&"For: every project".to_owned()));
    let is = beside(&look, "is:port");
    assert_eq!(is[0], "Staging is on port 8080");
    assert_eq!(is[2], "Listed: all of them fit");
    assert!(is[3].starts_with("Saved: by the model on Dec 27"), "{is:?}");
    assert!(beside(&look, "was:old")[2].starts_with("Removed: "));
    assert_eq!(
        look.text(),
        "2 memories to approve\n\nThis project:\n- port: Staging is on port 8080\n\n\
         In every project:\n- short: Likes short replies"
    );

    let PageContent::Browser { sheets, .. } = look.page().content else {
        panic!("it is a page to look through");
    };
    assert_eq!(sheets.find("PROXY"), [1]);
    assert_eq!(sheets.find("port"), [1, 4]);
    assert!(sheets.read(0, Sheet::Details).is_empty());
    assert!(!sheets.read(1, Sheet::Details).is_empty());
}

#[test]
fn only_what_the_owner_read_to_the_end_is_approved() {
    let home = tempfile::tempdir().unwrap();
    let memory = memory(&home);
    let change = Change::Save(note("A fact", ""));
    memory.store.wait(&here("a"), &change, None).unwrap();
    let page = look(&memory).page();
    let PageContent::Browser { browser, .. } = &page.content else {
        panic!("it is a page to look through");
    };
    let first: Vec<_> = browser.rows[1]
        .actions
        .iter()
        .filter(|does| does.read_first)
        .map(|does| (does.key, does.label.as_str()))
        .collect();
    assert_eq!(first, [(Some(PageKey::Enter), "Approve")]);
}

#[tokio::test]
async fn the_owner_approves_and_declines() {
    let home = tempfile::tempdir().unwrap();
    let memory = memory(&home);
    for name in ["a", "b"] {
        let change = Change::Save(note("A fact", ""));
        memory.store.wait(&here(name), &change, None).unwrap();
    }
    memory.waiting.count(&memory.store);
    let line = ToApprove(Arc::clone(&memory));
    let env = PromptAdornmentEnv::new("/", "model");
    let says = || {
        let spans = line.render(&env)?.into_iter();
        Some(spans.map(|span| span.text).collect::<String>())
    };
    assert_eq!(
        says().as_deref(),
        Some("2 memories to approve, review them with /memory")
    );
    assert_eq!(
        (line.id(), line.slot()),
        ("to-approve", PromptAdornmentSlot::BelowLeft)
    );
    let said = Person::default().does(APPROVE, "waits:a").at(&memory).await;
    assert_eq!(said, ["Approved a"]);
    assert_eq!(
        says().as_deref(),
        Some("1 memory to approve, review it with /memory")
    );
    // The first one is gone from the page by then.
    let said = Person::default()
        .does(DECLINE, "waits:b")
        .does(DECLINE, "waits:b")
        .at(&memory)
        .await;
    assert_eq!(said, ["Declined b"]);
    assert_eq!(says(), None);
    assert_eq!(text_of(&memory, "a"), "A fact\n");
    assert_eq!(text_of(&memory, "b"), "gone");
}

#[tokio::test]
async fn the_owner_removes_marks_and_moves_and_undoes_it() {
    let home = tempfile::tempdir().unwrap();
    let memory = memory(&home);
    save(&memory, &here("a"), note("A fact", ""));
    let said = Person::default()
        .does(REMOVE, "is:a")
        .does(UNDO, "was:a")
        .does(MARK, "is:a")
        .does(MOVE, "is:a")
        .does(MARK, "is:everywhere/a")
        .does(APPROVE, "is:everywhere/a")
        .at(&memory)
        .await;
    assert_eq!(
        said,
        [
            "Removed a, and u brings it back",
            "Undid the last change to a",
            "a is important",
            "a is for every project now",
            "a is not important",
        ]
    );
    save(&memory, &here("a"), note("Another", ""));
    let said = Person::default()
        .does(MOVE, "is:a")
        .does(REMOVE, "is:a")
        .does(MOVE, "is:everywhere/a")
        .at(&memory)
        .await;
    assert_eq!(said[0], "There is another memory called a there");
    assert_eq!(said[2], "a is for this project now");
}

#[tokio::test]
async fn a_note_that_the_owner_edits_is_theirs() {
    let home = tempfile::tempdir().unwrap();
    let memory = memory(&home);
    save(&memory, &here("a"), note("A fact", "why"));
    memory.store.mark(&here("a"), true).unwrap();
    let person = Person::default().does(EDIT, "is:a").answers(|question| {
        let field = question.field.expect("a field");
        assert!(field.lines);
        Some(PageAnswer::Typed(field.text + "\nand more\n"))
    });
    assert_eq!(person.at(&memory).await, ["Saved a, which is yours now"]);
    let there = memory.store.find("a", None).unwrap().unwrap().note;
    assert_eq!(
        (there.about.as_str(), there.details.as_str()),
        ("A fact", "why\n\nand more")
    );
    assert_eq!((there.by, there.important.is()), (By::Owner, true));
    assert_eq!(there.session.as_deref(), Some("sess_1"));

    let same = Person::default()
        .does(EDIT, "is:a")
        .types("A fact\n\nwhy\n\nand more")
        .does(EDIT, "is:a")
        .answers(|_| None);
    assert_eq!(same.at(&memory).await, ["a is as it was"]);

    // One that waits is saved as the owner left it, without another question.
    let change = Change::Save(note("Asked for", ""));
    memory.store.wait(&here("b"), &change, None).unwrap();
    let person = Person::default().does(EDIT, "waits:b").types("Better");
    assert_eq!(person.at(&memory).await, ["Saved b, which is yours now"]);
    assert_eq!(text_of(&memory, "b"), "Better\n");
    assert!(memory.store.waiting().unwrap().is_empty());
}

#[tokio::test]
async fn an_edit_that_cannot_be_saved_is_not_lost() {
    let home = tempfile::tempdir().unwrap();
    let memory = memory(&home);
    save(&memory, &here("a"), note("A fact", ""));
    let long = "x".repeat(151);
    let kept = long.clone();
    let person = Person::default()
        .does(EDIT, "is:a")
        .types(&long)
        .picks(0)
        .answers(move |question| {
            assert_eq!(question.field.expect("a field").text, kept);
            Some(PageAnswer::Typed("\u{200b}".into()))
        })
        .picks(0)
        .types(&format!("ok\n{}", "y".repeat(5000)))
        .picks(1);
    assert_eq!(person.clone().at(&memory).await, ["a is as it was"]);
    let asked = person.asked();
    assert!(asked[1].contains("a is not saved: ") && asked[1].contains("has 151 characters"));
    assert!(asked[3].contains("it is empty"), "{asked:?}");
    assert!(asked[5].contains("5000 bytes"), "{asked:?}");

    for (choice, left) in [(1, "By another\n"), (0, "Mine\n")] {
        save(&memory, &here("a"), note("A fact", ""));
        let other = Arc::clone(&memory);
        let person = Person::default().does(EDIT, "is:a").answers(move |_| {
            save(&other, &here("a"), note("By another", ""));
            Some(PageAnswer::Typed("Mine".into()))
        });
        let mut person = person.picks(choice);
        if choice == 0 {
            person = person.types("Mine");
        }
        person.clone().at(&memory).await;
        assert!(person.asked()[1].contains("It says now:\n\nBy another"));
        assert_eq!(text_of(&memory, "a"), left);
    }
}

#[tokio::test]
async fn the_page_opens_the_session_a_note_came_from() {
    let home = tempfile::tempdir().unwrap();
    let memory = memory(&home);
    save(&memory, &here("a"), note("The password is hunter2", ""));
    save(&memory, &here("b"), Note::new("By hand", "", By::Owner));
    assert_eq!(
        beside(&look(&memory), "is:a")[0],
        "The password is [redacted]"
    );
    let person = Person::default().does(OPEN, "is:b").does(OPEN, "is:a");
    let session = attend(Box::new(person), &memory, look(&memory)).await;
    assert_eq!(session.as_deref(), Some("sess_1"));
}

#[tokio::test]
async fn the_notes_of_a_folder_that_is_gone_can_move_here() {
    let home = tempfile::tempdir().unwrap();
    let memory = memory(&home);
    let gone = home.path().join("gone");
    let old = Store::new(home.path(), Some(&gone));
    let change = Change::Save(note("From before", ""));
    old.change(&here("a"), &change, None).unwrap();
    let look = look(&memory);
    let orphan = look.all[0].id();
    let row = format!("- {} |  | Move here", gone.display());
    assert_eq!(
        rows(&look.page()),
        ["From a folder that is gone".to_owned(), row]
    );
    assert!(beside(&look, &orphan)[0].starts_with("1 memory belongs to this folder"));
    let said = Person::default().does(ADOPT, &orphan).at(&memory).await;
    assert_eq!(said, ["Moved them here"]);
    assert_eq!(text_of(&memory, "a"), "From before\n");
}

#[test]
fn every_reason_and_every_trouble_has_words() {
    let today = jiff::civil::Date::constant(2026, 12, 28);
    let says = |why| said(why, today).unwrap_or_default();
    assert_eq!(says(Why::Yours), "yours");
    assert_eq!(says(Why::Important), "important");
    let needed = |sessions| says(Why::Needed { sessions, at: 0 });
    assert!(needed(1).starts_with("needed in 1 session, on "));
    assert!(needed(4).starts_with("needed in 4 sessions, last on "));
    assert!(says(Why::Lately { read: true, at: 0 }).starts_with("read on "));
    assert!(says(Why::Lately { read: false, at: 0 }).starts_with("changed on "));
    assert_eq!(
        (says(Why::New), says(Why::Unseen)),
        ("new".into(), "not seen for a while".into())
    );
    assert_eq!(said(Why::NotListed, today), None);
    for problem in [
        Problem::Unknown,
        Problem::Changed(None),
        Problem::Full(Scope::Project, 500),
        Problem::NothingBefore,
        Problem::NoProject,
        Problem::Io(std::io::Error::other("no")),
    ] {
        assert!(!trouble(&problem).is_empty());
    }
}

#[tokio::test]
async fn the_page_says_that_reflection_marked_a_note() {
    let home = tempfile::tempdir().unwrap();
    let memory = memory(&home);
    let change = Change::Save(note("No releases until January", ""));
    memory.store.change(&here("freeze"), &change, None).unwrap();
    memory.store.mark_reflected(&here("freeze")).unwrap();
    let look = look(&memory);
    let said = beside(&look, "is:freeze").join("\n");
    assert!(said.contains("Marked: important by Reflection"), "{said}");
}
