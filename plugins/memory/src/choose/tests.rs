use super::*;
use crate::note::{Important, Note};
use crate::store::{Key, Need, Used};

const NOW: i64 = 1_000_000_000;
const DAY: i64 = 24 * 60 * 60;

/// A note whose line has 150 characters, changed `days` ago.
fn entry(name: &str, days: i64) -> Entry {
    Entry {
        key: Key::new(Scope::Project, name),
        note: Note::new(&"x".repeat(150), "", By::Model),
        changed: NOW - days * DAY,
    }
}

fn many(count: usize) -> Vec<Entry> {
    (0..count)
        .map(|n| entry(&format!("n{n:03}"), 100 + n as i64))
        .collect()
}

fn why(entries: &[Entry], uses: &Uses, name: &str) -> Why {
    let whys = choose(entries, uses, NOW);
    let at = entries.iter().position(|entry| entry.key.name == name);
    whys[at.expect("the note")]
}

#[test]
fn all_of_them_are_listed_when_they_fit() {
    assert!(opening(&[], &Uses::new(), NOW, false).is_none());
    let mut global = entry("wide", 1);
    global.key.scope = Scope::Everywhere;
    global.note = Note {
        project: Some("shop".into()),
        ..Note::new("Likes short replies", "with details", By::Model)
    };
    let mut near = entry("near", 1);
    near.note.about = "Staging is on port 8443".into();
    let entries = [near, global];
    let (text, listed) = opening(&entries, &Uses::new(), NOW, false).unwrap();
    assert_eq!(listed.len(), 2);
    let list = text.strip_prefix(INTRO).unwrap();
    assert_eq!(
        list,
        "\nThis project:\n- near: Staging is on port 8443\n\
         \nIn every project:\n- wide (saved in shop): Likes short replies\n"
    );
    assert_eq!(choose(&entries, &Uses::new(), NOW), [Why::AllFit; 2]);
}

#[test]
fn the_text_keeps_to_its_room_and_says_what_is_left_out() {
    let entries = many(200);
    let (text, listed) = opening(&entries, &Uses::new(), NOW, false).unwrap();
    assert!(text.len() <= ROOM, "{}", text.len());
    assert!(text.len() > ROOM - 400, "{}", text.len());
    let left = 200 - listed.len();
    assert!(text.ends_with(&format!(
        "\n{left} more are not listed: memory search <text>\n"
    )));
    assert_eq!(opening(&entries, &Uses::new(), NOW, false).unwrap().0, text);
}

#[test]
fn the_owners_and_the_important_come_before_the_latest() {
    let mut entries = many(100);
    entries[90].note.by = By::Owner;
    entries[91].note.important = Important::Reflection;
    entries[92].note.important = Important::No;
    let mut uses = Uses::new();
    let read = Used {
        read: Some(NOW - DAY),
        ..Used::default()
    };
    uses.insert("n093".into(), read);
    assert_eq!(why(&entries, &uses, "n090"), Why::Yours);
    assert_eq!(why(&entries, &uses, "n091"), Why::Important);
    assert_eq!(why(&entries, &uses, "n092"), Why::NotListed);
    let (at, changed) = (NOW - DAY, entries[0].changed);
    assert_eq!(why(&entries, &uses, "n093"), Why::Lately { read: true, at });
    let first = Why::Lately {
        read: false,
        at: changed,
    };
    assert_eq!(why(&entries, &uses, "n000"), first);
}

#[test]
fn important_ones_leave_room_for_others() {
    let mut entries = many(100);
    for entry in &mut entries {
        entry.note.important = Important::Reflection;
    }
    entries[99].note.important = Important::Owner;
    assert_eq!(why(&entries, &Uses::new(), "n099"), Why::Important);
    let whys = choose(&entries, &Uses::new(), NOW);
    let important = whys.iter().filter(|why| **why == Why::Important).count();
    let lately = whys
        .iter()
        .filter(|why| matches!(why, Why::Lately { .. }))
        .count();
    assert!((20..30).contains(&important), "{important}");
    assert!(lately > 5, "{lately}");
}

#[test]
fn a_note_that_was_not_listed_for_long_gets_its_turn() {
    let entries = many(100);
    let mut uses = Uses::new();
    for entry in &entries {
        let listed = match entry.key.name.as_str() {
            "n080" => Some(NOW - 50 * DAY),
            _ => Some(NOW - DAY),
        };
        let used = Used {
            listed,
            ..Used::default()
        };
        uses.insert(entry.key.id(), used);
    }
    assert_eq!(why(&entries, &uses, "n080"), Why::Unseen);
    uses.remove("n081");
    assert_eq!(why(&entries, &uses, "n081"), Why::Unseen);
}

#[test]
fn a_new_note_is_listed_although_others_were_read_later() {
    let mut entries = many(100);
    let mut uses = Uses::new();
    for entry in &entries {
        let read = Used {
            read: Some(NOW - DAY),
            listed: Some(NOW - DAY),
            ..Used::default()
        };
        uses.insert(entry.key.id(), read);
    }
    entries.push(entry("fresh", 3));
    assert_eq!(why(&entries, &uses, "fresh"), Why::New);
}

/// Needed by sessions, each with its points and how many days ago.
fn needed(of: &[(u8, i64)]) -> Used {
    let needs = of.iter().enumerate().map(|(at, (points, days))| {
        let need = Need {
            at: NOW - days * DAY,
            points: *points,
        };
        (format!("ses_{at}"), need)
    });
    Used {
        needed: needs.collect(),
        ..Used::default()
    }
}

#[test]
fn the_most_needed_come_before_the_latest() {
    let mut entries = many(100);
    let mut uses = Uses::new();
    uses.insert("n095".into(), needed(&[(4, 30), (1, 3)]));
    uses.insert("n096".into(), needed(&[(1, 10)]));
    // Next to nothing is left of this one.
    uses.insert("n097".into(), needed(&[(1, 350)]));
    assert_eq!(why(&entries, &Uses::new(), "n095"), Why::NotListed);
    let at = NOW - 3 * DAY;
    assert_eq!(
        why(&entries, &uses, "n095"),
        Why::Needed { sessions: 2, at }
    );
    assert!(matches!(why(&entries, &uses, "n096"), Why::Needed { .. }));
    assert_eq!(why(&entries, &uses, "n097"), Why::NotListed);

    // The most points come first when these alone are too many, whoever was read later.
    for entry in &entries {
        uses.insert(entry.key.id(), needed(&[(1, 1)]));
    }
    uses.insert("n099".into(), needed(&[(2, 40), (2, 40)]));
    assert!(matches!(why(&entries, &uses, "n099"), Why::Needed { .. }));
    assert_eq!(why(&entries, &uses, "n098"), Why::NotListed);
    uses.insert("half".into(), needed(&[(4, 60)]));
    assert_eq!(points(&entry("half", 1), &uses, NOW), 20);

    // Points order those that are marked too.
    for entry in &mut entries {
        entry.note.important = Important::Reflection;
    }
    assert_eq!(why(&entries, &uses, "n099"), Why::Important);
}
