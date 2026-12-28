use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::*;

fn press(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn ctrl(character: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(character), KeyModifiers::CONTROL)
}

fn model(id: &str, window: u64, input: u64, output: u64) -> OfferedModel {
    OfferedModel::new(id)
        .with_context_window(Some(window))
        .with_price(Some(OfferedPrice::new(
            input * 1_000_000,
            output * 1_000_000,
            input * 142_000,
        )))
        .with_efforts(Some(["low", "medium", "high"].map(str::to_owned).to_vec()))
        .with_inputs(Some(vec!["image".to_owned(), "pdf".to_owned()]))
}

/// Two providers: one with six models, four of them featured, and one on this machine.
fn offers() -> ModelOffers {
    let anthropic = [
        model("opus-5-6", 1_000_000, 4, 20).with_effort(Some("high".to_owned())),
        model("sonnet-5-6", 1_000_000, 2, 10),
        model("haiku-5-5", 200_000, 1, 5),
        model("fable-5-2", 1_000_000, 10, 50),
        model("opus-5", 200_000, 5, 25),
        model("sonnet-5", 200_000, 3, 15),
        model("haiku-4-5", 200_000, 1, 5),
    ];
    let anthropic = anthropic
        .into_iter()
        .enumerate()
        .map(|(index, model)| model.with_featured(index < 4))
        .collect();
    let local = vec![
        model("qwen3.8:32b", 40_960, 0, 0)
            .with_featured(true)
            .with_unusable(Some(Unusable::WindowTooSmall)),
        model("gemma3:4b", 131_072, 0, 0).with_unusable(Some(Unusable::NoTools)),
        OfferedModel::new("mystery").with_featured(true),
    ];
    ModelOffers::new(
        "anthropic/opus-5-6",
        vec![
            ProviderOffers::new("anthropic", OffersState::Listed, anthropic),
            ProviderOffers::new("ollama", OffersState::Listed, local),
        ],
    )
    .with_default(Some("anthropic/opus-5-6".to_owned()))
    .with_conversation_tokens(142_000)
}

fn screen() -> Models {
    Models::open(Arc::new(Keymap::default()), offers(), 40).with_adding(true)
}

fn typed(screen: &mut Models, text: &str) {
    for character in text.chars() {
        assert_eq!(screen.key(&press(KeyCode::Char(character))), Outcome::Stay);
    }
}

fn down(screen: &mut Models, times: usize) {
    for _ in 0..times {
        screen.key(&press(KeyCode::Down));
    }
}

fn drawn(screen: &Models, width: u16, height: u16) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a backend");
    terminal
        .draw(|frame| {
            draw(frame, frame.area(), screen, &Palette::default());
        })
        .expect("draws");
    let buffer = terminal.backend().buffer();
    (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect()
}

fn page(screen: &Models) -> String {
    drawn(screen, 100, 34).join("\n")
}

fn shows(screen: &Models, wanted: &[&str]) {
    let page = page(screen);
    for wanted in wanted {
        assert!(page.contains(wanted), "`{wanted}` is not in:\n{page}");
    }
}

#[test]
fn it_opens_on_the_model_in_use_with_the_newest_of_each_provider() {
    let screen = screen();
    let lines = drawn(&screen, 80, 23);
    assert_eq!(
        lines.join("\n"),
        "\
╭ Models ────────────────────────────────────────── In use: anthropic/opus-5-6 ╮
│ / to search                                                                  │
│ anthropic                                                                    │
│ ● opus-5-6                                                     1M   $4 / $20 │
│   sonnet-5-6                                                   1M   $2 / $10 │
│   haiku-5-5                                                  200K    $1 / $5 │
│   fable-5-2                                                    1M  $10 / $50 │
│   3 more                                                                     │
│ ollama                                                                       │
│   qwen3.8:32b                                               Window too small │
│   mystery                                                                    │
│                                                                              │
│ + Add a provider                                                             │
│                                                                              │
│                                                                              │
│                                                                              │
│                                                                              │
├──────────────────────────────────────────────────────────────────────────────┤
│ anthropic/opus-5-6  ● In use  Your default                                   │
│ Effort      model's choice  low  medium [high]                               │
│ Reads      Images and PDFs                                                   │
│                                                                              │
╰ Prices: in / out per 1M tokens ──────────────────────────────────────────────╯",
        "\n{}",
        lines.join("\n")
    );
}

