use super::*;

#[test]
fn a_name_has_letters_digits_and_a_few_signs() {
    for name in ["mail", "a", "acme/app#7", "a-b_c.d/e#f:9", &"a".repeat(40)] {
        assert_eq!(check_outside_name(name), Ok(()), "{name}");
    }
}

#[test]
fn a_name_that_could_be_more_than_a_name_is_refused() {
    for name in [
        "",
        " ",
        "a b",
        "a\nb",
        "[a]",
        "a@b",
        "caf\u{e9}",
        &"a".repeat(41),
    ] {
        let refused = check_outside_name(name).expect_err(name).to_string();
        assert!(refused.contains("at most 40 letters"), "{refused}");
    }
}

/// The token is what a forged line cannot have.
#[test]
fn each_message_has_a_token_of_its_own() {
    let one = fenced("mail", Vec::new(), "hello".to_owned());
    let two = fenced("mail", Vec::new(), "hello".to_owned());
    assert_eq!(servo_agent_plugin_sdk::outside_words(&one), &one[1..2]);
    assert_eq!(one[1], two[1]);
    assert_ne!(one[0], two[0]);
    assert_ne!(one[2], two[2]);
}
