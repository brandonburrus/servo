use servo_agent_plugin_sdk::palette::Code;

use super::*;

/// The diagram of `spec/ARCHITECTURE.md` when the guard was written, which
/// loses two edge labels at 80 columns.
const ARCHITECTURE: &str = r"flowchart LR
  U[Owner] -->|keys| TUI[servo TUI<br/>plugin]
  U -->|servo run| RUN[headless runner]
  H[Harbor / scripts] -->|servo run --json| RUN
  DESK[Desktop app, planned] -->|session connection| SERVE[session host, planned]
  TUI --> CORE
  RUN --> CORE
  SERVE --> CORE
  subgraph proc[one servo process per session]
    CORE[servo-agent-core<br/>loop + session + registry]
  end
  CORE -->|HTTPS SSE| LLM[(OpenAI-compatible<br/>Chat Completions)]
  CORE -->|spawn via executor| BASH[bash processes]
  BASH -->|hosted commands<br/>Unix socket| CORE
  CORE -->|OTLP/gRPC or HTTP, opt-in| OTEL[(trace backend)]
  CORE --> FS[(~/.servo/sessions)]
";

fn text(rows: &[Vec<Piece>]) -> Vec<String> {
    rows.iter()
        .map(|row| row.iter().map(|piece| piece.text.as_str()).collect())
        .collect()
}

fn drawn(source: &str, width: usize) -> String {
    text(&draw(source, width).expect("a diagram")).join("\n")
}

/// The part of the piece that holds `words`.
fn part_of(source: &str, words: &str) -> Part {
    let rows = draw(source, 80).expect("a diagram");
    rows.iter()
        .flatten()
        .find(|piece| piece.text.contains(words))
        .unwrap_or_else(|| panic!("{words} is missing: {rows:#?}"))
        .part
}

#[test]
fn a_flowchart_is_drawn_with_its_labels() {
    let rows = drawn("flowchart LR\n  A[Owner] -->|keys| B[Surface]\n", 80);

    for label in ["Owner", "keys", "Surface"] {
        assert!(rows.contains(label), "{label} is missing:\n{rows}");
    }
    assert!(!rows.contains("flowchart"));
}

#[test]
fn a_sequence_diagram_is_drawn_though_it_cannot_be_measured() {
    let rows = drawn("sequenceDiagram\n  Owner->>Surface: keys\n", 80);

    assert!(rows.contains("Owner") && rows.contains("keys"), "{rows}");
}

#[test]
fn labels_that_find_no_room_are_listed_under_the_drawing() {
    let rows = drawn(ARCHITECTURE, 80);

    for text in [
        "(1) ",
        "\n(6) hosted commands Unix socket",
        "OTLP/gRPC or HTTP, opt-in",
        "spawn via executor",
    ] {
        assert!(rows.contains(text), "{text} is missing:\n{rows}");
    }
}

#[test]
fn the_same_diagram_has_its_labels_on_the_lines_once_it_has_the_room() {
    let rows = drawn(ARCHITECTURE, 120);

    for label in ["spawn via executor", "hosted commands", "HTTPS SSE"] {
        assert!(rows.contains(label), "{label} is missing:\n{rows}");
    }
    assert!(!rows.contains("(1)"), "{rows}");
}

#[test]
fn a_diagram_whose_label_is_cut_is_not_drawn() {
    let gantt = "gantt\n  dateFormat YYYY-MM-DD\n  section Core\n  \
                 Write the sandbox executor and its policy tests :2026-01-01, 30d\n";

    assert_eq!(draw(gantt, 30), None);
}

#[test]
fn a_source_that_does_not_parse_or_is_of_no_drawn_kind_is_not_drawn() {
    for source in [
        "flowchart TD\n  A[unclosed --> B\n",
        "zenuml\n  a->b: hi\n",
        "not a diagram",
        "",
    ] {
        assert_eq!(draw(source, 80), None, "{source:?}");
    }
}

#[test]
fn a_width_with_no_room_draws_nothing() {
    for width in [0, 1, 3] {
        assert_eq!(draw("flowchart LR\n  A --> B\n", width), None, "{width}");
    }
}

#[test]
fn a_drawing_asked_for_again_is_the_same_one_and_fits_its_width() {
    let source = "flowchart TD\n  A[First] --> B[Second]\n";

    let first = draw(source, 40).expect("a diagram");

    assert_eq!(draw(source, 40), Some(first.clone()));
    assert!(
        text(&first)
            .iter()
            .all(|row| unicode_width::UnicodeWidthStr::width(row.as_str()) <= 40),
        "{first:?}"
    );
}

