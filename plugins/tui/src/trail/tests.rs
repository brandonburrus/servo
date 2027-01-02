//! What the path says at each width.

use servo_agent_plugin_sdk::palette::Palette;

use super::*;

fn said(parts: Vec<Part>, room: usize) -> (String, Trail) {
    let trail = trail(parts, room, &Palette::default());
    let text = trail.spans.iter().map(|span| span.content.as_ref());
    (text.collect(), trail)
}

#[test]
fn what_is_long_gives_way_first() {
    let parts = || {
        vec![
            Part::new("Inspect"),
            Part::long("Fix the flaky build"),
            Part::new("Records"),
        ]
    };
    let (text, trail) = said(parts(), 60);
    assert_eq!(text, "Inspect › Fix the flaky build › Records");
    assert!(trail.says(1) && trail.says_last());

    let (text, trail) = said(parts(), 35);
    assert_eq!(text, "Inspect › Fix the flaky … › Records");
    assert!(!trail.says(1) && trail.says_last());

    let (text, trail) = said(parts(), 24);
    assert_eq!(text, "Inspect › Fix the fla…");
    assert!(!trail.says(1) && !trail.says_last(), "{text}");
}

#[test]
fn the_edge_drops_what_is_behind_and_then_the_facts() {
    let palette = Palette::default();
    let edge = |width: usize| {
        let (_, trail) = said(vec![Part::new("Memory")], width.saturating_sub(EDGES));
        let line = top(
            width,
            &trail,
            vec![" · 2 new".into()],
            vec![" shop ".into()],
            &palette,
        );
        let text: String = line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert_eq!(cells(&text), width);
        text
    };
    assert_eq!(
        edge(30),
        "╭ Memory · 2 new ──────  shop ╮".replace("  shop", " shop")
    );
    assert_eq!(edge(20), "╭ Memory · 2 new ──╮");
    assert_eq!(edge(14), "╭ Memory ────╮");
}
