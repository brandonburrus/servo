use super::*;

/// A terminal that has sixteen colours gets sixteen colours: a role with a
/// slot asks for it, and one without degrades to an attribute rather than to
/// a hue from somewhere else.
#[test]
fn the_slots_are_asked_for_by_role_and_the_fills_degrade() {
    let slots = Palette::new(servo_agent_plugin_sdk::palette::Theme::dark(), false, false);
    assert_eq!(slots.style(Role::Accent).fg, Some(Color::Cyan));
    assert_eq!(slots.style(Role::User).fg, Some(Color::Green));
    assert_eq!(slots.style(Role::Steer).fg, Some(Color::LightBlue));
    assert_eq!(slots.style(Role::Prose).fg, Some(Color::White));
    assert_eq!(
        slots.style(Role::Band),
        Style::new(),
        "no slot is a band, so a turn is marked by its diamond alone"
    );
    assert_eq!(
        slots.style(Role::Selected),
        Style::new().add_modifier(Modifier::REVERSED)
    );
    let paper = Palette::new(
        servo_agent_plugin_sdk::palette::Theme::builtin("light").expect("a built-in"),
        false,
        false,
    );
    assert_eq!(paper.style(Role::Prose).fg, Some(Color::Black));
    let exact = Palette::new(servo_agent_plugin_sdk::palette::Theme::dark(), true, false);
    assert_eq!(
        exact.style(Role::Band).bg,
        Some(Color::Rgb(0x23, 0x1f, 0x29))
    );
}

/// With no colour the glyphs carry everything, so nothing is written in one,
/// and the selected row is still marked by attribute alone.
#[test]
fn without_colour_no_role_asks_for_a_hue() {
    for palette in [
        Palette::none(),
        Palette::new(servo_agent_plugin_sdk::palette::Theme::dark(), true, true),
    ] {
        let style = palette.style(Role::Accent);
        assert_eq!(style.fg, None, "the accent is coloured with no colour");
        assert_eq!(style.bg, None, "the accent fills with no colour");
        assert_eq!(
            palette.style(Role::Selected).add_modifier,
            Modifier::REVERSED,
            "the selected row is still marked, by attribute alone"
        );
    }
}
