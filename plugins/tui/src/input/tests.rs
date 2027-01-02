use crossterm::event::KeyCode;

use super::*;

#[test]
fn the_cursor_steps_over_whole_characters() {
    let mut input = Input::default();
    input.insert("é");
    assert_eq!(input.cursor(), "é".len());
    input.left();
    assert_eq!(
        input.cursor(),
        0,
        "the cursor never lands inside a character"
    );
    input.backspace();
    assert_eq!(
        input.text(),
        "é",
        "deleting before the first character does nothing"
    );
    input.delete();
    assert!(
        input.is_empty(),
        "deleting over a character takes all of it"
    );
}

#[test]
fn a_word_is_deleted_back_to_its_space() {
    let mut input = Input::default();
    input.insert("run the tests");
    input.delete_word();
    assert_eq!(input.text(), "run the ");
    input.delete_word();
    assert_eq!(input.text(), "run ");
}

#[test]
fn the_cursor_goes_a_word_at_a_time() {
    let mut input = Input::default();
    input.insert("run the\ntests now");
    let mut stops = Vec::new();
    while input.cursor() > 0 {
        input.word_left();
        stops.push(input.cursor());
    }
    assert_eq!(stops, [14, 8, 4, 0]);
    stops.clear();
    while input.cursor() < input.text().len() {
        input.word_right();
        stops.push(input.cursor());
    }
    assert_eq!(stops, [3, 7, 13, 17]);
}

/// A terminal that sends Shift+Enter as Enter has this for a new line.
#[test]
fn a_backslash_before_enter_breaks_the_line() {
    let mut input = Input::default();
    keys(&mut input, "one\\");
    assert!(input.continues());
    assert_eq!(input.text(), "one\n");
    input.paste(&format!("{}\\", "a\n".repeat(20)));
    assert!(!input.continues(), "its placeholder is before the cursor");
    input.replace("");
    keys(&mut input, "one\\ ");
    assert!(!input.continues(), "it is not right before the cursor");
}

#[test]
fn undo_goes_back_a_word_of_typing_at_a_time() {
    let mut input = Input::default();
    assert!(!input.undo_edit(), "there is nothing to undo");
    keys(&mut input, "run the tests");
    input.paste("a\nb");
    input.delete_word();
    let mut steps = Vec::new();
    while input.undo_edit() {
        steps.push(input.text().to_owned());
    }
    assert_eq!(
        steps,
        ["run the testsa\nb", "run the tests", "run the ", "run ", ""]
    );
}

#[test]
fn undo_keeps_what_was_pasted_apart_and_ends_at_another_line() {
    let mut input = Input::default();
    input.paste("/etc/hosts");
    input.backspace();
    assert!(input.undo_edit());
    assert!(!input.typed_at(0), "it is still a paste");
    input.replace("a line of the history");
    assert!(!input.undo_edit(), "the line before is not this one");
    assert_eq!(input.text(), "a line of the history");
}

#[test]
fn undo_remembers_only_so_much() {
    let mut input = Input::default();
    for _ in 0..STEPS_BACK + 20 {
        input.paste("xy");
    }
    while input.undo_edit() {}
    assert_eq!(input.text(), "xy".repeat(20));
}

#[test]
fn the_rest_of_the_line_is_deleted_and_then_its_end() {
    let mut input = Input::default();
    input.insert("one two\nthree");
    while input.cursor() > 3 {
        input.word_left();
    }
    input.word_right();
    assert!(input.delete_to_end());
    assert_eq!(input.text(), "one\nthree");
    assert!(input.delete_to_end());
    assert_eq!(input.text(), "onethree");
    assert!(input.delete_to_end());
    assert!(!input.delete_to_end());
    assert_eq!(input.text(), "one");
}

/// The whitespace at the cursor is not a word of its own: one press takes it
/// with the word behind it, whether it is a line break or a tab, and a press
/// that has nothing to take leaves the text alone.
#[test]
fn a_word_is_deleted_across_the_whitespace_after_it() {
    let mut input = Input::default();
    input.insert("one\n");
    assert!(input.delete_word());
    assert_eq!(input.text(), "");
    let mut input = Input::default();
    input.insert("one\ttwo");
    assert!(input.delete_word());
    assert_eq!(input.text(), "one\t");
    let mut input = Input::default();
    assert!(!input.delete_word());
}

