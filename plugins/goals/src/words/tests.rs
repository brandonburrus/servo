use super::*;
use crate::testing::wish;

#[test]
fn a_line_is_one_line_and_not_longer_than_said() {
    assert_eq!(line("  a\n\tb  c ", 20), "a b c");
    assert_eq!(line("äbcdef", 4), "äbc…");
    assert!(!line("a\u{1b}[31mb", 20).contains('\u{1b}'));
}

#[test]
fn the_end_of_a_text_starts_at_a_character() {
    assert_eq!(tail("abc", 5), "abc");
    assert_eq!(tail("aäb", 2), "b");
    assert_eq!(tail("aäb", 3), "äb");
}

#[test]
fn numbers_read_as_words() {
    assert_eq!(dollars(5_000_000), "$5.00");
    assert_eq!(dollars(1_234_567), "$1.23");
    assert_eq!((turns(1), turns(4)), ("1 turn".into(), "4 turns".into()));
    for (ms, says) in [
        (40_000, "40s"),
        (12 * 60_000, "12m"),
        (7_200_000, "2h"),
        (7_500_000, "2h 5m"),
    ] {
        assert_eq!(time(ms), says);
    }
}

#[test]
fn the_model_reads_how_to_end_it() {
    let mut goal = Goal::new(wish("all tests pass"), 0);
    let brief = brief(&goal);
    for part in ["goal done", "goal blocked", "wake --in 10m", "second model"] {
        assert!(brief.contains(part), "{part}: {brief}");
    }
    assert!(!brief.contains("check, `"), "{brief}");
    goal.check = Some("cargo test".to_owned());
    goal.missing = "2 tests fail".to_owned();
    let told = push(&goal, None);
    assert!(told.contains("`cargo test`"), "{told}");
    let missing = "all tests pass\n\nStill missing: 2 tests fail\nGo on with it.";
    assert!(told.contains(missing), "{told}");
    goal.explained = true;
    let told = push(&goal, None);
    let short = " `goal done`, `goal blocked` and `wake --in` work as before.";
    assert!(told.ends_with(&format!("{missing}{short}")), "{told}");
    let told = push(&goal, Some("Next: 1.2 Move it"));
    assert!(told.contains("fail\nNext: 1.2 Move it\nGo on"), "{told}");
    assert!(reminder(&goal).contains("comes first"));
}

#[test]
fn a_model_without_a_price_has_only_turns() {
    let mut goal = Goal::new(wish("x"), 0);
    assert_eq!(at_most(&goal), "at most $5.00 or 50 turns");
    goal.priced = false;
    assert_eq!(at_most(&goal), "at most 50 turns");
}
