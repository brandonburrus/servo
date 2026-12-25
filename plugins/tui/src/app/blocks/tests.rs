use super::*;
use crate::app::NoteKind;

fn note(text: &str) -> Block {
    Block::Note {
        kind: NoteKind::Feedback,
        text: text.to_owned(),
    }
}

fn said(block: &Block) -> &str {
    match block {
        Block::Note { text, .. } => text,
        _ => "something else",
    }
}

/// Blocks that say `texts`, the first of them numbered 7.
fn numbered(texts: &[&str]) -> Blocks {
    Blocks {
        start: 7,
        list: texts.iter().map(|text| note(text)).collect(),
    }
}

fn texts(blocks: &Blocks) -> Vec<&str> {
    blocks.iter().map(said).collect()
}

#[test]
fn a_number_that_no_block_has_names_nothing() {
    let mut blocks = numbered(&["only"]);
    let only = blocks.start();
    assert!(blocks.get(only - 1).is_none());
    assert!(blocks.get(0).is_none());
    assert!(blocks.get(only + 1).is_none());
    assert!(blocks.get_mut(only - 1).is_none());
    let all = blocks.all();
    assert!(all.slice(only - 1..only + 1).is_none());
    assert_eq!(all.slice(only..only + 1).map(<[Block]>::len), Some(1));
    assert_eq!(all.slice(only + 1..only + 1).map(<[Block]>::len), Some(0));
}

#[test]
fn a_transcript_that_is_read_whole_counts_from_zero() {
    let mut blocks = Blocks::default();
    assert!(blocks.last().is_none());
    assert_eq!((blocks.start(), blocks.end()), (0, 0));
    blocks.push(note("first"));
    assert_eq!(said(&blocks[0]), "first");
    assert_eq!(blocks.last().map(said), Some("first"));
}

#[test]
fn taking_one_out_and_putting_one_in_go_by_number() {
    let mut blocks = numbered(&["one", "two", "four"]);
    let one = blocks.start();
    blocks.insert(one + 2, note("three"));
    assert_eq!(texts(&blocks), ["one", "two", "three", "four"]);
    assert_eq!(said(&blocks.remove(one + 1)), "two");
    assert_eq!(texts(&blocks), ["one", "three", "four"]);
    assert_eq!(
        blocks.rposition(|block| said(block) == "three"),
        Some(one + 1)
    );
    assert_eq!(blocks.rposition(|block| said(block) == "two"), None);
    let gone: Vec<_> = blocks.split_off(one + 1);
    assert_eq!(gone.iter().map(said).collect::<Vec<_>>(), ["three", "four"]);
    assert_eq!(blocks.end(), one + 1);
}
