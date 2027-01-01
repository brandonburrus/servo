use servo_agent_plugin_sdk::MAX_ATTACHMENT_BYTES;

use super::*;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nthe rest of it";

fn png(name: &str) -> Attachment {
    Attachment::new(name, PNG.to_vec())
}

/// A message that says `text`, with a mention of each word in it that has an `@`.
fn message(text: &str) -> (Input, Vec<Mention>) {
    let mut mentions = Vec::new();
    let mut at = 0;
    for word in text.split(' ') {
        if let Some(path) = word.strip_prefix('@') {
            mentions.push(Mention {
                range: at..at + word.len(),
                paths: vec![path.to_owned()],
                typed_here: true,
            });
        }
        at += word.len() + 1;
    }
    let expand = mentions.iter().map(|mention| mention.range.clone());
    (Input::new(text).with_expand(expand.collect()), mentions)
}

fn named_in(input: &Input) -> Vec<&str> {
    let names = input.expand.iter();
    names.map(|name| &input.text[name.clone()]).collect()
}

/// A file that is attached is no text to read, and one that is not to be attached is left to
/// the session.
#[test]
fn each_file_is_attached_or_left_to_the_session() {
    let (mut input, mentions) = message("see @a.png and @b.rs and @a.png");
    let read = vec![Ok(png("a.png")), Err(Refused::NotOne), Ok(png("a.png"))];
    assert_eq!(attach(&mut input, &mentions, read, true), []);
    assert_eq!(input.text, "see @a.png and @b.rs and @a.png");
    assert_eq!(input.attachments, [png("a.png")], "the same bytes once");
    assert_eq!(named_in(&input), ["@b.rs"]);
}

#[test]
fn a_file_that_may_not_be_attached_is_sent_as_typed_with_the_reason() {
    let (mut input, mentions) = message("@key.png @b.rs");
    let read = vec![Err(Refused::Denied), Err(Refused::Missing)];
    let refused = attach(&mut input, &mentions, read, true);
    assert_eq!(
        refused,
        [Warning::new(
            "`@key.png` was sent as typed: a protected path is never attached",
            "copy the file elsewhere if it is meant to be sent"
        )]
    );
    assert_eq!(named_in(&input), ["@b.rs"]);
    assert!(input.attachments.is_empty());
}

#[test]
fn a_line_that_loads_a_skill_takes_no_file() {
    let (mut input, mentions) = message("/okf @a.png");
    let refused = attach(&mut input, &mentions, vec![Ok(png("a.png"))], false);
    assert_eq!(
        refused[0].message,
        "`@a.png` was sent as typed: a line that loads a skill cannot carry a file"
    );
    assert!(input.attachments.is_empty());
    assert!(input.expand.is_empty());
}

#[test]
fn a_file_that_has_no_room_on_the_line_is_sent_as_typed() {
    let large = |fill: u8| {
        let mut bytes = vec![fill; MAX_ATTACHMENT_BYTES];
        bytes[..PNG.len()].copy_from_slice(PNG);
        Attachment::new(&format!("{fill}.png"), bytes)
    };
    let (mut input, mentions) = message("@5.png");
    input.attachments = (1..=4).map(large).collect();
    let refused = attach(&mut input, &mentions, vec![Ok(large(5))], true);
    assert_eq!(
        refused[0].message,
        "`@5.png` was sent as typed: it would put this line over 128 MiB of files"
    );
    assert_eq!(input.attachments.len(), 4);
}

/// A sentence ends with a full stop that is not of the name, unless there is a file that has
/// it.
#[test]
fn the_first_spelling_that_there_is_is_the_one_that_is_meant() {
    let folder = tempfile::TempDir::new().expect("a folder");
    std::fs::write(folder.path().join("a.png"), PNG).expect("written");
    let places = Places {
        folder: Some(folder.path().to_owned()),
        denied: Some(Vec::new()),
        home: None,
    };
    let mention = |paths: &[&str], typed_here| Mention {
        range: 0..0,
        paths: paths.iter().map(|&path| path.to_owned()).collect(),
        typed_here,
    };
    let found = find(&mention(&["a.png.", "a.png"], true), &places);
    assert_eq!(found, Ok(png("a.png")));
    std::fs::write(folder.path().join("a.png."), "words").expect("written");
    let found = find(&mention(&["a.png.", "a.png"], true), &places);
    assert_eq!(found, Err(Refused::NotOne));

    let elsewhere = tempfile::TempDir::new().expect("a folder");
    let far = elsewhere.path().join("far.png");
    std::fs::write(&far, PNG).expect("written");
    let far = far.to_string_lossy();
    assert!(find(&mention(&[&far], true), &places).is_ok());
    assert_eq!(
        find(&mention(&[&far], false), &places),
        Err(Refused::NotTyped)
    );
}

#[test]
fn files_refused_for_one_reason_share_a_warning() {
    let (mut input, mentions) = message("@a.key @b.key @c.png");
    let read = vec![
        Err(Refused::Denied),
        Err(Refused::Denied),
        Err(Refused::Changed),
    ];
    let refused = attach(&mut input, &mentions, read, true);
    let said: Vec<_> = refused.iter().map(|it| &*it.message).collect();
    assert_eq!(
        said,
        [
            "`@a.key` and `@b.key` were sent as typed: a protected path is never attached",
            "`@c.png` was sent as typed: the file changed while it was read",
        ]
    );
}

/// A picture comes from the machine that the person sits at, whose own rules hold for it.
#[tokio::test]
async fn a_file_for_another_machine_is_looked_for_on_this_one() {
    let session = crate::agents::fake::FakeTree::of([]);
    *session.cwd.lock().expect("not poisoned") = Some("/work/project".into());
    assert_eq!(places(&*session, None).folder, Some("/work/project".into()));
    let mini = Machine::new("mini").with_read_denied(vec!["/home/ada/.ssh".into()]);
    let there = places(&*session, Some(&mini));
    assert_eq!(there.folder, None);
    assert_eq!(there.denied, Some(vec!["/home/ada/.ssh".into()]));
}
