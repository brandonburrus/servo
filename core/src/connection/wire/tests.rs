use std::time::Duration;

use futures::FutureExt as _;
use proptest::prelude::*;
use servo_agent_plugin_sdk::framing::{OPEN_MOST, READ_SIZE};
use servo_agent_plugin_sdk::protocol::connection::{
    ClientKind, Hello, INVALID_REQUEST, Interrupt, LINE_LIMIT, Leave, PIECE_SIZE, Piece, RunSlash,
};
use servo_agent_plugin_sdk::{NewSession, SwitchTo, Switched};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::*;

/// Far over what any test here sends in pieces.
const ROOMY: usize = 64 * 1024 * 1024;

/// How long to wait for what should happen at once.
const PATIENCE: Duration = Duration::from_secs(10);

/// What a reader makes of `bytes`, up to the end of them.
async fn read_all(bytes: &[u8]) -> Result<Vec<Incoming>, WireError> {
    let mut reader = Reader::new(bytes, ROOMY);
    let mut messages = Vec::new();
    while let Some(message) = reader.next().await? {
        messages.push(message);
    }
    Ok(messages)
}

/// The one message `line` is.
async fn read_one(line: &str) -> Incoming {
    let mut messages = read_all(format!("{line}\n").as_bytes())
        .await
        .expect("the connection goes on");
    assert_eq!(messages.len(), 1, "{messages:?}");
    messages.remove(0)
}

fn encode_call<C: Call>(id: u64, params: &C) -> String {
    super::encode_call(id, params).expect("it holds no path")
}

fn encode_tell<T: Tell>(params: &T) -> String {
    super::encode_tell(params).expect("it holds no path")
}

#[test]
fn what_cannot_be_written_is_an_error_and_not_a_panic() {
    use std::os::unix::ffi::OsStringExt as _;
    let path = std::path::PathBuf::from(std::ffi::OsString::from_vec(vec![0xff]));
    let switched = Switched::new("s".into()).with_cwd(Some(path.clone()));
    let line = encode_reply(3, &switched);
    let answer: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(answer["id"], 3);
    assert!(
        answer["error"]["message"]
            .as_str()
            .unwrap()
            .contains("written")
    );
    let new = SwitchTo::New(NewSession::default().with_cwd(path));
    assert!(super::encode_call(4, &new).is_err());
}

#[test]
fn members_are_written_in_the_order_the_protocol_shows() {
    assert_eq!(
        encode_call(7, &RunSlash::new("cost", "")),
        r#"{"jsonrpc":"2.0","id":7,"method":"slash.run","params":{"name":"cost","args":""}}"#
    );
    assert_eq!(
        encode_tell(&Piece::new(3, "{}", true)),
        r#"{"jsonrpc":"2.0","method":"piece","params":{"id":3,"data":"{}","last":true}}"#
    );
    assert_eq!(
        encode_reply(7, &Leave::default()),
        r#"{"jsonrpc":"2.0","id":7,"result":{}}"#
    );
    assert_eq!(
        encode_refusal(Some(7), &RpcError::with_code(-32601, "no such method")),
        r#"{"jsonrpc":"2.0","id":7,"error":{"code":-32601,"message":"no such method"}}"#
    );
}

#[test]
fn a_refusal_of_a_line_that_could_not_be_read_names_no_call() {
    assert_eq!(
        encode_refusal(None, &RpcError::with_code(-32700, "not JSON")),
        r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"not JSON"}}"#
    );
}

#[tokio::test]
async fn a_call_is_read_back_with_its_parameters() {
    let sent = Interrupt::default().with_jobs(true);

    let Incoming::Call { id, method, params } = read_one(&encode_call(9, &sent)).await else {
        panic!("a call");
    };

    assert_eq!((id, method.as_str()), (9, "interrupt"));
    assert_eq!(
        serde_json::from_str::<Interrupt>(params.get()).expect("params"),
        sent
    );
}

#[tokio::test]
async fn a_notification_is_read_back_with_its_parameters() {
    let sent = Hello::new(ClientKind::Script, "1.2.3");
    let line = r#"{"jsonrpc":"2.0","method":"hi","params":{"protocol":10,"version":"1.2.3","client":"script"}}"#;

    let Incoming::Tell { method, params } = read_one(line).await else {
        panic!("a notification");
    };

    assert_eq!(method, "hi");
    assert_eq!(
        serde_json::from_str::<Hello>(params.get()).expect("params"),
        sent
    );
}