#[test]
fn enter_uses_the_model_for_the_session_and_ctrl_s_for_new_ones_too() {
    let mut screen = screen();
    down(&mut screen, 1);
    shows(
        &screen,
        &[
            "anthropic/sonnet-5-6",
            "Reads this conversation again, 142K tokens, about $0.28",
        ],
    );
    assert_eq!(
        screen.key(&press(KeyCode::Enter)),
        Outcome::Picked(ModelPick::new("anthropic/sonnet-5-6"))
    );
    assert_eq!(
        screen.key(&ctrl('s')),
        Outcome::Picked(ModelPick::new("anthropic/sonnet-5-6").with_save_default(true))
    );
}

#[test]
fn the_arrows_move_the_effort_and_stop_at_its_ends() {
    let mut screen = screen();
    screen.key(&press(KeyCode::Right));
    shows(&screen, &["[high]"]);
    screen.key(&press(KeyCode::Left));
    shows(&screen, &["[medium]"]);
    for _ in 0..5 {
        screen.key(&press(KeyCode::Left));
    }
    shows(&screen, &["[model's choice]"]);
    // It is remembered for the row, and is none of the next one's.
    down(&mut screen, 1);
    screen.key(&press(KeyCode::Right));
    screen.key(&press(KeyCode::Up));
    assert_eq!(
        screen.key(&press(KeyCode::Enter)),
        Outcome::Picked(ModelPick::new("anthropic/opus-5-6"))
    );
    down(&mut screen, 1);
    assert_eq!(
        screen.key(&press(KeyCode::Enter)),
        Outcome::Picked(ModelPick::new("anthropic/sonnet-5-6").with_effort(Some("low".to_owned())))
    );
}

#[test]
fn the_rest_of_a_provider_is_shown_and_hidden_again() {
    let mut screen = screen();
    down(&mut screen, 4);
    shows(
        &screen,
        &["3 more from anthropic", "A search finds these too."],
    );
    screen.key(&press(KeyCode::Enter));
    shows(&screen, &["haiku-4-5", "Show fewer"]);
    // The cursor stays on the row that was pressed, wherever that went.
    screen.key(&press(KeyCode::Enter));
    assert!(!page(&screen).contains("haiku-4-5"));
    shows(&screen, &["3 more from anthropic"]);
}

#[test]
fn a_search_finds_every_model_by_all_its_words() {
    let mut screen = screen();
    typed(&mut screen, "/anth 4-5");
    shows(
        &screen,
        &["1 of 7", "haiku-4-5", "1 match", "anthropic/haiku-4-5"],
    );
    assert!(!page(&screen).contains("Add a provider"));
    // Escape goes back to the list, on the model that was found, and then out.
    assert_eq!(screen.key(&press(KeyCode::Esc)), Outcome::Stay);
    shows(&screen, &["Show fewer", "sonnet-5-6"]);
    assert_eq!(
        screen.key(&press(KeyCode::Enter)),
        Outcome::Picked(ModelPick::new("anthropic/haiku-4-5"))
    );
    typed(&mut screen, "/nothing");
    shows(&screen, &["No model matches", "0 matches"]);
    assert_eq!(screen.key(&press(KeyCode::Enter)), Outcome::Stay);
    screen.key(&ctrl('u'));
    assert_eq!(screen.key(&press(KeyCode::Esc)), Outcome::Stay);
    assert_eq!(screen.key(&press(KeyCode::Esc)), Outcome::Close);
}

/// The list has the keyboard until a search is started, and a letter is text only in one.
#[test]
fn letters_move_in_the_list_until_a_search_starts() {
    let mut screen = screen();
    typed(&mut screen, "jjk");
    screen.key(&press(KeyCode::Backspace));
    screen.search("pasted");
    assert_eq!(screen.at, At::Model("anthropic/sonnet-5-6".to_owned()));
    assert!(screen.query.is_empty());
    typed(&mut screen, "/");
    screen.key(&press(KeyCode::Esc));
    assert_eq!(screen.at, At::Model("anthropic/sonnet-5-6".to_owned()));
    // One that the list hides also in full cannot be stayed on.
    typed(&mut screen, "/gemma3");
    screen.key(&press(KeyCode::Esc));
    assert_eq!(screen.at, At::Model("anthropic/opus-5-6".to_owned()));
    assert!(screen.open.is_empty());
}