#[test]
fn a_class_diagrams_end_texts_are_drawn_or_the_source_is() {
    let kept = "classDiagram\n  Customer \"1\" --> \"*\" Order : places\n";
    let rows = drawn(kept, 80);
    for text in ["1", "*", "places"] {
        assert!(rows.contains(text), "{text} is missing:\n{rows}");
    }

    // Side by side there is no room for them, which nothing else reports.
    let dropped = "classDiagram\n  direction LR\n  \
                   Customer \"exactly one\" --> \"zero or more\" Order\n";
    assert_eq!(draw(dropped, 80), None);
    let plain = "classDiagram\n  direction LR\n  Customer --> Order\n";
    assert!(draw(plain, 80).is_some());
}

#[test]
fn a_decision_is_one_closed_line_with_round_corners() {
    assert_eq!(
        drawn("flowchart TD\n  A{Cache hit?}\n", 80),
        "╭────────────╮\n│ Cache hit? │\n╰────────────╯"
    );
}

#[test]
fn a_line_that_leaves_the_side_of_a_decision_joins_it() {
    let rows = drawn("flowchart LR\n  A[Push] --> B{Pass?} --> C[Ship]\n", 80);

    assert!(rows.contains("▶│ Pass? ├─"), "{rows}");
}

#[test]
fn no_shape_or_line_has_a_slant_or_a_square_turn() {
    let source = "flowchart TD\n  A{{Hex}} --> B[/Input/]\n  A --> C[\\Output\\]\n  \
                  B --> D[/Trap\\]\n  C --> E[\\Inverted/]\n  D --> F>Flag]\n  \
                  E --> G{Two<br/>lines}\n  A --> G\n";
    let rows = drawn(source, 100);

    for glyph in ['╱', '╲', '┌', '┐', '└', '┘'] {
        assert!(!rows.contains(glyph), "{glyph} is drawn:\n{rows}");
    }
    for name in [
        "│ Hex │",
        "│ Input │",
        "│ Output │",
        "│ Trap │",
        "│ Inverted │",
        "│ Flag │",
        "│  Two  │",
        "│ lines │",
    ] {
        assert!(rows.contains(name), "{name} is missing:\n{rows}");
    }
}

#[test]
fn a_box_keeps_its_square_corners() {
    let rows = drawn("flowchart LR\n  A[Owner] --> B(Round)\n", 80);

    assert!(
        rows.starts_with("┌───────┐") && rows.contains("╭───────╮"),
        "{rows}"
    );
}

#[test]
fn a_name_has_the_tone_of_its_kind_of_node() {
    let source = "flowchart TD\n  A([Begin]) --> B{Known?}\n  B -->|perhaps| C[(Rows)]\n  \
                  B --> D[Work]\n  B --> E[[Routine]]\n  D --> F((Halt))\n";

    for (words, part) in [
        ("Begin", Part::Terminal),
        ("Known?", Part::Decision),
        ("perhaps", Part::Text),
        ("Rows", Part::Store),
        ("Work", Part::Step),
        ("Routine", Part::Other),
        ("Halt", Part::Terminal),
        ("▼", Part::Line),
    ] {
        assert_eq!(part_of(source, words), part, "{words}");
    }
}

#[test]
fn the_members_of_a_class_have_the_tones_of_code() {
    let source = "classDiagram\n  class Animal {\n    <<interface>>\n    +String name\n    +speak() void\n  }\n";

    assert_eq!(part_of(source, "Animal"), Part::Step);
    assert_eq!(part_of(source, "interface"), Part::Line);
    assert_eq!(part_of(source, "String"), Part::Syntax(Code::Type));
    assert_eq!(part_of(source, "name"), Part::Syntax(Code::Variable));
    assert_eq!(part_of(source, "speak"), Part::Syntax(Code::Function));
}

#[test]
fn the_attributes_of_an_entity_have_the_tones_of_code() {
    let source = "erDiagram\n  USER {\n    int id PK\n  }\n";

    assert_eq!(part_of(source, "USER"), Part::Step);
    assert_eq!(part_of(source, "int"), Part::Syntax(Code::Type));
    assert_eq!(part_of(source, "PK"), Part::Syntax(Code::Constant));
}

#[test]
fn what_a_state_says_of_itself_is_text() {
    let source = "stateDiagram-v2\n  state \"Waiting\" as W\n  W : entry / start timer\n";

    assert_eq!(part_of(source, "Waiting"), Part::Step);
    assert_eq!(part_of(source, "start timer"), Part::Text);
}

#[test]
fn the_border_of_every_node_is_as_quiet_as_the_lines() {
    let source = "flowchart TD\n  A([Begin]) --> B{Known?}\n  B --> C[(Rows)]\n  \
                  B --> D[Work]\n  B --> E[[Routine]]\n";
    let rows = draw(source, 80).expect("a diagram");

    let is_line = |c: char| ('\u{2500}'..='\u{257f}').contains(&c);
    for piece in rows
        .iter()
        .flatten()
        .filter(|piece| piece.text.contains(is_line))
    {
        assert_eq!(piece.part, Part::Line, "{}", piece.text);
    }
}

