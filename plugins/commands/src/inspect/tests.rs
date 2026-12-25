use super::*;
use crate::testing::{Fake, Said, does_its_work};

fn inspection() -> Inspection {
    use servo_agent_sdk::{MsgId, StoredRecord};
    let mut said = InspectedMessage::new(MsgId::from("msg_1"), "user", 1, "user.message");
    said.tokens = 3;
    said.records = vec![StoredRecord::new(
        1,
        "user.message",
        Some(r#"{"seq":1,"type":"user.message"}"#.into()),
    )];
    let mut ran = InspectedMessage::new(MsgId::from("msg_2"), "assistant", 3, "model.response");
    ran.tokens = 1_250;
    ran.commands = vec!["ls -la".to_owned(), "cargo test".to_owned()];
    ran.records = vec![
        StoredRecord::new(3, "model.response", Some(r#"{"seq":3}"#.into())),
        StoredRecord::new(4, "tool.started", None),
    ];
    let mut one = InspectedMessage::new(MsgId::from("msg_3"), "assistant", 9, "model.response");
    one.commands = vec!["git status".to_owned()];
    one.records = vec![StoredRecord::new(9, "model.response", None)];
    let mut inspection = Inspection::default();
    inspection.messages = vec![said, ran, one];
    inspection
}

/// A row is a message at a glance: its id, who said it, what it cost, the record it
/// came from, and what it ran, with the count when it ran more than one thing.
#[test]
fn the_inspection_page_is_a_row_per_message() {
    let page = inspection_page(&inspection());
    assert_eq!(page.title, "Session · 3 messages");
    let servo_agent_sdk::PageContent::Table { columns, rows } = page.content else {
        panic!("the inspection is a table");
    };
    assert_eq!(columns, ["Message", "Role", "Tokens", "Record", "Commands"]);
    let cells: Vec<&[String]> = rows.iter().map(|row| row.cells.as_slice()).collect();
    assert_eq!(cells[0], ["msg_1", "user", "~3", "seq 1 user.message", "-"]);
    assert_eq!(
        cells[1],
        [
            "msg_2",
            "assistant",
            "~1250",
            "seq 3 model.response",
            "2 · ls -la"
        ]
    );
    assert_eq!(cells[2][4], "git status");
}

/// Opening a row shows every record about it in log order, each exactly as the log
/// stores it, and a record the log had no line for says so where its line would be.
#[test]
fn a_rows_detail_is_its_records_as_stored_and_names_the_ones_the_log_lacks() {
    let page = inspection_page(&inspection());
    let servo_agent_sdk::PageContent::Table { rows, .. } = page.content else {
        panic!("the inspection is a table");
    };
    let text = |detail: Option<&servo_agent_sdk::PageDetail>| detail.map(|d| d.text().into_owned());
    assert_eq!(
        text(rows[0].detail.as_ref()).as_deref(),
        Some("seq 1  user.message\n{\"seq\":1,\"type\":\"user.message\"}")
    );
    assert_eq!(
        text(rows[1].detail.as_ref()).as_deref(),
        Some("seq 3  model.response\n{\"seq\":3}\n\nseq 4  tool.started: not in the log on disk")
    );
}

/// A problem with the log is on the page's edge and at the top of every detail, so the
/// missing lines are not mistaken for lines that were never written.
#[test]
fn a_log_that_could_not_be_read_says_why_above_the_records() {
    let mut unread = inspection();
    unread.unread = Some("this session keeps no log on disk".to_owned());
    let page = inspection_page(&unread);
    assert_eq!(page.title, "Session · 3 messages · log problem");
    let servo_agent_sdk::PageContent::Table { rows, .. } = page.content else {
        panic!("the inspection is a table");
    };
    for row in &rows {
        let detail = row.detail.as_ref().expect("a detail").text();
        assert!(
            detail.starts_with("Problem with the log: this session keeps no log on disk\n\nseq "),
            "{detail}"
        );
    }
}

/// One message is a message, not "1 messages".
#[test]
fn the_title_counts_one_message_in_the_singular() {
    let mut one = inspection();
    one.messages.truncate(1);
    assert_eq!(inspection_page(&one).title, "Session · 1 message");
}

/// `/inspect` opens the session's messages as a page and prints nothing.
#[tokio::test]
async fn inspect_opens_the_sessions_messages_as_a_page() {
    let said = Said::new();
    Inspect
        .run("", &said, Fake::inspecting(inspection()))
        .await
        .expect("the session is inspected");
    let [shown] = said.pages().try_into().expect("one page");
    let expected = inspection_page(&inspection());
    assert_eq!(shown.title, expected.title);
    let (
        servo_agent_sdk::PageContent::Table {
            columns: got_columns,
            rows: got_rows,
        },
        servo_agent_sdk::PageContent::Table { columns, rows },
    ) = (&shown.content, &expected.content)
    else {
        panic!("the inspection is a table");
    };
    assert_eq!(got_columns, columns);
    let cells = |rows: &[servo_agent_sdk::PageRow]| {
        rows.iter().map(|row| row.cells.clone()).collect::<Vec<_>>()
    };
    assert_eq!(cells(got_rows), cells(rows));
    let detail =
        |row: &servo_agent_sdk::PageRow| row.detail.as_ref().map(|d| d.text().into_owned());
    assert_eq!(
        got_rows.iter().map(detail).collect::<Vec<_>>(),
        rows.iter().map(detail).collect::<Vec<_>>()
    );
    assert!(said.said().is_empty(), "the conversation is left alone");
}

/// A session with nothing committed has nothing to look through: the person is told
/// so in the conversation and no empty page is opened over it.
#[tokio::test]
async fn inspect_says_so_when_there_is_nothing_to_look_through() {
    let said = Said::new();
    Inspect
        .run("", &said, Fake::inspecting(Inspection::default()))
        .await
        .expect("an empty session is not a failure");
    assert!(said.pages().is_empty());
    assert_eq!(said.said(), ["This session has no messages yet"]);
}

/// A session that cannot be inspected is a command that fails with the session's
/// reason, and a surface with no pages fails with its own.
#[tokio::test]
async fn inspect_fails_with_the_reason_of_whatever_cannot_do_it() {
    let said = Said::new();
    let error = Inspect
        .run("", &said, Fake::ready())
        .await
        .expect_err("the session cannot be inspected");
    assert!(error.to_string().contains("cannot be inspected"), "{error}");
    assert!(said.pages().is_empty());

    let bare = Said::new().without_pages();
    let error = Inspect
        .run("", &bare, Fake::inspecting(inspection()))
        .await
        .expect_err("the surface has no page");
    assert!(error.to_string().contains("cannot show a page"), "{error}");
}

/// That there is nothing to look through is the answer to what was asked.
#[tokio::test]
async fn saying_that_there_are_no_messages_is_work_done() {
    let surface = Said::new();
    let session = Fake::inspecting(Inspection::default());
    assert!(
        does_its_work("inspect", "", &surface, session).await,
        "{:?}",
        surface.said()
    );
}
