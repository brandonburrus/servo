use super::*;

#[test]
fn a_cluster_takes_the_cells_the_renderer_gives_it() {
    for (text, cells) in [
        ("\u{26a0}", 1),
        ("\u{26a0}\u{fe0f}", 2),
        ("\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}", 2),
        ("\u{1f44d}\u{1f3fd}", 2),
        ("\u{1f1e8}\u{1f1ed}", 2),
        ("e\u{301}", 1),
        ("a\tb", 6),
    ] {
        assert_eq!(width(text), cells, "{text:?}");
        assert_eq!(steps(text).map(|(_, wide)| wide).sum::<usize>(), cells);
    }
}

#[test]
fn what_is_drawn_holds_nothing_a_terminal_acts_on() {
    assert_eq!(drawn("a\u{1b}[2Jb\u{202e}c\u{7}\td"), "abc    d");
}
