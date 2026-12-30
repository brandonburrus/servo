use std::os::unix::fs::{PermissionsExt as _, symlink};

use tempfile::TempDir;

use super::*;

fn home() -> TempDir {
    tempfile::tempdir().expect("a folder")
}

fn at(home: &TempDir, project: &str) -> Store {
    Store::new(home.path(), Some(Path::new(project)))
}

fn note(about: &str) -> Note {
    Note::new(about, "", By::Model)
}

fn here(name: &str) -> Key {
    Key::new(Scope::Project, name)
}

fn everywhere(name: &str) -> Key {
    Key::new(Scope::Everywhere, name)
}

/// Save `about`, whatever is there now.
fn save(store: &Store, key: &Key, about: &str) {
    let there = store.find(&key.name, Some(key.scope)).unwrap();
    let seen = there.map(|entry| entry.note.digest());
    let change = Change::Save(note(about));
    store.change(key, &change, seen.as_deref()).unwrap();
}

fn remove(store: &Store, key: &Key) {
    let there = store.find(&key.name, Some(key.scope)).unwrap().unwrap();
    let seen = there.note.digest();
    store.change(key, &Change::Remove, Some(&seen)).unwrap();
}

fn said(store: &Store) -> Vec<(String, String)> {
    let all = store.all().unwrap();
    all.into_iter()
        .map(|entry| (entry.key.id(), entry.note.about))
        .collect()
}

fn pairs(of: &[(&str, &str)]) -> Vec<(String, String)> {
    of.iter()
        .map(|(id, about)| ((*id).to_owned(), (*about).to_owned()))
        .collect()
}

#[test]
fn a_project_has_its_own_notes_and_those_for_every_project() {
    let home = home();
    let (one, two) = (at(&home, "/work/one"), at(&home, "/work/two"));
    assert!(one.all().unwrap().is_empty());
    save(&one, &here("b"), "in one");
    save(&one, &here("a"), "also in one");
    save(&one, &everywhere("a"), "in all");
    save(&two, &here("b"), "in two");

    assert_eq!(
        said(&one),
        pairs(&[
            ("a", "also in one"),
            ("b", "in one"),
            ("everywhere/a", "in all")
        ])
    );
    assert_eq!(
        said(&two),
        pairs(&[("b", "in two"), ("everywhere/a", "in all")])
    );
    let found = |store: &Store, scope| store.find("a", scope).unwrap().unwrap().note.about;
    assert_eq!(found(&one, None), "also in one");
    assert_eq!(found(&one, Some(Scope::Everywhere)), "in all");
    assert_eq!(found(&two, None), "in all");

    let none = Store::new(home.path(), None);
    assert_eq!(said(&none), pairs(&[("everywhere/a", "in all")]));
    let refused = none.change(&here("x"), &Change::Save(note("x")), None);
    assert!(matches!(refused, Err(Problem::NoProject)));
    assert!(none.uses().unwrap().is_empty());
}

#[test]
fn only_the_owner_can_open_what_is_written() {
    let home = home();
    let store = at(&home, "/work/One Thing");
    save(&store, &here("a"), "a fact");
    let folder = store.folder(Scope::Project).unwrap();
    let name = folder.file_name().unwrap().to_str().unwrap();
    assert!(name.starts_with("one-thing-"), "{name}");
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&store.root), 0o700);
    assert_eq!(mode(&folder), 0o700);
    assert_eq!(mode(&folder.join("a.md")), 0o600);
}

#[test]
fn a_change_is_made_only_to_the_text_that_was_seen() {
    let home = home();
    let store = at(&home, "/work/one");
    let key = here("a");
    save(&store, &key, "first");
    let first = store.find("a", None).unwrap().unwrap().note.digest();
    save(&store, &key, "second");

    let late = Change::Save(note("third"));
    for seen in [Some(first.as_str()), None] {
        let Err(Problem::Changed(Some(there))) = store.change(&key, &late, seen) else {
            panic!("it was changed");
        };
        assert_eq!(there.note.about, "second");
    }
    let gone = store.change(&here("b"), &Change::Remove, None);
    assert!(matches!(gone, Err(Problem::Unknown)));
}

