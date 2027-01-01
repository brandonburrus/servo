use super::*;

/// A field in NORMAL holding `marked`, with the cursor at its `|`.
fn field(marked: &str) -> Input {
    let at = marked.find('|').expect("the cursor is marked");
    let mut input = Input::default();
    input.edit_with(Some(&Hands::default()));
    input.insert(&marked.replacen('|', "", 1));
    input.start_over();
    input.leave_insert();
    input.cursor = at;
    input.rest();
    input
}

/// Type `keys`, where `<` is `Esc`, `>` is `Ctrl+R` and `~` is a line break in INSERT.
fn type_keys(input: &mut Input, keys: &str) {
    for key in keys.chars() {
        match (key, input.normal()) {
            ('<', Some(false)) => input.leave_insert(),
            ('<', _) => {
                input.drop_command();
            }
            ('>', _) => input.redo(),
            ('~', Some(false)) => input.insert("\n"),
            (key, Some(true)) => {
                input.press(key);
            }
            (key, _) => input.insert(&key.to_string()),
        }
    }
}

fn shown(input: &Input) -> String {
    let mut text = input.text().to_owned();
    text.insert(input.cursor(), '|');
    text
}

#[track_caller]
fn check(cases: &[(&str, &str, &str)]) {
    for (before, keys, after) in cases {
        let mut input = field(before);
        type_keys(&mut input, keys);
        assert_eq!(shown(&input), *after, "{keys:?} on {before:?}");
    }
}

/// `held` as a placeholder: more lines than the field shows.
fn long(word: &str) -> String {
    [word; 12].join("\n")
}

#[test]
fn motions_go_where_vim_takes_them() {
    check(&[
        ("a|bc", "h", "|abc"),
        ("|abc", "h", "|abc"),
        ("|abc", "2l", "ab|c"),
        ("|abc\nd", "9l", "ab|c\nd"),
        ("ab|cd\nx\nefgh", "j", "abcd\n|x\nefgh"),
        // The column survives a line too short for it.
        ("ab|cd\nx\nefgh", "jj", "abcd\nx\nef|gh"),
        ("|abcd\nx\nefgh", "$jj", "abcd\nx\nefg|h"),
        ("abcd\nx\nef|gh", "2k", "ab|cd\nx\nefgh"),
        ("a|b\ncd", "9j", "ab\nc|d"),
        ("|foo.bar baz", "w", "foo|.bar baz"),
        ("|foo.bar baz", "3w", "foo.bar |baz"),
        ("|foo\n\nbar", "w", "foo\n|\nbar"),
        ("|foo\n\nbar", "2w", "foo\n\n|bar"),
        ("|foo\n  bar", "w", "foo\n  |bar"),
        ("|foo", "w", "fo|o"),
        ("foo\n\nb|ar", "2b", "foo\n|\nbar"),
        ("foo\n\nb|ar", "3b", "|foo\n\nbar"),
        ("foo_1 |-- x", "b", "|foo_1 -- x"),
        ("|foo bar", "e", "fo|o bar"),
        ("fo|o\n bar", "e", "foo\n ba|r"),
        ("|foo bar baz", "3e", "foo bar ba|z"),
        ("  fo|o", "0", "|  foo"),
        ("  fo|o", "^", "  |foo"),
        ("|foo\nbar", "$", "fo|o\nbar"),
        ("|foo\nbar", "2$", "foo\nba|r"),
        ("a\n  b\n|c", "gg", "|a\n  b\nc"),
        ("a\n  b\n|c", "2gg", "a\n  |b\nc"),
        ("|a\n  b\nc", "G", "a\n  b\n|c"),
        ("|a\n  b\nc", "2G", "a\n  |b\nc"),
        ("|a\nb", "99G", "a\n|b"),
        ("|a-b-c-d", "f-", "a|-b-c-d"),
        ("|a-b-c-d", "2f-", "a-b|-c-d"),
        ("|ab cd", "f ", "ab| cd"),
        ("|ab-c-d", "t-", "a|b-c-d"),
        ("|ab-c-d", "t-;", "ab-|c-d"),
        ("|a-b-c-d", "f-;;", "a-b-c|-d"),
        ("|a-b-c-d", "f-;;,", "a-b|-c-d"),
        ("|ab-c-d", "t-;,", "ab-|c-d"),
        ("|ab\nx", "fx", "|ab\nx"),
        ("|", "wbe0^$gGfx;,", "|"),
    ]);
}

