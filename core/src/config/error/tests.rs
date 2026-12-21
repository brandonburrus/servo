use super::*;

#[test]
fn a_file_error_renders_like_the_spec_example() {
    let error = ConfigError::file(
        Path::new("/repo/.servo.json"),
        "sets providers.openai.base_url, which only user config may set",
        "move it to ~/.servo/config.json or set SERVO_BASE_URL",
    );
    assert_eq!(
        error.to_string(),
        "Error: /repo/.servo.json sets providers.openai.base_url, which only user config may set\n\
             Hint: move it to ~/.servo/config.json or set SERVO_BASE_URL"
    );
}

#[test]
fn a_sourceless_error_opens_with_the_problem() {
    let error = ConfigError::global("model is not set", "pass -m");
    assert_eq!(error.to_string(), "Error: model is not set\nHint: pass -m");
    assert_eq!(error.source(), None);
}

#[test]
fn environment_and_flag_errors_name_their_source() {
    let env = ConfigError::env("SERVO_MODEL", "is empty", "unset it or give it a value");
    assert_eq!(env.source(), Some("$SERVO_MODEL"));
    assert_eq!(env.problem(), "is empty");
    let flag = ConfigError::flag("model", "is empty", "pass a model id");
    assert_eq!(flag.source(), Some("--model"));
    assert_eq!(flag.hint(), "pass a model id");
    assert_eq!(
        flag.with_source("--model=...").source(),
        Some("--model=...")
    );
}
