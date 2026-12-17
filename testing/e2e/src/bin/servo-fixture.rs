//! The test binary: the published CLI with the test-only fixture plugin linked.

fn main() -> std::process::ExitCode {
    let backend = std::env::var_os("SERVO_SECRETS_TEST_BACKEND")
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| "secrets-backend.json".into());
    let plugins = vec![
        servo_agent_fixture_plugin::fixture_plugin(),
        servo_agent_plugin_secrets::fixture_plugin(backend),
    ];
    servo_agent::run("servo-fixture", plugins)
}
