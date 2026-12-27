use servo_agent_sdk::Completion;

use super::*;

fn offered(paths: &[&str]) -> Completions {
    Completions::new(
        paths
            .iter()
            .map(|path| Completion::new(*path, ""))
            .collect(),
    )
}

fn listed(files: &Files, typed: &str) -> Vec<String> {
    let rows = files.matching(typed).into_iter();
    rows.map(|row| row.name).collect()
}

/// A session can be a while with the next answer, and the list is drawn meanwhile.
#[test]
fn the_rows_are_narrowed_by_what_was_typed_since() {
    let mut files = Files::default();
    assert!(files.offer("", offered(&["src/", "src/Main.rs", "docs/src.md"])));
    assert_eq!(listed(&files, "sr"), ["src/", "src/Main.rs", "docs/src.md"]);
    assert_eq!(listed(&files, "src/ma"), ["src/Main.rs"], "in any case");
    assert_eq!(
        listed(&files, "src/"),
        ["src/Main.rs"],
        "a directory typed in full offers what is in it"
    );
    assert_eq!(listed(&files, "zzz"), Vec::<String>::new());
    let kinds: Vec<Kind> = files.matching("sr").iter().map(|row| row.kind).collect();
    assert_eq!(kinds, [Kind::Dir, Kind::File, Kind::File]);
}

/// An empty list says that it waits only until there was something to find.
#[test]
fn nothing_found_is_said_to_be_nothing_once_the_workspace_was_read() {
    let mut files = Files::default();
    assert!(!files.reading(), "nobody asked");
    assert!(files.asked(), "which is drawn");
    assert!(files.reading());
    assert!(!files.asked(), "once");
    assert!(!files.offer("", offered(&[]).with_reading(true)));
    assert!(files.reading());
    assert!(files.offer("", offered(&[])));
    assert!(!files.reading(), "it was read and has nothing");
    assert!(!files.offer("", offered(&[]).with_reading(true)));
    assert!(!files.reading(), "it is only read again");
}

/// Answers each question with what it was, or once it is told to.
struct Session(Vec<String>);

impl Session {
    fn ask(&mut self, asking: &mut Asking, typed: Option<&str>) -> Option<Completions> {
        asking.follow(typed, |typed| {
            self.0.push(typed.clone());
            async move { offered(&[&typed]) }.boxed()
        })
    }
}

#[test]
fn a_session_that_has_the_answer_is_asked_once_for_each_edit() {
    let (mut asking, mut session) = (Asking::default(), Session(Vec::new()));
    assert_eq!(session.ask(&mut asking, None), None, "nothing is named");
    assert_eq!(session.ask(&mut asking, Some("s")), Some(offered(&["s"])));
    assert_eq!(session.ask(&mut asking, Some("s")), None);
    assert_eq!(session.ask(&mut asking, Some("sr")), Some(offered(&["sr"])));
    asking.again();
    assert_eq!(session.ask(&mut asking, Some("sr")), None, "it was read");
    assert_eq!(session.ask(&mut asking, None), None);
    assert_eq!(
        session.ask(&mut asking, Some("sr")),
        Some(offered(&["sr"])),
        "a file can have been made since"
    );
    assert_eq!(session.0, ["s", "sr", "sr"]);
}

/// The workspace is read beside the session, which cannot say when it is done.
#[test]
fn a_session_that_still_reads_is_asked_again() {
    let mut asking = Asking::default();
    let reading = offered(&[]).with_reading(true);
    let first = asking.follow(Some("s"), |_| std::future::ready(reading.clone()).boxed());
    assert_eq!(first, Some(reading));
    let mut session = Session(Vec::new());
    assert_eq!(session.ask(&mut asking, Some("s")), None, "not at once");
    asking.again();
    assert_eq!(session.ask(&mut asking, Some("s")), Some(offered(&["s"])));
}

/// What was typed while an answer was on its way is asked about once that has come, so a
/// fast typist never has more than one question out.
#[tokio::test]
async fn an_answer_that_takes_a_while_is_waited_for_once() {
    let mut asking = Asking::default();
    let (answer, answered) = tokio::sync::oneshot::channel();
    let first = asking.follow(Some("s"), |_| async { answered.await.unwrap() }.boxed());
    assert_eq!(first, None);
    assert!(asking.is_waiting());
    let mut session = Session(Vec::new());
    assert_eq!(session.ask(&mut asking, Some("sr")), None);
    asking.again();
    assert_eq!(session.ask(&mut asking, Some("src")), None);
    assert!(session.0.is_empty());
    assert!(asking.landed().now_or_never().is_none(), "it is kept");
    answer.send(offered(&["src/"])).unwrap();
    assert_eq!(asking.landed().await, offered(&["src/"]));
    assert!(!asking.is_waiting());
    assert_eq!(
        session.ask(&mut asking, Some("src")),
        Some(offered(&["src"]))
    );
}

/// Whoever stops naming a file wants no answer any more.
#[tokio::test]
async fn a_question_about_nothing_is_dropped() {
    let mut asking = Asking::default();
    asking.follow(Some("s"), |_| std::future::pending().boxed());
    assert!(asking.is_waiting());
    asking.follow(None, |_| unreachable!("nothing is named"));
    assert!(!asking.is_waiting());
    assert!(asking.landed().now_or_never().is_none());
}

/// A resource is found by what it is called, and one that stands for many is gone on with,
/// as a folder is.
#[test]
fn a_resource_is_found_by_its_title_and_an_open_address_is_gone_on_with() {
    let mut files = Files::default();
    files.offer(
        "",
        Completions::new(vec![
            servo_agent_sdk::Completion::new("docs:guide://money", "Money and rounding"),
            servo_agent_sdk::Completion::new("docs:api://", "A page of the API"),
        ]),
    );
    let found = files.matching("round");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "docs:guide://money");
    assert_eq!(found[0].kind, Kind::File);
    assert_eq!(files.matching("page")[0].kind, Kind::Dir);
}
