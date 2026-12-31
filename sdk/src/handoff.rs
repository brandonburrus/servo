//! The lines that start an agent or a workflow with a message that was written for it.
//!
//! A surface writes such a line for a person who hands something off, and the plugin that has
//! the command reads it as it reads what is typed. What is written is here, and each of those
//! plugins has a test that it reads it back, so that neither changes alone.

/// `value` in quotes, as the inputs of a workflow are read.
#[must_use]
pub fn quoted_input(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

/// What follows `/workflows` to start the workflow `name` with `message` as its `input`.
#[must_use]
pub fn starts_workflow(name: &str, input: &str, message: &str) -> String {
    format!("start {name} {input}={}", quoted_input(message))
}

/// What follows `/agents` to start the agent `name` with `message` as its task.
#[must_use]
pub fn starts_agent(name: &str, effort: Option<&str>, message: &str) -> String {
    let effort = effort.map(|effort| format!(" --effort {effort}"));
    let effort = effort.unwrap_or_default();
    format!("start --agent {name}{effort} -- {message}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lines_that_start_something_hold_the_message_whole() {
        let message = "Say \"hi\" in C:\\x\nand --stop";
        assert_eq!(
            starts_workflow("port", "from", message),
            "start port from=\"Say \\\"hi\\\" in C:\\\\x\nand --stop\""
        );
        assert_eq!(
            starts_agent("reviewer", Some("low"), message),
            format!("start --agent reviewer --effort low -- {message}")
        );
    }
}
