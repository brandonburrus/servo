use serde_json::json;

use super::*;

#[test]
fn a_block_id_reads_back_and_orders_as_its_event_and_place() {
    let id = BlockId::new(12, 3);
    assert_eq!(id.to_string(), "12.3");
    assert_eq!("12.3".parse(), Ok(id));
    assert_eq!("12".parse(), Ok(BlockId::new(12, 0)), "a seq from a search");
    assert_eq!((id.seq(), id.place()), (12, 3));
    assert_eq!(BlockId::at(id.order()), id);
    assert!(BlockId::new(12, u64::MAX) < BlockId::new(13, 0));
    for wrong in [
        "",
        "a.1",
        "1.a",
        "1.2.3",
        "-1.0",
        "1.4096",
        "18446744073709551615.0",
    ] {
        assert_eq!(wrong.parse::<BlockId>(), Err(NoBlockId), "{wrong}");
    }
}

#[test]
fn a_block_is_flat_and_leaves_out_what_it_does_not_have() {
    let reply = ReplyBlock {
        markdown: "Hello".to_owned(),
        cut: None,
    };
    let block = Block::new(BlockId::new(4, 1), BlockKind::Reply(reply), "Hello");
    let written = serde_json::to_value(&block).expect("JSON");
    let expected = json!({
        "id": "4.1", "order": 4 * 4096 + 1, "state": "done", "text": "Hello",
        "kind": "reply", "markdown": "Hello",
    });
    assert_eq!(written, expected);
    let read: Block = serde_json::from_value(written).expect("a block");
    assert_eq!(read, block);
}

#[test]
fn a_kind_from_a_newer_servo_is_still_a_block_with_a_line() {
    let newer = json!({
        "id": "4.0", "order": 16384, "state": "done", "text": "A picture of a cat",
        "kind": "canvas", "strokes": [1, 2],
    });
    let read: Block = serde_json::from_value(newer).expect("a block");
    assert_eq!(read.kind, BlockKind::Unknown);
    assert_eq!(read.text, "A picture of a cat");
}
