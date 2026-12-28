use std::fs;

use super::*;
use crate::deleting::tests::{World, in_world_of};
use servo_agent_core::storage;

fn in_world(test: &str, body: impl FnOnce(&World)) {
    in_world_of(&format!("sessions::removing::tests::{test}"), body);
}

/// What `servo session rm` prints and its exit code, when `answer` is given to its question.
fn rm(world: &World, ids: &[&str], yes: bool, answer: Option<&str>) -> (String, u8) {
    let ids: Vec<String> = ids.iter().map(|id| (*id).to_owned()).collect();
    let now = "2026-12-21T11:00:00Z".parse().expect("a time");
    let mut asked = String::new();
    let mut answers = |question: &str| {
        asked = question.to_owned();
        Ok(answer.unwrap_or_default().to_owned())
    };
    let ask: Option<Ask<'_>> = match answer {
        Some(_) => Some(&mut answers),
        None => None,
    };
    let mut printed = Vec::new();
    let code = remove(
        &world.store,
        &ids,
        yes,
        ask,
        now,
        &mut Out::new(&mut printed),
    );
    let printed = String::from_utf8(printed).expect("UTF-8");
    match code {
        Ok(code) => (format!("{printed}{asked}"), code),
        Err(why) => (format!("{printed}{why}"), 2),
    }
}

#[test]
fn what_goes_and_what_stays_is_said_before_anything_goes() {
    in_world(
        "what_goes_and_what_stays_is_said_before_anything_goes",
        |world| {
            let worktree = world.worktree("limiter");
            fs::write(worktree.join("draft"), "d").expect("written");
            let top = world.session("01A", &worktree, None, &[]);
            world.session("01B", &world.project, Some("01A"), &[]);
            let other = world.session("01C", &world.project, None, &[]);
            let draft = world.uncommitted();
            world.git(&["update-ref", "refs/servo/agents/01C/x", &draft]);
            storage::keep(&world.store, &other, true).expect("kept");

            let (said, code) = rm(world, &["01a", "01C", "01A"], false, Some("n\n"));
            assert_eq!(code, 1);
            assert!(world.there(&top) && world.there(&other));
            // How much room it takes is not the same everywhere.
            let said = without_sizes(&said);
            assert_eq!(
                said,
                "\"fix 01A\" (01A)
  1 message, 1 agent, N KiB, last used 2 days ago. Its cost stays in servo usage.
  Stays: its worktree, with uncommitted work   ~/.servo/worktrees/project/agents/limiter
\"fix 01C\" (01C)
  You are keeping this one.
  The only copy of some uncommitted work may go with it.
  1 message, N KiB, last used 2 days ago. Its cost stays in servo usage.
Nothing was deleted.
Delete these 2 sessions for good? [y/N] "
            );

            let (said, code) = rm(world, &["01A", "01C"], false, Some("yes\n"));
            assert_eq!(code, 0, "{said}");
            assert!(!world.there(&top) && !world.there(&other));
            assert!(worktree.join("draft").exists());
        },
    );
}

/// `said` without the sizes in it.
fn without_sizes(said: &str) -> String {
    let words = said.split_inclusive(' ').collect::<Vec<_>>();
    let mut text = String::new();
    for (at, word) in words.iter().enumerate() {
        let next = words.get(at + 1).copied().unwrap_or_default();
        text.push_str(match next.starts_with("KiB") {
            true => "N ",
            false => word,
        });
    }
    text
}

#[test]
fn a_flag_agrees_to_nothing_that_has_to_be_read() {
    in_world("a_flag_agrees_to_nothing_that_has_to_be_read", |world| {
        let kept = world.session("01A", &world.project, None, &[]);
        let only = world.session("01B", &world.project, None, &[]);
        let plain = world.session("01C", &world.project, None, &[]);
        storage::keep(&world.store, &kept, true).expect("kept");
        let draft = world.uncommitted();
        world.git(&["update-ref", "refs/servo/agents/01B/x", &draft]);

        for named in ["01A", "01B"] {
            let (said, code) = rm(world, &["01C", named], true, None);
            assert_eq!((said.as_str(), code), ("", 1), "{named}");
        }
        assert!([&kept, &only, &plain].iter().all(|id| world.there(id)));
        assert_eq!(
            rm(world, &["01C"], true, None),
            ("Deleted \"fix 01C\" (01C).\n".to_owned(), 0)
        );
        assert!(!world.there(&plain));
    });
}

#[test]
fn nothing_goes_when_nobody_can_be_asked_or_one_is_open() {
    in_world(
        "nothing_goes_when_nobody_can_be_asked_or_one_is_open",
        |world| {
            let first = world.session("01A", &world.project, None, &[]);
            let second = world.session("01B", &world.project, None, &[]);
            let (said, code) = rm(world, &["01A"], false, None);
            assert_eq!(code, 2);
            assert!(said.contains("nobody is there to ask"), "{said}");
            let (said, code) = rm(world, &["01A", "01X"], true, None);
            assert_eq!(code, 2, "{said}");

            let open = world.store.lock_only(&second).expect("free");
            assert_eq!(rm(world, &["01A", "01B"], true, None).1, 1);
            drop(open);
            assert!(world.there(&first) && world.there(&second));
        },
    );
}

#[test]
fn how_long_ago_it_was_is_said_in_one_unit() {
    let now = "2026-12-21T11:00:00Z".parse().expect("a time");
    for (at, said) in [
        ("2026-12-21T11:00:30Z", "just now"),
        ("2026-12-21T10:59:00Z", "1 minute ago"),
        ("2026-12-21T08:10:00Z", "2 hours ago"),
        ("2026-12-19T10:33:00.000Z", "2 days ago"),
        ("not a time", "at an unknown time"),
    ] {
        assert_eq!(ago(at, now), said);
    }
}

#[test]
fn a_worktree_that_a_hook_keeps_is_named_once_the_session_is_gone() {
    in_world(
        "a_worktree_that_a_hook_keeps_is_named_once_the_session_is_gone",
        |world| {
            let worktree = world.worktree("limiter");
            world.hook("echo a demo runs there >&2; exit 2");
            let id = world.session("01A", &worktree, None, &[]);

            let (said, code) = rm(world, &["01A"], true, None);

            assert_eq!(code, 0, "{said}");
            assert!(!world.there(&id) && worktree.exists());
            assert!(
                said.contains(
                    "Stays: the worktree ~/.servo/worktrees/project/agents/limiter, \
                     because a hook blocked its removal: a demo runs there"
                ),
                "{said}"
            );
        },
    );
}
