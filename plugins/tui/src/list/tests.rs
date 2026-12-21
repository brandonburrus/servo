use super::{cells, fit, mid};

/// The room a row has is in cells, and a wide label spends two of them per
/// character: a cut counted in characters pushed the row's right edge off the
/// box by one cell for every wide character it kept.
#[test]
fn a_cut_row_fits_the_room_it_was_given() {
    let label = "日本語のラベルはとても長い";
    for room in 1..=cells(label) {
        let cut = fit(label, room);
        assert!(
            cells(&cut) <= room,
            "fit({room}) kept {} cells: {cut:?}",
            cells(&cut)
        );
    }
}

/// The same arithmetic in the middle: both ends are measured in cells, not in
/// characters, and the two never meet at a wide character's expense.
#[test]
fn a_middled_row_fits_the_room_it_was_given() {
    let id = "日本01M9R629G4SAM434V6H5BPR7PB日本";
    for room in 1..=cells(id) {
        let cut = mid(id, room);
        assert!(
            cells(&cut) <= room,
            "mid({room}) kept {} cells: {cut:?}",
            cells(&cut)
        );
    }
}

/// Nothing to cut is nothing to change, and a narrow label behaves as it
/// always did.
#[test]
fn a_narrow_row_is_cut_where_it_used_to_be() {
    assert_eq!(fit("reference", 20), "reference");
    assert_eq!(fit("reference", 5), "refe…");
    assert_eq!(mid("01M9R629G4SAM434V6H5BPR7PB", 9), "01M9…R7PB");
}
