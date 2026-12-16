use std::process::ExitCode;

fn main() -> ExitCode {
    servo_agent::run("servo", Vec::new())
}
