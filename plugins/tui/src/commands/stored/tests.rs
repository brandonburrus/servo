use super::super::tests::Said;
use super::*;
use crate::sessions::fake::{FakeLibrary, saved};

/// Three sessions of this folder, of which `old` is archived.
fn library() -> Arc<FakeLibrary> {
    let here = crate::frontend::here()
        .expect("a folder")
        .display()
        .to_string();
    let used = "2026-12-24T12:00:00.000Z";
    let library = FakeLibrary::of(
        [],
        [
            saved("new1", "Theme colors", &here, used),
            saved("next1", "Theme names", &here, used),
            saved("old1", "Docs search", &here, used),
            saved("open1", "This one", &here, used),
        ],
    );
    library
        .archived
        .lock()
        .expect("not poisoned")
        .push(SessionId::new("old1"));
    library
}

async fn act(library: &Arc<FakeLibrary>, surface: &Said, args: &str) -> Result<()> {
    let Some(Act::Archive { words, archived }) = Act::of(args) else {
        panic!("{args} archives nothing");
    };
    let current = SessionId::new("open1");
    archive(surface, &**library, &current, &words, archived).await
}

fn archived(library: &FakeLibrary) -> Vec<String> {
    let archived = library.archived.lock().expect("not poisoned");
    archived.iter().map(ToString::to_string).collect()
}

#[test]
fn only_its_own_words_act_on_a_session() {
    for other in ["", "search archive", "keep", "archived docs", "theme"] {
        assert_eq!(Act::of(other), None, "{other}");
    }
    let words = "docs search".to_owned();
    let archived = true;
    assert_eq!(
        Act::of(" archive  docs search "),
        Some(Act::Archive { words, archived })
    );
}

#[tokio::test]
async fn a_session_is_archived_and_brought_back_by_its_title() {
    let library = library();
    let surface = Said::over(Arc::clone(&library) as Arc<_>);
    act(&library, &surface, "archive colors")
        .await
        .expect("done");
    assert_eq!(archived(&library), ["old1", "new1"]);
    act(&library, &surface, "unarchive docs")
        .await
        .expect("done");
    assert_eq!(archived(&library), ["new1"]);
    assert_eq!(
        surface.said(),
        ["Archived. A search still finds it", "Not archived any more"]
    );
    // Only the ones that can be changed are looked through.
    let refused = act(&library, &surface, "archive colors").await;
    let refused = refused.expect_err("it is archived already").to_string();
    assert!(refused.contains("not archived"), "{refused}");
    let refused = act(&library, &surface, "archive this").await;
    refused.expect_err("this one is open here");
}

#[tokio::test]
async fn the_person_picks_when_no_words_say_which() {
    let library = library();
    let surface = Said::over(Arc::clone(&library) as Arc<_>).picking(1);
    act(&library, &surface, "archive").await.expect("done");
    act(&library, &surface, "archive theme")
        .await
        .expect("the one that is left");
    assert_eq!(archived(&library), ["old1", "next1", "new1"]);
    act(&library, &surface, "archive")
        .await
        .expect("nothing to do");
    let said = surface.said();
    let last = said.last().expect("it is said");
    assert_eq!(last, "There is no other session here to archive");

    let gone = Said::over(Arc::clone(&library) as Arc<_>);
    act(&library, &gone, "unarchive")
        .await
        .expect("nothing was picked");
    assert_eq!(archived(&library).len(), 3);
    library.refuses("the disk is full");
    let refused = act(&library, &surface, "unarchive docs").await;
    refused.expect_err("it was refused");
}

#[tokio::test]
async fn what_is_offered_leaves_out_what_is_archived() {
    let library = library();
    let surface = Said::over(Arc::clone(&library) as Arc<_>);
    let current = SessionId::new("open1");
    let every = || ["new1", "old1"].map(|id| Completion::new(id, "")).to_vec();
    let offered = async |args: &str| -> Vec<String> {
        let offers = offers(args, &surface, &*library, &current, every()).await;
        offers.into_iter().map(|offer| offer.value).collect()
    };
    assert_eq!(offered("").await, ["new1"]);
    // Whoever types looks for one, wherever it is.
    assert_eq!(offered("docs").await, ["new1", "old1"]);
    assert_eq!(offered("arch").await.len(), 2);
    assert_eq!(offered("archive").await.len(), 2);
    assert_eq!(offered("archive ").await, ["archive new1", "archive next1"]);
    assert_eq!(offered("archive names").await, ["archive next1"]);
    assert_eq!(offered("unarchive ").await, ["unarchive old1"]);
    // One that is archived can be deleted, by whichever word is typed.
    let delete = ["delete new1", "delete next1", "delete old1"];
    assert_eq!(offered("delete ").await, delete);
    assert_eq!(offered("rm docs").await, ["rm old1"]);
}

#[tokio::test]
async fn the_open_session_is_exported_as_the_words_say() {
    let library = library();
    let surface = Said::over(Arc::clone(&library) as Arc<_>);
    let id = SessionId::new("open1");
    for words in ["", "--json --thinking  my notes.txt"] {
        export(&surface, &*library, &id, words)
            .await
            .expect("written");
    }
    assert_eq!(
        library.did(),
        ["exported open1 page", "exported open1 log thinking"]
    );
    let note = "It can still hold secrets Servo doesn't know";
    assert_eq!(
        surface.said(),
        [
            format!("Exported to /exports/a-title.md. {note}"),
            format!("Exported to /exports/my notes.txt. {note}"),
        ]
    );
    let refused = export(&surface, &*library, &id, "--html").await;
    let refused = refused.expect_err("there is none").to_string();
    assert!(refused.contains("--html is not a flag"), "{refused}");
}

#[tokio::test]
async fn the_session_to_delete_is_found_by_its_title_and_nothing_goes_yet() {
    let library = library();
    let surface = Said::over(Arc::clone(&library) as Arc<_>).picking(1);
    let current = SessionId::new("open1");
    let found = async |words: &str| to_delete(&surface, &*library, &current, words).await;
    let id = |found: Option<(String, Deletion)>| found.expect("one").1.id.to_string();
    for word in ["rm", "remove", "delete"] {
        let words = "docs search".to_owned();
        let act = Act::of(&format!("{word} docs search"));
        assert_eq!(act, Some(Act::Delete { words }));
    }
    assert_eq!(id(found("docs").await.expect("found")), "old1");
    assert_eq!(id(found("").await.expect("picked")), "next1");
    let refused = found("this").await.expect_err("this one is open here");
    assert!(refused.to_string().contains("no other session"));
    let did = library.did();
    assert!(did.iter().all(|did| !did.starts_with("deleted")), "{did:?}");
}