#[tokio::test]
async fn an_answer_and_a_refusal_are_read_back_for_the_call_they_name() {
    let refusal = RpcError::with_code(-32602, "no such parameters");

    let Incoming::Reply {
        id: 4,
        result: Ok(result),
    } = read_one(&encode_reply(4, &Interrupt::default())).await
    else {
        panic!("an answer");
    };
    assert_eq!(result.get(), r#"{"jobs":false}"#);

    let Incoming::Reply {
        id: 5,
        result: Err(error),
    } = read_one(&encode_refusal(Some(5), &refusal)).await
    else {
        panic!("a refusal");
    };
    assert_eq!(error, refusal);
}

#[tokio::test]
async fn an_answer_of_null_is_still_an_answer() {
    let read = read_one(r#"{"jsonrpc":"2.0","id":4,"result":null}"#).await;

    let Incoming::Reply {
        id: 4,
        result: Ok(result),
    } = read
    else {
        panic!("an answer: {read:?}");
    };
    assert_eq!(result.get(), "null");
}

#[tokio::test]
async fn parameters_left_out_are_an_empty_object() {
    let Incoming::Call { params, .. } =
        read_one(r#"{"jsonrpc":"2.0","id":1,"method":"stop"}"#).await
    else {
        panic!("a call");
    };
    assert_eq!(params.get(), "{}");

    let Incoming::Tell { params, .. } = read_one(r#"{"jsonrpc":"2.0","method":"state"}"#).await
    else {
        panic!("a notification");
    };
    assert_eq!(params.get(), "{}");
}

#[tokio::test]
async fn blank_lines_and_members_nobody_defined_are_passed_over() {
    let read =
        read_all(b"\n  \r\n{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"stop\",\"meta\":[1]}\n\n")
            .await
            .expect("the connection goes on");

    assert!(
        matches!(read.as_slice(), [Incoming::Call { id: 1, .. }]),
        "{read:?}"
    );
}

#[tokio::test]
async fn json_that_is_no_message_is_told_and_the_next_one_is_read() {
    let cases = [
        ("5", None),
        ("null", None),
        (r#"["2.0",3,"stop",{}]"#, None),
        ("{}", None),
        (r#"{"jsonrpc":"2.0"}"#, None),
        (r#"{"jsonrpc":"2.0","id":3}"#, Some(3)),
        (r#"{"jsonrpc":"2.0","id":3,"method":7}"#, Some(3)),
        (r#"{"jsonrpc":"1.0","id":3,"method":"stop"}"#, Some(3)),
        (r#"{"jsonrpc":2.0,"id":3,"method":"stop"}"#, Some(3)),
        (r#"{"id":3,"method":"stop"}"#, Some(3)),
        (r#"{"jsonrpc":"2.0","id":"three","method":"stop"}"#, None),
        (r#"{"jsonrpc":"2.0","id":null,"method":"stop"}"#, None),
        (r#"{"jsonrpc":"2.0","id":-3,"method":"stop"}"#, None),
        (r#"{"jsonrpc":"2.0","result":{}}"#, None),
    ];
    for (line, refused) in cases {
        let stream = format!("{line}\n{}\n", encode_call(9, &Leave::default()));

        let read = read_all(stream.as_bytes())
            .await
            .unwrap_or_else(|error| panic!("{line}: {error}"));

        let [
            Incoming::Malformed { id, message },
            Incoming::Call { id: 9, .. },
        ] = read.as_slice()
        else {
            panic!("{line}: {read:?}");
        };
        assert_eq!(*id, refused, "{line}");
        assert!(!message.is_empty(), "{line}");
    }
}

/// Refusing what looks like an answer could be taken for the answer to a call of
/// the other side's own, whose ids are counted apart from ours.
#[tokio::test]
async fn an_answer_in_another_version_names_no_call_to_refuse() {
    let read = read_one(r#"{"jsonrpc":"1.0","id":3,"result":{}}"#).await;

    assert!(
        matches!(read, Incoming::Malformed { id: None, .. }),
        "{read:?}"
    );
}

#[tokio::test]
async fn what_the_other_side_could_not_read_is_passed_on_with_its_reason() {
    let refusal = RpcError::with_code(-32700, "that was not JSON");

    let read = read_one(&encode_refusal(None, &refusal)).await;

    let Incoming::Malformed { id: None, message } = read else {
        panic!("it answers no call: {read:?}");
    };
    assert!(message.contains("that was not JSON"), "{message}");
}

#[tokio::test]
async fn an_answer_nobody_can_read_still_ends_the_call_it_names() {
    for line in [
        r#"{"jsonrpc":"2.0","id":3,"error":"boom"}"#,
        r#"{"jsonrpc":"2.0","id":3,"error":null}"#,
        r#"{"jsonrpc":"2.0","id":3,"result":{},"error":"boom"}"#,
    ] {
        let read = read_one(line).await;

        let Incoming::Reply {
            id: 3,
            result: Err(error),
        } = read
        else {
            panic!("{line}: {read:?}");
        };
        assert_eq!(error.code, INVALID_REQUEST, "{line}");
    }
}

#[tokio::test]
async fn a_line_that_is_not_json_ends_the_connection() {
    for line in [
        &b"hello\n"[..],
        b"{\"jsonrpc\":\"2.0\",\"id\":3\n",
        b"{\"jsonrpc\":5,\n",
        b"{} {}\n",
        b"{\"jsonrpc\":\"2.0\",\"method\":\"\xff\"}\n",
    ] {
        let read = read_all(line).await;

        assert!(
            matches!(read, Err(WireError::NotJson(_))),
            "{}: {read:?}",
            String::from_utf8_lossy(line)
        );
    }
}

/// A call whose line is `length` bytes long.
fn line_of(length: usize) -> Vec<u8> {
    let around = encode_call(1, &RunSlash::new("", "")).len();
    encode_call(1, &RunSlash::new("x".repeat(length - around), "")).into_bytes()
}

#[tokio::test]
async fn a_line_may_be_as_long_as_the_limit_and_no_longer() {
    let mut longest = line_of(LINE_LIMIT);
    longest.push(b'\n');
    let read = read_all(&longest).await.expect("the longest line is read");
    assert!(matches!(read.as_slice(), [Incoming::Call { .. }]));

    let mut over = line_of(LINE_LIMIT + 1);
    over.push(b'\n');
    let read = read_all(&over).await;
    assert!(matches!(read, Err(WireError::LineTooLong(LINE_LIMIT))));
}

#[tokio::test]
async fn a_line_that_never_ends_is_given_up_on_at_the_limit() {
    let offered = 8 * LINE_LIMIT as u64;
    let mut endless = tokio::io::repeat(b'x').take(offered);

    let read = Reader::new(&mut endless, ROOMY).next().await;

    assert!(
        matches!(read, Err(WireError::LineTooLong(LINE_LIMIT))),
        "{read:?}"
    );
    let taken = offered - endless.limit();
    assert!(
        taken <= (LINE_LIMIT + READ_SIZE) as u64,
        "{taken} bytes were taken in"
    );
}

#[tokio::test]
async fn input_that_ends_between_messages_ends_clean_and_part_way_does_not() {
    let whole = format!("{}\n", encode_call(1, &Leave::default()));
    assert!(read_all(b"").await.expect("a clean end").is_empty());
    assert_eq!(
        read_all(whole.as_bytes()).await.expect("a clean end").len(),
        1
    );

    for part in [&whole[..whole.len() - 1], &whole[..5]] {
        let read = read_all(part.as_bytes()).await;
        assert!(
            matches!(&read, Err(WireError::Io(error)) if error.kind() == io::ErrorKind::UnexpectedEof),
            "{read:?}"
        );
    }
}

/// What is polled in a `select!` is dropped whenever another branch is ready.
#[tokio::test]
async fn a_read_dropped_part_way_through_a_line_loses_nothing() {
    let (mut far, near) = tokio::io::duplex(1024);
    let mut reader = Reader::new(near, ROOMY);
    let line = format!("{}\n", encode_call(1, &RunSlash::new("cost", "")));
    let (first, second) = line.split_at(20);

    far.write_all(first.as_bytes()).await.expect("write");
    assert!(reader.next().now_or_never().is_none(), "half a line");
    assert!(reader.next().now_or_never().is_none(), "still half a line");
    far.write_all(second.as_bytes()).await.expect("write");

    let read = reader.next().await.expect("it goes on");
    assert!(
        matches!(&read, Some(Incoming::Call { method, .. }) if method == "slash.run"),
        "{read:?}"
    );
}

#[tokio::test]
async fn a_connection_that_breaks_says_how() {
    struct Broken;
    impl AsyncRead for Broken {
        fn poll_read(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            _: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            std::task::Poll::Ready(Err(io::ErrorKind::ConnectionReset.into()))
        }
    }

    let error = Reader::new(Broken, ROOMY)
        .next()
        .await
        .expect_err("the socket failed");

    assert!(
        matches!(&error, WireError::Io(error) if error.kind() == io::ErrorKind::ConnectionReset)
    );
    assert!(error.to_string().contains("connection reset"), "{error}");
}

#[test]
fn each_end_of_a_connection_says_what_happened() {
    for (error, said) in [
        (WireError::Io(io::ErrorKind::TimedOut.into()), "timed out"),
        (WireError::LineTooLong(LINE_LIMIT), "1048576 byte limit"),
        (WireError::MessageTooLong, "in pieces"),
        (
            WireError::NotJson("expected value".to_owned()),
            "expected value",
        ),
    ] {
        assert!(error.to_string().contains(said), "{error}");
    }
}

fn piece_line(id: u64, data: &str, last: bool) -> String {
    format!("{}\n", encode_tell(&Piece::new(id, data, last)))
}

/// `message` in lines of `size` characters each.
fn in_pieces(id: u64, message: &str, size: usize) -> Vec<String> {
    let letters: Vec<char> = message.chars().collect();
    let count = letters.chunks(size).len();
    letters
        .chunks(size)
        .enumerate()
        .map(|(at, piece)| piece_line(id, &piece.iter().collect::<String>(), at + 1 == count))
        .collect()
}

/// The name of the slash command each message runs.
fn names(messages: &[Incoming]) -> Vec<String> {
    messages
        .iter()
        .map(|message| match message {
            Incoming::Call { params, .. } => {
                serde_json::from_str::<RunSlash>(params.get())
                    .expect("params")
                    .name
            }
            other => panic!("not a call: {other:?}"),
        })
        .collect()
}

#[tokio::test]
async fn pieces_are_joined_and_only_the_whole_message_comes_out() {
    let name = "caf\u{e9} \u{1f980} \"\\\n".repeat(20);
    let message = encode_call(1, &RunSlash::new(&name, ""));

    let read = read_all(in_pieces(8, &message, 7).concat().as_bytes())
        .await
        .expect("read");

    assert_eq!(names(&read), [name]);
}

#[tokio::test]
async fn pieces_of_two_messages_may_take_turns() {
    let first = in_pieces(1, &encode_call(1, &RunSlash::new("first", "")), 20);
    let second = in_pieces(2, &encode_call(2, &RunSlash::new("second", "")), 9);
    let between = format!("{}\n", encode_call(3, &RunSlash::new("between", "")));
    let mut lines = vec![first[0].clone(), second[0].clone(), between];
    lines.extend(second[1..].iter().cloned());
    lines.extend(first[1..].iter().cloned());

    let read = read_all(lines.concat().as_bytes()).await.expect("read");

    assert_eq!(names(&read), ["between", "second", "first"]);
}

/// An empty piece holds no bytes, and what is kept of it takes room all the same.
#[tokio::test]
async fn only_so_many_messages_are_open_at_once_whatever_is_in_them() {
    let open = |count: u64| (1..=count).map(|id| piece_line(id, "", false));
    let most = OPEN_MOST as u64;
    let message = encode_call(1, &RunSlash::new("last", ""));

    let last = piece_line(most, &message, true);
    let lines: String = open(most).chain([last]).collect();
    let mut reader = Reader::new(lines.as_bytes(), ROOMY);
    let read = reader.next().await.expect("they fit").expect("a message");
    assert_eq!(names(&[read]), ["last"]);

    let lines: String = open(most + 1).collect();
    let refused = read_all(lines.as_bytes()).await;
    assert!(matches!(refused, Err(WireError::MessageTooLong)));
}

#[tokio::test]
async fn unfinished_messages_may_hold_the_limit_between_them_and_no_more() {
    let message = encode_call(1, &RunSlash::new("cost", ""));
    let (start, end) = message.split_at(10);
    let lines = [
        piece_line(1, start, false),
        piece_line(2, start, false),
        piece_line(1, end, true),
        piece_line(2, end, true),
    ]
    .concat();
    // The most held at once: one message whole, and the start of the other.
    let most = message.len() + start.len();

    let mut reader = Reader::new(lines.as_bytes(), most);
    let mut read = Vec::new();
    while let Some(message) = reader.next().await.expect("it fits") {
        read.push(message);
    }
    assert_eq!(names(&read), ["cost", "cost"]);

    let refused = Reader::new(lines.as_bytes(), most - 1).next().await;
    assert!(
        matches!(refused, Err(WireError::MessageTooLong)),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_message_that_was_read_no_longer_counts_against_the_limit() {
    let message = encode_call(1, &RunSlash::new("cost", ""));
    let lines: String = (0..50).flat_map(|id| in_pieces(id, &message, 10)).collect();

    let mut reader = Reader::new(lines.as_bytes(), message.len());
    for at in 0..50 {
        let read = reader.next().await;
        assert!(
            matches!(read, Ok(Some(Incoming::Call { .. }))),
            "message {at}: {read:?}"
        );
    }
}

#[tokio::test]
async fn a_piece_nobody_can_join_is_told_and_the_next_message_is_read() {
    let nested = encode_tell(&Piece::new(2, "{}", true));
    for line in [
        piece_line(1, &nested, true),
        "{\"jsonrpc\":\"2.0\",\"method\":\"piece\",\"params\":{\"id\":1}}\n".to_owned(),
        "{\"jsonrpc\":\"2.0\",\"method\":\"piece\"}\n".to_owned(),
    ] {
        let stream = format!("{line}{}\n", encode_call(9, &Leave::default()));

        let read = read_all(stream.as_bytes()).await.expect("read");

        assert!(
            matches!(
                read.as_slice(),
                [
                    Incoming::Malformed { id: None, .. },
                    Incoming::Call { id: 9, .. }
                ]
            ),
            "{line}: {read:?}"
        );
    }
}

#[tokio::test]
async fn pieces_that_do_not_join_into_json_end_the_connection() {
    let lines = piece_line(1, "{\"jsonrpc\":", false) + &piece_line(1, "oops", true);

    let read = read_all(lines.as_bytes()).await;

    assert!(matches!(read, Err(WireError::NotJson(_))), "{read:?}");
}

#[tokio::test]
async fn input_that_ends_between_two_pieces_ends_part_way() {
    let read = read_all(piece_line(1, "{\"jsonrpc\":", false).as_bytes()).await;

    assert!(
        matches!(&read, Err(WireError::Io(error)) if error.kind() == io::ErrorKind::UnexpectedEof),
        "{read:?}"
    );
}

#[tokio::test]
async fn a_read_dropped_between_two_pieces_loses_neither() {
    let (mut far, near) = tokio::io::duplex(4096);
    let mut reader = Reader::new(near, ROOMY);
    let message = encode_call(1, &RunSlash::new("cost", ""));
    let (start, end) = message.split_at(10);

    let first = piece_line(1, start, false);
    far.write_all(first.as_bytes()).await.expect("write");
    assert!(reader.next().now_or_never().is_none(), "half a message");
    let second = piece_line(1, end, true);
    far.write_all(second.as_bytes()).await.expect("write");

    let read = reader.next().await.expect("read").expect("a message");
    assert_eq!(names(&[read]), ["cost"]);
}

/// The lines `outbound` writes from what is queued now.
async fn lines_of(outbound: &Outbound) -> Vec<String> {
    let mut written = Vec::new();
    outbound.close();
    outbound.write_to(&mut written).await.expect("written");
    let written = String::from_utf8(written).expect("lines are text");
    assert!(written.is_empty() || written.ends_with('\n'));
    written.lines().map(ToOwned::to_owned).collect()
}

/// The piece a line carries.
fn piece_of(line: &str) -> Piece {
    let Ok(Incoming::Tell { method, params }) = parse(line) else {
        panic!("not a notification: {line:.80}");
    };
    assert_eq!(method, "piece");
    serde_json::from_str(params.get()).expect("a piece")
}

/// A message whose JSON is exactly `length` bytes long.
fn message_of(length: usize) -> String {
    String::from_utf8(line_of(length)).expect("text")
}

#[tokio::test]
async fn ordered_messages_are_lines_in_the_order_they_were_pushed() {
    let outbound = Outbound::new();
    let messages: Vec<String> = (0..20)
        .map(|id| encode_call(id, &Leave::default()))
        .collect();
    for message in &messages {
        outbound.push(Lane::Ordered, message.clone());
    }

    assert_eq!(lines_of(&outbound).await, messages);
}

#[tokio::test]
async fn only_a_message_over_the_piece_size_is_cut() {
    let whole = Outbound::new();
    whole.push(Lane::Ordered, message_of(PIECE_SIZE));
    let lines = lines_of(&whole).await;
    assert!(lines == [message_of(PIECE_SIZE)], "{} lines", lines.len());

    let cut = Outbound::new();
    cut.push(Lane::Ordered, message_of(PIECE_SIZE + 1));
    let pieces: Vec<Piece> = lines_of(&cut)
        .await
        .iter()
        .map(|line| piece_of(line))
        .collect();
    let sizes: Vec<_> = pieces
        .iter()
        .map(|piece| (piece.data.len(), piece.last))
        .collect();
    assert_eq!(sizes, [(PIECE_SIZE, false), (1, true)]);
}

/// Characters of two, three, and four bytes, so that every way a cut can fall
/// inside one comes up, and enough quotes that escaping doubles a piece.
#[tokio::test]
async fn a_long_message_is_cut_between_characters_and_joined_as_it_was() {
    for name in [
        "\u{e9}\u{20ac}\u{1f980}".repeat(200_000),
        "\"\\".repeat(400_000),
    ] {
        let message = encode_call(1, &RunSlash::new(&name, ""));
        assert!(message.len() > LINE_LIMIT);
        let outbound = Outbound::new();
        outbound.push(Lane::Ordered, message.clone());

        let lines = lines_of(&outbound).await;

        for line in &lines {
            assert!(line.len() < LINE_LIMIT, "a line of {} bytes", line.len());
            assert!(piece_of(line).data.len() <= PIECE_SIZE);
        }
        assert!(
            lines.len() <= message.len() / PIECE_SIZE + 2,
            "{} pieces for {} bytes",
            lines.len(),
            message.len()
        );
        let read = read_all((lines.join("\n") + "\n").as_bytes())
            .await
            .expect("read");
        assert!(names(&read) == [name], "it came out changed");
    }
}

#[tokio::test]
async fn the_order_holds_around_long_messages_and_each_has_its_own_number() {
    let outbound = Outbound::new();
    let sent: Vec<String> = ["a", "b", "c", "d"]
        .iter()
        .zip([1, PIECE_SIZE + 10, 2 * PIECE_SIZE, 1])
        .map(|(name, length)| name.repeat(length))
        .collect();
    for name in &sent {
        let message = encode_call(1, &RunSlash::new(name, ""));
        outbound.push(Lane::Ordered, message);
    }

    let lines = lines_of(&outbound).await;

    assert_eq!(lines.len(), 1 + 2 + 3 + 1);
    let numbers: Vec<u64> = lines[1..6].iter().map(|line| piece_of(line).id).collect();
    assert_eq!(numbers[0], numbers[1]);
    assert_eq!(numbers[2], numbers[4]);
    assert_ne!(numbers[0], numbers[2]);
    let read = read_all((lines.join("\n") + "\n").as_bytes())
        .await
        .expect("read");
    assert!(names(&read) == sent, "they came out in another order");
}

#[tokio::test]
async fn nothing_is_queued_once_it_is_closed() {
    let outbound = Outbound::new();
    outbound.push(Lane::Ordered, "1".to_owned());
    outbound.close();
    outbound.push(Lane::Ordered, "2".to_owned());
    outbound.push(Lane::Quick, "3".to_owned());

    assert_eq!(lines_of(&outbound).await, ["1"]);
    assert_eq!(lines_of(&outbound).await, [""; 0]);
}

#[tokio::test]
async fn quick_messages_are_written_before_any_ordered_one() {
    let outbound = Outbound::new();
    outbound.push(Lane::Ordered, "1".to_owned());
    outbound.push(Lane::Ordered, "2".to_owned());
    outbound.push(Lane::Quick, message_of(PIECE_SIZE));
    outbound.push(Lane::Quick, "4".to_owned());

    let lines = lines_of(&outbound).await;

    assert_eq!(lines[1..], ["4", "1", "2"]);
}

/// A message in pieces at the front of the quick lane would hold up everything that
/// has to be quick.
#[tokio::test]
async fn a_message_too_long_to_be_quick_keeps_its_place() {
    let outbound = Outbound::new();
    outbound.push(Lane::Ordered, "1".to_owned());
    outbound.push(Lane::Quick, message_of(PIECE_SIZE + 1));
    outbound.push(Lane::Quick, "3".to_owned());

    let lines = lines_of(&outbound).await;

    assert_eq!(lines.len(), 4);
    assert_eq!(lines[..2], ["3", "1"]);
    assert!(!piece_of(&lines[2]).last);
    assert!(piece_of(&lines[3]).last);
}

/// An interrupt is for the messages before it, unless they are too long to wait for.
#[tokio::test]
async fn a_message_goes_past_long_ones_and_behind_the_short_ones_before_them() {
    let outbound = Outbound::new();
    let push = |lane, message: &str| outbound.push(lane, message.to_owned());
    push(Lane::Ordered, "1");
    assert_eq!(push(Lane::PastLong, "2").passed, None);
    push(Lane::Ordered, "3");
    let long = push(Lane::Ordered, &message_of(PIECE_SIZE + 1));
    let short = push(Lane::Ordered, "4");
    let past = push(Lane::PastLong, "5");
    assert_eq!(past.passed, Some(long.number));
    assert!(long.number < short.number && short.number < past.number);
    let itself = push(Lane::PastLong, &message_of(PIECE_SIZE + 1));
    assert_eq!(
        itself.passed, None,
        "it is no quicker than what it would pass"
    );

    let lines = lines_of(&outbound).await;

    assert_eq!(lines[..4], ["1", "2", "3", "5"]);
    let sent = |line: &String| match parse(line) {
        Ok(Incoming::Tell { .. }) => piece_of(line).id,
        _ => u64::MAX,
    };
    let rest: Vec<u64> = lines[4..].iter().map(sent).collect();
    let (long, itself) = (long.number, itself.number);
    assert_eq!(rest, [long, long, u64::MAX, itself, itself]);
    assert_eq!(lines[6], "4");
}

/// An interrupt sent behind a big message is why the two lanes exist.
#[tokio::test]
async fn a_quick_message_waits_for_no_more_than_the_line_being_written() {
    let (near, mut far) = tokio::io::duplex(64 * 1024);
    let outbound = Outbound::new();
    let big = "b".repeat(5 * 1024 * 1024);
    outbound.push(Lane::Ordered, encode_call(1, &RunSlash::new(&big, "")));
    let writer = tokio::spawn({
        let outbound = outbound.clone();
        async move { outbound.write_to(near).await }
    });
    let mut written = vec![0; 100 * 1024];
    far.read_exact(&mut written).await.expect("part of a line");

    let urgent = encode_call(2, &Interrupt::default());
    let behind = encode_call(3, &Interrupt::default());
    outbound.push(Lane::PastLong, behind.clone());
    outbound.push(Lane::Quick, urgent.clone());
    outbound.close();
    far.read_to_end(&mut written).await.expect("the rest");
    writer.await.expect("it ran").expect("it wrote");

    let lines: Vec<&[u8]> = written.split(|byte| *byte == b'\n').collect();
    assert!(
        lines[1..3] == [urgent.as_bytes(), behind.as_bytes()],
        "the second line is another piece"
    );
    let read = read_all(&written).await.expect("read");
    let [
        Incoming::Call { id: 2, .. },
        Incoming::Call { id: 3, .. },
        Incoming::Call { id: 1, params, .. },
    ] = read.as_slice()
    else {
        panic!("{} messages", read.len());
    };
    let call: RunSlash = serde_json::from_str(params.get()).expect("params");
    assert!(call.name == big, "the big one came out changed");
}

#[tokio::test]
async fn a_message_pushed_while_the_writer_waits_goes_out_at_once() {
    let (near, far) = tokio::io::duplex(1024);
    let outbound = Outbound::new();
    let writer = tokio::spawn({
        let outbound = outbound.clone();
        // It keeps small writes to itself until it is flushed.
        async move { outbound.write_to(tokio::io::BufWriter::new(near)).await }
    });
    let mut reader = Reader::new(far, ROOMY);

    for (id, lane) in [(1, Lane::Ordered), (2, Lane::Quick), (3, Lane::Ordered)] {
        outbound.push(lane, encode_call(id, &Leave::default()));
        let read = tokio::time::timeout(PATIENCE, reader.next())
            .await
            .expect("it was flushed")
            .expect("read");
        assert!(
            matches!(read, Some(Incoming::Call { id: read, .. }) if read == id),
            "{id}: {read:?}"
        );
    }

    outbound.close();
    writer.await.expect("it ran").expect("it wrote");
    assert!(reader.next().await.expect("a clean end").is_none());
}

#[tokio::test]
async fn what_waits_is_counted_until_it_is_handed_to_the_writer() {
    let (near, mut far) = tokio::io::duplex(1024);
    let outbound = Outbound::new();
    assert_eq!(outbound.waiting(), 0);
    outbound.push(Lane::Quick, "12".to_owned());
    outbound.push(Lane::Ordered, message_of(3 * PIECE_SIZE));
    assert_eq!(outbound.waiting(), 2 + 3 * PIECE_SIZE);

    let writer = tokio::spawn({
        let outbound = outbound.clone();
        async move { outbound.write_to(near).await }
    });
    let mut start = [0; 4];
    far.read_exact(&mut start)
        .await
        .expect("into the first piece");
    assert_eq!(&start, b"12\n{");
    assert_eq!(outbound.waiting(), 2 * PIECE_SIZE);

    outbound.close();
    far.read_to_end(&mut Vec::new()).await.expect("the rest");
    writer.await.expect("it ran").expect("it wrote");
    assert_eq!(outbound.waiting(), 0);
}

#[tokio::test]
async fn room_is_made_as_what_waits_is_written() {
    let (near, mut far) = tokio::io::duplex(1024);
    let outbound = Outbound::new();
    outbound.push(Lane::Ordered, message_of(3 * PIECE_SIZE));
    let limit = 3 * PIECE_SIZE;
    assert!(outbound.below(limit).now_or_never().is_none(), "not fewer");
    assert!(outbound.below(limit + 1).now_or_never().is_some());

    // Two that wait, for different room.
    let some = tokio::spawn({
        let outbound = outbound.clone();
        async move { outbound.below(limit).await }
    });
    let all = tokio::spawn({
        let outbound = outbound.clone();
        async move { outbound.below(1).await }
    });
    let writer = tokio::spawn({
        let outbound = outbound.clone();
        async move { outbound.write_to(near).await }
    });
    tokio::time::timeout(PATIENCE, some)
        .await
        .expect("the first piece made room")
        .expect("it ran");
    assert!(!all.is_finished(), "nobody has read the first piece yet");

    outbound.push(Lane::Ordered, "last".to_owned());
    let reading = tokio::spawn(async move { far.read_to_end(&mut Vec::new()).await });
    tokio::time::timeout(PATIENCE, all)
        .await
        .expect("all of it was written")
        .expect("it ran");

    outbound.close();
    writer.await.expect("it ran").expect("it wrote");
    reading.await.expect("it ran").expect("read");
}

#[tokio::test]
async fn closing_lets_go_of_who_waits_for_room() {
    let outbound = Outbound::new();
    outbound.push(Lane::Ordered, "1".to_owned());
    let waiter = tokio::spawn({
        let outbound = outbound.clone();
        async move { outbound.below(1).await }
    });
    tokio::task::yield_now().await;
    assert!(!waiter.is_finished());

    outbound.close();

    tokio::time::timeout(PATIENCE, waiter)
        .await
        .expect("let go")
        .expect("it ran");
}

#[tokio::test]
async fn a_writer_that_fails_closes_the_queue_and_lets_go_of_who_waits() {
    let (near, far) = tokio::io::duplex(1024);
    let outbound = Outbound::new();
    outbound.push(Lane::Ordered, message_of(3 * PIECE_SIZE));
    let waiter = tokio::spawn({
        let outbound = outbound.clone();
        async move { outbound.below(1).await }
    });
    let writer = tokio::spawn({
        let outbound = outbound.clone();
        async move { outbound.write_to(near).await }
    });
    tokio::task::yield_now().await;
    assert!(!waiter.is_finished());

    drop(far);

    let error = writer.await.expect("it ran").expect_err("nobody reads");
    assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    tokio::time::timeout(PATIENCE, waiter)
        .await
        .expect("let go")
        .expect("it ran");
    assert_eq!(outbound.waiting(), 0, "what was queued is dropped");
    outbound.push(Lane::Quick, "2".to_owned());
    assert_eq!(outbound.waiting(), 0, "and nothing more is taken");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(12))]

    /// Repeating a short run of characters puts a cut at every kind of place in it,
    /// at a fraction of what as many random characters would cost.
    #[test]
    fn any_text_survives_being_written_and_read(
        run in proptest::collection::vec(any::<char>(), 1..40),
        length in 0usize..600_000,
    ) {
        let run: String = run.into_iter().collect();
        let name = run.repeat(length / run.len());
        let read = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a runtime")
            .block_on(async {
                let outbound = Outbound::new();
                outbound.push(Lane::Ordered, encode_call(1, &RunSlash::new(&name, "")));
                let lines = lines_of(&outbound).await;
                read_all((lines.join("\n") + "\n").as_bytes()).await
            })
            .expect("read");

        prop_assert!(names(&read) == [name], "it came out changed");
    }
}

/// A message that came in pieces can hold line breaks between its tokens.
#[tokio::test]
async fn what_is_passed_on_fits_on_a_line_and_is_the_same() {
    let raw = |json: &str| RawValue::from_string(json.to_owned()).expect("JSON");
    let params = raw("{\n  \"text\": \"two\\nlines\",\r\n  \"n\": 1.50\n}");
    let call = pass_call(7, "session.send", &params).expect("it is written");
    let told = pass_tell("session.event", &params).expect("it is written");
    let answer = pass_reply(9, &Ok(params));
    let refusal = RpcError::with_code(-32000, "no");
    let refused = pass_reply(9, &Err(refusal.clone()));
    for line in [&call, &told, &answer, &refused] {
        assert!(!line.contains(['\n', '\r']), "{line}");
    }
    for line in [&call, &told, &answer] {
        assert!(line.contains(r#""text": "two\nlines""#), "{line}");
        assert!(line.contains("1.50"), "{line}");
    }
    let read = [call, told, answer, refused].join("\n") + "\n";
    let mut reader = Reader::new(read.as_bytes(), ROOMY);
    let mut next = async || reader.next().await.expect("read").expect("a message");
    assert!(
        matches!(next().await, Incoming::Call { id: 7, method, .. } if method == "session.send")
    );
    assert!(matches!(next().await, Incoming::Tell { method, .. } if method == "session.event"));
    assert!(matches!(
        next().await,
        Incoming::Reply {
            id: 9,
            result: Ok(_)
        }
    ));
    let Incoming::Reply { result, .. } = next().await else {
        panic!("an answer");
    };
    assert_eq!(result.expect_err("refused"), refusal);
}
