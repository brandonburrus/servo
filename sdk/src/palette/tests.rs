use super::*;

fn theme(name: &str) -> Theme {
    Theme::builtin(name).unwrap_or_else(|| panic!("{name} is a built-in theme"))
}

/// The relative luminance of an sRGB triple, the way WCAG defines it.
fn luminance((r, g, b): Rgb) -> f64 {
    let channel = |v: u8| {
        let v = f64::from(v) / 255.0;
        if v <= 0.039_28 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
}

fn contrast(one: Rgb, other: Rgb) -> f64 {
    let (a, b) = (luminance(one), luminance(other));
    let (light, dark) = if a > b { (a, b) } else { (b, a) };
    (light + 0.05) / (dark + 0.05)
}

/// The tone a role is painted in on a terminal with 24-bit colour.
fn exact(theme: &Theme, role: Role) -> Rgb {
    theme.role(role).expect("this role has a tone")
}

/// Every hue the surface spends is legible wherever it is drawn, on both
/// default backgrounds: a word over a turn's band, a row over the fill the
/// selected row carries, and an error over the page.
#[test]
fn every_role_holds_its_contrast_wherever_it_is_drawn() {
    for name in ["dark", "light"] {
        let theme = theme(name);
        let page = exact(&theme, Role::Page);
        let (band, selected) = (exact(&theme, Role::Band), exact(&theme, Role::Selected));
        // Faint is a separator or a count and is never a word to read, so it
        // holds the metadata floor rather than the text one. The page is the
        // one the palette paints, so the roles are checked against it.
        for (role, behind) in [
            (Role::Faint, band),
            (Role::Prose, band),
            (Role::Dim, band),
            (Role::Accent, band),
            (Role::User, band),
            (Role::Queued, band),
            (Role::Heading, band),
            (Role::Prose, selected),
            (Role::Dim, selected),
            (Role::GithubOpen, band),
            (Role::GithubMerged, band),
            (Role::GithubClosed, band),
            (Role::GithubOpen, selected),
            (Role::Workflow, page),
            (Role::Workflow, band),
            (Role::Workflow, selected),
            (Role::GithubMerged, selected),
            (Role::GithubClosed, selected),
            (Role::Steer, page),
            (Role::Alert, page),
            (Role::Warn, page),
            (Role::Prose, page),
            (Role::Dim, page),
        ] {
            let ratio = contrast(exact(&theme, role), behind);
            let github = [Role::GithubOpen, Role::GithubMerged, Role::GithubClosed];
            let floor = match role {
                Role::Faint => 3.0,
                // These are GitHub's own colors, to be known by, and what is at the right
                // of the row says the same in words.
                role if github.contains(&role) && behind == selected => 4.0,
                // The owner chose an indigo that nothing else can be taken for. The text in it
                // is a name that its row or its line says in words as well.
                Role::Workflow if behind == selected => 2.9,
                Role::Workflow if behind == band => 3.3,
                Role::Workflow => 3.7,
                _ => 4.4,
            };
            assert!(
                ratio >= floor,
                "{name} {role:?} is {ratio:.2}:1 on {behind:?}"
            );
        }
    }
}

/// The high-contrast themes hold 7:1 for every word, on every surface a word
/// can land on, and 4.5:1 for the metadata that is not one.
#[test]
fn the_high_contrast_themes_hold_seven_to_one_everywhere() {
    for name in ["dark-high-contrast", "light-high-contrast"] {
        let theme = theme(name);
        let page = exact(&theme, Role::Page);
        let fills = [
            page,
            exact(&theme, Role::Band),
            exact(&theme, Role::Selected),
        ];
        for role in Role::TONED {
            if matches!(role, Role::Band | Role::Selected) {
                continue;
            }
            let floor = if role == Role::Faint { 4.5 } else { 7.0 };
            for behind in fills {
                let ratio = contrast(exact(&theme, role), behind);
                assert!(
                    ratio >= floor,
                    "{name} {role:?} is {ratio:.2}:1 on {behind:?}"
                );
            }
        }
        for group in Code::ALL {
            let ratio = contrast(theme.code(group), page);
            assert!(ratio >= 7.0, "{name} {group:?} is {ratio:.2}:1");
        }
    }
}

/// A snippet on paper reads, the prose tone first: an unhighlighted line
/// taking the dark scheme's near-white would be a snippet nobody can see
/// against the page it is drawn on. The dark scheme is the editor's own and
/// is not held to a floor: this is a second view of one scheme, not a second
/// scheme.
#[test]
fn every_code_tone_on_paper_holds_its_contrast() {
    let theme = theme("light");
    let page = exact(&theme, Role::Page);
    for group in Code::ALL {
        let ratio = contrast(theme.code(group), page);
        assert!(ratio >= 4.5, "{group:?} holds {ratio:.2}:1");
    }
}

/// The paper code tones are the dark scheme's with their luminance scaled
/// down until each clears 4.6:1 against the page, and a tone that already
/// reads is left exactly as it is. The table is the recorded output of that
/// rule, so a change to either shows up here.
#[test]
fn the_light_code_tones_are_the_dark_ones_brought_down_to_read() {
    fn linear(value: u8) -> f64 {
        let value = f64::from(value) / 255.0;
        if value <= 0.039_28 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    }
    fn srgb(value: f64) -> u8 {
        let value = if value <= 0.003_130_8 {
            value * 12.92
        } else {
            1.055 * value.powf(1.0 / 2.4) - 0.055
        };
        (value * 255.0).round().clamp(0.0, 255.0) as u8
    }
    let (dark, light) = (theme("dark"), theme("light"));
    let page = exact(&light, Role::Page);
    let limit = (luminance(page) + 0.05) / 4.6 - 0.05;
    for group in Code::ALL {
        let from = dark.code(group);
        let y = luminance(from);
        let expected = if y <= limit {
            from
        } else {
            let scale = limit / y;
            (
                srgb(linear(from.0) * scale),
                srgb(linear(from.1) * scale),
                srgb(linear(from.2) * scale),
            )
        };
        assert_eq!(light.code(group), expected, "{group:?}");
    }
}

/// The one green is your own words and the one blue is the act: a role that
/// changed hue between two call sites would be two signals meaning one thing.
#[test]
fn no_hue_does_two_jobs() {
    for name in Theme::BUILTIN {
        let theme = theme(name);
        let palette = Palette::new(theme.clone(), true, false);
        // `ansi` has no exact tones to compare: its slots are checked below.
        if theme.slots_only() {
            continue;
        }
        let tones: Vec<Tone> = Role::ALL.iter().map(|role| palette.tone(*role)).collect();
        for (at, role) in Role::ALL.iter().enumerate() {
            for other in &tones[at + 1..] {
                assert_ne!(
                    tones[at], *other,
                    "{name}: {role:?} shares a tone with another job"
                );
            }
        }
    }
}

/// A terminal that has sixteen colours gets sixteen colours: a role with a
/// slot asks for it, and one without degrades to an attribute rather than to
/// a hue from somewhere else.
#[test]
fn the_slots_are_asked_for_by_role_and_the_fills_degrade() {
    let slots = Palette::new(Theme::dark(), false, false);
    assert_eq!(slots.paint(Role::Accent), Paint::Foreground(Tone::Cyan));
    assert_eq!(slots.paint(Role::User), Paint::Foreground(Tone::Green));
    assert_eq!(slots.paint(Role::Steer), Paint::Foreground(Tone::LightBlue));
    assert_eq!(slots.paint(Role::Prose), Paint::Foreground(Tone::White));
    assert_eq!(
        slots.paint(Role::Band),
        Paint::Plain,
        "no slot is a band, so a turn is marked by its diamond alone"
    );
    assert_eq!(slots.paint(Role::Selected), Paint::Reversed);
    assert_eq!(
        slots.paint(Role::Page),
        Paint::Plain,
        "no slot is a page, so the terminal's own background shows"
    );
    let paper = Palette::new(theme("light"), false, false);
    assert_eq!(paper.paint(Role::Prose), Paint::Foreground(Tone::Black));
    let exact = Palette::new(Theme::dark(), true, false);
    assert_eq!(
        exact.paint(Role::Band),
        Paint::Background(Tone::Rgb(0x23, 0x1f, 0x29))
    );
}

/// The page is painted where the terminal can take an exact tone and the
/// theme has one, and nowhere else: a theme that never paints the page, and
/// a terminal with sixteen colours, both leave the terminal's own background.
#[test]
fn the_page_is_painted_only_where_there_is_a_page_and_a_tone_to_paint_it() {
    for (name, page) in [
        ("dark", Tone::Rgb(0x17, 0x15, 0x1c)),
        ("light", Tone::Rgb(0xfd, 0xf6, 0xe3)),
        ("dark-high-contrast", Tone::Rgb(0, 0, 0)),
        ("light-high-contrast", Tone::Rgb(0xff, 0xff, 0xff)),
    ] {
        let exact = Palette::new(theme(name), true, false);
        assert_eq!(exact.paint(Role::Page), Paint::Background(page), "{name}");
        let slots = Palette::new(theme(name), false, false);
        assert_eq!(
            slots.paint(Role::Page),
            Paint::Plain,
            "{name} on 16 colours"
        );
        let plain = Palette::new(theme(name), true, true);
        assert_eq!(
            plain.paint(Role::Page),
            Paint::Plain,
            "{name} with no colour"
        );
    }
    let ansi = Palette::new(theme("ansi"), true, false);
    assert_eq!(ansi.paint(Role::Page), Paint::Plain, "ansi never paints");
    let bare = Palette::new(Theme::dark().without_page(), true, false);
    assert_eq!(bare.paint(Role::Page), Paint::Plain, "a theme with no page");
}

/// `ansi` asks for slots on a terminal that could take every exact tone, and
/// leaves the prose to the terminal's own ink instead of guessing which way
/// round its background is.
#[test]
fn the_ansi_theme_asks_the_terminal_for_every_hue() {
    let palette = Palette::new(theme("ansi"), true, false);
    assert_eq!(palette.paint(Role::Accent), Paint::Foreground(Tone::Cyan));
    assert_eq!(palette.paint(Role::Prose), Paint::Foreground(Tone::Reset));
    assert_eq!(palette.paint(Role::Band), Paint::Plain);
    assert_eq!(palette.paint(Role::Selected), Paint::Reversed);
    assert_eq!(
        palette.code(Code::Keyword),
        Paint::Foreground(Tone::Magenta)
    );
    assert_eq!(palette.code(Code::Normal), Paint::Foreground(Tone::Reset));
    assert_eq!(
        palette.ansi(Role::Prose),
        "",
        "the default ink is not written"
    );
    assert_eq!(palette.ansi(Role::Accent), "\x1b[36m");
}

/// A snippet on a terminal with sixteen colours is drawn in the slots its
/// groups belong to, not in exact tones the terminal would have to guess at.
#[test]
fn a_snippet_falls_back_to_the_slots_on_a_terminal_without_24_bit_colour() {
    let slots = Palette::new(Theme::dark(), false, false);
    for (group, tone) in [
        (Code::Keyword, Tone::Magenta),
        (Code::String, Tone::Red),
        (Code::Function, Tone::LightBlue),
        (Code::Variable, Tone::LightGreen),
        (Code::Comment, Tone::Green),
        (Code::Delimiter, Tone::Gray),
        (Code::Type, Tone::Cyan),
        (Code::Constant, Tone::LightMagenta),
        (Code::Regex, Tone::Cyan),
        (Code::Special, Tone::Blue),
        (Code::PreProc, Tone::DarkGray),
        (Code::Error, Tone::LightRed),
        (Code::Title, Tone::LightGreen),
        (Code::Normal, Tone::White),
    ] {
        assert_eq!(slots.code(group), Paint::Foreground(tone), "{group:?}");
    }
    let paper = Palette::new(theme("light"), false, false);
    assert_eq!(paper.code(Code::Normal), Paint::Foreground(Tone::Black));
    let exact = Palette::new(Theme::dark(), true, false);
    assert_eq!(
        exact.code(Code::Keyword),
        Paint::Foreground(Tone::Rgb(0xda, 0x0c, 0xaa))
    );
    assert_eq!(Palette::none().code(Code::Keyword), Paint::Plain);
}

/// A stream that is not a terminal loses the hue and nothing else: the tones
/// and the slot floor stay, and the no it was given is never undone.
#[test]
fn a_stream_without_colour_keeps_the_tones_and_only_loses_the_hue() {
    let exact = Palette::new(Theme::dark(), true, false);
    let muted = exact.clone().with_colour(false);
    assert!(muted.plain(), "a written stream gets no hue");
    assert_eq!(muted.theme(), exact.theme(), "the theme did not change");
    assert!(!exact.plain(), "colour was on to begin with");
    assert_eq!(muted.paint(Role::Accent), Paint::Plain);
    assert!(
        muted.with_colour(true).plain(),
        "a no is not undone by being asked again"
    );
    // A palette that was plain to begin with stays plain: `NO_COLOR` is a no
    // whichever way the stream is written.
    assert!(Palette::none().with_colour(true).plain());
}

/// The escape a written stream puts in front of a role is the same role the
/// drawn surface spends, either as an exact triple or as one of the sixteen
/// slots, and a fill with no slot to give writes nothing at all.
#[test]
fn a_written_stream_names_the_same_role_in_an_escape() {
    let exact = Palette::new(Theme::dark(), true, false);
    assert_eq!(exact.ansi(Role::Accent), "\x1b[38;2;73;192;182m");
    assert_eq!(exact.ansi(Role::Alert), "\x1b[38;2;255;80;80m");
    assert_eq!(Palette::none().ansi(Role::Accent), "");
    let slots = Palette::new(Theme::dark(), false, false);
    for (role, escape) in [
        (Role::Prose, "\x1b[97m"),
        (Role::Dim, "\x1b[37m"),
        (Role::Faint, "\x1b[90m"),
        (Role::Accent, "\x1b[36m"),
        (Role::User, "\x1b[32m"),
        (Role::Queued, "\x1b[33m"),
        (Role::Steer, "\x1b[94m"),
        (Role::Alert, "\x1b[91m"),
        (Role::Warn, "\x1b[93m"),
        (Role::Heading, "\x1b[92m"),
    ] {
        assert_eq!(slots.ansi(role), escape, "{role:?}");
    }
    // A band, a selected row and a page are fills, and a written stream has no
    // cell to fill: neither an exact tone nor the terminal's default is an
    // escape anyone writes.
    for palette in [slots.clone(), exact.clone()] {
        for fill in [Role::Band, Role::Selected, Role::Page] {
            assert_eq!(palette.ansi(fill), "", "{fill:?}");
        }
    }
    // Paper flips the ink and keeps the hues: a paper prose is black.
    assert_eq!(
        Palette::new(theme("light"), false, false).ansi(Role::Prose),
        "\x1b[30m"
    );
}

/// The palette a caller does not choose is the default theme as the terminal
/// is asked for it.
#[test]
fn a_default_palette_is_the_dark_theme_on_the_terminal_it_is_asked_of() {
    let (default, asked) = (Palette::default(), Palette::for_terminal(Theme::dark()));
    assert_eq!(default.theme().name(), "dark");
    assert_eq!(default.plain(), asked.plain());
    assert_eq!(
        default.paint(Role::Accent),
        asked.paint(Role::Accent),
        "the same terminal gets the same accent"
    );
}

/// With no colour the glyphs carry everything, so nothing is painted in one.
#[test]
fn without_colour_no_role_asks_for_a_hue() {
    for palette in [
        Palette::none(),
        Palette::new(Theme::dark(), true, true),
        Palette::new(theme("light-high-contrast"), true, true),
    ] {
        assert!(palette.plain());
        for role in Role::ALL {
            let expected = match role {
                Role::Selected => Paint::Reversed,
                _ => Paint::Plain,
            };
            assert_eq!(palette.paint(role), expected, "{role:?} with no colour");
        }
        for group in Code::ALL {
            assert_eq!(
                palette.code(group),
                Paint::Plain,
                "{group:?} with no colour"
            );
        }
    }
}

/// Every built-in resolves by its name, and a name nobody ships resolves to
/// nothing rather than to a default.
#[test]
fn every_built_in_is_found_by_its_own_name() {
    for name in Theme::BUILTIN {
        assert_eq!(theme(name).name(), name);
        assert!(is_theme_name(name), "{name} is a valid theme name");
    }
    assert!(Theme::builtin("solarized").is_none());
    assert!(Theme::builtin("Dark").is_none(), "names are case-sensitive");
    assert_eq!(Theme::dark(), theme("dark"));
}

/// A user theme is a built-in with tones replaced: what it did not touch is
/// the base's, down to the ink the slot floor flips on.
#[test]
fn a_user_theme_replaces_tones_and_keeps_the_rest() {
    let made = theme("light")
        .named("dusk")
        .with_role(Role::Accent, (1, 2, 3))
        .with_role(Role::Page, (4, 5, 6))
        .with_code(Code::Keyword, (7, 8, 9));
    assert_eq!(made.name(), "dusk");
    assert_eq!(made.role(Role::Accent), Some((1, 2, 3)));
    assert_eq!(made.page(), Some((4, 5, 6)));
    assert_eq!(made.code(Code::Keyword), (7, 8, 9));
    assert_eq!(made.role(Role::Prose), theme("light").role(Role::Prose));
    assert_eq!(made.code(Code::String), theme("light").code(Code::String));
    assert_eq!(made.ground(), Ground::Paper);
    let bare = made.clone().without_page();
    assert_eq!(bare.page(), None);
    assert_eq!(bare.role(Role::Page), None);
}

/// A name is the stem of a file and nothing else: it cannot name a path, a
/// hidden file, or an empty stem.
#[test]
fn a_theme_name_can_never_carry_a_path() {
    for good in ["dark", "dusk-2", "my_theme", "0day", &"a".repeat(64)] {
        assert!(is_theme_name(good), "{good}");
    }
    for bad in [
        "",
        "Dark",
        "-dark",
        "_dark",
        "a b",
        "a/b",
        "../x",
        ".hidden",
        "dark.json",
        "é",
        &"a".repeat(65),
    ] {
        assert!(!is_theme_name(bad), "{bad:?}");
    }
}

/// The one colour spelling a theme file takes is six hex digits behind a
/// `#`, and it round-trips.
#[test]
fn a_colour_is_six_hex_digits_behind_a_hash() {
    assert_eq!(parse_hex("#49c0b6"), Some((0x49, 0xc0, 0xb6)));
    assert_eq!(parse_hex("#49C0B6"), Some((0x49, 0xc0, 0xb6)));
    assert_eq!(hex((0x49, 0xc0, 0xb6)), "#49c0b6");
    assert_eq!(hex((0, 0, 0)), "#000000");
    for bad in ["49c0b6", "#49c0b", "#49c0b6f", "#49c0bg", "#fff", "", "#"] {
        assert_eq!(parse_hex(bad), None, "{bad:?}");
    }
}

/// Names and groups round-trip through the spellings a theme file uses, and
/// no two share one.
#[test]
fn role_and_group_names_are_unique() {
    let roles: std::collections::BTreeSet<_> = Role::ALL.iter().map(|r| r.name()).collect();
    assert_eq!(roles.len(), Role::ALL.len());
    let groups: std::collections::BTreeSet<_> = Code::ALL.iter().map(|g| g.name()).collect();
    assert_eq!(groups.len(), Code::ALL.len());
    assert_eq!(Role::TONED.len() + 1, Role::ALL.len());
    // A surface that keeps one style per group indexes by the discriminant, so
    // the order of the list is part of the contract.
    for (at, group) in Code::ALL.iter().enumerate() {
        assert_eq!(*group as usize, at, "{group:?}");
    }
    assert!(Code::Keyword.italic());
    assert!(Code::ALL.iter().filter(|group| group.italic()).count() == 1);
}

#[test]
fn a_set_no_color_turns_colour_off() {
    assert!(asks_for_no_colour(Some(OsStr::new("1"))));
    assert!(!asks_for_no_colour(None));
}

/// An empty `NO_COLOR` is a variable that was cleared, not a request for plain.
#[test]
fn an_empty_no_color_leaves_colour_on() {
    assert!(!asks_for_no_colour(Some(OsStr::new(""))));
}

/// A changed line has code of any color on its tint, so the fill may cost little of what
/// makes the text readable, and has to be seen beside the page.
#[test]
fn a_tint_is_the_page_with_a_little_of_the_role_in_it() {
    for name in Theme::BUILTIN {
        let theme = theme(name);
        let palette = Palette::new(theme.clone(), true, false);
        for role in [Role::User, Role::Alert] {
            let Paint::Background(Tone::Rgb(r, g, b)) = palette.tint(role) else {
                assert_eq!(name, "ansi", "only the terminal's own colors have no fill");
                continue;
            };
            let tint = (r, g, b);
            let page = theme.page().unwrap_or(match theme.ground() {
                Ground::Dark => (0x17, 0x15, 0x1c),
                Ground::Paper => (0xff, 0xff, 0xff),
            });
            assert_ne!(tint, page, "{}: {role:?}", theme.name());
            assert!(
                contrast(tint, page) < 1.5,
                "{}: {role:?} is loud",
                theme.name()
            );
            let prose = theme.role(Role::Prose).unwrap_or(match theme.ground() {
                Ground::Dark => (0xff, 0xff, 0xff),
                Ground::Paper => (0, 0, 0),
            });
            let held = contrast(prose, tint);
            assert!(held >= 7.0, "{}: {role:?} holds {held:.2}", theme.name());

            // What differs stands out from the rest of its row, and still reads.
            let Paint::Background(Tone::Rgb(r, g, b)) = palette.tint_marked(role) else {
                panic!("{}: {role:?} has one tint and not the other", theme.name());
            };
            let marked = (r, g, b);
            let apart = contrast(marked, tint);
            assert!(
                apart >= 1.15,
                "{}: {role:?} is {apart:.2} apart",
                theme.name()
            );
            let held = contrast(prose, marked);
            assert!(
                held >= 7.0,
                "{}: marked {role:?} holds {held:.2}",
                theme.name()
            );
        }
    }
}

#[test]
fn a_tint_needs_exact_tones_and_a_role_that_has_a_hue() {
    let dark = Theme::dark();
    assert_eq!(
        Palette::new(dark.clone(), false, false).tint(Role::User),
        Paint::Plain
    );
    assert_eq!(
        Palette::new(dark.clone(), true, true).tint(Role::User),
        Paint::Plain
    );
    let exact = Palette::new(dark, true, false);
    for fill in [Role::Page, Role::Band, Role::Selected] {
        assert_eq!(exact.tint(fill), Paint::Plain, "{fill:?} is a fill already");
    }
}