#[test]
fn an_undone_change_can_be_undone() {
    let home = home();
    let store = at(&home, "/work/one");
    let key = here("a");
    assert!(matches!(store.undo(&key), Err(Problem::NothingBefore)));
    save(&store, &key, "first");
    save(&store, &key, "second");
    store.undo(&key).unwrap();
    assert_eq!(said(&store), pairs(&[("a", "first")]));
    store.undo(&key).unwrap();
    assert_eq!(said(&store), pairs(&[("a", "second")]));

    remove(&store, &key);
    let (undoable, removed) = store.past().unwrap();
    assert_eq!(undoable, BTreeSet::from([key.clone()]));
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].note.about, "second");
    store.undo(&key).unwrap();
    assert_eq!(said(&store), pairs(&[("a", "second")]));
    assert!(store.past().unwrap().1.is_empty());

    // The first save of a note is undone by removing it.
    save(&store, &here("b"), "new");
    store.undo(&here("b")).unwrap();
    assert_eq!(said(&store), pairs(&[("a", "second")]));
}

#[test]
fn a_change_from_long_ago_is_forgotten() {
    let home = home();
    let store = at(&home, "/work/one");
    save(&store, &here("a"), "first");
    let folder = store.folder(Scope::Project).unwrap();
    let old = Before {
        at: now() - KEPT_S - 1,
        name: "old".into(),
        was: Some("gone".into()),
        reflected: false,
    };
    let mut text = format!("{}\nnot a change\n", serde_json::to_string(&old).unwrap());
    text += &files::read(&folder.join(CHANGES_FILE)).unwrap().unwrap();
    files::write(&folder.join(CHANGES_FILE), &text).unwrap();
    save(&store, &here("a"), "second");
    let names: Vec<_> = changes_in(&folder)
        .unwrap()
        .into_iter()
        .map(|c| c.name)
        .collect();
    assert_eq!(names, ["a", "a"]);
}

#[test]
fn a_change_that_waits_is_made_when_it_is_approved() {
    let home = home();
    let store = at(&home, "/work/one");
    let key = here("a");
    let change = |about: &str| {
        Change::Save(Note {
            session: Some("sess_1".into()),
            ..note(about)
        })
    };
    store.wait(&key, &change("first"), None).unwrap();
    store.wait(&key, &change("better"), None).unwrap();
    assert!(store.all().unwrap().is_empty());
    let waiting = store.waiting().unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].change, change("better"));
    assert_eq!(waiting[0].session.as_deref(), Some("sess_1"));
    assert_eq!(store.waits(&key).unwrap().as_ref(), waiting.first());

    store.settle(&waiting[0], true).unwrap();
    assert_eq!(said(&store), pairs(&[("a", "better")]));
    assert!(store.waiting().unwrap().is_empty());
    assert!(matches!(
        store.settle(&waiting[0], true),
        Err(Problem::Changed(None))
    ));

    // The owner's mark stays, whatever is approved later.
    store.mark(&key, true).unwrap();
    let seen = store.find("a", None).unwrap().unwrap().note.digest();
    store.wait(&key, &change("newest"), Some(&seen)).unwrap();
    store.settle(&store.waiting().unwrap()[0], true).unwrap();
    let there = store.find("a", None).unwrap().unwrap().note;
    assert_eq!(
        (there.about.as_str(), there.important),
        ("newest", Important::Owner)
    );

    let seen = there.digest();
    store.wait(&key, &Change::Remove, Some(&seen)).unwrap();
    store.settle(&store.waiting().unwrap()[0], false).unwrap();
    assert_eq!(said(&store), pairs(&[("a", "newest")]));
    store.wait(&key, &Change::Remove, Some(&seen)).unwrap();
    save(&store, &key, "changed meanwhile");
    assert!(store.waiting().unwrap().is_empty());
}

#[test]
fn a_scope_holds_only_so_many_notes() {
    let home = home();
    let store = at(&home, "/work/one");
    let folder = store.root.join(EVERYWHERE);
    files::private_dir(&folder).unwrap();
    for n in 0..EVERYWHERE_NOTES - 1 {
        fs::write(folder.join(format!("n{n}.md")), "a fact").unwrap();
    }
    store
        .wait(&everywhere("last"), &Change::Save(note("last")), None)
        .unwrap();
    let more = Change::Save(note("more"));
    let full = store.change(&everywhere("more"), &more, None);
    assert!(matches!(full, Err(Problem::Full(Scope::Everywhere, 100))));
    save(&store, &everywhere("n1"), "in its place");
    save(&store, &here("more"), "there is room here");
}

