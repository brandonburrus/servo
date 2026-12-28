use super::*;
use crate::pull::Who;
use crate::track::Said;

#[test]
fn the_end_of_a_text_starts_with_a_whole_letter() {
    assert_eq!(end_of("abé", 2), "é");
    assert_eq!(end_of("abé", 1), "");
    assert_eq!(end_of("ab", 9), "ab");
    let mut room = 3;
    let mut all = Vec::new();
    push(&mut all, &mut room, "a".to_owned(), "1234");
    push(&mut all, &mut room, "b".to_owned(), "5");
    assert_eq!((all, room), (vec![("a".to_owned(), "234".to_owned())], 0));
}

#[test]
fn what_a_stranger_wrote_is_only_counted() {
    let note = |id: &str, by: &str| Note {
        id: id.to_owned(),
        by: Who {
            name: by.to_owned(),
            is_app: false,
        },
        text: format!("{by} says"),
        at: "now".to_owned(),
    };
    let talk = Talk {
        threads: vec![crate::pull::Thread {
            id: "T".to_owned(),
            path: "src/a.rs".to_owned(),
            line: Some(9),
            from: Some(7),
            notes: vec![note("1", "sam"), note("2", "eve")],
        }],
        reviews: vec![note("3", "sam")],
        ..Talk::default()
    };
    let of = |node: &str, what: Said| Cause::Comment {
        id: "c1".to_owned(),
        node: node.to_owned(),
        what,
        by: "sam".to_owned(),
        person: true,
        place: None,
        last: String::new(),
    };
    let trusted = BTreeSet::from(["1".to_owned(), "3".to_owned()]);
    let (name, text) = comment(&of("T", Said::Thread), &talk, &trusted).expect("it is there");
    assert_eq!(name, "github:comment-c1");
    assert!(text.starts_with("About src/a.rs, lines 7 to 9\n"), "{text}");
    assert!(
        text.contains("sam says") && !text.contains("eve says"),
        "{text}"
    );
    assert!(text.contains("1 more by people"), "{text}");
    let (_, text) = comment(&of("3", Said::Review), &talk, &trusted).expect("it is there");
    assert!(text.contains("sam says"));
    assert_eq!(comment(&Cause::Conflict, &talk, &trusted), None);
    assert_eq!(comment(&of("gone", Said::Thread), &talk, &trusted), None);
}
