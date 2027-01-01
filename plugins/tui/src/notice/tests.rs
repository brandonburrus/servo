use super::*;

use servo_agent_plugin_sdk::palette::Theme;

/// The terminal's sixteen colours, which every theme falls back to.
fn sixteen() -> Palette {
    Palette::new(Theme::dark(), false, false)
}

/// The hint starts a line of its own at the margin: an indent here is the
/// shape this surface stopped saying.
#[test]
fn the_exit_feedback_lines_are_plain() {
    let plain = Palette::none();
    assert_eq!(
        error(&plain, "failed on `servo mcp list`"),
        "Error: failed on servo mcp list"
    );
    assert_eq!(hint(&plain, "run `servo help`"), "Hint: run servo help");
    assert_eq!(
        error(&plain, "failed\x1b[31m on `one`\x1b[0m"),
        "Error: failed on one"
    );
}

#[test]
fn a_line_is_the_label_and_the_text() {
    let plain = Palette::none();
    assert_eq!(
        render(&plain, Role::Alert, "Error: ", &"no session"),
        "Error: no session"
    );
    assert_eq!(
        render(&plain, Role::Dim, "Hint: ", &"pass -m"),
        "Hint: pass -m"
    );
}

/// The command takes the accent and the words around it do not: the line is a
/// sentence with something in it to type, not a highlighted block. Stripped of
/// the escapes it is the plain sentence, the id inside the command's span.
#[test]
fn a_line_that_names_a_command_marks_the_command_only() {
    let plain = render_naming(
        &Palette::none(),
        "Resume with: ",
        &"servo session resume 01H",
    );
    assert_eq!(plain, "Resume with: servo session resume 01H");
    let styled = render_naming(&sixteen(), "Resume with: ", &"servo session resume 01H");
    assert_eq!(
        styled,
        "Resume with: \x1b[36mservo session resume 01H\x1b[0m"
    );
}

#[test]
fn color_wraps_the_whole_line_and_resets_after_it() {
    assert_eq!(
        render(&sixteen(), Role::Alert, "Error: ", &"no session"),
        "\x1b[91mError: no session\x1b[0m"
    );
    assert_eq!(
        render(&sixteen(), Role::Dim, "Hint: ", &"pass -m"),
        "\x1b[37mHint: pass -m\x1b[0m"
    );
}

/// The surface's own theme colours what it says on the way out.
#[test]
fn a_line_takes_the_tone_of_the_surfaces_theme() {
    let light = Theme::builtin("light").expect("a built-in theme");
    let palette = Palette::new(light, true, false);
    let line = render(&palette, Role::Alert, "Error: ", &"no session");
    assert!(line.starts_with(&palette.ansi(Role::Alert)), "{line:?}");
    assert_ne!(palette.ansi(Role::Alert), sixteen().ansi(Role::Alert));
}

#[test]
fn a_session_of_another_machine_is_opened_again_over_there() {
    let (plain, id) = (Palette::none(), SessionId::from("01H".to_owned()));
    let mini = Machine::new("mini");
    assert_eq!(
        resume(&plain, &id, Some(&mini)),
        "Resume with: servo --on mini -r 01H"
    );
    assert_eq!(
        come_back(&plain, "Detached.", &id, Some(&mini)),
        "Detached. Come back with: servo --on mini -r 01H"
    );
    assert_eq!(
        come_back(&plain, "Detached.", &id, None),
        "Detached. Come back with: servo session resume 01H"
    );
}