#[test]
fn a_model_that_cannot_be_used_says_why_and_is_not_taken() {
    let mut screen = screen();
    typed(&mut screen, "/qwen");
    shows(
        &screen,
        &[
            "Window too small",
            "It holds 41K tokens, and this conversation has 142K.",
            "Compact the conversation first",
        ],
    );
    for key in [press(KeyCode::Enter), ctrl('s'), press(KeyCode::Right)] {
        assert_eq!(screen.key(&key), Outcome::Stay);
    }
    screen.key(&ctrl('u'));
    assert!(!page(&screen).contains("gemma3"), "{}", page(&screen));
    typed(&mut screen, "gemma3");
    shows(
        &screen,
        &["Can't call tools", "Servo does everything through one"],
    );
}

#[test]
fn a_provider_that_cannot_be_used_is_one_row_that_tries_again() {
    let state = |state| {
        vec![ProviderOffers::new(
            "p",
            state,
            vec![OfferedModel::new("m")],
        )]
    };
    let cases = [
        (
            OffersState::KeyRefused {
                key: "$K".to_owned(),
            },
            ["✗ K was refused", "restart Servo"],
        ),
        (
            OffersState::KeyMissing {
                key: "provider/p".to_owned(),
            },
            ["✗ No key is stored", "servo secret set provider/p"],
        ),
        (
            OffersState::NotRunning {
                address: "127.0.0.1:1234".to_owned(),
            },
            ["✗ Not running at 127.0.0.1:1234", "Start the server"],
        ),
        (
            OffersState::Unreachable {
                why: "It answered HTTP 500".to_owned(),
            },
            ["✗ It answered HTTP 500", "Press Enter to try again."],
        ),
    ];
    for (problem, wanted) in cases {
        let offers = ModelOffers::new("other/model", state(problem));
        let mut screen = Models::open(Arc::new(Keymap::default()), offers, 40);
        shows(&screen, &wanted);
        assert_eq!(screen.key(&press(KeyCode::Enter)), Outcome::Refresh);
        shows(&screen, &["Refreshing…"]);
        // It is asked once, however often the key is pressed.
        assert_eq!(screen.key(&press(KeyCode::Enter)), Outcome::Stay);
        screen.offered(Ok(ModelOffers::new(
            "other/model",
            state(OffersState::Listed),
        )));
        shows(&screen, &["Refreshed"]);
        assert_eq!(
            screen.key(&press(KeyCode::Enter)),
            Outcome::Picked(ModelPick::new("p/m"))
        );
    }
}

#[test]
fn a_refresh_that_fails_keeps_what_was_there() {
    let mut screen = screen();
    assert_eq!(screen.key(&ctrl('r')), Outcome::Refresh);
    screen.offered(Err(
        "The models could not be refreshed: it is gone".to_owned()
    ));
    shows(
        &screen,
        &["could not be refreshed: it is gone", "sonnet-5-6"],
    );
    screen.key(&press(KeyCode::Down));
    assert!(!page(&screen).contains("could not be refreshed"));
}

#[test]
fn a_provider_without_a_list_says_where_its_models_come_from() {
    let mut screen = Models::open(
        Arc::new(Keymap::default()),
        ModelOffers::new(
            "gateway/m",
            vec![ProviderOffers::new(
                "gateway",
                OffersState::FromConfig,
                vec![OfferedModel::new("m")],
            )],
        ),
        40,
    );
    shows(
        &screen,
        &[
            "Has no model list, so these are from your config",
            "Unknown",
        ],
    );
    // Nothing is known of it, and it can be used all the same. There is nothing to add.
    assert_eq!(
        screen.key(&press(KeyCode::Enter)),
        Outcome::Picked(ModelPick::new("gateway/m"))
    );
    assert!(!page(&screen).contains("Add a provider"));
}

#[test]
fn the_last_row_sets_up_another_provider() {
    let mut screen = screen();
    screen.key(&press(KeyCode::End));
    shows(&screen, &["Pick one, give its key"]);
    assert_eq!(screen.key(&press(KeyCode::Enter)), Outcome::Add);
    assert_eq!(screen.key(&ctrl('s')), Outcome::Stay);
    // The ends meet for the arrows and not for the wheel.
    screen.wheel(true);
    assert_eq!(screen.at, At::Add);
    down(&mut screen, 1);
    assert_eq!(screen.at, At::Model("anthropic/opus-5-6".to_owned()));
}

