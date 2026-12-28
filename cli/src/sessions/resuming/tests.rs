use std::path::Path;

use servo_agent_core::host::{HostFiles, HostState};

use super::super::running::tests::host;
use super::*;
use crate::tests::{in_throwaway_home, store_session};

const ONE: &str = "01JR0000000000000000000001";
const TWO: &str = "01JR0000000000000000000002";
const THREE: &str = "01JR0000000000000000000003";

fn target(id: &str) -> ResumeTarget {
    ResumeTarget::Id(id.to_owned())
}

/// A store with a session in each of `folders`, by its id.
fn stored(root: &Path, sessions: &[(&str, &Path)]) -> SessionStore {
    for (id, folder) in sessions {
        std::fs::create_dir_all(folder).expect("a folder");
        store_session(root, id, folder.to_str().expect("text"));
    }
    SessionStore::new(root.join("home/.servo"))
}

fn running(hosts: &[(&str, HostState)]) -> Running {
    Running::of_hosts(hosts.iter().map(|(id, state)| host(id, *state)), true)
}

/// Answer with each of `answers`, and keep what was asked.
fn answering<'a>(
    answers: &'a [&str],
    asked: &'a mut Vec<String>,
) -> impl FnMut(&str) -> std::io::Result<String> + 'a {
    let mut answers = answers.iter();
    move |question| {
        asked.push(question.to_owned());
        Ok(answers
            .next()
            .map_or(String::new(), |line| format!("{line}\n")))
    }
}

#[test]
fn the_one_that_runs_here_comes_before_the_latest() {
    let root = tempfile::tempdir().expect("a folder");
    let root = root.path().canonicalize().expect("a folder");
    let (repo, other) = (root.join("repo"), root.join("other"));
    let below = repo.join("below");
    std::fs::create_dir_all(repo.join(".git")).expect("a checkout");
    let store = stored(&root, &[(ONE, &below), (TWO, &repo), (THREE, &other)]);
    let cwd = repo.to_str().expect("text");
    let here = |hosts: &[(&str, HostState)]| here(&store, cwd, &running(hosts), None);

    // From anywhere in the checkout, though another one is newer.
    assert_eq!(here(&[(ONE, HostState::Idle)]).expect("one"), target(ONE));
    assert_eq!(
        here(&[(ONE, HostState::NeedsYou), (THREE, HostState::Working)]).expect("one"),
        target(ONE)
    );
    // None runs, or only elsewhere, or is about to end.
    for hosts in [
        &[][..],
        &[(THREE, HostState::Working)],
        &[(ONE, HostState::Ending)],
    ] {
        assert_eq!(here(hosts).expect("the latest"), ResumeTarget::Latest);
    }
}

#[test]
fn another_worktree_is_looked_in_after_this_checkout() {
    let root = tempfile::tempdir().expect("a folder");
    let root = root.path().canonicalize().expect("a folder");
    let (repo, fix, docs) = (root.join("repo"), root.join("fix"), root.join("docs"));
    crate::worktree::testing::repository(&repo, false);
    for tree in [&fix, &docs] {
        let tree = tree.to_str().expect("text");
        crate::worktree::testing::git_in(&repo, &["worktree", "add", "--quiet", tree]);
    }
    let store = stored(&root, &[(ONE, &repo), (TWO, &fix), (THREE, &docs)]);
    let from = |cwd: &Path, hosts: &[(&str, HostState)]| {
        let cwd = cwd.to_str().expect("text");
        here(&store, cwd, &running(hosts), None)
    };

    // One that runs is opened from any checkout, unless one runs in that itself.
    let fix_runs = (TWO, HostState::Working);
    for cwd in [&repo, &docs, &fix] {
        assert_eq!(from(cwd, &[fix_runs]).expect("it runs"), target(TWO));
    }
    let both = [fix_runs, (ONE, HostState::Idle)];
    assert_eq!(from(&repo, &both).expect("it is here"), target(ONE));
    let refused = from(&docs, &both).unwrap_err().to_string();
    for part in ["2 sessions are running in other worktrees", "DIR", "/fix"] {
        assert!(refused.contains(part), "{part}: {refused}");
    }

    // A saved one here comes before a newer one there, which is better than none.
    assert_eq!(from(&repo, &[]).expect("saved"), ResumeTarget::Latest);
    store
        .remove(store.lock_only(&SessionId::new(ONE)).expect("free"))
        .expect("removed");
    let elsewhere = from(&repo, &[]).expect("saved there");
    assert!(
        [target(TWO), target(THREE)].contains(&elsewhere),
        "{elsewhere:?}"
    );
}

