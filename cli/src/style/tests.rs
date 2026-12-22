use super::*;

#[test]
fn rendered_lines_drop_controls_and_bidi_before_styling() {
    let error = render("Error: ", RED, &"bad \u{202e}\u{1b}[31mred", true);
    assert_eq!(error, format!("{RED}Error: bad red{RESET}"));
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
