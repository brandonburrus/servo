use super::*;

/// The terminal's sixteen colours, which every theme falls back to.
fn sixteen() -> Ink {
    Ink::of(Palette::new(Theme::dark(), false, false))
}

fn plain() -> Ink {
    Ink::of(Palette::none())
}

#[test]
fn rendered_lines_drop_controls_and_bidi_before_styling() {
    assert_eq!(
        sixteen().error("bad \u{202e}\u{1b}[31mred"),
        "\x1b[91mError: bad red\x1b[0m"
    );
    assert_eq!(plain().values("bad `\u{202e}x` \u{1b}[31mred"), "bad x red");
}

#[test]
fn a_line_is_the_label_and_the_text() {
    assert_eq!(plain().error("no model"), "Error: no model");
    assert_eq!(plain().hint("pass -m"), "Hint: pass -m");
}

#[test]
fn color_wraps_the_whole_line_and_resets_after_it() {
    assert_eq!(
        sixteen().error("no model"),
        "\x1b[91mError: no model\x1b[0m"
    );
    assert_eq!(sixteen().hint("pass -m"), "\x1b[37mHint: pass -m\x1b[0m");
}

/// `Error:`, `Hint:` and `warning:` are the theme's own roles, so one run cannot
/// say them out of two colour sources.
#[test]
fn a_failure_and_a_warning_are_painted_from_one_palette() {
    let palette = Palette::new(Theme::dark(), true, false);
    let ink = Ink::of(palette.clone());

    assert!(
        ink.error("no model")
            .starts_with(&palette.ansi(Role::Alert))
    );
    assert!(ink.hint("pass -m").starts_with(&palette.ansi(Role::Dim)));
    assert!(
        ink.feedback(Role::Warn, "warning: slow")
            .starts_with(&palette.ansi(Role::Warn))
    );
    assert!(ink.values("run `x`").contains(&palette.ansi(Role::Accent)));
}

#[test]
fn inline_values_are_accented_without_backticks() {
    assert_eq!(
        sixteen().values("Stored secret `provider/openai`."),
        "Stored secret \x1b[36mprovider/openai\x1b[0m."
    );
    assert_eq!(
        plain().values("Stored secret `provider/openai`."),
        "Stored secret provider/openai."
    );
    assert_eq!(
        sixteen().values("`a` and `b` are set"),
        "\x1b[36ma\x1b[0m and \x1b[36mb\x1b[0m are set"
    );
}

#[test]
fn failures_and_hints_are_plain_without_parsing_backticks_as_markup() {
    assert_eq!(
        sixteen().error("no `secrets` plugin"),
        "\x1b[91mError: no secrets plugin\x1b[0m"
    );
    assert_eq!(
        sixteen().hint("run `servo --help`"),
        "\x1b[37mHint: run servo --help\x1b[0m"
    );
    assert_eq!(
        sixteen().feedback(Role::Warn, "warning: `a` then `b`"),
        "\x1b[93mwarning: a then b\x1b[0m"
    );
    assert_eq!(
        plain().error("no `secrets` plugin"),
        "Error: no secrets plugin"
    );
}

/// What is said before a config is read takes the terminal's own colours, which
/// suit a light terminal as well as a dark one.
#[test]
fn words_follow_the_terminal_until_a_theme_is_configured() {
    assert_eq!(theme_of_words(None).name(), "ansi");
    let light = Theme::builtin("light").expect("a built-in theme");
    assert_eq!(theme_of_words(Some(&light)).name(), "light");
}

/// A process speaks for one workspace, so a later config does not repaint it.
#[test]
fn the_first_adopted_theme_is_kept() {
    adopt(&Theme::builtin("light").expect("a built-in theme"));
    adopt(&Theme::dark());
    assert_eq!(theme_of_words(THEME.get()).name(), "light");
}

/// A backtick is a character of the command, which without it does something else.
#[test]
fn what_is_there_to_copy_keeps_its_backticks() {
    assert_eq!(literal("run git -C 'a`b'"), "run git -C 'a`b'");
    assert_eq!(
        literal("a\u{1b}[31mb"),
        servo_agent_plugin_sdk::display_safe("a\u{1b}[31mb")
    );
}
