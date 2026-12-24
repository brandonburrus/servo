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

fn drawn(source: &str, width: usize) -> String {
    draw(source, width).expect("a diagram").join("\n")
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
        "pie\n  \"a\" : 1\n",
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
        first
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
