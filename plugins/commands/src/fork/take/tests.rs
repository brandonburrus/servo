use servo_agent_sdk::protocol::{ForkWorkspace, ForkedFiles};
use servo_agent_sdk::{
    ChangeStatus, ChangedFile, ForkedFrom, SessionId, SessionStatus, SlashCommand as _,
};

use std::sync::Mutex;

use super::*;
use crate::testing::{Fake, Manager, Said, shown};

/// A stored session called `title`, which is a fork of `source` when there is one.
fn stored(id: &str, title: &str, source: Option<&str>, own: bool) -> SessionMeta {
    let place = match own {
        true => ForkWorkspace::own("/work", "/trees/otter", "otter", "abc", ForkedFiles::Now),
        false => ForkWorkspace::here("/work"),
    };
    SessionMeta::new(
        SessionId::new(id),
        "/work".to_owned(),
        Some(title.to_owned()),
        "2026-12-26T10:00:00.000Z".to_owned(),
        "2026-12-26T10:00:00.000Z".to_owned(),
        "m".to_owned(),
        "p".to_owned(),
        "a".to_owned(),
        None,
        0,
        source.map(|source| {
            ForkedFrom::new(SessionId::new(source), 6, 9).with_workspace(Some(place))
        }),
        SessionStatus::Idle,
        "1".to_owned(),
    )
}

fn new_in(id: &str, seen: &str, files: &[(&str, ChangeStatus)]) -> ForkChanges {
    let files = files
        .iter()
        .map(|(name, status)| ChangedFile::new(*name, *status))
        .collect();
    ForkChanges::new(SessionId::new(id), "otter", "/work", seen).with_files(files)
}

const FILES: [(&str, ChangeStatus); 3] = [
    ("src/a.rs", ChangeStatus::Modified),
    ("b.rs", ChangeStatus::Added),
    ("c.md", ChangeStatus::Deleted),
];

/// The session of the tests, which is called `fake`, with two forks of its own and one that
/// shares its folder, and a fork of another session.
fn world(changes: Vec<ForkChanges>) -> Manager {
    Manager {
        stored: vec![
            stored("fork-1", "Round per currency", Some("fake"), true),
            stored("fork-2", "Round on the server", Some("fake"), true),
            stored("shares", "In the same folder", Some("fake"), false),
            stored("other", "Of another session", Some("else"), true),
            stored("fake", "Round", None, false),
        ],
        changes: Mutex::new(changes),
        ..Manager::empty()
    }
}

async fn take(
    manager: Manager,
    args: &str,
    acts: &[(&'static str, &'static str)],
    answers: &[usize],
) -> (Arc<Manager>, Said, Result<()>) {
    let manager = Arc::new(manager);
    let surface = Said::over(manager.clone());
    surface.acts.lock().expect("not poisoned").extend(acts);
    surface
        .answers
        .lock()
        .expect("not poisoned")
        .extend(answers);
    let args = format!("take {args}");
    let ran = super::super::Fork.run(&args, &surface, Fake::ready()).await;
    (manager, surface, ran)
}

/// The forks with files of their own are listed at once and say what is new when it is known.
/// Enter shows it, and nothing is written before `t`.
#[tokio::test]
async fn changes_are_looked_at_and_then_taken() {
    let world = world(vec![new_in("fork-1", "tree", &FILES)]);
    let acts = [(SEE, "fork-2"), (SEE, "fork-1"), (TAKE, "/")];
    let (manager, surface, ran) = take(world, "", &acts, &[]).await;
    ran.expect("it was taken");

    let up = surface.up.lock().expect("not poisoned");
    let (title, rows, _) = shown(&up[0]);
    assert_eq!(title, "Take from a fork");
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(
        rows[0].starts_with("Round per currency | ... | "),
        "{rows:?}"
    );
    let (_, rows, read) = shown(&up[2]);
    assert!(rows[0].starts_with("Round per currency | 3 files | "));
    assert!(rows[1].starts_with("Round on the server | Can't be told | "));
    assert_eq!(read[0][..2], ["Branch: otter", "Folder: /trees/otter"]);
    assert!(read[0][2].ends_with(" ago, at turn 6"), "{read:?}");
    assert_eq!(read[0][3..5], ["3 files to take", "Changed: src/a.rs"]);
    assert_eq!(read[1].last().expect("why"), "the folder is gone");

    let (title, rows, read) = shown(up.last().expect("a page"));
    assert_eq!(title, "Round per currency");
    assert_eq!(
        rows,
        [
            "All changes | 3 files",
            "~ | src/a.rs | Changed",
            "+ | b.rs | New",
            "✗ | c.md | Deleted"
        ]
    );
    assert_eq!(
        read[0][0],
        "They go into /work, uncommitted. Your own changes stay."
    );
    assert_eq!(read[1], ["Changed", "The lines of src/a.rs"]);
    assert_eq!(read[3], ["Deleted", "no lines"]);
    assert_eq!(
        *manager.taken.lock().expect("not poisoned"),
        [(SessionId::new("fork-1"), "tree".to_owned())]
    );
    assert!(surface.heard_done());
    assert_eq!(
        surface.said(),
        [
            "Took 3 files from otter. They are uncommitted in /work.\nChanged: src/a.rs\n\
          New: b.rs\nDeleted: c.md\n/fork take --undo puts them back."
        ]
    );
}

