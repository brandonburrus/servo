use super::*;

/// The hint starts a line of its own at the margin: an indent here is the
/// shape this surface stopped saying.
#[test]
fn a_line_is_the_label_and_the_text() {
    assert_eq!(
        render("Error: ", RED, &"no session", false),
        "Error: no session"
    );
    assert_eq!(render("Hint: ", DIM, &"pass -m", false), "Hint: pass -m");
}

/// The command takes the accent and the words around it do not: the line is a
/// sentence with something in it to type, not a highlighted block. Stripped of
/// the escapes it is the plain sentence, the id inside the command's span.
#[test]
fn a_line_that_names_a_command_marks_the_command_only() {
    let plain = render_naming("Resume with: ", &"servo session resume 01H", false);
    assert_eq!(plain, "Resume with: servo session resume 01H");
    let styled = render_naming("Resume with: ", &"servo session resume 01H", true);
    assert_eq!(
        styled,
        "Resume with: \x1b[36mservo session resume 01H\x1b[0m"
    );
    assert_eq!(
        styled.replace("\x1b[36m", "").replace(RESET, ""),
        plain,
        "the escapes wrap the command and leave the sentence alone"
    );
}

#[test]
fn color_wraps_the_whole_line_and_resets_after_it() {
    assert_eq!(
        render("Error: ", RED, &"no session", true),
        "\x1b[31mError: no session\x1b[0m"
    );
    assert_eq!(
        render("Hint: ", DIM, &"pass -m", true),
        "\x1b[2mHint: pass -m\x1b[0m"
    );
}