#[test]
fn a_bar_says_how_its_task_stands() {
    let source = "gantt\n  dateFormat YYYY-MM-DD\n  section Ship\n  One :done, a, 2026-01-01, 9d\n  \
                  Two :active, b, after a, 9d\n  Three :crit, after b, 9d\n";
    let rows = draw(source, 80).expect("a diagram");

    let bars: Vec<Part> = rows
        .iter()
        .flatten()
        .filter(|piece| piece.text.contains('█'))
        .map(|piece| piece.part)
        .collect();
    assert_eq!(bars, [Part::Done, Part::Active, Part::Critical]);
    assert_eq!(part_of(source, "Ship"), Part::GroupTitle);
}

#[test]
fn the_emphasis_of_a_label_and_its_wide_characters_are_kept() {
    let source = "flowchart LR\n  A[\"<b>strong</b> 日本\"] --> B{日本?}\n";
    let rows = draw(source, 80).expect("a diagram");

    let strong = rows
        .iter()
        .flatten()
        .find(|piece| piece.text.contains("strong"))
        .expect("the bold word");
    assert!(strong.emphasis.contains(ratatui::style::Modifier::BOLD));
    let widths: Vec<usize> = text(&rows).iter().map(|row| row.width()).collect();
    assert!(widths.iter().all(|width| *width == widths[0]), "{rows:#?}");
    assert!(text(&rows)[1].contains("│ 日本? │"), "{rows:#?}");
}

#[test]
fn every_kind_of_round_node_is_closed_too() {
    assert_eq!(
        drawn("flowchart TD\n  A(((Halt)))\n", 80),
        "╭────────╮\n│  Halt  │\n╰────────╯"
    );
    assert_eq!(
        drawn("flowchart TD\n  A([Begin])\n", 80),
        "╭───────╮\n│ Begin │\n╰───────╯"
    );
}

#[test]
fn the_dots_of_a_state_diagram_say_where_it_starts_and_ends() {
    let source = "stateDiagram-v2\n  [*] --> Draft\n  Draft --> [*]\n";

    assert_eq!(part_of(source, "●"), Part::Terminal);
    assert_eq!(part_of(source, "◉"), Part::Terminal);
}

#[test]
fn a_known_word_has_a_tone_beside_the_lines_and_not_inside_of_a_node() {
    let source =
        "sequenceDiagram\n  App->>API: DELETE /users\n  alt invalid\n    API-->>App: 401\n  end\n";
    assert_eq!(part_of(source, "DELETE"), Part::Bad);
    assert_eq!(part_of(source, "/users"), Part::Text);
    assert_eq!(part_of(source, "invalid"), Part::Bad);
    assert_eq!(part_of(source, "401"), Part::Caution);

    let chart =
        "flowchart TD\n  A{Is it valid?} -->|Yes| B[Return an error]\n  A -->|No| C[Stop]\n";
    assert_eq!(part_of(chart, "Yes"), Part::Good);
    assert_eq!(part_of(chart, "No"), Part::Bad);
    assert_eq!(part_of(chart, "valid"), Part::Decision);
    assert_eq!(part_of(chart, "error"), Part::Step);

    let class = "classDiagram\n  class Form {\n    +bool valid\n  }\n";
    assert_eq!(part_of(class, "valid"), Part::Syntax(Code::Variable));
}

/// Two diagrams of a model that were shown as their source.
const RUN: &str = include_str!("fixtures/run.mmd");
const STATES: &str = include_str!("fixtures/states.mmd");

#[test]
fn a_crowded_state_diagram_has_numbers_on_its_lines_and_the_texts_below() {
    for width in [70, 80, 112] {
        let rows = drawn(STATES, width);
        assert!(rows.lines().all(|row| row.width() <= width), "{rows}");
        let (drawing, list) = rows.split_once("\n\n").expect("a list");

        for (number, text) in [
            (1, "setup succeeded"),
            (2, "setup failed"),
            (4, "needs a repair or an answer"),
            (5, "change, redo, or owner answers"),
            (6, "last step ends"),
            (7, "a limit or a restart cuts it off"),
            (8, "workflow resume"),
            (9, "workflow stop or job kill"),
            (10, "a step fails, or at most reached"),
        ] {
            assert!(drawing.contains(&format!("({number})")), "{rows}");
            assert!(list.contains(&format!("({number}) {text}")), "{rows}");
        }
        // A line with no room for its number is named by the nodes that it joins.
        assert!(!drawing.contains("(3)"), "{rows}");
        assert!(
            list.contains("(3) running → running: step finishes, next step starts"),
            "{rows}"
        );
    }
}

