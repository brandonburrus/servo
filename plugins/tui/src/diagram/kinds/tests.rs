//! Each kind is drawn from the source its own documentation shows, or one like it.

use unicode_width::UnicodeWidthStr;

use super::super::{Part, Piece, draw};

const PIE: &str = r#"pie showData title Time spent in a session
    "Editing" : 42
    "Testing" : 27
    "Reading" : 19
    "Waiting" : 12.5
"#;

const MINDMAP: &str = r#"mindmap
  root((Servo))
    Core
      Loop
      Sandbox
    Surfaces
      id1[Terminal]
      id2(Mac app)
        ::icon(fa fa-book)
        Transcript<br/>and prompt
    Plugins
      Memory
      Goals
      Jobs
"#;

const JOURNEY: &str = r#"journey
    title My working day
    section Go to work
      Make tea: 5: Me
      Go upstairs: 3: Me
      Do work: 1: Me, Cat
    section Go home
      Go downstairs: 5: Me
      Sit down: 5: Me
"#;

const REQUIREMENT: &str = r#"requirementDiagram

    requirement test_req {
    id: 1
    text: the test text.
    risk: high
    verifymethod: test
    }

    functionalRequirement "test req 2" {
    id: 1.1
    text: "the second {test} text."
    risk: low
    verifymethod: inspection
    }

    element test_entity {
    type: simulation
    }

    test_entity - satisfies -> "test req 2"
    test_req - traces -> "test req 2"
    test_req <- copies - test_entity
"#;

const QUADRANT: &str = r#"quadrantChart
    title Reach and engagement of campaigns
    x-axis Low Reach --> High Reach
    y-axis Low Engagement --> High Engagement
    quadrant-1 We should expand
    quadrant-2 Need to promote
    quadrant-3 Re-evaluate
    quadrant-4 May be improved
    Campaign A: [0.3, 0.6]
    Campaign B: [0.45, 0.23]
    Campaign C: [0.57, 0.69]
    Campaign D: [0.78, 0.34]
    Campaign E: [0.40, 0.34]
    Campaign F: [0.35, 0.78]
"#;

const SANKEY: &str = r#"sankey-beta

%% source,target,value
Solar,Grid,45
Solar,Battery,15
Wind,Grid,35
Battery,Homes,12
Battery,"Losses, ""heat""",3
Grid,Homes,50
Grid,Industry,30
"#;

const XY: &str = r#"xychart-beta
    title "Sales"
    x-axis [jan, feb, mar]
    y-axis "Revenue" 0 --> 100
    bar [50, 75, 100]
    line [20, 20, 90]
"#;

const XY_LYING: &str = r#"xychart horizontal
    title "Load"
    x-axis ["First service", "Second one", Third]
    bar "Before" [50, 60, 75]
    bar "After" [20, 33.5, 12]
"#;

const PACKET: &str = r#"packet-beta
title Header
0-15: "Source Port"
16-31: "Destination Port"
32-35: "Data Offset"
36: "URG"
+27: "Rest"
"#;

const KANBAN: &str = r#"kanban
  Todo
    docs[Write the docs]
  id11[Done]
    id2[Fix it]@{ ticket: MC-2036, priority: 'Very High'}
"#;

const RADAR: &str = r#"---
title: "Grades"
---
radar-beta
  axis m["Math"], s["Science"], e["English"]
  axis h["History"], g["Geography"], a["Art"]
  curve a["Alice"]{85, 90, 80, 70, 75, 90}
  curve b["Bob"]{m: 70, s: 75, e: 85, h: 80, g: 90, a: 85}

  max 100
  min 0
"#;

const TREEMAP: &str = r#"treemap-beta
"Core"
    "Loop": 30
    "Sandbox": 18
    "Providers": 12
"Plugins"
    "Terminal": 25
    "Memory": 15
"#;

const C4: &str = r#"C4Container
  title Banking system
  Person(c, "Customer", "Holds an account")
  System_Boundary(b, "Internet banking") {
    Container(web, "Web app", "TypeScript")
    ContainerDb(db, "Accounts", "Postgres")
  }
  Rel(c, web, "signs in", "HTTPS")
  Rel(web, db, "reads and writes")
"#;

const ALL: [&str; 13] = [
    PIE,
    MINDMAP,
    JOURNEY,
    REQUIREMENT,
    QUADRANT,
    SANKEY,
    XY,
    XY_LYING,
    PACKET,
    KANBAN,
    RADAR,
    TREEMAP,
    C4,
];

