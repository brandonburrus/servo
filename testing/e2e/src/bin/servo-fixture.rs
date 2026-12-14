//! The test binary: the published CLI with the test-only fixture plugin linked.

fn main() -> std::process::ExitCode {
    servo_agent::run(
        "servo-fixture",
        vec![servo_agent_fixture_plugin::fixture_plugin()],
    )
}
