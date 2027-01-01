use servo_agent_plugin_sdk::HostContext;

use super::*;
use crate::store::Reflected;

fn memories(home: &Path) -> Memories {
    let host = HostContext::default().with_servo_home(home);
    Memories::open(&host.with_project("/work/shop", false)).unwrap()
}

fn save(memories: &Memories, scope: Scope, name: &str, about: &str) {
    let key = Key::new(scope, name);
    let note = Note::new(about, "why", By::Model);
    memories.0.change(&key, &Change::Save(note), None).unwrap();
}

const CWD: &str = "/work/shop";

/// Ask for a change to the note `name` of the project, or for every project.
fn ask(memories: &Memories, name: &str, seen: &str, to: MemoryTo) -> Result<(), String> {
    let asked = ChangeMemory::new(Some(CWD.into()), name, to);
    memories.change(&asked.with_seen(Some(seen.to_owned())), &str::to_owned)
}

fn project(memories: &Memories) -> OwnMemories {
    memories.of_project(Path::new(CWD)).unwrap()
}

#[test]
fn each_scope_is_listed_by_itself() {
    let home = tempfile::tempdir().unwrap();
    let memories = memories(home.path());
    save(&memories, Scope::Project, "a", "Here");
    save(&memories, Scope::Everywhere, "b", "Everywhere");
    let here = project(&memories);
    assert_eq!(here.memories.len(), 1);
    assert_eq!(here.memories[0].about, "Here");
    assert_eq!(here.memories[0].cwd.as_deref(), Some(Path::new(CWD)));
    let all = memories.everywhere().unwrap();
    assert_eq!(all.memories.len(), 1);
    assert_eq!((&*all.memories[0].name, &all.memories[0].cwd), ("b", &None));
}

#[test]
fn the_owner_changes_what_they_have_in_front_of_them() {
    let home = tempfile::tempdir().unwrap();
    let memories = memories(home.path());
    save(&memories, Scope::Project, "a", "Here");
    let seen = project(&memories).memories[0].seen.clone();
    let edit = |about: &str| MemoryTo::Edit {
        about: about.to_owned(),
        details: String::new(),
    };
    let missed = ask(&memories, "a", "other", edit("New")).unwrap_err();
    assert_eq!(missed, "It changed meanwhile, so look at it again");
    ask(&memories, "a", &seen, edit(" ")).unwrap_err();
    ask(&memories, "a", &seen, edit(&"x".repeat(ABOUT_CHARS + 1))).unwrap_err();
    ask(&memories, "../a", &seen, edit("New")).unwrap_err();
    ask(&memories, "a", &seen, edit("New")).unwrap();
    let now = project(&memories).memories.remove(0);
    assert_eq!((&*now.about, now.by), ("New", MemoryAuthor::Owner));

    ask(
        &memories,
        "a",
        &now.seen,
        MemoryTo::Mark { important: true },
    )
    .unwrap();
    assert!(project(&memories).memories[0].important);
    ask(&memories, "a", &now.seen, MemoryTo::Remove).unwrap();
    assert!(project(&memories).memories.is_empty());
    ask(&memories, "a", &now.seen, MemoryTo::Undo { learned: false }).unwrap();
    assert_eq!(project(&memories).memories[0].about, "New");

    ask(&memories, "a", &now.seen, MemoryTo::Move).unwrap();
    assert!(project(&memories).memories.is_empty());
    let back = ChangeMemory::new(Some(CWD.into()), "a", MemoryTo::Move);
    let back = back.with_everywhere(true).with_seen(Some(now.seen));
    memories.change(&back, &str::to_owned).unwrap();
    assert_eq!(project(&memories).memories.len(), 1);
}

#[test]
fn a_decision_can_be_taken_back() {
    let home = tempfile::tempdir().unwrap();
    let memories = memories(home.path());
    save(&memories, Scope::Project, "old", "Said before");
    let old = project(&memories).memories[0].seen.clone();
    let waits = |name: &str, change: Change, seen: Option<&str>| {
        let wanted = Reflected {
            name,
            change,
            seen,
            session: "s-1".to_owned(),
            waits: Some(Some("Only the model said it".to_owned())),
        };
        memories.0.reflect(&wanted).unwrap();
    };
    waits(
        "new",
        Change::Save(Note::new("A fact", "", By::Reflection)),
        None,
    );
    waits("old", Change::Remove, Some(&old));
    let asked = project(&memories).waiting;
    let (new, gone) = (&asked[0], &asked[1]);
    assert_eq!((new.removes, gone.removes), (false, true));
    assert_eq!(new.why.as_deref(), Some("Only the model said it"));
    assert_eq!(gone.memory.about, "Said before");

    for (one, name, is_there) in [(new, "new", true), (gone, "old", false)] {
        for (to, after) in [
            (MemoryTo::Approve, is_there),
            (MemoryTo::Decline, !is_there),
        ] {
            let seen = &one.memory.seen;
            ask(&memories, name, "other", to.clone()).unwrap_err();
            ask(&memories, name, seen, to).unwrap();
            let now = project(&memories);
            assert_eq!(now.waiting.len(), 1);
            assert_eq!(now.memories.iter().any(|it| it.name == name), after);
            ask(&memories, name, seen, MemoryTo::Ask).unwrap();
            let now = project(&memories);
            assert_eq!(now.waiting, asked);
            assert!(now.memories.iter().all(|it| it.name == "old"));
            assert!(memories.0.declined().unwrap().is_empty());
        }
        ask(&memories, name, "", MemoryTo::Ask).unwrap_err();
    }
}

#[test]
fn a_memory_with_a_secret_is_not_written_back_without_it() {
    let home = tempfile::tempdir().unwrap();
    let memories = memories(home.path());
    save(&memories, Scope::Project, "a", "The password is hunter2");
    save(&memories, Scope::Project, "b", "Here");
    let change = |name: &str, about: &str| {
        let all = project(&memories).memories;
        let there = all.iter().find(|one| one.name == name).unwrap();
        let to = MemoryTo::Edit {
            about: about.to_owned(),
            details: String::new(),
        };
        let asked = ChangeMemory::new(Some(CWD.into()), name, to);
        let asked = asked.with_seen(Some(there.seen.clone()));
        memories.change(&asked, &|text| text.replace("hunter2", "[hidden]"))
    };
    let why = change("a", "The password is [hidden]!").unwrap_err();
    assert!(why.contains("in this memory"), "{why}");
    let why = change("b", "It is hunter2").unwrap_err();
    assert!(why.ends_with("so it is not saved"), "{why}");
    change("b", "There").unwrap();
}

#[test]
fn what_was_learned_is_undone_only_while_nothing_came_after_it() {
    let home = tempfile::tempdir().unwrap();
    let memories = memories(home.path());
    save(&memories, Scope::Project, "a", "Mine");
    let now = project(&memories).memories.remove(0);
    let why = ask(&memories, "a", &now.seen, MemoryTo::Undo { learned: true }).unwrap_err();
    assert_eq!(why, "It changed meanwhile, so look at it again");
    for to in [
        MemoryTo::Undo { learned: false },
        MemoryTo::Mark { important: true },
    ] {
        ask(&memories, "a", "other", to).unwrap_err();
    }
    assert_eq!(project(&memories).memories, [now]);
}