#[test]
fn a_line_up_keeps_the_column_when_the_line_is_long_enough() {
    let mut input = Input::default();
    input.insert("abcde\nxz\njkl");
    assert!(input.up_line());
    assert!(input.up_line());
    assert_eq!(input.cursor(), 2);
    assert!(input.on_first_line());
}

#[test]
fn a_line_up_keeps_the_column_the_terminal_shows() {
    let mut input = Input::default();
    input.insert("abcd\néa");
    assert!(input.up_line());
    assert_eq!(
        input.cursor(),
        2,
        "the column is counted in cells, so the wide line puts the cursor under itself"
    );
    assert!(input.down_line());
    assert_eq!(input.cursor(), "abcd\néa".len());
}

/// Stepping right is the one move that has nowhere to go on an empty prompt,
/// and an empty insert is not an edit at all: the prompt does not change.
#[test]
fn the_cursor_steps_right_until_the_prompt_runs_out() {
    let mut input = Input::default();
    assert!(!input.right(), "an empty prompt has nowhere to step");
    assert!(!input.left(), "nor anywhere to step back to");
    assert!(!input.delete(), "and nothing after the cursor to take");
    let edits = input.edits();
    input.insert("");
    assert_eq!(input.edits(), edits, "an empty insert is not an edit");
    input.insert("ab");
    input.line_start();
    assert!(input.right());
    assert_eq!(input.cursor(), 1, "one character a press");
    assert!(input.right());
    assert!(!input.right(), "the end of the prompt is where it stops");
    assert_eq!(input.cursor(), "ab".len());
}

/// Home and end belong to the line the cursor is on rather than to the
/// prompt, and a move that would not move is not an edit.
#[test]
fn home_and_end_reach_the_ends_of_the_line_under_the_cursor() {
    let mut input = Input::default();
    input.insert("one\ntwo\nthree");
    assert!(
        !input.line_end(),
        "the cursor is already at the end of the last line"
    );
    assert!(input.line_start(), "the last line starts after the break");
    assert_eq!(input.cursor(), "one\ntwo\n".len());
    assert!(!input.line_start(), "already there");
    assert!(input.line_end());
    assert_eq!(input.cursor(), "one\ntwo\nthree".len());
    // Up through the middle line to the first, where the end of a line is
    // the break rather than the end of the prompt.
    assert!(input.up_line());
    assert_eq!(input.cursor(), "one\ntwo".len(), "the middle line, kept to");
    assert!(input.up_line());
    assert_eq!(
        input.cursor(),
        3,
        "the first line, kept to as far as it goes"
    );
    assert!(!input.line_end(), "already at the end of its line");
    assert!(input.line_start());
    assert_eq!(input.cursor(), 0);
    assert!(
        !input.line_start(),
        "the first line starts where the prompt does"
    );
}

/// The moves stop at the edges of the prompt, and a move that would not move
/// is not a move.
#[test]
fn a_move_past_the_edge_of_the_prompt_stays_where_it_is() {
    let mut input = Input::default();
    input.insert("one");
    assert!(!input.up_line(), "the first line has no line above it");
    assert!(!input.down_line(), "the last line has no line below it");
    assert!(input.on_first_line());
    assert!(input.on_last_line(), "one line is both the first and last");
    input.insert("\ntwo");
    assert!(!input.on_first_line(), "the cursor is on the line below");
    assert!(input.on_last_line());
    assert!(!input.down_line(), "there is no line below the last one");
    assert!(input.up_line(), "the line above is where a move lands");
    assert_eq!(input.cursor(), 3, "the column is kept as far as it reaches");
    assert!(input.on_first_line());
    assert!(!input.up_line(), "already on the first line");
    assert!(input.down_line(), "and down is back onto the line below");
    assert_eq!(input.cursor(), 7, "the short line below takes the column");
}

