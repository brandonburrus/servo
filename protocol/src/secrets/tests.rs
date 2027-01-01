use super::*;

#[test]
fn a_secret_value_never_prints_itself() {
    let value = SecretValue::new("sk-secret-value");
    assert_eq!(format!("{value:?}"), "<redacted>");
    assert_eq!(value.expose_secret(), "sk-secret-value");
}
