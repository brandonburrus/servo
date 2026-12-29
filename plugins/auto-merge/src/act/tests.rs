use super::*;

fn posted(replied: bool, resolved: bool, by: Option<&str>) -> Posted {
    Posted {
        number: 312,
        by: by.map(str::to_owned),
        replied,
        resolved,
    }
}

#[test]
fn what_was_posted_together_is_one_line() {
    let (sam, eve) = (
        posted(true, true, Some("sam")),
        posted(true, true, Some("eve")),
    );
    let (report, only) = (posted(true, false, None), posted(false, true, Some("sam")));
    for (all, line) in [
        (
            vec![&sam, &eve, &sam],
            "Replied to @eve, @sam and resolved 3 comments",
        ),
        (vec![&report], "Replied to a comment"),
        (vec![&only], "Resolved a comment"),
    ] {
        assert_eq!(says(&all), line);
    }
}