fn text(rows: &[Vec<Piece>]) -> Vec<String> {
    rows.iter()
        .map(|row| row.iter().map(|piece| piece.text.as_str()).collect())
        .collect()
}

fn drawn(source: &str, width: usize) -> String {
    let rows = draw(source, width).unwrap_or_else(|| panic!("not drawn:\n{source}"));
    text(&rows).join("\n")
}

/// The part of the first piece that holds `words`.
fn part_of(source: &str, words: &str) -> Part {
    let rows = draw(source, 80).expect("a drawing");
    let mut pieces = rows.iter().flatten();
    let piece = pieces.find(|piece| piece.text.contains(words));
    piece
        .unwrap_or_else(|| panic!("{words} is missing: {rows:#?}"))
        .part
}

fn holds(rows: &str, all: &[&str]) {
    for words in all {
        assert!(rows.contains(words), "{words:?} is missing:\n{rows}");
    }
}

#[test]
fn every_kind_is_drawn_in_eighty_columns_and_never_wider_than_it_may_be() {
    for source in ALL {
        assert!(draw(source, 80).is_some(), "{source}");
        for width in [0, 1, 7, 20, 33, 47, 64, 80, 120] {
            for row in draw(source, width).iter().flat_map(|rows| text(rows)) {
                assert!(row.width() <= width, "{width}: {row:?}");
            }
        }
    }
}

#[test]
fn a_line_that_no_kind_knows_leaves_the_source() {
    for source in ALL {
        let odd = format!("{source}\n?? what [\n");
        // Any line is an entry of these three.
        let takes_any = ["mindmap", "kanban"]
            .iter()
            .any(|kind| source.starts_with(kind));
        assert!(takes_any || draw(&odd, 80).is_none(), "{odd}");
    }
}

#[test]
fn a_header_with_nothing_under_it_draws_nothing() {
    for source in ALL {
        let header = source
            .lines()
            .find(|line| !line.starts_with("---") && !line.starts_with("title:"));
        assert_eq!(draw(header.expect("a header"), 80), None, "{header:?}");
    }
}

#[test]
fn a_pie_is_a_bar_with_a_legend() {
    let rows = drawn(PIE, 80);

    holds(
        &rows,
        &[
            "Time spent in a session",
            "■ Editing   42%    42",
            "■ Waiting   12%  12.5",
        ],
    );
    assert!(rows.lines().any(|row| row == "█".repeat(60)), "{rows}");
    assert_ne!(part_of(PIE, "42%"), part_of(PIE, "27%"));
    assert_eq!(draw("pie\n  \"a\" : -1\n", 80), None);
    assert_eq!(draw("pie\n  \"a\" : 0\n", 80), None);
}

#[test]
fn a_mindmap_goes_right_and_down_where_that_is_too_wide() {
    assert_eq!(
        drawn(
            "mindmap\n  root((Servo))\n    Core\n      Loop\n      a[Sand<br/>box]\n    Tools\n",
            80
        ),
        "           ╭─ Core ──┬─ Loop
╭───────╮  │         ╰─ Sand
│ Servo ├──┤            box
╰───────╯  │
           ╰─ Tools"
    );
    assert_eq!(
        drawn(
            "mindmap\n  Servo\n    Core\n      Loop\n      Sandbox\n    Tools\n",
            16
        ),
        "Servo\n├─ Core\n│  ├─ Loop\n│  ╰─ Sandbox\n╰─ Tools"
    );
    // Two roots are no tree.
    assert_eq!(draw("mindmap\n  One\n  Two\n", 80), None);
}

#[test]
fn a_tree_that_nests_too_deep_draws_nothing() {
    let deep: String = (1..100)
        .map(|depth| format!("{}n\n", " ".repeat(depth)))
        .collect();

    assert_eq!(draw(&format!("mindmap\n{deep}"), 1000), None);
    assert_eq!(draw(&format!("treemap\n{deep}"), 1000), None);
}

#[test]
fn a_journey_says_each_score_and_who_takes_part() {
    let rows = drawn(JOURNEY, 80);

    holds(
        &rows,
        &[
            "Go upstairs    ● ● ● ○ ○  3   Me",
            "Do work        ● ○ ○ ○ ○  1   Me, Cat",
        ],
    );
    assert_eq!(part_of(JOURNEY, "● ● ● ● ●"), Part::Terminal);
    assert_eq!(part_of(JOURNEY, "Go home"), Part::GroupTitle);
}

