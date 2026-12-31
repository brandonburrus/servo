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

fn paged(texts: &[&str]) -> Blocks {
    let mut blocks = Blocks::with_room();
    for text in texts {
        blocks.push(note(text));
    }
    blocks
}

fn texts(blocks: &Blocks) -> Vec<&str> {
    blocks.iter().map(said).collect()
}

#[test]
fn a_block_keeps_its_number_when_older_ones_go_in_front() {
    let mut blocks = paged(&["three", "four"]);
    let (three, four) = (blocks.start(), blocks.start() + 1);
    blocks.put_in_front(vec![note("one"), note("two")].into());
    assert_eq!(texts(&blocks), ["one", "two", "three", "four"]);
    assert_eq!(blocks.get(three).map(said), Some("three"));
    assert_eq!(said(&blocks[four]), "four");
    assert_eq!(blocks.start(), three - 2);
    assert_eq!(blocks.end(), four + 1);
    let numbers: Vec<_> = blocks.numbered_mut().map(|(at, _)| at).collect();
    assert_eq!(numbers, [three - 2, three - 1, three, four]);
}

#[test]
fn a_number_that_no_block_has_names_nothing() {
    let mut blocks = paged(&["only"]);
    let only = blocks.start();
    assert!(blocks.get(only - 1).is_none(), "an older one may come");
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
    assert!(blocks.is_empty());
    assert_eq!((blocks.start(), blocks.end()), (0, 0));
    blocks.push(note("first"));
    assert_eq!(said(&blocks[0]), "first");
    assert_eq!(blocks.last().map(said), Some("first"));
}

#[test]
fn one_that_is_taken_out_takes_its_number_with_it() {
    let mut blocks = paged(&["one", "two", "three", "four"]);
    let one = blocks.start();
    assert_eq!(blocks.remove(one + 1).as_ref().map(said), Some("two"));
    assert!(blocks.remove(one + 1).is_none());
    assert!(blocks.get(one + 1).is_none());
    assert_eq!(blocks.get(one + 2).map(said), Some("three"));
    assert_eq!(texts(&blocks), ["one", "three", "four"]);
    let place = |text| blocks.rposition(|block| said(block) == text);
    assert_eq!(place("one"), Some(one));
    assert_eq!(place("three"), Some(one + 2));
    assert_eq!(place("two"), None);

    let all = blocks.all();
    let numbers = |range| all.numbers(range).collect::<Vec<_>>();
    assert_eq!(numbers(one..one + 4), [one, one + 2, one + 3]);
    assert_eq!(numbers(one + 1..one + 3), [one + 2]);
    assert_eq!(all.number_before(one + 2), Some(one));
    assert_eq!(all.number_before(one), None);
    let slice = |range| {
        all.slice(range)
            .map(|blocks| blocks.iter().map(said).collect())
    };
    assert_eq!(slice(one..one + 3), Some(vec!["one", "three"]));
    assert_eq!(slice(one + 1..one + 2), Some(vec![]));
    assert_eq!(all.until(one + 2).last_number(), Some(one));

    let gone: Vec<_> = blocks.split_off(one + 2);
    assert_eq!(gone.iter().map(said).collect::<Vec<_>>(), ["three", "four"]);
    assert_eq!(texts(&blocks), ["one"]);
}

#[test]
fn the_number_of_the_last_one_is_not_given_again() {
    let mut blocks = paged(&["one", "two"]);
    let two = blocks.end() - 1;
    blocks.remove(two);
    blocks.push(note("three"));
    assert!(blocks.get(two).is_none());
    assert_eq!(blocks.get(two + 1).map(said), Some("three"));
    assert_eq!(blocks.end(), two + 2);
    let numbers: Vec<_> = blocks.numbered_mut().map(|(at, _)| at).collect();
    assert_eq!(numbers, [two - 1, two + 1]);
}

#[test]
fn older_ones_bring_the_numbers_that_they_lost() {
    let mut older = Blocks::from(vec![note("one"), note("two"), note("three")]);
    older.remove(1);
    let mut blocks = paged(&["four", "five", "six"]);
    let four = blocks.start();
    blocks.remove(four + 1);
    blocks.put_in_front(older);
    assert_eq!(texts(&blocks), ["one", "three", "four", "six"]);
    assert_eq!(blocks.get(four).map(said), Some("four"));
    assert_eq!(blocks.get(four + 2).map(said), Some("six"));
    assert_eq!(blocks.get(four - 1).map(said), Some("three"));
    assert!(blocks.get(four - 2).is_none());
    assert_eq!(blocks.get(four - 3).map(said), Some("one"));
}

#[test]
fn nothing_in_front_changes_nothing() {
    let mut blocks = paged(&["one"]);
    let start = blocks.start();
    blocks.put_in_front(Blocks::default());
    assert_eq!(blocks.start(), start);
    assert_eq!(texts(&blocks), ["one"]);
}
