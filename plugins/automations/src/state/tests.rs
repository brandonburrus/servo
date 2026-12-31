use std::fs;
use std::path::Path;

use jiff::Timestamp;
use jiff::civil::date;

use super::{Day, Entry, Full, Run, Spent, State, StateError, Store, read_text};
use crate::limits::Limits;

const RUN: Spent = Spent {
    cost_micros: 2_000_000,
    tokens: 0,
};

fn run() -> Run {
    Run {
        by_stranger: false,
        due: None,
        item: None,
        started: Timestamp::UNIX_EPOCH,
        session: None,
        turn: None,
        base: Spent::default(),
        fix: None,
        nth: None,
        note: None,
        most: RUN,
        counted: Spent::default(),
        needs_you: false,
        looked: Timestamp::UNIX_EPOCH,
    }
}

fn cost(cost_micros: u64) -> Spent {
    Spent {
        cost_micros,
        tokens: 0,
    }
}

#[test]
fn runs_that_wait_keep_their_share_of_the_day() {
    let mut state = State::default();
    let monday = date(2026, 12, 28);
    state.turn_to(monday);
    let limits = Limits::default();
    let room = |state: &State| state.has_room("news", RUN, &limits, 25_000_000);
    for _ in 0..5 {
        room(&state).expect("there is room");
        state.begin("news", run(), Path::new("/w"), false);
    }
    assert_eq!(room(&state), Err(Full::Own("day_cost")));

    // One of them ends for less than it might have.
    state.count("news", |_| true, cost(500_000));
    state
        .automations
        .get_mut("news")
        .expect("it")
        .runs
        .remove(0);
    assert_eq!(state.automations["news"].day.spent, cost(500_000));
    assert_eq!(room(&state), Err(Full::Own("day_cost")));
    state
        .automations
        .get_mut("news")
        .expect("it")
        .runs
        .remove(0);
    room(&state).expect("there is room again");

    // Midnight frees what was spent, and not what may still be.
    state.turn_to(date(2026, 12, 29));
    assert_eq!(state.automations["news"].day.spent, Spent::default());
    room(&state).expect("three wait");
    state.begin("news", run(), Path::new("/w"), false);
    room(&state).expect("four wait");
    state.begin("news", run(), Path::new("/w"), false);
    assert_eq!(room(&state), Err(Full::Own("day_cost")));
}

#[test]
fn what_a_run_spends_counts_once_and_on_its_day() {
    let mut state = State::default();
    state.turn_to(date(2026, 12, 28));
    state.begin("news", run(), Path::new("/w"), false);
    state.count("news", |_| true, cost(700_000));
    state.count("news", |_| true, cost(700_000));
    assert_eq!(state.day.spent, cost(700_000));
    state.turn_to(date(2026, 12, 29));
    state.count("news", |_| true, cost(900_000));
    assert_eq!(state.day.spent, cost(200_000));
    assert_eq!(state.day.runs, 0);
    state.count("other", |_| true, cost(1));
    state.count("news", |_| false, cost(1_000_000));
    assert_eq!(state.day.spent, cost(200_000));
}

#[test]
fn each_limit_of_a_day_holds() {
    let mut state = State::default();
    let limits = Limits {
        day_runs: 1,
        tokens: Some(10),
        day_tokens: Some(15),
        ..Limits::default()
    };
    let most = Spent {
        cost_micros: 0,
        tokens: 10,
    };
    state.begin("news", Run { most, ..run() }, Path::new("/w"), false);
    assert_eq!(
        state.has_room("news", most, &limits, u64::MAX),
        Err(Full::Own("day_runs"))
    );
    let more = Limits {
        day_runs: 9,
        ..limits
    };
    assert_eq!(
        state.has_room("news", most, &more, u64::MAX),
        Err(Full::Own("day_tokens"))
    );

    state.begin("other", run(), Path::new("/w"), false);
    assert_eq!(
        state.has_room("third", RUN, &Limits::default(), 3_000_000),
        Err(Full::All)
    );
}

#[test]
fn a_day_starts_empty() {
    let day = Day {
        date: Some(date(2026, 12, 28)),
        spent: RUN,
        runs: 3,
        asked: 2,
    };
    assert_eq!(day.on(date(2026, 12, 28)), day);
    assert_eq!(day.on(date(2026, 12, 29)).runs, 0);
}

#[test]
fn a_change_is_kept_and_a_broken_state_turns_everything_off() {
    let home = tempfile::tempdir().expect("a folder");
    let store = Store::new(home.path());
    assert_eq!(store.read().expect("nothing yet"), State::default());
    store
        .change_now(|state| {
            let entry = Entry {
                on: true,
                ..Entry::default()
            };
            state.automations.insert("news".to_owned(), entry);
        })
        .expect("written");
    assert!(store.read().expect("a state").automations["news"].on);

    fs::write(store.state_file(), "{").expect("written");
    let error = store.read().expect_err("it is broken");
    assert!(matches!(error, StateError::Unreadable(_)));
    assert!(error.to_string().contains("every automation is off"));
    store.change_now(|_| ()).expect("begun anew");
    assert_eq!(store.read().expect("a state"), State::default());

    fs::write(store.state_file(), r#"{"version":2,"automations":{}}"#).expect("written");
    store.read().expect_err("a later version wrote it");
}

#[test]
fn one_process_at_a_time_has_a_lock() {
    let home = tempfile::tempdir().expect("a folder");
    let store = Store::new(home.path());
    let held = store.try_lock("service").expect("a lock");
    assert!(held.is_some());
    assert!(store.try_lock("service").expect("a lock").is_none());
    drop(held);
    assert!(store.try_lock("service").expect("a lock").is_some());
}

#[test]
fn only_files_that_name_an_automation_are_listed() {
    let home = tempfile::tempdir().expect("a folder");
    let store = Store::new(home.path());
    assert!(store.names().expect("no folder").is_empty());
    for name in ["news", "fix-ci", "news.new", "Read Me"] {
        let file = store.dir().join(format!("{name}.md"));
        store.write(&file, b"text").expect("written");
    }
    store.write(&store.state_file(), b"{}").expect("written");
    assert_eq!(store.names().expect("names"), ["fix-ci", "news"]);
}

#[test]
fn a_file_is_read_and_never_a_link() {
    let home = tempfile::tempdir().expect("a folder");
    let file = home.path().join("news.md");
    assert_eq!(read_text(&file), Ok(None));
    fs::write(&file, "text").expect("written");
    assert_eq!(read_text(&file), Ok(Some("text".to_owned())));

    let link = home.path().join("link.md");
    std::os::unix::fs::symlink(&file, &link).expect("a link");
    assert!(read_text(&link).expect_err("a link").contains("is a link"));
    assert!(
        read_text(home.path())
            .expect_err("a folder")
            .contains("is not a file")
    );

    fs::write(&file, vec![b'a'; crate::file::FILE_MAX + 1]).expect("written");
    assert!(
        read_text(&file)
            .expect_err("long")
            .contains("larger than 64 KiB")
    );
    fs::write(&file, [0xff, 0xfe]).expect("written");
    assert!(read_text(&file).expect_err("bytes").contains("is not text"));
}