fn lines(count: usize) -> String {
    (1..=count)
        .map(|n| format!("line {n}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A paste is the text it was and is remembered as pasted; what is typed next
/// to it is not part of it, on either side.
#[test]
fn a_paste_is_remembered_and_the_typing_around_it_is_not() {
    let mut input = Input::default();
    input.insert("see ");
    input.paste("/etc/hosts");
    input.insert(" now");
    assert_eq!(input.text(), "see /etc/hosts now");
    assert!(input.typed_at(0), "the words before it were typed");
    assert!(!input.typed_at(4), "its first byte was pasted");
    assert!(!input.typed_at(13), "so was its last");
    assert!(input.typed_at(14), "the words after it were typed");
    let draft = input.draft();
    assert_eq!(draft.text, "see /etc/hosts now");
    assert_eq!(draft.pasted, vec![4..14]);
    assert!(!draft.typed_at(5));
}

/// The words of `draft` that are known to have been typed by hand.
fn by_hand(draft: &Draft) -> Vec<String> {
    let text = draft.words();
    let keyed = draft.keyed_words().into_iter();
    keyed.map(|range| text[range].to_owned()).collect()
}

fn keys(input: &mut Input, text: &str) {
    for ch in text.chars() {
        match ch {
            '\n' => input.break_line(),
            ch => input.type_key(&KeyEvent::from(KeyCode::Char(ch))),
        }
    }
}

/// What reflection may take for the owner's words is what keys wrote, and nothing else that
/// gets into the field.
#[test]
fn only_what_keys_wrote_was_typed_by_hand() {
    let mut input = Input::default();
    keys(&mut input, "né see ");
    input.paste("a pasted line");
    keys(&mut input, " and\nuse ");
    input.insert("@completed");
    keys(&mut input, " now");
    let draft = input.draft();
    assert_eq!(by_hand(&draft), ["né see ", " and\nuse ", " now"]);

    input.restore(draft);
    let again = by_hand(&input.draft());
    assert_eq!(again, ["né see ", " and\nuse ", " now"], "given back");
    input.replace("a line of the history");
    assert!(by_hand(&input.draft()).is_empty());
    keys(&mut input, "!");
    assert_eq!(by_hand(&input.draft()), ["!"]);
}

/// A held paste is longer in the message than in the field, and a file is not in it at all.
#[test]
fn typed_words_are_found_behind_a_held_paste_and_a_file() {
    let mut input = Input::default();
    keys(&mut input, "before ");
    input.attach(Attachment::new("a.png", b"png".to_vec()));
    input.paste(&"line\n".repeat(40));
    keys(&mut input, "after");
    assert_eq!(by_hand(&input.draft()), ["before ", "after"]);
}

#[test]
fn an_edit_keeps_what_is_still_typed_by_hand() {
    let mut input = Input::default();
    keys(&mut input, "use npm here");
    input.replace_range(4..7, "pnpm");
    assert_eq!(by_hand(&input.draft()), ["use ", " here"]);
    input.cursor = 4;
    input.paste("not ");
    assert_eq!(input.text(), "use not pnpm here");
    assert_eq!(by_hand(&input.draft()), ["use ", " here"]);
}

/// A terminal that does not mark a paste hands it over as keys, and that shows only after
/// some of them.
#[test]
fn a_burst_was_not_typed_from_its_first_key() {
    let mut input = Input::default();
    keys(&mut input, "né: ");
    keys(&mut input, "ünmark");
    input.paced(true, 6);
    keys(&mut input, "ed paste");
    input.paced(false, 0);
    keys(&mut input, " ok");
    assert_eq!(input.text(), "né: ünmarked paste ok");
    assert_eq!(by_hand(&input.draft()), ["né: ", " ok"]);
}

#[test]
fn what_a_recording_wrote_counts_as_typed() {
    let mut input = Input::default();
    input.paste("pasted");
    input.begin_dictation();
    input.dictate_partial("never push");
    input.dictate_settled("never push to main");
    input.finish_dictation();
    assert_eq!(by_hand(&input.draft()), [" never push to main"]);
}

/// Lines that come back together stay apart from what was typed.
#[test]
fn drafts_that_are_joined_keep_what_was_typed_in_each() {
    let draft = |typed: &str, pasted: &str| {
        let mut input = Input::default();
        keys(&mut input, typed);
        input.paste(pasted);
        input.take_draft()
    };
    let both = draft("one ", "x").then(draft("two ", "y"));
    assert_eq!(by_hand(&both), ["one ", "two "]);
    let mut input = Input::default();
    keys(&mut input, "last");
    input.restore_ahead(both.clone());
    assert_eq!(by_hand(&input.draft()), ["one ", "two ", "last"]);
    input.append(both);
    let all = by_hand(&input.draft());
    assert_eq!(all, ["one ", "two ", "last", "one ", "two "]);
}

/// A terminal sends a pasted line break as a carriage return, and the field
/// only breaks lines on a line feed.
#[test]
fn a_pastes_line_breaks_are_line_feeds() {
    let mut input = Input::default();
    input.paste("one\r\ntwo\rthree\nfour");
    assert_eq!(input.text(), "one\ntwo\nthree\nfour");
    input.paste("");
    assert_eq!(
        input.text(),
        "one\ntwo\nthree\nfour",
        "nothing is not a paste"
    );
}

/// A paste too large to read in the field is one placeholder in it and the
/// whole text where the line is read, whichever way it is large.
#[test]
fn a_large_paste_is_held_behind_a_placeholder() {
    let mut input = Input::default();
    input.insert("read ");
    let long = lines(42);
    input.paste(&long);
    assert_eq!(input.text(), "read [Pasted 42 lines]");
    assert_eq!(input.held(), vec![5..22]);
    let draft = input.draft();
    assert_eq!(draft.text, format!("read {long}"));
    assert_eq!(draft.pasted, vec![5..5 + long.len()]);

    let mut input = Input::default();
    input.paste(&"x".repeat(1001));
    assert_eq!(input.text(), "[Pasted 1001 characters]");
    assert_eq!(input.draft().text.len(), 1001);

    let mut input = Input::default();
    input.paste(&lines(10));
    input.paste(&"y".repeat(1000));
    assert!(
        input.held().is_empty(),
        "ten lines and a thousand characters still show"
    );
}

/// The placeholder is one character to every key that moves or deletes.
#[test]
fn a_placeholder_moves_and_deletes_as_one_character() {
    let mut input = Input::default();
    input.insert("a");
    input.paste(&lines(11));
    input.insert("b");
    assert_eq!(input.text(), "a[Pasted 11 lines]b");
    assert!(input.left());
    assert!(input.left());
    assert_eq!(input.cursor(), 1, "one step back crosses the placeholder");
    assert!(input.right());
    assert_eq!(input.cursor(), 18, "one step forward crosses it again");
    assert!(input.left());
    assert!(input.delete());
    assert_eq!(input.text(), "ab", "the whole placeholder goes");
    assert_eq!(
        input.draft().text,
        "ab",
        "and the text it stood for with it"
    );
    assert!(input.held().is_empty());

    let mut input = Input::default();
    input.paste(&lines(11));
    assert!(input.backspace());
    assert!(input.is_empty());

    let mut input = Input::default();
    input.insert("run ");
    input.paste(&lines(11));
    assert!(input.delete_word());
    assert_eq!(
        input.text(),
        "run ",
        "a word does not start inside a placeholder"
    );
    assert!(input.delete_word());
    assert_eq!(input.text(), "");
}

/// A move between lines that lands inside a placeholder lands on its nearer
/// edge rather than between the halves of a character.
#[test]
fn a_line_move_never_lands_inside_a_placeholder() {
    let mut input = Input::default();
    input.paste(&lines(11));
    input.insert("\nabcde");
    assert!(input.up_line());
    assert_eq!(
        input.cursor(),
        0,
        "column 5 is nearer the start than the end"
    );
    let mut input = Input::default();
    input.paste(&lines(11));
    input.insert("\nabcdefghijklm");
    assert!(input.up_line());
    assert_eq!(input.cursor(), 17, "column 13 is nearer the end");
}

/// Typing inside a pasted stretch splits it around the typed text, and a
/// deletion keeps what it did not reach.
#[test]
fn editing_a_paste_keeps_what_is_still_pasted() {
    let mut input = Input::default();
    input.paste("abcdef");
    input.left();
    input.left();
    input.left();
    input.insert("X");
    assert_eq!(input.text(), "abcXdef");
    assert_eq!(input.draft().pasted, vec![0..3, 4..7]);
    assert!(input.typed_at(3));

    input.backspace();
    input.backspace();
    assert_eq!(input.text(), "abdef");
    assert_eq!(input.draft().pasted, vec![0..2, 2..5]);
    assert!((0..5).all(|at| !input.typed_at(at)));

    let mut input = Input::default();
    input.paste("abc def");
    assert!(input.delete_word());
    assert_eq!(input.text(), "abc ");
    assert_eq!(input.draft().pasted, vec![0..4]);
}

/// Text put in the field from outside the keys was sent before and was not a
/// paste, and sending takes the pastes with the text.
#[test]
fn only_a_paste_is_a_paste() {
    let mut input = Input::default();
    input.paste("/a");
    input.replace("/b");
    assert!(input.typed_at(0), "a recalled line is the person's own");
    input.paste(&lines(11));
    input.insert("!");
    let taken = input.take_draft();
    assert!(taken.text.ends_with('!'));
    assert_eq!(taken.pasted, vec![2..2 + lines(11).len()]);
    assert!(input.text().is_empty());
    assert!(input.held().is_empty());
    input.paste("kept");
    input.clear();
    assert!(input.draft().pasted.is_empty());
}

/// A range read out of the text that ends inside a placeholder is drawn in to
/// its edge, so replacing it never cuts the placeholder in two.
#[test]
fn a_range_is_drawn_in_to_the_edge_of_a_placeholder() {
    let mut input = Input::default();
    input.insert("@sr");
    input.paste(&lines(12));
    assert_eq!(input.text(), "@sr[Pasted 12 lines]");
    // The word `@sr[Pasted` read from the text ends inside the label.
    assert_eq!(input.outside(0..10), 0..3);
    assert_eq!(
        input.outside(0..3),
        0..3,
        "a range that is clear is as it was"
    );
    assert_eq!(
        input.outside(0..20),
        0..20,
        "and one that takes the whole of it"
    );
    assert_eq!(input.outside(10..12), 3..3, "one wholly inside is nothing");
    input.replace_range(input.outside(0..10), "@src/");
    assert_eq!(input.draft().text, format!("@src/{}", lines(12)));
    assert_eq!(input.held().len(), 1, "the placeholder is still one");
}

fn carries(text: &str, files: &[&str]) -> Draft {
    Draft {
        text: text.to_owned(),
        files: files
            .iter()
            .map(|name| Attachment::new(name, vec![1]))
            .collect(),
        ..Draft::default()
    }
}

fn names(files: &[Attachment]) -> Vec<&str> {
    files.iter().map(Attachment::name).collect()
}

#[test]
fn files_come_back_with_their_words_and_leave_with_a_clear() {
    let mut input = Input::default();
    input.restore(carries("second", &["b.pdf"]));
    input.restore_ahead(carries("first", &["a.pdf"]));
    assert_eq!(input.text(), "first\nsecond");
    assert_eq!(names(&input.files), ["a.pdf", "b.pdf"]);

    // Whatever takes the place of the words leaves the files.
    input.replace("another line");
    assert_eq!(names(&input.files), ["a.pdf", "b.pdf"]);
    assert_eq!(input.draft(), Draft::recalled("another line".to_owned()));

    input.clear();
    assert!(input.files.is_empty());
    assert!(input.is_empty());
}

/// A message can be nothing but files, which is something to send and no line of its own.
#[test]
fn files_without_words_add_no_line() {
    let mut input = Input::default();
    input.restore_ahead(carries("", &["a.pdf"]));
    assert!(!input.is_empty());
    input.insert("words");
    input.restore_ahead(carries("", &["b.pdf"]));
    assert_eq!(input.text(), "words");
    assert_eq!(names(&input.files), ["b.pdf", "a.pdf"]);

    let only = |name| carries("", &[name]);
    assert_eq!(
        only("a.pdf").then(carries("one", &[])).then(only("b.pdf")),
        carries("one", &["a.pdf", "b.pdf"])
    );
    assert_eq!(
        carries("one", &["a.pdf"]).then(carries("two", &["b.pdf"])),
        carries("one\ntwo", &["a.pdf", "b.pdf"])
    );
}

fn file(name: &str, bytes: &[u8]) -> Attachment {
    Attachment::new(name, bytes.to_vec())
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n1";

#[test]
fn what_was_written_since_goes_behind_an_unsent_line_with_its_files() {
    let mut since = Input::default();
    since.attach(file("shot.png", b"\x89PNG\r\n\x1a\n2"));
    since.insert("and this");
    let mut input = Input::default();
    input.attach(file("shot.png", PNG));
    input.insert("look");
    input.append(since.draft());
    assert_eq!(
        input.text(),
        "[Image: shot.png] look\n[Image: shot.png 2] and this"
    );
    assert_eq!(input.draft().attachments().len(), 2);
    input.append(Draft::default());
    assert!(input.text().ends_with("and this"));
}

#[test]
fn an_attached_file_is_one_character_that_the_words_do_not_have() {
    let mut input = Input::default();
    input.attach(file("shot.png", PNG));
    input.attach(file("spec.pdf", b"%PDF-1.7"));
    input.attach(file("memo.mp3", b"ID3\x03"));
    input.insert("what is this");
    assert_eq!(
        input.text(),
        "[Image: shot.png] [PDF: spec.pdf] [Audio: memo.mp3] what is this"
    );
    let draft = input.draft();
    assert_eq!(draft.words(), "what is this");
    assert_eq!(draft.attachments().len(), 3);
    assert!(!draft.typed_at(0), "a label was not typed");

    // From the end of the words back over the last placeholder, and it goes at once.
    for _ in 0.."what is this".len() + 1 {
        input.backspace();
    }
    input.backspace();
    assert_eq!(input.text(), "[Image: shot.png] [PDF: spec.pdf] ");
    assert_eq!(input.draft().attachments().len(), 2);
    assert_eq!(input.draft().words(), "");
}

#[test]
fn no_two_labels_of_a_line_are_the_same_and_the_same_bytes_go_once() {
    let mut input = Input::default();
    input.attach(file("shot.png", PNG));
    input.attach(file("shot.png", b"\x89PNG\r\n\x1a\n2"));
    input.attach(file("copy.png", PNG));
    assert_eq!(
        input.text(),
        "[Image: shot.png] [Image: shot.png 2] [Image: copy.png] "
    );
    assert_eq!(input.draft().attachments().len(), 2);

    let long = format!("{}.png", "a".repeat(60));
    let mut input = Input::default();
    input.attach(file(&long, PNG));
    assert_eq!(input.text(), format!("[Image: {}…] ", "a".repeat(40)));
}

#[test]
fn an_editor_keeps_moves_and_drops_the_files_whose_labels_it_does() {
    let mut input = Input::default();
    input.attach(file("a.png", PNG));
    input.attach(file("b.png", b"\x89PNG\r\n\x1a\n2"));
    input.insert("look");
    input.edited("look at [Image: b.png] first".to_owned());
    let draft = input.draft();
    assert_eq!(draft.words(), "look at first");
    let names: Vec<String> = draft
        .attachments()
        .iter()
        .map(|file| file.name().to_owned())
        .collect();
    assert_eq!(names, ["b.png"]);
}

/// A line that was not sent comes back with its files, ahead of what was typed since.
#[test]
fn a_restored_line_has_its_files() {
    let mut input = Input::default();
    input.attach(file("a.png", PNG));
    input.insert("one");
    let draft = input.take_draft();
    input.insert("two");
    input.restore_ahead(draft);
    assert_eq!(input.text(), "[Image: a.png] one\ntwo");
    assert_eq!(input.draft().words(), "one\ntwo");
    assert_eq!(input.draft().attachments().len(), 1);
    assert_eq!(input.held().len(), 1);
}

/// One the start attached is a character of the line, and one that came back is not.
#[test]
fn a_line_sends_the_files_with_a_label_and_those_without() {
    let mut input = Input::default();
    input.restore(carries("", &["back.pdf"]));
    input.attach(file("a.png", PNG));
    input.insert("one");
    let mut draft = input.draft();
    assert_eq!(names(&input.files), ["back.pdf"], "they stay in the field");
    draft.files = std::mem::take(&mut input.files);
    // The same bytes go once, whichever way they are on the line.
    draft.files.push(file("copy.png", PNG));
    assert_eq!(names(&draft.attachments()), ["a.png", "back.pdf"]);

    // Under another line, the label still stands for its file.
    let both = carries("zero", &["first.pdf"]).then(draft);
    assert_eq!(both.text, "zero\n[Image: a.png] one");
    assert_eq!(both.words(), "zero\none");
    let label = &both.placed[0];
    assert_eq!(&both.text[label.range.clone()], "[Image: a.png]");
    assert_eq!(both.files.len(), 3);
}