#[test]
fn the_cursor_stays_in_a_box_of_any_size() {
    for (width, height) in [
        (80, 24),
        (60, 12),
        (40, 9),
        (20, 5),
        (12, 4),
        (11, 4),
        (30, 3),
    ] {
        let mut screen = screen();
        screen.resize(height + CHROME as u16);
        for _ in 0..14 {
            let lines = drawn(&screen, width, height);
            for line in &lines {
                assert!(
                    list::cells(line) <= width as usize,
                    "{width}x{height}: {line}"
                );
            }
            if height >= 5
                && width >= 40
                && let At::Model(name) = &screen.at
            {
                let id = name.split_once('/').expect("a name").1;
                assert!(
                    lines.iter().any(|line| line.contains(id)),
                    "{width}x{height} {id}: {lines:#?}"
                );
            }
            down(&mut screen, 1);
        }
    }
}

#[test]
fn numbers_read_as_a_person_says_them() {
    for (count, said) in [
        (950, "950"),
        (40_960, "41K"),
        (142_000, "142K"),
        (999_600, "1M"),
        (1_048_576, "1M"),
        (1_250_000, "1.3M"),
    ] {
        assert_eq!(tokens(count), said);
    }
    for (micros, said) in [
        (4_000_000, "$4"),
        (1_250_000, "$1.25"),
        (75_000, "$0.08"),
        (3_000, "$0.003"),
    ] {
        assert_eq!(dollars(micros), said);
    }
    for (micros, said) in [
        (10, ", less than 1 cent"),
        (9_000, ", about 1 cent"),
        (1_230_000, ", about $1.23"),
    ] {
        assert_eq!(cost_of_reading(OfferedPrice::new(1, 1, micros)), said);
    }
    assert_eq!(cost_of_reading(OfferedPrice::default()), ", free");
}

#[test]
fn models_and_providers_are_shown_and_found_by_their_names() {
    let mut offers = offers();
    let anthropic = &mut offers.providers[0];
    anthropic.display_name = Some("Anthropic API".to_owned());
    anthropic.models[0].display_name = Some("Opus 5.6".to_owned());
    // Two of one name are told apart by their IDs.
    for model in &mut anthropic.models[1..3] {
        model.display_name = Some("Twin".to_owned());
    }
    let mut screen = Models::open(Arc::new(Keymap::default()), offers, 40);
    shows(
        &screen,
        &[
            "In use: Opus 5.6",
            "│ Anthropic API",
            "● Opus 5.6",
            "sonnet-5-6",
            "haiku-5-5",
            "│ Opus 5.6  anthropic/opus-5-6  ● In use",
        ],
    );
    for query in ["/api opus 5.6", "/anthropic/opus-5-6"] {
        typed(&mut screen, query);
        shows(&screen, &["1 match", "Opus 5.6"]);
        screen.key(&press(KeyCode::Esc));
    }
}

/// A reviewer is no model for the conversation, so nothing here says what it would mean
/// for one.
#[test]
fn a_model_for_a_role_is_only_chosen() {
    let offered = offers().with_role(Some("Reviewer".to_owned()));
    let mut screen = Models::open(Arc::new(Keymap::default()), offered, 40);
    let page = page(&screen);
    assert!(page.contains("╭ Reviewer ─"), "{page}");
    for absent in [
        "Effort",
        "Your default",
        "Window too small",
        "Use as default",
    ] {
        assert!(!page.contains(absent), "`{absent}` is in:\n{page}");
    }
    assert_eq!(screen.key(&ctrl('s')), Outcome::Stay, "it sets no default");
    screen.key(&press(KeyCode::Right));
    down(&mut screen, 1);
    let Outcome::Picked(pick) = screen.key(&press(KeyCode::Enter)) else {
        panic!("it is chosen");
    };
    assert_eq!(pick.model, "anthropic/sonnet-5-6");

    // What the providers say when they are asked again is for the same role.
    let kept = like(&screen.offers, offers());
    screen.offered(Ok(kept));
    shows(&screen, &["╭ Reviewer ─", "In use: anthropic/opus-5-6"]);
}

#[test]
fn a_click_selects_a_model_then_takes_it() {
    let mut screen = screen();
    let clicks = |screen: &mut Models, words: &str| {
        let (x, y) = crate::app::clicking::tests::place(&drawn(screen, 100, 34), words);
        screen.click(x, y)
    };
    assert_eq!(clicks(&mut screen, "haiku-5-5"), Clicked::Moved);
    shows(&screen, &["anthropic/haiku-5-5"]);
    assert_eq!(
        clicks(&mut screen, "haiku-5-5  "),
        Clicked::code(KeyCode::Enter)
    );
    assert_eq!(clicks(&mut screen, "ollama"), Clicked::Missed, "a heading");
    assert_eq!(
        clicks(&mut screen, "/ to search"),
        Clicked::code(KeyCode::Char('/'))
    );
}
