use super::estimate_tokens;

#[test]
fn a_quarter_of_the_bytes_rounded_down() {
    assert_eq!(estimate_tokens(0), 0);
    assert_eq!(estimate_tokens(3), 0);
    assert_eq!(estimate_tokens(4), 1);
    assert_eq!(estimate_tokens(7), 1);
    assert_eq!(estimate_tokens(4096), 1024);
    assert_eq!(
        estimate_tokens(usize::MAX),
        u64::try_from(usize::MAX / 4).unwrap_or(u64::MAX)
    );
}