#[test]
fn a_note_moves_to_every_project_and_back() {
    let home = home();
    let store = at(&home, "/work/one");
    save(&store, &here("a"), "a fact");
    let moved = store.shift(&here("a")).unwrap();
    assert_eq!(moved, everywhere("a"));
    let there = store.find("a", None).unwrap().unwrap();
    assert_eq!(
        (there.key, there.note.project.as_deref()),
        (moved.clone(), Some("one"))
    );

    save(&store, &here("a"), "another");
    assert!(matches!(
        store.shift(&moved),
        Err(Problem::Changed(Some(_)))
    ));
    remove(&store, &here("a"));
    assert_eq!(store.shift(&moved).unwrap(), here("a"));
    assert_eq!(store.find("a", None).unwrap().unwrap().note.project, None);
    assert!(matches!(store.shift(&here("b")), Err(Problem::Unknown)));
    assert!(matches!(
        store.mark(&here("b"), true),
        Err(Problem::Unknown)
    ));
}

#[test]
fn it_is_known_when_a_note_was_used_in_a_project() {
    let home = home();
    let store = at(&home, "/work/one");
    let before = now();
    store
        .use_now([&here("a"), &everywhere("a")], false)
        .unwrap();
    store.use_now([&here("a")], true).unwrap();
    store.use_now([], true).unwrap();
    let uses = store.uses().unwrap();
    assert!(uses["a"].read >= Some(before) && uses["a"].listed >= Some(before));
    assert_eq!(uses["everywhere/a"].read, None);
    assert!(at(&home, "/work/two").uses().unwrap().is_empty());

    let folder = store.folder(Scope::Project).unwrap();
    files::write(&folder.join(USED_FILE), "broken").unwrap();
    assert!(store.uses().unwrap().is_empty());
}

#[test]
fn a_project_that_moved_gets_its_notes_back() {
    let (home, work) = (home(), tempfile::tempdir().unwrap());
    let (old, new) = (work.path().join("old"), work.path().join("new"));
    fs::create_dir(&old).unwrap();
    let was = Store::new(home.path(), Some(&old));
    save(&was, &here("a"), "from before");
    save(&was, &here("b"), "from before");
    assert!(was.orphans().is_empty());

    fs::rename(&old, &new).unwrap();
    let store = Store::new(home.path(), Some(&new));
    save(&store, &here("b"), "mine");
    let orphans = store.orphans();
    assert_eq!(orphans.len(), 1);
    assert_eq!((&orphans[0].was, orphans[0].notes), (&old, 2));
    assert_eq!(store.adopt(&orphans[0]).unwrap(), 1);
    assert_eq!(said(&store), pairs(&[("a", "from before"), ("b", "mine")]));
    assert_eq!(store.orphans()[0].notes, 1);
}

#[test]
fn a_folder_of_another_project_and_a_link_are_not_opened() {
    let home = home();
    let store = at(&home, "/work/one");
    save(&store, &here("a"), "a fact");
    let folder = store.folder(Scope::Project).unwrap();
    let secret = home.path().join("secret");
    fs::write(&secret, "not a note").unwrap();
    symlink(&secret, folder.join("b.md")).unwrap();
    assert_eq!(said(&store), pairs(&[("a", "a fact")]));
    assert!(matches!(store.find("b", None), Err(Problem::Io(_))));
    assert!(store.find("../secret", None).unwrap().is_none());

    files::write(&folder.join(PROJECT_FILE), "{\"path\":\"/work/other\"}").unwrap();
    assert!(matches!(store.all(), Err(Problem::Io(_))));
}

#[test]
fn two_that_write_at_once_lose_nothing() {
    let home = home();
    let store = at(&home, "/work/one");
    std::thread::scope(|threads| {
        for n in 0..8 {
            let store = store.clone();
            threads.spawn(move || save(&store, &here(&format!("n{n}")), "a fact"));
        }
    });
    assert_eq!(store.all().unwrap().len(), 8);
    assert_eq!(store.past().unwrap().0.len(), 8);
}