#[test]
fn operators_take_what_their_motion_covers() {
    check(&[
        ("|foo bar baz", "dw", "|bar baz"),
        ("|a b c d e f g", "2d3w", "|g"),
        ("foo |bar\nbaz", "dw", "foo| \nbaz"),
        ("|foo\nbar baz", "d2w", "|baz"),
        ("foo b|ar", "db", "foo |ar"),
        ("|foo bar", "de", "| bar"),
        ("|foo bar", "cwx<", "|x bar"),
        ("|a bar", "cwx<", "|x bar"),
        ("|a b c", "c2wx<", "|x c"),
        ("foo|  bar", "cwx<", "foo|xbar"),
        ("foo| bar", "d$", "fo|o"),
        ("fo|o\nbar", "D", "f|o\nbar"),
        ("fo|o bar", "Cx<", "fo|x"),
        ("foo |bar", "d0", "|bar"),
        ("|a-b-c", "df-", "|b-c"),
        ("|ab-c", "dt-", "|-c"),
        ("a-b-|c", "f-", "a-b-|c"),
        ("|a-b-c", "f-$d,", "a-b|c"),
        ("|abc", "2x", "|c"),
        ("ab|c", "5x", "a|b"),
        ("a\n|b\nc", "dd", "a\n|c"),
        ("a\n  b\n|c", "dd", "a\n  |b"),
        ("|a\nb\nc\nd", "2dd", "|c\nd"),
        ("|a\nb\nc\nd", "dj", "|c\nd"),
        ("a\nb\n|c", "dk", "|a"),
        ("a\nb|\nc", "dG", "|a"),
        ("a\n|b\nc", "dgg", "|c"),
        ("a\nb\n|c", "dj", "a\nb\n|c"),
        ("|a", "dk", "|a"),
        ("a\nb|b\nc", "ccx<", "a\n|x\nc"),
        ("a\n|b\nc", "cjx<", "a\n|x"),
        ("|only", "dd", "|"),
        ("|", "ddxDdwyyp", "|"),
        ("|", "ccx<", "|x"),
    ]);
}

#[test]
fn objects_are_what_stands_around_the_cursor() {
    check(&[
        ("foo b|ar baz", "diw", "foo | baz"),
        ("foo b|ar baz", "daw", "foo |baz"),
        ("foo b|ar", "daw", "fo|o"),
        ("foo|  bar baz", "daw", "foo| baz"),
        ("foo|  bar", "diw", "foo|bar"),
        ("say \"a |b\" now", "di\"", "say \"|\" now"),
        ("say \"a |b\" now", "da\"", "say | now"),
        ("|say \"a\" \"b\"", "ci\"x<", "say \"|x\" \"b\""),
        ("\"a\" |and \"b\"", "ci\"x<", "\"a\" and \"|x\""),
        ("say \"a|", "di\"", "say \"|a"),
        ("f(a, g(b|), c)", "di(", "f(a, g(|), c)"),
        ("f(a, g(b), |c)", "di)", "f(|)"),
        ("f(a\n|b\n)", "da(", "|f"),
        ("f|(a)", "ci(x<", "f(|x)"),
        ("f|()", "ci(x<", "f(|x)"),
        ("f|()", "di(", "f|()"),
        ("a |b)", "di(", "a |b)"),
        ("a (|b", "di(", "a (|b"),
        // Its count is dropped, before the operator or after it.
        ("|a b c d", "2diw", "| b c d"),
    ]);
}

