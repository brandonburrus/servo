use super::*;

fn start(numbers: &[u64], change: Option<fn(&mut Settings)>) -> Asked {
    Asked::Start {
        numbers: numbers.to_vec(),
        settings: change.map(|change| {
            let mut settings = Settings::NOTHING;
            change(&mut settings);
            settings
        }),
    }
}

#[test]
fn each_word_turns_on_what_it_names_and_nothing_else() {
    let cases: [(&str, Asked); 10] = [
        ("", start(&[], None)),
        ("312", start(&[312], None)),
        ("#312 315 312", start(&[312, 315], None)),
        ("ci", start(&[], Some(|set| set.ci = true))),
        (
            "312 conflicts",
            start(&[312], Some(|set| set.conflicts = true)),
        ),
        ("comments", start(&[], Some(|set| set.comments = true))),
        (
            "resolve",
            start(&[], Some(|set| (set.comments, set.resolve) = (true, true))),
        ),
        (
            "reply 7",
            start(&[7], Some(|set| (set.comments, set.reply) = (true, true))),
        ),
        (
            "merge=auto",
            start(&[], Some(|set| set.merge = Merge::Auto)),
        ),
        (
            "all merge=ask",
            start(
                &[],
                Some(|set| {
                    *set = Settings {
                        reply: true,
                        ..Settings::default()
                    };
                }),
            ),
        ),
    ];
    for (typed, asked) in cases {
        assert_eq!(read(typed), Ok(asked), "{typed}");
    }
}

#[test]
fn the_other_commands_take_numbers_or_nothing() {
    assert_eq!(read("status"), Ok(Asked::Status(None)));
    assert_eq!(read("status #312"), Ok(Asked::Status(Some(312))));
    assert_eq!(read("stop"), Ok(Asked::Stop(Vec::new())));
    assert_eq!(read("stop 312 #315"), Ok(Asked::Stop(vec![312, 315])));
    assert_eq!(read(" configure "), Ok(Asked::Configure));
    for (typed, why) in [
        ("status x", "x is not the number of a pull request"),
        ("status 1 2", "status takes one pull request"),
        ("stop all", "all is not the number of a pull request"),
        ("stop 0", "0 is not the number of a pull request"),
        ("configure ci", "configure takes nothing after it"),
        ("merge=now", "merge=now is not one of none, ask, and auto"),
    ] {
        assert_eq!(read(typed), Err(why.to_owned()), "{typed}");
    }
    let unknown = read("cl").expect_err("there is no such word");
    assert!(
        unknown.starts_with("cl is not one of conflicts, ci, comments"),
        "{unknown}"
    );
    assert!(read("+5").is_err());
}

#[test]
fn completion_offers_what_can_come_next() {
    let pulls = [
        (312, "Add retry".to_owned()),
        (315, "Show progress".to_owned()),
    ];
    let words = |args: &str| -> Vec<String> {
        complete(args, &pulls)
            .into_iter()
            .map(|(word, _)| word)
            .collect()
    };
    let first = words("");
    assert_eq!(first[..3], ["312", "315", "conflicts"]);
    assert!(first.contains(&"status".to_owned()) && first.contains(&"merge=auto".to_owned()));
    assert_eq!(words("#31"), ["#312", "#315"]);
    assert_eq!(
        words("312 co"),
        ["conflicts", "comments"],
        "configure comes first or not at all"
    );
    assert_eq!(words("co"), ["conflicts", "comments", "configure"]);
    assert_eq!(words("312 "), {
        let mut rest = first.clone();
        rest.retain(|word| !["312", "status", "stop", "configure"].contains(&word.as_str()));
        rest
    });
    assert_eq!(words("merge=ask me"), Vec::<String>::new());
    assert_eq!(words("status 3"), ["312", "315"]);
    assert_eq!(words("status 312 "), Vec::<String>::new());
    assert_eq!(words("stop 312 "), ["315"]);
    assert_eq!(words("configure "), Vec::<String>::new());
}
