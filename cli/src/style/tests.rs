use super::*;

#[test]
fn rendered_lines_drop_controls_and_bidi_before_styling() {
    let error = render("Error: ", RED, &"bad \u{202e}\u{1b}[31mred", true);
    assert_eq!(error, format!("{RED}Error: bad red{RESET}"));
    let naming = render_naming(
        "Resume with: ",
        &"servo \u{202e}\u{1b}]0;owned\u{7}run",
        true,
    );
    assert_eq!(naming, format!("Resume with: {CYAN}servo run{RESET}"));
    assert_eq!(
        inline("bad `\u{202e}x` \u{1b}[31mred", None, false),
        "bad x red"
    );
}

#[test]
fn a_line_is_the_label_and_the_text() {
    assert_eq!(
        render("Error: ", RED, &"no model", false),
        "Error: no model"
    );
    assert_eq!(render("Hint: ", DIM, &"pass -m", false), "Hint: pass -m");
}

/// The command takes the accent and the words around it do not, so the line
/// reads as a sentence with something in it to type. Stripped of the escapes
/// it is the plain sentence, and the id is inside the same span as the
/// command rather than dimmer than it.
#[test]
fn a_line_that_names_a_command_marks_the_command_only() {
    let plain = render_naming("Resume with: ", &"servo session resume 01H", false);
    assert_eq!(plain, "Resume with: servo session resume 01H");
    let styled = render_naming("Resume with: ", &"servo session resume 01H", true);
    assert_eq!(
        styled,
        "Resume with: \x1b[36mservo session resume 01H\x1b[0m"
    );
    let stripped: String = styled
        .chars()
        .scan(false, |escaped, c| match (c, *escaped) {
            ('\x1b', _) => {
                *escaped = true;
                Some(None)
            }
            (_, true) if c == 'm' => {
                *escaped = false;
                Some(None)
            }
            (_, true) => Some(None),
            (c, false) => Some(Some(c)),
        })
        .flatten()
        .collect();
    assert_eq!(stripped, plain);
}

#[test]
fn color_wraps_the_whole_line_and_resets_after_it() {
    assert_eq!(
        render("Error: ", RED, &"no model", true),
        "\x1b[31mError: no model\x1b[0m"
    );
    assert_eq!(
        render("Hint: ", DIM, &"pass -m", true),
        "\x1b[2mHint: pass -m\x1b[0m"
    );
}

#[test]
fn inline_values_are_cyan_without_backticks() {
    assert_eq!(
        inline("Stored secret `provider/openai`.", None, true),
        "Stored secret \x1b[36mprovider/openai\x1b[0m."
    );
    assert_eq!(
        inline("Stored secret `provider/openai`.", None, false),
        "Stored secret provider/openai."
    );
    assert_eq!(
        inline("`a` and `b` are set", None, true),
        "\x1b[36ma\x1b[0m and \x1b[36mb\x1b[0m are set"
    );
}

#[test]
fn an_inline_value_inside_an_outer_tone_restores_the_tone() {
    assert_eq!(
        render("Error: ", RED, &"no `secrets` plugin", true),
        "\x1b[31mError: no \x1b[0m\x1b[36msecrets\x1b[0m\x1b[31m plugin\x1b[0m"
    );
    assert_eq!(
        render("Hint: ", DIM, &"run `servo --help`", true),
        "\x1b[2mHint: run \x1b[0m\x1b[36mservo --help\x1b[0m"
    );
    assert_eq!(
        render("Error: ", RED, &"`a` then `b`", true),
        "\x1b[31mError: \x1b[0m\x1b[36ma\x1b[0m\x1b[31m then \x1b[0m\x1b[36mb\x1b[0m"
    );
    assert_eq!(
        render("Error: ", RED, &"no `secrets` plugin", false),
        "Error: no secrets plugin"
    );
}