/// A fork is named by its id or the start of it, and closing the page takes nothing.
#[tokio::test]
async fn a_fork_can_be_named() {
    for (name, said) in [
        ("fork-1", None),
        ("oth", None),
        (
            "fork",
            Some("More than one session has an id that starts with fork"),
        ),
        (
            "gone",
            Some("No session has the id gone. /fork take lists the forks"),
        ),
    ] {
        let changes = vec![
            new_in("fork-1", "tree", &FILES),
            new_in("other", "tree", &FILES),
        ];
        let (manager, surface, ran) = take(world(changes), name, &[], &[]).await;
        ran.expect("it is no error");
        assert_eq!(surface.said(), Vec::from_iter(said), "{name}");
        let up = surface.up.lock().expect("not poisoned").len();
        assert_eq!(up, usize::from(said.is_none()), "{name}");
        assert!(manager.taken.lock().expect("not poisoned").is_empty());
        assert!(!surface.heard_done(), "{name}");
    }
}

/// In a fork, its own changes are meant.
#[tokio::test]
async fn a_fork_shows_its_own_changes() {
    let mut manager = world(vec![new_in("fake", "tree", &[])]);
    manager.stored.pop();
    let me = stored("fake", "Round", Some("source"), true);
    manager.stored.push(me);
    let (_, surface, ran) = take(manager, "", &[], &[]).await;
    ran.expect("it is no error");
    assert_eq!(
        surface.said(),
        ["otter has no changes that you do not have."]
    );
}

/// With a file that does not fit there is no key to take the changes, and the page says how
/// to combine them.
#[tokio::test]
async fn changes_that_do_not_fit_cannot_be_taken() {
    let changes = new_in("fork-1", "tree", &FILES)
        .with_misfits(vec!["b.rs".to_owned()])
        .with_left_out(vec!["vendor".to_owned()]);
    let manager: Arc<dyn Sessions> = Arc::new(world(Vec::new()));
    let page = one("Take", &changes, &manager);
    let (_, rows, read) = shown(&page);
    assert_eq!(rows[2], "! | b.rs | Does not fit");
    assert!(read[0].contains(&"git merge otter".to_owned()), "{read:?}");
    assert!(
        read[0]
            .last()
            .expect("a line")
            .ends_with("yours to change: vendor.")
    );
    assert_eq!(
        read[2],
        [
            "Does not fit",
            "You changed the same lines in /work.",
            "The lines of b.rs"
        ]
    );
    let servo_agent_sdk::PageContent::Browser { browser, sheets } = &page.content else {
        panic!("not a list");
    };
    assert!(browser.actions.is_empty());
    assert_eq!(sheets.find("B.R"), [2]);
}

/// What still runs may be writing files, so waiting is what Enter does.
#[tokio::test]
async fn a_fork_that_works_is_asked_about() {
    for (answer, taken) in [(0, 0), (1, 1)] {
        let busy = Some("Session fork-1 is running 1 job.".to_owned());
        let world = world(vec![new_in("fork-1", "tree", &FILES).with_busy(busy)]);
        let (manager, surface, ran) = take(world, "fork-1", &[(TAKE, "/")], &[answer]).await;
        ran.expect("it is no error");
        assert_eq!(manager.taken.lock().expect("not poisoned").len(), taken);
        assert_eq!(
            *surface.told.lock().expect("not poisoned"),
            ["Take the changes while the fork is working?"]
        );
    }
}

/// When the fork went on after its changes were shown, they are shown anew and nothing was
/// taken until the person says so again.
#[tokio::test]
async fn changes_that_moved_on_are_shown_anew() {
    let mut manager = world(vec![
        new_in("fork-1", "old", &FILES),
        new_in("fork-1", "new", &FILES[..1]),
    ]);
    manager.refusals = Mutex::new(vec!["the files changed".to_owned()]);
    let acts = [(TAKE, "/"), (TAKE, "/")];
    let (manager, surface, ran) = take(manager, "fork-1", &acts, &[]).await;
    ran.expect("it was taken");
    assert_eq!(
        *surface.told.lock().expect("not poisoned"),
        ["the files changed"]
    );
    assert_eq!(
        *manager.taken.lock().expect("not poisoned"),
        [(SessionId::new("fork-1"), "new".to_owned())]
    );
    assert!(surface.said()[0].starts_with("Took 1 file from otter. It is uncommitted"));
}

/// `--undo` goes to the fork that is named, or lets the manager find the last one.
#[tokio::test]
async fn a_take_is_put_back() {
    for (args, asked) in [("--undo", "fake"), ("fork-1 --undo", "fork-1")] {
        let (manager, surface, ran) = take(world(Vec::new()), args, &[], &[]).await;
        ran.expect("it was put back");
        assert_eq!(
            *manager.untaken.lock().expect("not poisoned"),
            [SessionId::new(asked)]
        );
        assert_eq!(
            surface.said(),
            ["Put back 1 file in /work that came from otter. /fork take can take them again."]
        );
    }
}

#[tokio::test]
async fn a_line_that_is_none_says_what_one_is() {
    for args in ["a b", "--undo --undo", "--redo"] {
        let (_, surface, ran) = take(world(Vec::new()), args, &[], &[]).await;
        ran.expect("it is no error");
        assert_eq!(surface.said(), [USAGE], "{args}");
    }
}
