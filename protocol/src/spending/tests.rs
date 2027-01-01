use super::*;

const CENT: u64 = 10_000_000_000;

#[test]
fn a_note_says_how_much_is_an_estimate() {
    let note = |requests, cost| Estimated::new(requests, cost).note();
    assert_eq!(note(0, Some(0)), None);
    assert_eq!(
        note(1, Some(4 * CENT)).as_deref(),
        Some("1 request was cut off. Its $0.0400 is an estimate.")
    );
    assert_eq!(
        note(1_214, Some(38 * CENT)).as_deref(),
        Some("1,214 requests were cut off. Their $0.3800 is an estimate.")
    );
    assert_eq!(note(2, None).as_deref(), Some("2 requests were cut off."));
}

#[test]
fn a_part_without_a_price_leaves_the_whole_without_one() {
    let mut sum = Estimated::default();
    sum.add(&Estimated::new(1, Some(CENT)));
    sum.add(&Estimated::new(2, Some(CENT)));
    assert_eq!(sum, Estimated::new(3, Some(2 * CENT)));
    sum.add(&Estimated::new(1, None));
    assert_eq!(sum, Estimated::new(4, None));
}
