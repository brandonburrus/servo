use super::*;
use servo_agent_plugin_sdk::Completion;

fn offered(rows: &[&str], elsewhere: Option<&str>) -> Completions {
    let title = |title: &&str| {
        let quoted = format!("\"{title}\"");
        Completion::new(quoted.as_str(), "idle · 01DDDD").with_label(quoted.as_str())
    };
    let kind = Some(CompletionKind::Elsewhere);
    let more = elsewhere.map(|more| Completion::new("", more).with_kind(kind));
    Completions::new(rows.iter().map(title).chain(more).collect())
}

fn names(others: &OtherSessions, typed: &str) -> Vec<String> {
    let rows = others.matching(typed).into_iter();
    rows.map(|row| row.name).collect()
}

fn typing(query: &str) -> Mention {
    Mention {
        range: 4..5 + query.len(),
        query: query.to_owned(),
    }
}

/// Until the session has said that there are others, no list opens.
#[test]
fn an_and_is_what_the_session_says_it_is() {
    let mut others = OtherSessions::default();
    assert!(!others.are_named());
    assert!(others.offer("", Completions::default().with_absent(true)));
    assert!(!others.are_named());
    assert!(others.offer("", offered(&["Docs"], None)));
    assert!(others.are_named());
    assert!(!others.offer("", offered(&["Docs"], None)), "the same");
}

/// While the answer is on its way the rows there are are narrowed, and what they do not say is
/// not shown.
#[test]
fn rows_go_on_with_what_is_typed() {
    let mut others = OtherSessions::default();
    others.offer("", offered(&["Write the Docs", "Release"], Some("2 more")));
    assert_eq!(
        names(&others, ""),
        ["\"Write the Docs\"", "\"Release\"", ""]
    );
    assert_eq!(names(&others, "doc"), ["\"Write the Docs\""]);
    assert!(others.reading("doc") && !others.reading(""));
}

/// All projects are looked through for the name that it was asked for, and not for the next.
#[test]
fn all_projects_are_asked_about_for_one_name() {
    let mut others = OtherSessions::default();
    assert_eq!(others.question(Some(&typing("d"))).as_deref(), Some("d"));
    others.offer("d", offered(&[], Some("2 more")));
    others.look_everywhere(4);
    assert!(others.reading("d"), "the rows are those of this project");
    let everywhere = others.question(Some(&typing("d"))).expect("a question");
    assert_eq!(everywhere, "\nd");
    others.offer(&everywhere, offered(&["Docs"], None));
    assert_eq!(names(&others, "d"), ["\"Docs\""]);
    assert_eq!(
        others.question(Some(&typing("do"))).as_deref(),
        Some("\ndo")
    );
    assert_eq!(others.question(None), None);
    assert_eq!(others.question(Some(&typing(""))).as_deref(), Some(""));
}