#[test]
fn insert_opens_where_the_command_says() {
    check(&[
        ("a|bc", "ix<", "a|xbc"),
        ("a|bc", "ax<", "ab|xc"),
        ("  a|bc", "Ix<", "  |xabc"),
        ("|abc\nd", "Ax<", "abc|x\nd"),
        ("|abc\nd", "ox<", "abc\n|x\nd"),
        ("a\nb|c", "Ox<", "a\n|x\nbc"),
        ("|abc", "3ix<", "|xabc"),
        ("|", "ax<", "|x"),
        ("|abc", "i<", "|abc"),
        ("a|\n", "ix~<", "x\n|a\n"),
    ]);
}

#[test]
fn a_key_that_means_nothing_drops_the_command() {
    check(&[
        ("|abc", " qrsSJ~%FTWBEvV:/", "|abc"),
        ("|a b c", "2 w", "a |b c"),
        ("|a b c", "dqw", "a |b c"),
        ("|a b c", "dcw", "a |b c"),
        ("|a b c", "gxw", "a |b c"),
        ("|a b c", "dixw", "a |b c"),
        ("|a b c", "d<w", "a |b c"),
        ("|a b c", "2<w", "a |b c"),
        ("|a b c", "f<w", "a |b c"),
        ("|abcdefghijklm", "10l0l", "a|bcdefghijklm"),
    ]);
}

#[test]
fn a_count_has_a_ceiling() {
    let mut input = field("|a");
    type_keys(&mut input, "yl123456p");
    assert_eq!(input.text().len(), 1 + MOST);
}

#[test]
fn the_register_is_put_as_it_was_taken() {
    check(&[
        ("|foo bar", "dwp", "bfoo| ar"),
        ("|foo bar", "dwP", "foo| bar"),
        ("|ab", "x3p", "baa|a"),
        ("a|b\nc", "yyp", "ab\n|ab\nc"),
        ("a\n  b|b", "yyP", "a\n  |bb\n  bb"),
        ("|a\nb", "yyjp", "a\nb\n|a"),
        ("|a\nb", "yy2p", "a\n|a\na\nb"),
        ("|a\nb\nc", "ddp", "b\n|a\nc"),
        // Where a yank leaves the cursor.
        ("foo ba|r", "yb", "foo |bar"),
        ("foo ba|r", "yiwP", "foo ba|rbar"),
        ("a\nfoo b|ar", "yy", "a\n|foo bar"),
        ("a|b\ncd", "yj", "|ab\ncd"),
        ("|ab", "p", "|ab"),
        // An empty line is a line too.
        ("|\na", "yyjp", "\na\n|"),
        ("|a\n\nb", "yyjp", "a\n\n|a\nb"),
    ]);
}

#[test]
fn undo_goes_back_a_command_at_a_time() {
    check(&[
        ("|foo bar baz", "dwdwu", "|bar baz"),
        ("|foo bar baz", "dwdwuu", "|foo bar baz"),
        ("|foo bar baz", "dwdw2u", "|foo bar baz"),
        ("|foo bar baz", "dwdw2u>", "|bar baz"),
        ("|foo bar baz", "dwdw2u2>", "|baz"),
        // A new change leaves nothing to redo.
        ("|foo bar baz", "dwux>", "|oo bar baz"),
        // One stay in INSERT is one step, the command that entered it included.
        ("|foo bar", "cwone two<u", "|foo bar"),
        ("|foo bar", "cwone two<u>", "|one two bar"),
        ("|foo", "ob~c<u", "fo|o"),
        // At the start of what changed, which is not where the text first differs.
        ("|aaa", "x$u", "|aaa"),
        ("a\n|b", "ddggu", "a\n|b"),
        ("a\n|b\nc", "ddggu", "a\n|b\nc"),
        ("|a", "yypggu>", "a\n|a"),
        ("|ab", "u>", "|ab"),
        // Yanks and motions are no steps.
        ("|ab cd", "xywwu", "|ab cd"),
        ("|ab", "ix<x>u", "|xab"),
    ]);
}

#[test]
fn a_stay_in_insert_is_a_step_wherever_it_went() {
    let mut input = field("|one\ntwo");
    type_keys(&mut input, "Ab");
    input.down_line();
    input.backspace();
    input.paste("pasted");
    input.line_start();
    input.insert(">");
    type_keys(&mut input, "<");
    assert_eq!(input.text(), "oneb\n>twpasted");
    type_keys(&mut input, "u");
    assert_eq!(shown(&input), "on|e\ntwo");
    type_keys(&mut input, ">");
    assert_eq!(input.text(), "oneb\n>twpasted");
}

