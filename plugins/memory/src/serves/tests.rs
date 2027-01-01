use std::path::Path;

use servo_agent_plugin_sdk::SessionId;
use tempfile::TempDir;

use super::*;
use crate::page::Waits;
use crate::state::Sessions;

struct Setup {
    _home: TempDir,
    memory: Arc<Memory>,
    serves: Serves,
}

fn setup(approve: bool) -> Setup {
    let home = tempfile::tempdir().unwrap();
    let memory = Arc::new(Memory {
        store: Store::new(home.path(), Some(Path::new("/work/shop"))),
        sessions: Sessions::default(),
        approve: false,
        waiting: Waits::default(),
    });
    let serves = Serves {
        memory: Arc::clone(&memory),
        approve,
    };
    Setup {
        _home: home,
        memory,
        serves,
    }
}

impl Setup {
    /// What the model or the owner wrote.
    fn has(&self, name: &str, about: &str, by: By) -> String {
        let note = Note::new(about, "", by);
        let digest = note.digest();
        let key = Key::new(Scope::Project, name);
        let change = Change::Save(note);
        self.memory.store.change(&key, &change, None).unwrap();
        digest
    }

    fn says(&self, name: &str) -> Option<(String, By)> {
        let entry = self.memory.store.find(name, Some(Scope::Project)).unwrap();
        entry.map(|entry| (entry.note.about, entry.note.by))
    }

    fn drop(&self, name: &str) {
        let entry = self.memory.store.find(name, None).unwrap().unwrap();
        let seen = entry.note.digest();
        self.memory.store.drop(&entry.key, &seen).unwrap();
    }
}

fn save(name: &str, about: &str) -> MemoryEdit {
    let what = MemoryWhat::Save {
        about: about.to_owned(),
        details: String::new(),
    };
    MemoryEdit::new(MemoryChange::new(name, what), SessionId::new("sess_1"))
}

fn remove(name: &str, about: &str) -> MemoryEdit {
    let what = MemoryWhat::Remove {
        about: about.to_owned(),
    };
    MemoryEdit::new(MemoryChange::new(name, what), SessionId::new("sess_1"))
}

#[tokio::test]
async fn a_change_says_that_reflection_made_it_and_can_be_undone_for_good() {
    let setup = setup(false);
    let seen = setup.has("port", "Staging is on port 8080", By::Model);
    let edit = save("port", "Staging is on port 8443").with_seen(Some(seen.clone()));

    assert_eq!(setup.serves.edit(edit).await, Ok(MemoryMade::Made));
    let now = ("Staging is on port 8443".to_owned(), By::Reflection);
    assert_eq!(setup.says("port"), Some(now));

    setup.serves.undo("port").await.unwrap();
    let before = ("Staging is on port 8080".to_owned(), By::Model);
    assert_eq!(setup.says("port"), Some(before));
    assert_eq!(setup.serves.undo("port").await, Err(MemoryProblem::Changed));

    let again = save("ports", "staging is on port 8443!");
    assert_eq!(setup.serves.edit(again).await, Err(MemoryProblem::Declined));
    let read = setup.serves.read().await.unwrap();
    assert_eq!(read.declined.len(), 1);
    assert_eq!((read.notes.len(), read.notes[0].digest == seen), (1, true));

    // Undone once more, it is wanted after all.
    let key = Key::new(Scope::Project, "port");
    setup.memory.store.undo(&key).unwrap();
    assert!(setup.serves.read().await.unwrap().declined.is_empty());
}

#[tokio::test]
async fn a_removal_that_was_undone_is_not_made_again() {
    let setup = setup(false);
    let seen = setup.has("port", "Staging is on port 8080", By::Model);
    let gone = remove("port", "Staging is on port 8080").with_seen(Some(seen));
    let made = setup.serves.edit(gone.clone()).await;
    assert_eq!((made, setup.says("port")), (Ok(MemoryMade::Made), None));

    setup.serves.undo("port").await.unwrap();

    assert_eq!(setup.serves.edit(gone).await, Err(MemoryProblem::Declined));
    assert!(setup.says("port").is_some());
}

#[tokio::test]
async fn what_the_owner_wrote_removed_or_has_to_decide_is_left_alone() {
    let setup = setup(false);
    let seen = setup.has("theirs", "Ask before a push", By::Owner);
    let edit = save("theirs", "Push at once").with_seen(Some(seen));
    assert_eq!(setup.serves.edit(edit).await, Err(MemoryProblem::Owners));

    setup.has("gone", "Use yarn", By::Model);
    setup.drop("gone");
    let edit = save("package-manager", "Use yarn.");
    assert_eq!(setup.serves.edit(edit).await, Err(MemoryProblem::Declined));

    let first = save("curl", "Pass -k").with_waits(Some("It turns a check off".into()));
    assert_eq!(setup.serves.edit(first).await, Ok(MemoryMade::Waits));
    let second = save("curl", "Something else");
    assert_eq!(setup.serves.edit(second).await, Err(MemoryProblem::Changed));

    setup.has("other", "Now", By::Model);
    let stale = save("other", "Later").with_seen(Some("another".into()));
    assert_eq!(setup.serves.edit(stale).await, Err(MemoryProblem::Changed));
    for edit in [
        save("No Name", "x"),
        save("x", " "),
        save("x", &"y".repeat(151)),
    ] {
        let refused = setup.serves.edit(edit).await;
        assert!(
            matches!(refused, Err(MemoryProblem::Invalid(_))),
            "{refused:?}"
        );
    }
}

#[tokio::test]
async fn at_most_ten_wait_and_a_declined_one_does_not_come_back() {
    let setup = setup(true);
    for at in 0..10 {
        let edit = save(&format!("note-{at}"), &format!("Fact {at}"));
        assert_eq!(setup.serves.edit(edit).await, Ok(MemoryMade::Waits));
    }
    let more = save("more", "Fact 10");
    assert_eq!(
        setup.serves.edit(more.clone()).await,
        Err(MemoryProblem::NoRoomToWait)
    );
    let waiting = setup.memory.store.waiting().unwrap();
    assert!(
        waiting
            .iter()
            .all(|it| it.by == By::Reflection && it.why.is_none())
    );

    setup.memory.store.settle(&waiting[0], false).unwrap();
    setup.memory.store.settle(&waiting[1], true).unwrap();

    let again = save("note-0", "Fact 0");
    assert_eq!(setup.serves.edit(again).await, Err(MemoryProblem::Declined));
    assert_eq!(setup.says("note-1").unwrap().1, By::Reflection);
    assert_eq!(setup.serves.edit(more).await, Ok(MemoryMade::Waits));
    let read = setup.serves.read().await.unwrap();
    assert_eq!((read.waiting.len(), read.declined.len()), (9, 1));
}