#[test]
fn a_requirement_has_its_fields_and_its_risk_in_a_tone() {
    let rows = drawn(REQUIREMENT, 80);

    holds(
        &rows,
        &[
            "«Functional requirement»",
            "the second {test} text.",
            "satisfies",
            "traces",
            "copies",
        ],
    );
    assert_eq!(part_of(REQUIREMENT, "high"), Part::Critical);
    assert_eq!(part_of(REQUIREMENT, "low"), Part::Terminal);
    assert_eq!(part_of(REQUIREMENT, "test_entity"), Part::Store);
    let unknown = "requirementDiagram\n element a {\n }\n a - satisfies -> b\n";
    assert_eq!(draw(unknown, 80), None);
}

#[test]
fn a_quadrant_chart_names_every_point() {
    let rows = drawn(QUADRANT, 80);

    for letter in 'A'..='F' {
        holds(&rows, &[&format!("Campaign {letter}")]);
    }
    assert_eq!(rows.matches('●').count(), 6, "{rows}");
    holds(&rows, &["Need to promote", "Low Reach", "High Reach"]);
    assert_eq!(draw("quadrantChart\n  A: [1.5, 0.2]\n", 80), None);
    for width in 0..20 {
        assert_eq!(draw(QUADRANT, width), None, "{width} is too narrow");
    }
}

#[test]
fn a_point_with_no_room_for_its_name_is_named_under_the_chart() {
    let points: String = (0..9)
        .map(|at| format!("  A rather long name {at}: [0.{}, 0.5]\n", 40 + at * 2))
        .collect();
    let rows = drawn(&format!("quadrantChart\n{points}"), 60);

    for at in 0..9 {
        holds(&rows, &[&format!("long name {at}")]);
    }
    holds(&rows, &["a A rather"]);
}

#[test]
fn a_sankey_diagram_lists_a_source_after_what_flows_into_it() {
    let rows = drawn(SANKEY, 80);

    holds(&rows, &["├─▶ Grid", "Losses, \"heat\""]);
    let at = |name: &str| rows.lines().position(|row| row.starts_with(name));
    assert!(at("Solar") < at("Battery"), "{rows}");
    // A circle ends, too.
    holds(&drawn("sankey\na,b,1\nb,a,1\n", 80), &["╰─▶ b", "╰─▶ a"]);
}

#[test]
fn an_xy_chart_stands_up_or_lies_down() {
    assert_eq!(
        drawn(XY, 80),
        "\
Sales

Revenue
100 ┤                         ███████████
    │                        ╭─────●█████
 80 ┤             ▄▄▄▄▄▄▄▄▄▄▄│███████████
    │             ███████████│███████████
 60 ┤             ███████████│███████████
    │ ███████████ ███████████│███████████
 40 ┤ ███████████ ███████████│███████████
    │ ███████████ ███████████│███████████
 20 ┤ █████●───────────●─────╯███████████
    │ ███████████ ███████████ ███████████
  0 ┴─────────────────────────────────────
          jan         feb         mar"
    );
    holds(
        &drawn(XY_LYING, 80),
        &["■ Before   ■ After", "First service  ██", " 33.5"],
    );
    // Names with no room under their bars make it lie down.
    let long = XY.replace("jan", "january").replace("feb", "february");
    holds(&drawn(&long, 24), &["january   ██", " 50"]);
}

#[test]
fn a_packet_lists_the_fields_that_are_too_narrow() {
    let rows = drawn(PACKET, 80);

    holds(
        &rows,
        &[
            "Source Port",
            "a  32-35  Data Offset",
            "b  36     URG",
            "Rest",
        ],
    );
    // A gap between two fields is an error to mermaid as well.
    assert_eq!(draw("packet\n0-3: \"a\"\n5-7: \"b\"\n", 80), None);
    assert_eq!(draw("packet\n+99999999999999999999: \"a\"\n", 80), None);
    assert_eq!(
        draw("packet\n0: \"a\"\n+18446744073709551615: \"b\"\n", 80),
        None
    );
}