#[test]
fn the_dot_repeats_the_last_change() {
    check(&[
        ("|a b c d", "dw.", "|c d"),
        ("|a b c d e f g", "d2w.", "|e f g"),
        ("|a b c d e f g", "dw3.", "|e f g"),
        ("|a b c d e f g", "2dw3.", "|f g"),
        ("|a b c d e f g h", "d2w3.", "|f g h"),
        // The first of two counts.
        ("|a b c d e f g h i j k", "2d2w3.", "|k"),
        ("|a b c", "cwx<w.w.", "x x |x"),
        ("|a b c", "cwx<w.u", "x |b c"),
        ("|abc", "x..", "|"),
        ("|ab", "x.u", "|b"),
        ("|a", "ylp.", "aa|a"),
        ("|a", "ylp3.", "aaaa|a"),
        ("|a\nb", "Ax<j.", "ax\nb|x"),
        ("|a", "ox<.", "a\nx\n|x"),
        ("|a \"b\" c \"d\"", "ci\"x<$.", "a \"x\" c \"|x\""),
        ("|a-b-c-d", "df-.", "|c-d"),
        // Neither a motion, nor a yank, nor an undo, nor what changed nothing.
        ("|a b c d", "dwwyyu.", "|b c d"),
        ("|a b c d", "dwfz.", "|c d"),
        ("|a b", "i<.", "|a b"),
        ("|a b", ".", "|a b"),
    ]);
}

#[test]
fn the_dot_types_what_is_left_of_the_typing() {
    let mut input = field("|foo bar");
    type_keys(&mut input, "cwtwoo");
    input.backspace();
    type_keys(&mut input, "<w.");
    assert_eq!(shown(&input), "two tw|o");
    // A field that was sent from INSERT is what was changed last.
    type_keys(&mut input, "A, please");
    input.take();
    input.insert("next");
    type_keys(&mut input, "<.");
    assert_eq!(shown(&input), "next, pleas|e");
}

#[test]
fn a_placeholder_is_one_character_and_one_word() {
    let held = "[Pasted 12 lines]";
    for (keys, after) in [
        ("0w", format!("a |{held} b")),
        ("0ww", format!("a {held} |b")),
        ("0wl", format!("a {held}| b")),
        ("$b", format!("a |{held} b")),
        ("0ee", format!("a {held} |b")),
        ("0wx", "a | b".to_owned()),
        ("0wdiw", "a | b".to_owned()),
        ("0wdw", "a |b".to_owned()),
        ("0dfb", "|".to_owned()),
        ("0de", "| b".to_owned()),
        // No character of its label is one to find.
        ("0fP", format!("|a {held} b")),
        ("0f[", format!("|a {held} b")),
        ("0dd", "|".to_owned()),
        ("0waz<", format!("a {held}|z b")),
        ("0wu", "a | b".to_owned()),
        ("0wxu", format!("a |{held} b")),
        ("0wx$p", format!("a  b|{held}")),
        ("0wylP", format!("a |{held}{held} b")),
        ("0wcwz<", "a |z b".to_owned()),
    ] {
        let mut input = field("|a  b");
        input.cursor = 2;
        input.paste(&long("x"));
        assert_eq!(input.text(), format!("a {held} b"), "it is held");
        type_keys(&mut input, keys);
        assert_eq!(shown(&input), after, "{keys:?}");
        let full = input.text().replace(held, &long("x"));
        assert_eq!(
            input.draft().text,
            full,
            "{keys:?} keeps what it stands for"
        );
    }
}

