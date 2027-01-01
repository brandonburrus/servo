use super::*;
use servo_agent_plugin_sdk::Completion;

fn offered(rows: &[&str]) -> Completions {
    let rows = rows.iter().map(|row| Completion::new(*row, "issue"));
    Completions::new(rows.collect())
}

fn names(numbers: &Numbers, typed: &str) -> Vec<String> {
    let rows = numbers.matching(typed).into_iter();
    rows.map(|row| row.name).collect()
}

/// Until the session has answered, a number may stand for something but no list opens. After
/// it, both are as it said.
#[test]
fn a_hash_is_what_the_session_says_it_is() {
    let mut numbers = Numbers::default();
    let said = |numbers: &Numbers| (numbers.may_be_named(), numbers.are_named());
    assert!(numbers.unasked());
    assert_eq!(said(&numbers), (true, false));
    assert!(numbers.offer("", Completions::default().with_absent(true)));
    assert_eq!(said(&numbers), (false, false));
    assert!(!numbers.unasked());
    numbers.forget();
    assert!(numbers.unasked());
    assert!(numbers.offer("", Completions::default().with_reading(true)));
    assert!(numbers.reading(""));
    assert_eq!(said(&numbers), (true, true));
    assert!(numbers.offer("", offered(&["123", "45", "12"])));
    assert!(!numbers.reading(""));
    assert!(
        !numbers.offer("", offered(&["123", "45", "12"])),
        "the same again"
    );
    assert_eq!(
        names(&numbers, "1"),
        ["123", "12"],
        "in the order they came in"
    );
    assert_eq!(names(&numbers, "9"), Vec::<String>::new());
}

/// The reason is shown as it is given, but for what would change how it is drawn.
#[test]
fn a_problem_is_kept_as_text() {
    let mut numbers = Numbers::default();
    let problem = Some("timed \u{1b}[31mout".to_owned());
    numbers.offer("", Completions::default().with_problem(problem));
    let problem = numbers.problem().expect("one");
    assert!(
        problem.starts_with("timed") && !problem.contains('\u{1b}'),
        "{problem:?}"
    );
    numbers.offer("", offered(&[]));
    assert_eq!(numbers.problem(), None);
}

/// How a number stands is kept once it was offered, and one that was asked about is not asked
/// about again. What was offered for other digits does not say that there is no more.
#[test]
fn what_is_known_of_a_number_stays() {
    let mut numbers = Numbers::default();
    let row = Completion::new("45", "PR").with_state(Some(GithubState::Merged));
    numbers.offer("4", Completions::new(vec![row]));
    assert!(!numbers.reading("4") && numbers.reading("45"));
    numbers.offer("9", Completions::default().with_reading(true));
    assert!(!numbers.asked_about("9"));
    numbers.offer("9", Completions::default());
    assert!(numbers.asked_about("9") && numbers.asked_about("45"));
    assert_eq!(numbers.state("45"), Some(GithubState::Merged));
    assert_eq!(numbers.state("9"), None);
}
