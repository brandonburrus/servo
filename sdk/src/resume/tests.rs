use crate::{SessionId, SessionStatus};

use super::*;

fn session(id: &str, title: Option<&str>) -> SessionMeta {
    SessionMeta::new(
        SessionId::new(id),
        "/work".to_owned(),
        title.map(ToOwned::to_owned),
        "1970-01-01T00:00:00.000Z".to_owned(),
        "1970-01-01T00:00:00.000Z".to_owned(),
        "a/model".to_owned(),
        "a".to_owned(),
        "test".to_owned(),
        None,
        0,
        None,
        SessionStatus::Idle,
        "0.1.0".to_owned(),
    )
}

fn stored() -> Vec<SessionMeta> {
    vec![
        session("01AAA1", Some("Fix the sandbox policy")),
        session("01AAA2", Some("Draw mermaid fences")),
        session("01BBB3", Some("Fix the config schema")),
        session("01CCC4", None),
    ]
}

fn ids(named: Named<'_>) -> Vec<String> {
    match named {
        Named::Id(id) => vec![id.to_owned()],
        Named::Several(matched) => matched.iter().map(|m| m.id.to_string()).collect(),
        Named::Nothing => Vec::new(),
    }
}

#[test]
fn words_one_title_answers_name_its_session() {
    let sessions = stored();
    for line in [
        "mermaid",
        "Draw MERMAID fences",
        "fences mermaid",
        "drw mrmd",
    ] {
        assert_eq!(named(&sessions, line), Named::Id("01AAA2"), "{line}");
    }
}

#[test]
fn words_several_titles_answer_leave_the_choice_to_the_person() {
    let sessions = stored();

    let matched = named(&sessions, "fix the");

    assert!(matches!(matched, Named::Several(_)), "{matched:?}");
    assert_eq!(ids(matched), ["01AAA1", "01BBB3"]);
}

#[test]
fn a_closer_kind_of_match_outranks_a_looser_one() {
    let sessions = vec![
        session("01A", Some("config")),
        session("01B", Some("read the config file")),
        session("01C", Some("cancel on flag")),
    ];

    assert_eq!(named(&sessions, "config"), Named::Id("01A"));
    assert_eq!(
        named(&sessions, "cfg"),
        Named::Several(sessions[..2].iter().collect())
    );
}

#[test]
fn words_no_title_answers_name_nothing() {
    let sessions = stored();
    for line in ["kubernetes", "xiF", "ix the sandbx now"] {
        assert_eq!(named(&sessions, line), Named::Nothing, "{line}");
    }
}

#[test]
fn an_id_or_its_prefix_is_taken_as_an_id() {
    let sessions = stored();

    assert_eq!(named(&sessions, "01BBB3"), Named::Id("01BBB3"));
    assert_eq!(named(&sessions, "01B"), Named::Id("01BBB3"));
    assert_eq!(named(&sessions, "01bb"), Named::Id("01BBB3"));
    // Two share it, which the store says; one from elsewhere is its to find.
    assert_eq!(named(&sessions, "01AAA"), Named::Id("01AAA"));
    assert_eq!(named(&sessions, "09ZZZ"), Named::Id("09ZZZ"));
}

/// A repository with one linked worktree, laid out as git lays one out.
fn repository() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let base = dir.path().canonicalize().expect("it exists");
    let main = base.join("main");
    let linked = base.join("linked");
    let admin = main.join(".git/worktrees/linked");
    fs::create_dir_all(&admin).expect("the registry");
    fs::create_dir_all(linked.join("src")).expect("the worktree");
    fs::create_dir_all(main.join("src")).expect("the main checkout");
    fs::write(admin.join("commondir"), "../..\n").expect("commondir");
    fs::write(
        admin.join("gitdir"),
        format!("{}\n", linked.join(".git").display()),
    )
    .expect("gitdir");
    fs::write(
        linked.join(".git"),
        format!("gitdir: {}\n", admin.display()),
    )
    .expect("pointer");
    (dir, main, linked)
}

#[test]
fn every_checkout_is_found_from_any_of_them_and_from_inside_one() {
    let (_dir, main, linked) = repository();
    let both = vec![linked.clone(), main.clone()];

    for from in [&main, &linked, &main.join("src"), &linked.join("src")] {
        assert_eq!(checkouts(from), both, "{}", from.display());
    }
}

#[test]
fn a_directory_outside_a_repository_or_gone_has_no_checkouts() {
    let dir = tempfile::tempdir().expect("a temporary directory");

    assert_eq!(checkouts(dir.path()), Vec::<PathBuf>::new());
    assert_eq!(checkouts(&dir.path().join("gone")), Vec::<PathBuf>::new());
}

#[test]
fn a_directory_is_in_the_checkout_whose_git_marks_it_and_in_no_other() {
    let (_dir, main, linked) = repository();
    let nested = main.join("nested");
    let cloned = main.join("vendor/lib");
    fs::create_dir_all(nested.join("src")).expect("a nested checkout");
    fs::create_dir_all(cloned.join(".git")).expect("a repository of its own");
    fs::write(nested.join(".git"), "gitdir: elsewhere").expect("its pointer");
    let roots = vec![main.clone(), nested.clone(), linked];

    assert_eq!(checkout_of(&nested.join("src"), &roots), Some(&nested));
    assert_eq!(checkout_of(&main.join("src"), &roots), Some(&main));
    assert_eq!(checkout_of(&cloned, &roots), None);
    assert_eq!(checkout_of(&main.join("gone"), &roots), None);
}

#[test]
fn a_half_typed_line_offers_every_session_it_could_mean_closest_first() {
    let sessions = vec![
        session("01AAA1", Some("read the config file")),
        session("01AAA2", Some("config")),
        session("01BBB3", Some("cancel on flag")),
        session("01CCC4", None),
    ];
    let ids = |line: &str| -> Vec<&str> {
        offered(&sessions, line)
            .iter()
            .map(|session| session.id.as_str())
            .collect()
    };

    assert_eq!(ids("config"), ["01AAA2", "01AAA1"]);
    // Both the same kind of match, so they stay as listed.
    assert_eq!(ids("cfg"), ["01AAA1", "01AAA2"]);
    assert_eq!(ids("01cc"), ["01CCC4"]);
    assert_eq!(ids("kubernetes"), Vec::<&str>::new());
}
