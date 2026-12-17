//! The `servo` binary. Its only job is to hand control to the library entry
//! point, which a test build can call with additional plugins linked.

use std::process::ExitCode;

fn main() -> ExitCode {
    servo_agent::run("servo", Vec::new())
}