#[test]
fn pasted_text_stays_pasted_through_the_register_and_the_history() {
    let mut input = field("|a");
    input.paste("/b ");
    assert_eq!(shown(&input), "/b |a");
    type_keys(&mut input, "0dwu");
    assert!(!input.typed_at(0) && !input.typed_at(1), "undone");
    type_keys(&mut input, "d2wP");
    assert_eq!(input.text(), "/b a");
    assert!(!input.typed_at(0) && !input.typed_at(1), "put");
    assert!(input.typed_at(3));
    // And what `.` types.
    let mut input = field("|a b");
    type_keys(&mut input, "cw");
    input.paste("/c");
    type_keys(&mut input, "<w.");
    assert_eq!(input.text(), "/c /c");
    assert!(!input.typed_at(3));
}

#[test]
fn a_paste_in_normal_is_text_and_a_step() {
    let mut input = field("a|b");
    type_keys(&mut input, "2d");
    input.paste("dd\ndd");
    assert_eq!(shown(&input), "add\ndd|b");
    assert_eq!(input.normal(), Some(true));
    type_keys(&mut input, "u");
    assert_eq!(shown(&input), "a|b");
}

#[test]
fn what_an_editor_made_is_a_step_and_keeps_the_mode() {
    let mut input = field("|a  b");
    input.cursor = 2;
    input.paste(&long("x"));
    let whole = input.draft().text;
    input.edited(format!("{whole}, and c"));
    assert_eq!(input.normal(), Some(true));
    assert_eq!(input.text(), format!("{whole}, and c"));
    type_keys(&mut input, "u");
    assert_eq!(input.text(), "a [Pasted 12 lines] b");
    assert_eq!(input.draft().text, whole);

    let mut input = field("|same old");
    input.edited("same new".to_owned());
    type_keys(&mut input, "0u");
    assert_eq!(shown(&input), "same |old");
    // In INSERT it splits the stay.
    type_keys(&mut input, "A!");
    input.edited("from the editor".to_owned());
    assert_eq!(input.normal(), Some(false));
    type_keys(&mut input, "?<u");
    assert_eq!(input.text(), "from the editor");
    type_keys(&mut input, "u");
    assert_eq!(input.text(), "same old!");
    type_keys(&mut input, "u");
    assert_eq!(input.text(), "same old");
}

/// Something that happens to the field from outside it.
type Event = fn(&mut Input);

#[test]
fn a_line_servo_clears_or_replaces_starts_over() {
    let events: [(&str, Event); 4] = [
        ("cleared", Input::clear),
        ("sent", |input| {
            input.take_draft();
        }),
        ("put back", |input| {
            let draft = input.take_draft();
            input.restore_ahead(draft);
        }),
        ("put back ahead of more", |input| {
            input.restore_ahead(Draft {
                text: "first".to_owned(),
                ..Draft::default()
            });
        }),
    ];
    for (name, event) in events {
        let mut input = field("|abc");
        type_keys(&mut input, "x2d");
        event(&mut input);
        assert_eq!(input.normal(), Some(false), "{name}");
        let text = input.text().to_owned();
        type_keys(&mut input, "<u");
        assert_eq!(input.text(), text, "{name}: nothing to undo");
    }
    // A history walk keeps the mode, and only the history goes.
    let mut input = field("|abc");
    type_keys(&mut input, "x");
    input.replace("recalled");
    assert_eq!(input.normal(), Some(true));
    assert_eq!(shown(&input), "recalle|d");
    type_keys(&mut input, "u");
    assert_eq!(input.text(), "recalled");
}

#[test]
fn a_hundred_steps_are_kept() {
    let mut input = field(&format!("|{}", "a".repeat(150)));
    for _ in 0..101 {
        type_keys(&mut input, "x");
    }
    type_keys(&mut input, "999u");
    assert_eq!(input.text().len(), 149, "the first of 101 is gone");
    type_keys(&mut input, "999>");
    assert_eq!(input.text().len(), 49);
}

