use super::*;

fn entry(kind: &str, name: &str, text: &str, document: bool) -> Piece {
    Piece {
        block: format!("{kind}s"),
        kind: Some(kind.to_owned()),
        name: name.to_owned(),
        text: text.to_owned(),
        document,
        listed: false,
    }
}

fn skill(name: &str, about: &str) -> Piece {
    entry("skill", name, &format!("- {name}: {about}"), false)
}

fn file(name: &str, text: &str) -> Piece {
    entry("file", name, &format!("## {name}\n{text}"), true)
}

fn block(id: &str, text: &str) -> Piece {
    Piece::block(id, text, true)
}

fn parts(pieces: &[Piece]) -> Vec<PromptPart> {
    pieces.iter().map(Piece::part).collect()
}

fn told(before: &[Piece], now: &[Piece]) -> Option<String> {
    difference(&parts(before), now).map(|difference| difference.text)
}

#[test]
fn a_prompt_that_says_the_same_has_no_difference() {
    let now = [block("skills", "Skills:\n- a: one"), skill("a", "one")];
    assert_eq!(told(&now, &now), None);
}

/// The introduction and the lines of a list are the scaffold of its entries.
#[test]
fn only_the_words_around_the_entries_are_not_told_again() {
    let before = [block("skills", "Skills:"), skill("a", "one")];
    let now = [block("skills", "The skills there are:"), skill("a", "one")];
    assert_eq!(told(&before, &now), None);
}

#[test]
fn entries_are_told_by_what_became_of_them() {
    let before = [
        block("skills", "x"),
        skill("a", "one"),
        skill("b", "two"),
        skill("c", "three"),
    ];
    let now = [
        block("skills", "x"),
        skill("a", "one"),
        skill("b", "two, better"),
        skill("d", "four"),
        skill("e", "five"),
    ];
    let text = told(&before, &now).expect("three things changed");
    assert_eq!(
        text,
        format!(
            "{OPENING}\n\nChanged skill:\n- b: two, better\n\nNew skills:\n- d: four\n- e: five\
             \n\nNo longer there, so do not go by what was said of it: skill c"
        )
    );
}

#[test]
fn a_document_is_told_whole_in_place_of_the_one_before() {
    let before = [block("files", "x"), file("AGENTS.md", "Use tabs.")];
    let now = [block("files", "x"), file("AGENTS.md", "Use spaces.")];
    let text = told(&before, &now).expect("it changed");
    assert!(
        text.ends_with(
            "Changed file, in place of the version you were given before:\n\n\
             ## AGENTS.md\nUse spaces."
        ),
        "{text}"
    );
}

/// The block has the introduction that says what its entries are for, so its text is
/// told in place of the entries.
#[test]
fn a_block_that_was_not_there_is_told_with_its_introduction_and_once() {
    let now = [
        block("skills", "Run `skill <name>`.\n\n- a: one"),
        skill("a", "one"),
    ];
    let change = difference(&parts(&[]), &now).expect("the block is new");
    assert_eq!(
        change.text,
        format!("{OPENING}\n\nNew:\n\nRun `skill <name>`.\n\n- a: one")
    );
    assert_eq!(change.parts, parts(&now));
}

#[test]
fn a_block_that_goes_takes_its_entries_with_it_and_can_come_back() {
    let full = [block("skills", "Skills:\n- a: one"), skill("a", "one")];
    let gone = difference(&parts(&full), &[]).expect("the skill went");
    assert!(gone.text.ends_with("skill a"), "{}", gone.text);

    let known: Vec<_> = parts(&full).into_iter().chain(gone.parts).collect();
    assert_eq!(difference(&known, &[]), None);
    let back = difference(&known, &full).expect("it came back");
    assert!(back.text.contains("New:\n\nSkills:"), "{}", back.text);
}

#[test]
fn a_block_of_one_piece_is_told_whole_and_named_by_how_it_begins() {
    let plain = |text: &str| Piece::block("github.references", text, false);
    let changed = told(&[plain("Read #12 so.")], &[plain("Read #12 otherwise.")]).unwrap();
    assert!(
        changed.ends_with(
            "Changed, in place of the version you were given before:\n\nRead #12 otherwise."
        ),
        "{changed}"
    );
    let gone = told(&[plain("Read #12 so.\nMore.")], &[]).unwrap();
    assert!(gone.ends_with("begins \"Read #12 so.\""), "{gone}");
}

#[test]
fn a_move_is_told_first_and_with_both_folders() {
    let before = [Piece::folder("/repo"), skill("a", "one")];
    let now = [Piece::folder("/trees/otter"), skill("a", "two")];
    assert_eq!(
        told(&before, &now).expect("two things changed"),
        format!(
            "{OPENING}\n\nYou now work in /trees/otter. Commands start there. You no longer work in \
             /repo: for a path you know below it, use the same path below /trees/otter.\n\n\
             Changed skill:\n- a: two"
        )
    );
}

/// What was told last counts, and what came before it does not.
#[test]
fn a_later_message_takes_the_place_of_an_earlier_one() {
    let base = parts(&[skill("a", "one")]);
    let told = parts(&[skill("a", "two")]);
    let known: Vec<_> = base.into_iter().chain(told).collect();
    assert_eq!(difference(&known, &[skill("a", "two")]), None);
    let back = difference(&known, &[skill("a", "one")]).expect("it went back");
    assert!(
        back.text.contains("Changed skill:\n- a: one"),
        "{}",
        back.text
    );
}
