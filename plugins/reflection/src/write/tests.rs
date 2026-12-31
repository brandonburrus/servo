use super::*;

fn said(memory: Option<&str>) -> Lesson {
    Lesson {
        known: None,
        costly: false,
        again: false,
        from: Evidence::Said {
            quotes: vec!["port 8443".to_owned()],
            messages: vec!["staging is on port 8443".to_owned()],
            later: Vec::new(),
        },
        memory: memory.map(str::to_owned),
    }
}

fn ran(weakens: Option<&str>) -> Lesson {
    Lesson {
        known: None,
        costly: false,
        again: false,
        from: Evidence::Ran {
            failed: "cargo test".to_owned(),
            passed: "KEY=\u{2026} cargo test".to_owned(),
            weakens: weakens.map(str::to_owned),
        },
        memory: None,
    }
}

fn reply() -> Lesson {
    Lesson {
        known: None,
        costly: false,
        again: false,
        from: Evidence::Reply(vec!["I was wrong, it is pnpm.".to_owned()]),
        memory: None,
    }
}

fn memories(by: MemoryBy) -> Memories {
    let note = KeptMemory::new("staging-port", "Staging is on port 8080", by, "d1");
    Memories::new(vec![note])
}

fn note(more: Value) -> Value {
    let mut note = json!({
        "id": 0, "keep": true, "name": "Staging Port!", "about": "Staging is on port 8443",
        "details": "", "all_said": true, "changes": "new", "weakens": "no", "how": "",
    });
    let fields = note.as_object_mut().unwrap();
    fields.extend(more.as_object().unwrap().clone());
    json!({ "notes": [note] })
}

/// What becomes of `lesson` when the model answers `answer`, or why nothing does.
fn made(lesson: Lesson, answer: Value, memories: &Memories) -> Result<Outcome, &'static str> {
    let kind = Kind::ALL.into_iter().find(|kind| kind.is_of(&lesson.from));
    let mut taken = memories
        .notes
        .iter()
        .map(|note| note.name.clone())
        .collect();
    let answer = answer.to_string();
    let read = read(kind.unwrap(), &answer, &[lesson], memories, &mut taken, &[]);
    let (mut outcomes, dropped) = read.unwrap();
    outcomes.pop().ok_or_else(|| dropped[0])
}

#[test]
fn words_that_say_it_all_are_saved_at_once_and_others_wait() {
    let none = Memories::default();
    let whole = made(said(None), note(json!({})), &none).unwrap();
    assert_eq!(
        (whole.name.as_str(), whole.why.as_deref()),
        ("staging-port", None)
    );
    assert_eq!(
        whole.from,
        Shown::Said(vec!["staging is on port 8443".to_owned()])
    );
    let part = made(said(None), note(json!({"all_said": false})), &none).unwrap();
    assert!(part.why.is_some());
    // So much was typed later that the call did not see whether it was taken back.
    let mut long = said(None);
    if let Evidence::Said { later, .. } = &mut long.from {
        later.push("x".repeat(LATER + 1));
    }
    assert!(made(long, note(json!({})), &none).unwrap().why.is_some());
}

#[test]
fn a_note_that_is_wrong_is_replaced_or_removed() {
    let there = memories(MemoryBy::Model);
    let about = || said(Some("staging-port"));
    let new = made(about(), note(json!({"changes": "replace"})), &there).unwrap();
    assert_eq!((new.name.as_str(), new.did), ("staging-port", Did::Made));
    assert_eq!(
        (new.was.as_deref(), new.seen.as_deref()),
        (Some("Staging is on port 8080"), Some("d1"))
    );
    let gone = made(about(), note(json!({"changes": "remove"})), &there).unwrap();
    assert!(gone.removed);
    let what = MemoryWhat::Remove {
        about: "Staging is on port 8080".to_owned(),
    };
    assert_eq!(change(&gone), MemoryChange::new("staging-port", what));
    // One about no note removes nothing, and a new one takes a name that is free.
    assert_eq!(
        made(said(None), note(json!({"changes": "remove"})), &there),
        Err(NOTHING)
    );
    let other = made(said(None), note(json!({"changes": "replace"})), &there).unwrap();
    assert_eq!((other.name.as_str(), other.was), ("staging-port-2", None));
}