#[test]
fn steps_go_when_they_hold_too_much_and_the_farthest_first() {
    let mut input = field("|");
    let vim = |input: &mut Input, room| input.vim.as_mut().expect("vim is on").room = room;
    vim(&mut input, 60);
    for word in ["aa", "bb", "cc"] {
        input.paste(&long(word));
        // The register shares the last of them, and each paste is 35 bytes.
        type_keys(&mut input, "dd");
    }
    assert_eq!(input.text(), "");
    type_keys(&mut input, "9u");
    assert_eq!(
        input.text(),
        "",
        "the delete and the paste under it, no further"
    );
    type_keys(&mut input, "9>");
    // What the field holds is never dropped, nor counted.
    input.paste(&long("dd"));
    vim(&mut input, 0);
    type_keys(&mut input, "yy");
    assert_eq!(input.draft().text, long("dd"));
    assert!(input.vim.as_ref().is_some_and(|vim| vim.undo.is_empty()));
}

#[test]
fn hands_are_shared_between_fields() {
    let hands = Hands::default();
    let (mut one, mut other) = (Input::default(), Input::default());
    for input in [&mut one, &mut other] {
        input.edit_with(Some(&hands));
        input.insert("word");
        input.leave_insert();
    }
    type_keys(&mut one, "0x");
    type_keys(&mut other, "p");
    assert_eq!(other.text(), "wordw");
    type_keys(&mut other, "0.");
    assert_eq!(other.text(), "wwordw", "the put was the last change");
}

#[test]
fn off_there_is_no_mode() {
    let mut input = Input::default();
    input.insert("a");
    input.leave_insert();
    input.redo();
    assert_eq!(input.normal(), None);
    assert_eq!(input.press('x'), Pressed::Done);
    assert_eq!(input.text(), "a");
    input.edit_with(Some(&Hands::default()));
    assert_eq!(input.normal(), Some(false));
    input.edit_with(None);
    assert_eq!(input.normal(), None);
}

#[test]
fn the_ends_of_the_field_are_the_histories() {
    let walk = |up, count| Pressed::Walk { up, count };
    let mut input = field("|a\nb");
    assert_eq!(input.press('k'), walk(true, 1));
    assert_eq!(input.press('j'), Pressed::Done);
    input.press('3');
    assert_eq!(input.press('j'), walk(false, 3));
    assert_eq!(shown(&input), "a\n|b");
}

#[test]
fn a_long_draft_takes_a_command_in_time() {
    let mut input = field(&format!("|{}", "word (a b) ".repeat(1_000)));
    let began = std::time::Instant::now();
    type_keys(&mut input, "Gggdwu$bcwx<.uG0di(yyp");
    // Loose, for a build without optimization on a busy machine: it is there to catch a
    // command that takes the square of the text's length.
    assert!(began.elapsed() < std::time::Duration::from_secs(5));
}

/// An attached file is one character to a command, and is still the file wherever it goes.
#[test]
fn a_file_goes_through_the_register_the_history_and_the_editor() {
    let files = |input: &Input| input.draft().attachments().len();
    let mut input = field("|look");
    input.attach(servo_agent_plugin_sdk::Attachment::new(
        "a.png",
        b"\x89PNG\r\n\x1a\n1".to_vec(),
    ));
    assert_eq!(input.text(), "[Image: a.png] look");

    type_keys(&mut input, "0x");
    assert_eq!((input.text(), files(&input)), (" look", 0));
    type_keys(&mut input, "p");
    assert_eq!((input.text(), files(&input)), (" [Image: a.png]look", 1));
    type_keys(&mut input, "uu");
    assert_eq!((input.text(), files(&input)), ("[Image: a.png] look", 1));

    input.edited("see [Image: a.png]".to_owned());
    assert_eq!((input.text(), files(&input)), ("see [Image: a.png]", 1));
    assert_eq!(input.held().len(), 1);
    type_keys(&mut input, "u");
    assert_eq!((input.text(), files(&input)), ("[Image: a.png] look", 1));
    input.edited("no file".to_owned());
    assert_eq!(files(&input), 0);
    type_keys(&mut input, "u");
    assert_eq!((input.text(), files(&input)), ("[Image: a.png] look", 1));

    // An editor that changed nothing leaves nothing to undo but what was there.
    type_keys(&mut input, "u");
    let before = input.text().to_owned();
    input.edited(before.clone());
    type_keys(&mut input, ">");
    assert_eq!(input.text(), "[Image: a.png] look");
}
