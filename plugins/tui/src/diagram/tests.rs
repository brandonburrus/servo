use servo_agent_sdk::palette::Code;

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
fn a_diagram_that_would_lose_a_label_is_not_drawn() {
    assert_eq!(draw(ARCHITECTURE, 80), None);
}

#[test]
fn the_same_diagram_is_drawn_once_it_has_the_room() {
    let rows = drawn(ARCHITECTURE, 120);

    for label in ["spawn via executor", "hosted commands", "HTTPS SSE"] {
        assert!(rows.contains(label), "{label} is missing:\n{rows}");
    }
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
