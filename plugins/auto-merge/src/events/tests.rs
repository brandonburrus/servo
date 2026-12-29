use super::*;
use crate::settings::Settings;

fn check(job: u64) -> Cause {
    Cause::Check {
        name: "macOS".to_owned(),
        job: Some(job),
    }
}

fn comment(last: &str) -> Cause {
    Cause::Comment {
        id: "c1".to_owned(),
        node: "T_1".to_owned(),
        what: Said::Thread,
        by: "sam".to_owned(),
        person: true,
        place: None,
        last: last.to_owned(),
    }
}

/// One as a build wrote it whose model did not push yet, down to what is gone since.
fn followed(settings: Settings) -> Followed {
    let kept = serde_json::json!({
        "number": 312, "branch": "retry", "settings": settings, "since_ms": 0, "own": [],
        "fixes": [], "counted": 0, "cost": 0, "tried": {}, "paused": null, "told": [],
        "seen": [], "handed": [], "settled": [], "others": [], "allowed": [], "put_off": null,
        "refused": null, "yes": null, "merges": null, "checks": {}, "given": ["macOS"],
        "updating": null,
    });
    serde_json::from_value(kept).expect("it is read")
}

#[test]
fn each_thing_is_new_once() {
    let mut one = followed(Settings::default());
    one.hand(&[check(1), comment("a"), Cause::Conflict], "head");
    let again = vec![check(1), comment("a"), Cause::Conflict];
    assert_eq!(sort(&one, "head", again), (Vec::new(), Vec::new()));
    // The check ran again, somebody wrote more, and there is another commit.
    let more = vec![check(2), comment("b")];
    assert_eq!(sort(&one, "head", more.clone()).0, more);
    let next = vec![check(1), Cause::Conflict];
    assert_eq!(sort(&one, "next", next.clone()).0, next);
}

#[test]
fn what_is_turned_off_is_the_owners() {
    let mut one = followed(Settings::NOTHING);
    let all = vec![
        Cause::Conflict,
        check(1),
        comment("a"),
        Cause::Outdated,
        Cause::Unpushed {
            tip: "abc".to_owned(),
            count: 1,
        },
    ];
    let (fresh, theirs) = sort(&one, "head", all.clone());
    assert_eq!(fresh, all[4..], "its own commits are its own");
    assert_eq!(theirs, all[..4]);
    one.handed.insert("T_1".to_owned());
    assert_eq!(sort(&one, "head", vec![comment("a")]).0.len(), 1);
}
