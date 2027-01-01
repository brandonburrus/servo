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

/// A session that started with `there`, was told of `listed`, and read `opened`.
fn session(home: &TempDir, there: &Store, listed: &[&str], opened: &[&str]) -> SessionId {
    let start = there.all().unwrap().into_iter().map(|entry| {
        let digest: String = entry.note.digest().chars().take(16).collect();
        (entry.key.id(), digest)
    });
    let start: BTreeMap<String, String> = start.collect();
    let folder = home.path().join("sessions/ses_1/plugins/memory");
    fs::create_dir_all(&folder).unwrap();
    let kept = serde_json::json!({
        "changed": 0, "seen": {}, "there": start, "listed": listed, "opened": opened,
    });
    fs::write(folder.join("session.json"), kept.to_string()).unwrap();
    SessionId::new("ses_1")
}

fn points(store: &Store) -> Vec<(String, u8)> {
    let uses = store.uses().unwrap().into_iter();
    let points = uses.flat_map(|(id, used)| {
        let needs = used.needed.into_values();
        needs.map(move |need| (id.clone(), need.points))
    });
    points.collect()
}

#[test]
fn a_session_gives_points_for_what_it_had() {
    let home = home();
    let store = at(&home, "/work/one");
    for name in ["listed", "found", "missed", "unread", "changed"] {
        save(&store, &here(name), "It says this");
    }
    save(&store, &everywhere("wide"), "For all");
    let ses = session(&home, &store, &["listed", "everywhere/wide"], &["found"]);
    save(&store, &here("changed"), "It says that");
    save(&store, &here("later"), "It came later");
    let needs = [
        (here("listed"), MemoryNeed::Missed),
        (here("listed"), MemoryNeed::Used),
        (here("found"), MemoryNeed::Used),
        (here("missed"), MemoryNeed::Missed),
        (here("unread"), MemoryNeed::Used),
        (here("changed"), MemoryNeed::Missed),
        (here("later"), MemoryNeed::Missed),
        (here("gone"), MemoryNeed::Missed),
        (everywhere("wide"), MemoryNeed::Used),
    ];
    store.needed(&ses, &needs).unwrap();
    let want = [
        ("everywhere/wide", 1),
        ("found", 2),
        ("listed", 1),
        ("missed", 4),
    ];
    let want = want.map(|(id, points)| (id.to_owned(), points));
    assert_eq!(points(&store), want);

    // Read again it counts once, with the most.
    let again = [
        (here("found"), MemoryNeed::Missed),
        (here("missed"), MemoryNeed::Missed),
    ];
    store.needed(&ses, &again).unwrap();
    let want = [
        ("everywhere/wide", 1),
        ("found", 4),
        ("listed", 1),
        ("missed", 4),
    ];
    let want = want.map(|(id, points)| (id.to_owned(), points));
    assert_eq!(points(&store), want);

    // One that kept no record gives none, and what one project needs is its own.
    let other = SessionId::new("ses_2");
    store.needed(&other, &again).unwrap();
    assert_eq!(points(&store).len(), 4);
    assert!(points(&at(&home, "/work/two")).is_empty());
}

#[test]
fn points_stay_with_a_note_that_changes_or_moves() {
    let home = home();
    let store = at(&home, "/work/one");
    save(&store, &here("a"), "Before");
    let ses = session(&home, &store, &[], &[]);
    store
        .needed(&ses, &[(here("a"), MemoryNeed::Missed)])
        .unwrap();
    save(&store, &here("a"), "After");
    assert_eq!(points(&store), [("a".to_owned(), 4)]);
    let moved = store.shift(&here("a")).unwrap();
    assert_eq!(points(&store), [("everywhere/a".to_owned(), 4)]);
    store.shift(&moved).unwrap();
    let two = at(&home, "/work/two");
    let orphan = Orphan {
        folder: store.folder(Scope::Project).unwrap(),
        was: "/work/one".into(),
        notes: 1,
    };
    assert_eq!(two.adopt(&orphan).unwrap(), 0);
    assert_eq!(points(&two), [("a".to_owned(), 4)]);

    // A need from more than a year ago is let go of at the next one.
    let folder = two.folder(Scope::Project).unwrap();
    let mut uses = uses_in(&folder).unwrap();
    let old = Need {
        at: now() - NEEDED_S - 1,
        points: 4,
    };
    let used = uses.get_mut("a").unwrap();
    used.needed.insert("ses_0".to_owned(), old);
    put_uses(&folder, &uses).unwrap();
    assert_eq!(points(&two).len(), 2);
    session(&home, &two, &["a"], &[]);
    two.needed(&ses, &[(here("a"), MemoryNeed::Used)]).unwrap();
    assert_eq!(points(&two).len(), 1);
}

#[test]
fn a_mark_is_no_change_and_the_owner_has_the_last_word() {
    let home = home();
    let store = at(&home, "/work/one");
    let key = here("freeze");
    save(&store, &key, "No releases");
    save(&store, &key, "No releases until January");
    let file = store.folder(Scope::Project).unwrap().join("freeze.md");
    let long_ago = SystemTime::now() - std::time::Duration::from_secs(1_000_000);
    let opened = fs::File::options().write(true).open(&file).unwrap();
    opened.set_modified(long_ago).unwrap();
    let is = || store.find("freeze", None).unwrap().unwrap();
    let before = is().changed;

    assert!(store.mark_reflected(&key).unwrap());
    assert_eq!(
        (is().note.important, is().changed),
        (Important::Reflection, before)
    );
    assert!(!store.mark_reflected(&key).unwrap());
    store.mark(&key, false).unwrap();
    assert!(!store.mark_reflected(&key).unwrap());
    // Also after an undo, which brings back a text from before the mark.
    store.undo(&key).unwrap();
    assert_eq!(is().note.about, "No releases");
    assert_eq!(is().note.important, Important::No);

    let mine = here("mine");
    let change = Change::Save(Note::new("Ask first", "", By::Owner));
    store.change(&mine, &change, None).unwrap();
    assert!(!store.mark_reflected(&mine).unwrap());
    assert!(matches!(
        store.mark_reflected(&here("none")),
        Err(Problem::Unknown)
    ));
}

#[test]
fn an_agent_has_the_notes_of_its_scope_alone() {
    let home = home();
    let of = |user: Option<&str>| {
        Store::of_agent(home.path(), &DescribedMemory::new(user.map(str::to_owned)))
    };
    let owner = at(&home, "/work/one");
    save(&owner, &everywhere("a"), "of the owner");
    // Names that a path would take for the same one.
    let scopes = [
        None,
        Some("ada"),
        Some("ada/"),
        Some("ada/."),
        Some("shared"),
        Some("Ada"),
        Some(".."),
    ];
    for user in scopes {
        let store = of(user);
        assert!(store.is_alone());
        assert_eq!(said(&store), [], "{user:?}");
        save(&store, &here("a"), &format!("{user:?}"));
    }
    for user in scopes {
        assert_eq!(said(&of(user)), pairs(&[("a", &format!("{user:?}"))]));
    }
}
