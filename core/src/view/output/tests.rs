use super::*;

fn outcome(inline: &str, bytes: u64) -> ExecOutcome {
    ExecOutcome::new(1, inline).with_output_bytes(bytes)
}

#[test]
fn a_short_output_is_there_whole() {
    let output = of(&outcome("\u{1b}[1mone\u{1b}[0m\ntwo", 20), 9).expect("it printed");
    assert_eq!(output.end, "one\ntwo");
    assert_eq!((output.start, output.more), (None, false));
    assert_eq!(of(&outcome("", 0), 9), None);
}

#[test]
fn what_was_left_out_is_between_the_start_and_the_end() {
    let inline = "first\n[… 90 lines / 4000 bytes omitted; full output: /x]\nlast\n";
    let output = of(&outcome(inline, 4_011), 9).expect("it printed");
    assert_eq!(output.start.as_deref(), Some("first\n"));
    assert_eq!(output.end, "last\n");
    assert!(output.more);
    let only_end = of(&outcome("[… 1 lines / 40 bytes omitted]\nlast", 44), 9).expect("it printed");
    assert_eq!((only_end.start, only_end.more), (None, true));
}

#[test]
fn a_long_output_is_cut_at_lines() {
    let inline = "a line of text\n".repeat(4_000);
    let output = of(&outcome(&inline, inline.len() as u64), 9).expect("it printed");
    assert!(output.more);
    assert!(output.end.len() <= END_MOST && output.end.starts_with("a line"));
    assert!(output.start.is_some_and(|start| start.len() <= START_MOST));
}

#[test]
fn a_running_command_keeps_its_start_and_its_end() {
    let (mut output, mut held) = (CommandOutput::default(), String::new());
    let mut seen = String::new();
    for at in 0..10_000 {
        seen.push_str(&add(&mut output, &mut held, &format!("line {at}\n")));
    }
    assert!(seen.ends_with("line 9999\n") && output.end.ends_with("line 9999\n"));
    assert!(
        output
            .start
            .as_deref()
            .is_some_and(|start| start.starts_with("line 0\n"))
    );
    assert!(output.more && output.end.len() <= 2 * END_MOST);
    assert_eq!(output.bytes, seen.len() as u64);
}

#[test]
fn a_control_sequence_that_came_in_pieces_is_not_shown() {
    let (mut output, mut held) = (CommandOutput::default(), String::new());
    let pieces = [
        "a\u{1b}",
        "[3",
        "1mb",
        "\u{1b}]0;title",
        "\u{7}c",
        "\u{1b}[0md",
    ];
    let seen: String = pieces
        .iter()
        .map(|it| add(&mut output, &mut held, it))
        .collect();
    assert_eq!(seen, "abcd");
    assert_eq!(output.end, "abcd");
}