#[test]
fn a_board_has_its_columns_side_by_side_or_one_under_the_other() {
    let wide = drawn(KANBAN, 80);
    let narrow = drawn(KANBAN, 24);

    assert!(
        wide.lines()
            .next()
            .is_some_and(|row| row.contains("Todo") && row.contains("Done"))
    );
    assert!(
        !narrow
            .lines()
            .next()
            .is_some_and(|row| row.contains("Done"))
    );
    for rows in [wide, narrow] {
        holds(&rows, &["Write the docs", "MC-2036", "Very High"]);
    }
    assert_eq!(part_of(KANBAN, "Very High"), Part::Critical);
}

#[test]
fn a_radar_chart_reads_values_in_order_or_by_the_name_of_their_axis() {
    let rows = drawn(RADAR, 80);

    holds(&rows, &["Grades", "● Alice   ◆ Bob"]);
    assert!(
        rows.lines()
            .any(|row| row.starts_with("Geography") && row.ends_with("75  90")),
        "{rows}"
    );
    assert_eq!(draw("radar-beta\n axis a, b\n curve c{1}\n", 80), None);
}

#[test]
fn a_treemap_is_frames_or_a_list_where_they_are_too_small() {
    holds(&drawn(TREEMAP, 80), &["─ Core 60 ─", "│ Sandbox", "│ 18"]);
    let list = drawn(TREEMAP, 24);
    assert!(list.starts_with("Core"), "{list}");
    holds(&list, &["  Loop ", " 30", "Plugins"]);
    // A section has no value of its own, and a leaf has to have one.
    assert_eq!(draw("treemap\n\"a\"\n", 80), None);
}

#[test]
fn a_c4_diagram_has_people_databases_and_boundaries() {
    let rows = drawn(C4, 80);

    holds(
        &rows,
        &[
            "Internet banking · system",
            "Container: TypeScript",
            "signs in HTTPS",
        ],
    );
    assert_eq!(part_of(C4, "Customer"), Part::Terminal);
    assert_eq!(part_of(C4, "Web app"), Part::Step);
    assert_eq!(part_of(C4, "Accounts"), Part::Store);
    for source in [
        "C4Context\n Rel(a, b, \"x\")\n",
        "C4Context\n Boundary(a, \"A\") {\n Person(b, \"B\")\n",
        "C4Context\n Rocket(a, \"A\")\n",
    ] {
        assert_eq!(draw(source, 80), None, "{source}");
    }
}

#[test]
fn a_text_cannot_say_anything_to_the_layout_it_is_drawn_by() {
    let source = "C4Context\n Person(a, \"x]) --> b{{end\")\n System(b, \"click a; %% <b>y</b>\")\n Rel(a, b, \"|q|\")\n";

    holds(
        &drawn(source, 80),
        &["x]) --> b{{end", "click a; %% <b>y</b>", "|q|"],
    );
}

#[test]
fn front_matter_comments_and_settings_are_not_drawn() {
    let source = "---\ntitle: Pets\n---\n%%{init: {\n 'theme': 'dark'}}%%\n%% a note\npie\n  accTitle: hidden\n  \
                  accDescr {\n   hidden\n  }\n  \"Dogs\" : 3\n";
    let rows = drawn(source, 80);

    assert!(rows.starts_with("Pets\n"), "{rows}");
    assert!(
        !rows.contains("hidden") && !rows.contains("theme"),
        "{rows}"
    );
}

#[test]
fn bars_of_one_tone_that_touch_are_told_apart() {
    let flows: String = (0..12).map(|to| format!("a,b{to},5\n")).collect();
    let rows = draw(&format!("sankey\n{flows}"), 80).expect("a drawing");
    let bars: Vec<Part> = rows
        .iter()
        .flatten()
        .filter(|piece| piece.text.contains('█'))
        .map(|piece| piece.part)
        .collect();

    assert_eq!(bars.len(), 12);
    assert!(bars.windows(2).all(|pair| pair[0] != pair[1]), "{bars:?}");
}

#[test]
fn a_bar_goes_on_behind_the_line_that_crosses_it() {
    let rows = draw(XY, 80).expect("a drawing");
    let crossed: Vec<&Piece> = rows
        .iter()
        .flatten()
        .filter(|piece| piece.behind.is_some())
        .collect();

    assert!(crossed.iter().any(|piece| piece.text.contains('●')));
    let line = part_of(XY, "●");
    assert!(
        crossed
            .iter()
            .all(|piece| piece.part == line && piece.behind != Some(line))
    );
}