#[test]
fn several_that_run_here_are_asked_about() {
    let root = tempfile::tempdir().expect("a folder");
    let root = root.path().canonicalize().expect("a folder");
    let store = stored(&root, &[(ONE, &root), (TWO, &root), (THREE, &root)]);
    let cwd = root.to_str().expect("text");
    let running = running(&[(ONE, HostState::NeedsYou), (TWO, HostState::Idle)]);
    let choose = |answers: &[&str]| {
        let mut asked = Vec::new();
        let chosen = here(
            &store,
            cwd,
            &running,
            Some(&mut answering(answers, &mut asked)),
        );
        (chosen, asked)
    };

    let (chosen, asked) = choose(&["2"]);
    assert_eq!(chosen.expect("a choice"), target(ONE));
    let [question] = &asked[..] else {
        panic!("it is asked once: {asked:?}");
    };
    for part in [
        "2 sessions are running here",
        ONE,
        TWO,
        "needs you",
        "tidy the shed",
    ] {
        assert!(question.contains(part), "{part}: {question}");
    }
    assert!(!question.contains(THREE), "{question}");

    // One that is none of them is asked for again, without the list.
    let (chosen, asked) = choose(&["7", "x", "1"]);
    assert_eq!(chosen.expect("a choice"), target(TWO));
    assert_eq!(asked.len(), 3);
    assert!(!asked[1].contains(ONE), "{asked:?}");

    // Nothing is opened for no answer, nor where nobody can give one.
    let (none, _) = choose(&[""]);
    assert!(
        none.unwrap_err()
            .to_string()
            .contains("no session was chosen")
    );
    let refused = here(&store, cwd, &running, None).unwrap_err();
    assert!(refused.to_string().contains(ONE), "{refused}");
    assert!(refused.hint().contains("id"), "{refused:?}");
}

/// Outside a repository it is this folder alone, and nobody has to have hosts.
#[test]
fn a_home_without_hosts_has_the_latest() {
    in_throwaway_home(
        "sessions::resuming::tests::a_home_without_hosts_has_the_latest",
        &[],
        |root| {
            store_session(root, ONE, "/elsewhere");
            assert_eq!(unnamed().expect("a target"), ResumeTarget::Latest);
            let hosts = root.join("home/.servo/run/hosts");
            std::fs::create_dir_all(&hosts).expect("a folder");
            // One that others could write to says nothing that can be believed.
            let open = std::os::unix::fs::PermissionsExt::from_mode(0o777);
            std::fs::set_permissions(&hosts, open).expect("set");
            assert!(
                unnamed()
                    .unwrap_err()
                    .to_string()
                    .contains("running sessions")
            );
        },
    );
}

#[test]
fn a_run_names_what_goes_on_with_a_session_that_runs() {
    in_throwaway_home(
        "sessions::resuming::tests::a_run_names_what_goes_on_with_a_session_that_runs",
        &[],
        |root| {
            store_session(root, ONE, "/elsewhere");
            let held = || Fail::new("it is held", "wait");
            let resume = Resume::Id(ONE.to_lowercase());
            // By something that is no host, as ever.
            let plain = refused(&resume, held(), Access::Human);
            assert_eq!(plain.to_string(), "it is held");

            let mut record = host(ONE, HostState::Working);
            record.pid = std::process::id();
            let files = HostFiles::new(&root.join("home/.servo"));
            let file = files.publish(&record).expect("published");
            let human = refused(&resume, held(), Access::Human);
            assert!(human.to_string().contains(ONE), "{human:?}");
            for command in ["servo session resume", "servo session stop"] {
                assert!(human.hint().contains(command), "{human:?}");
            }
            // Neither is for the agent.
            let agent = refused(&resume, held(), Access::AgentBash);
            assert_eq!(agent.to_string(), human.to_string());
            assert!(!agent.hint().contains("servo session"), "{agent:?}");
            file.remove().expect("removed");
        },
    );
}
