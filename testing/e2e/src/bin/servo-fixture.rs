//! The test binary: the published CLI with the test-only fixture plugin linked.

fn main() -> std::process::ExitCode {
    let mut plugins = vec![servo_agent_fixture_plugin::fixture_plugin()];
    if let Some(path) =
        std::env::var_os("SERVO_SECRETS_TEST_BACKEND").filter(|path| !path.is_empty())
    {
        plugins.push(servo_agent_plugin_secrets::fixture_plugin(path));
    }
    servo_agent::run("servo-fixture", plugins)
}