#[test]
fn a_line_with_no_room_for_its_number_is_named_by_what_the_nodes_are_called() {
    let source = STATES.replace(
        "    [*] --> preparing",
        "    state \"Under way\" as running\n    [*] --> preparing",
    );

    let rows = drawn(&source, 112);

    assert!(
        rows.contains("(3) Under way → Under way: step finishes"),
        "{rows}"
    );
}

#[test]
fn a_participant_may_have_a_word_of_the_language_as_its_name() {
    let rows = drawn(RUN, 112);

    for text in [
        "Optimize agent",
        "(1) until score is at least 8, at most 5 rounds",
    ] {
        assert!(rows.contains(text), "{text} is missing:\n{rows}");
    }
    assert!(!rows.contains(CUT), "{rows}");

    let source = "sequenceDiagram\n  participant End as Endpoint\n  Link->>+End: GET\n  \
                  Note over Link,End: both\n  End-->>-Link: 200\n  Alt->>Loop: hi\n  \
                  par Break to Link\n    Break->>Link: one\n  and Critical\n    \
                  Critical->>Link: two\n  end\n  activate Opt\n  deactivate Opt\n";
    let rows = drawn(source, 120);
    for name in [
        "│ Link │",
        "│ Endpoint │",
        "│ Alt │",
        "│ Loop │",
        "│ Break │",
        "│ Critical │",
        "[Break to Link]",
        "both",
    ] {
        assert!(rows.contains(name), "{name} is missing:\n{rows}");
    }
}

#[test]
fn a_message_goes_on_after_a_mark_that_would_end_it() {
    let source = "sequenceDiagram\n  A->>B: fix #12; then #quot;ship#quot;\n  \
                  loop for #3\n    B->>A: one; A->>B: two;\n  end\n  Note over A: see #4\n  \
                  %% A->>B: none; of this\n";
    let rows = drawn(source, 80);

    for text in ["fix #12; then \"ship\"", "[for #3]", "one", "two", "see #4"] {
        assert!(rows.contains(text), "{text} is missing:\n{rows}");
    }
    assert!(!rows.contains("one;") && !rows.contains("none"), "{rows}");
}

#[test]
fn a_title_that_its_frame_shows_whole_stays_there() {
    let source = "sequenceDiagram\n  A->>B: x\n  alt short\n    A->>B: y\n  \
                  else a title that is far too long for a frame this narrow\n    B->>A: z\n  end\n";
    let rows = drawn(source, 40);

    assert!(rows.contains("[short]"), "{rows}");
    assert!(
        rows.contains("(1) a title that is far too long for a\n"),
        "{rows}"
    );
}

#[test]
fn every_kind_with_texts_beside_its_lines_lists_what_does_not_fit() {
    let flow = "flowchart TD\n  A[Call the model] -->|rate limited, retry with backoff| A\n  \
                A -- \"tool | call\" --> B{Run -- it}\n  B -. output, cut at the limit .-> A\n  \
                A ==>|Yes| C[Reply]\n  A -->|failed three times| D[Error]\n  D -->|again| A\n  \
                linkStyle 0 stroke:red\n";
    let class = "classDiagram\n  Session \"1\" --> \"*\" Turn : runs in order\n  \
                 Turn --> Tool : calls while running\n  Tool --> Executor : hands commands to\n  \
                 Session --> Session : forks into a new\n  Executor --> Session : reports to\n  \
                 Session --> Executor : owns and closes\n  class Turn:::plain\n";
    let entity = "erDiagram\n  USER ||--o{ ORDER : \"places one or more\"\n  \
                  USER ||--o{ REVIEW : \"writes about a product\"\n  \
                  USER ||--o| USER : \"was referred by\"\n  \
                  ORDER ||--|{ ITEM : \"is made up of\"\n  PRODUCT ||--o{ ITEM : \"ordered as\"\n  \
                  PRODUCT ||--o{ REVIEW : \"is described by\"\n";
    let block = "block-beta\n  columns 3\n  a[\"Front\"] space b[\"API\"]\n  \
                 a -- \"sends a request\" --> b\n  b -- \"answers it\" --> a\n";
    for (source, width, texts) in [
        (
            flow,
            60,
            &[
                "rate limited, retry with backoff",
                "tool | call",
                "output, cut at the limit",
                "Yes",
            ][..],
        ),
        (
            class,
            80,
            &["runs in order", "forks into a new", "owns and closes"],
        ),
        (entity, 56, &["writes about a product", "was referred by"]),
        (block, 80, &["sends a request", "answers it"]),
    ] {
        let rows = drawn(source, width);
        assert!(rows.contains("\n\n(1) "), "no list:\n{rows}");
        for text in texts {
            assert!(rows.contains(text), "{text} is missing:\n{rows}");
        }
    }
}