#[test]
fn what_the_owner_wrote_or_keeps_for_every_project_is_left() {
    let about = || said(Some("staging-port"));
    let answer = || note(json!({"changes": "replace"}));
    let own = made(about(), answer(), &memories(MemoryBy::Owner)).unwrap();
    assert_eq!(own.did, Did::Theirs);
    let mut everywhere = memories(MemoryBy::Model);
    everywhere.notes[0].everywhere = true;
    assert_eq!(
        made(about(), answer(), &everywhere).unwrap().did,
        Did::Theirs
    );
}

#[test]
fn a_way_that_may_weaken_security_waits_whoever_finds_it() {
    let none = Memories::default();
    let clean = made(ran(None), note(json!({})), &none).unwrap();
    assert_eq!(clean.why, None);
    assert_eq!(
        clean.about,
        "`cargo test` failed, `KEY=\u{2026} cargo test` passed"
    );
    let by_code = made(ran(Some("-k is bad")), note(json!({})), &none).unwrap();
    assert!(by_code.why.unwrap().contains("-k is bad"));
    let by_model = note(json!({"weakens": "yes", "how": "skips the hooks"}));
    let by_model = made(ran(None), by_model, &none).unwrap();
    assert!(by_model.why.unwrap().contains("skips the hooks"));
    for unclear in ["unsure", "", "maybe"] {
        let made = made(ran(None), note(json!({"weakens": unclear})), &none).unwrap();
        assert!(made.why.is_some(), "{unclear}");
    }
}

#[test]
fn what_only_the_model_said_waits_and_never_weakens_anything() {
    let none = Memories::default();
    let waits = made(reply(), note(json!({"about": "Use `pnpm`"})), &none).unwrap();
    assert!(waits.why.unwrap().starts_with("Only the model said this."));
    let unsafe_one = note(json!({"about": "Commit with `git commit --no-verify`"}));
    assert!(made(reply(), unsafe_one, &none).is_err());
    assert!(made(reply(), note(json!({"weakens": "unsure"})), &none).is_err());
}

#[test]
fn what_gives_no_note_is_dropped() {
    let there = memories(MemoryBy::Model);
    let same = note(json!({"about": "Staging is on port 8080"}));
    for (answer, why) in [
        (note(json!({"keep": false})), NOTHING),
        (json!({"notes": []}), NOTHING),
        (note(json!({"about": "  "})), NO_WORDS),
        (note(json!({"name": "???"})), NO_WORDS),
        (same, "a memory says it already"),
    ] {
        assert_eq!(made(said(None), answer, &there), Err(why));
    }
    let mut taken = BTreeSet::new();
    let lessons = [said(None)];
    assert!(read(Kind::Said, "no", &lessons, &there, &mut taken, &[]).is_none());
}

#[test]
fn a_long_note_goes_on_in_its_details() {
    let long = "word ".repeat(60);
    let (about, details) = words(&long, "more").unwrap();
    assert_eq!(about.chars().count(), ABOUT_CHARS);
    assert_eq!(details, format!("{}\n\nmore", long.trim()));
    let (about, details) = worded(&long, "true");
    assert!(about.chars().count() <= ABOUT_CHARS, "{about}");
    assert!(details.starts_with("Failed:\nword word"));
}

#[test]
fn each_call_sees_only_its_own_kind_of_evidence() {
    let lessons = [said(Some("staging-port")), ran(None), reply()];
    let there = memories(MemoryBy::Model);
    let input = |kind| -> Value {
        serde_json::from_str(&input(kind, &lessons, &there, &[]).unwrap()).unwrap()
    };
    let words = input(Kind::Said);
    assert_eq!(
        words["lessons"][0]["memory"]["says"],
        "Staging is on port 8080"
    );
    assert_eq!(words["lessons"].as_array().map(Vec::len), Some(1));
    assert_eq!(input(Kind::Ran)["lessons"][0]["id"], 1);
    assert_eq!(
        input(Kind::Reply)["lessons"][0]["replies"][0],
        "I was wrong, it is pnpm."
    );
    assert_eq!(super::input(Kind::Ran, &lessons[..1], &there, &[]), None);
    let asks = Asks {
        everybody: true,
        stops: true,
        hooks: true,
    };
    for kind in Kind::ALL {
        let schema = kind.schema(asks);
        let fields = schema["properties"]["notes"]["items"]["required"].as_array();
        for field in fields.unwrap() {
            let field = format!("\"{}\"", field.as_str().unwrap());
            assert!(kind.instructions(asks).contains(&field), "{kind:?} {field}");
        }
    }
}
