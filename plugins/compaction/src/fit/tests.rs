use super::*;

#[test]
fn the_budget_is_half_the_window_and_never_less_than_a_real_one_needs() {
    let budget = |limit| summarizer_budget(&ContextInfo::default().with_summarizer_limit(limit));

    assert_eq!(budget(Some(100_000)), Some(200_000));
    assert_eq!(budget(Some(2)), Some(8 * 1024));
    assert_eq!(budget(None), None, "an unknown window is not guessed at");
}

#[test]
fn text_that_fits_is_untouched_and_the_rest_loses_its_middle() {
    let text = "é".repeat(5_000);

    assert_eq!(fitted(text.clone(), None), text);
    assert_eq!(fitted(text.clone(), Some(10_000)), text, "exactly fits");
    let cut = fitted(text, Some(1_000));
    assert!(cut.len() <= 1_000, "{}", cut.len());
    assert!(cut.starts_with('é') && cut.ends_with('é'));
    assert!(cut.contains("bytes left out to fit"), "{cut}");
}
