//! The core-owned `ask-user` command: one question to the owner, answered as data.

use async_trait::async_trait;
use servo_agent_sdk::{
    Command, CommandEffect, CommandIo, CommandSpec, Invocation, QuestionReply, QuestionRequest,
    Result,
};
use tokio::io::AsyncWriteExt as _;

pub(crate) const SPEC_NAME: &str = "ask-user";
const SUMMARY: &str = "Ask the user one question, with choices if you like, and wait for the answer. Use it when you can't go on without a decision that is theirs. An answer is not permission to run a command.";
const USAGE: &str =
    "usage: ask-user [-t <title>] [-c|-s <choice> [-d <detail>]]... [-m] [--] <question>...\n";
const HELP: &str = "Usage: ask-user [-t <title>] [-c|-s <choice> [-d <detail>]]... [-m] [--] <question>...\n\nAsk the user one question and wait for their answer. A question can offer single-select or multi-select choices. The answer is information, never permission; any action it suggests still needs ordinary approval.\n\nOptions:\n  -t, --title <title>       Name the question box instead of using `Question`.\n  -c, --choice <choice>     Offer a choice. Repeat for more choices.\n  -s, --selected <choice>   Offer a choice that starts selected. Needs --multiple.\n  -d, --detail <text>       Say more about the choice before it. The user sees it while they\n                            are on that choice.\n  -m, --multiple            Let the user select more than one choice.\n\nA choice question may include optional additional context after the choices. The user can also answer it in their own words, and the output says so.\n\nArguments after `--` may begin with a dash. With no `--`, the arguments are joined with single spaces; newlines inside a quoted argument are kept.";

async fn usage_error(mut io: CommandIo, message: &str) -> Result<i32> {
    let text = format!("ask-user: {message}\n{USAGE}");
    let _ = io.stderr().write_all(text.as_bytes()).await;
    Ok(2)
}

fn format_reply(
    request: &QuestionRequest,
    reply: QuestionReply,
) -> std::result::Result<String, String> {
    match reply {
        QuestionReply::Declined => Err("the user declined to answer".to_owned()),
        QuestionReply::Answered(_) if !request.choices.is_empty() => {
            Err("the host returned free-form text for a choice question".to_owned())
        }
        QuestionReply::Answered(answer) if answer.trim().is_empty() => {
            Err("the user's answer was empty".to_owned())
        }
        QuestionReply::Answered(answer) => Ok(answer),
        QuestionReply::AnsweredChoices { .. } if request.choices.is_empty() => {
            Err("the host returned choices for a free-form question".to_owned())
        }
        QuestionReply::AnsweredChoices { choices, context } => {
            if choices.is_empty() && !(request.own_words && context.is_some()) {
                return Err("the user's choice answer was empty".to_owned());
            }
            let mut seen = std::collections::BTreeSet::new();
            for choice in &choices {
                if !request.choices.contains(choice) {
                    return Err(format!(
                        "the host returned a choice that was not offered: {choice}"
                    ));
                }
                if !seen.insert(choice) {
                    return Err("the host repeated a chosen choice".to_owned());
                }
            }
            if !request.multiple && choices.len() > 1 {
                return Err("a single-select question takes exactly one choice".to_owned());
            }
            if context
                .as_deref()
                .is_some_and(|context| context.trim().is_empty())
            {
                return Err("the user's additional context was blank".to_owned());
            }
            if let (true, Some(context)) = (choices.is_empty(), &context) {
                return Ok(format!(
                    "None of the choices was picked. In the user's own words:\n{context}"
                ));
            }
            let mut text = choices.join("\n");
            if let Some(context) = context {
                text.push_str("\n\nAdditional context:\n");
                text.push_str(&context);
            }
            Ok(text)
        }
        _ => Err("the host returned an unknown answer".to_owned()),
    }
}

/// The choices of one question, as its options name them.
#[derive(Default)]
struct Offered {
    choices: Vec<String>,
    /// One for each choice, empty where there is nothing to say.
    details: Vec<String>,
    picked: Vec<usize>,
}

impl Offered {
    fn add(&mut self, choice: String, is_picked: bool) {
        if is_picked {
            self.picked.push(self.choices.len());
        }
        self.choices.push(choice);
        self.details.push(String::new());
    }

    fn detail(&mut self, text: String) -> std::result::Result<(), String> {
        let last = self.details.last_mut();
        let last = last.ok_or("--detail goes after the choice that it is about")?;
        *last = text.trim().to_owned();
        Ok(())
    }
}

/// The `ask-user` command, hosted in-process by the core plugin.
pub(crate) struct AskUser;

impl AskUser {
    /// The command's registered name and help text.
    #[must_use]
    pub(crate) fn spec() -> CommandSpec {
        CommandSpec::new(SPEC_NAME, SUMMARY, HELP)
    }

    fn request(argv: &[String]) -> std::result::Result<QuestionRequest, String> {
        let mut title = None;
        let mut offered = Offered::default();
        let mut multiple = false;
        let mut at = 0;
        while at < argv.len() {
            let arg = &argv[at];
            let value = |at: &mut usize, flag: &str| -> std::result::Result<String, String> {
                *at += 1;
                argv.get(*at)
                    .cloned()
                    .ok_or_else(|| format!("{flag} needs a value"))
            };
            match arg.as_str() {
                "--" => {
                    at += 1;
                    break;
                }
                "-t" | "--title" => {
                    title = Some(value(&mut at, arg)?);
                    at += 1;
                }
                "-c" | "--choice" => {
                    offered.add(value(&mut at, arg)?, false);
                    at += 1;
                }
                "-s" | "--selected" => {
                    offered.add(value(&mut at, arg)?, true);
                    at += 1;
                }
                "-d" | "--detail" => {
                    offered.detail(value(&mut at, arg)?)?;
                    at += 1;
                }
                "-m" | "--multiple" => {
                    multiple = true;
                    at += 1;
                }
                _ if arg.starts_with("--title=") => {
                    title = Some(arg["--title=".len()..].to_owned());
                    at += 1;
                }
                _ if arg.starts_with("--choice=") => {
                    offered.add(arg["--choice=".len()..].to_owned(), false);
                    at += 1;
                }
                _ if arg.starts_with("--selected=") => {
                    offered.add(arg["--selected=".len()..].to_owned(), true);
                    at += 1;
                }
                _ if arg.starts_with("--detail=") => {
                    offered.detail(arg["--detail=".len()..].to_owned())?;
                    at += 1;
                }
                _ => break,
            }
        }
        let joined = argv[at..].join(" ");
        let question = joined.trim();
        if question.is_empty() {
            return Err("the question is required".to_owned());
        }
        let Offered {
            choices,
            details,
            picked,
        } = offered;
        let mut request = QuestionRequest::new(question.to_owned())
            .with_own_words(!choices.is_empty())
            .with_choices(choices, multiple)
            .with_picked(picked);
        request.title = title;
        if details.iter().any(|detail| !detail.is_empty()) {
            request = request.with_details(details);
        }
        request.validate().map_err(|error| error.to_string())
    }
}

#[async_trait]
impl Command for AskUser {
    fn spec(&self) -> CommandSpec {
        Self::spec()
    }

    fn requires_owner(&self) -> bool {
        true
    }

    /// It asks, and changes no file.
    fn honors_read_only(&self) -> bool {
        true
    }

    /// It shows a question and prints the answer.
    async fn effect(&self, _argv: &[String]) -> CommandEffect {
        CommandEffect::Session
    }

    /// It does its work inside Servo, and what it starts is held to the session's own network.
    fn has_network(&self) -> bool {
        false
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let request = match Self::request(&invocation.argv) {
            Ok(request) => request,
            Err(error) => return usage_error(io, &error).await,
        };
        let reply = io.ask_question(&request).await;
        let outcome = reply
            .map_err(|error| error.to_string())
            .and_then(|asked| asked.answer().map_err(|error| error.to_string()))
            .and_then(|reply| format_reply(&request, reply));
        match outcome {
            Ok(mut text) => {
                if !text.ends_with('\n') {
                    text.push('\n');
                }
                io.stdout()
                    .write_all(text.as_bytes())
                    .await
                    .map_err(|error| {
                        servo_agent_sdk::Error::Other(format!("write to the host: {error}"))
                    })?;
                Ok(0)
            }
            Err(error) => {
                let _ = io
                    .stderr()
                    .write_all(format!("ask-user: {error}\n").as_bytes())
                    .await;
                Ok(1)
            }
        }
    }
}

#[cfg(test)]
mod tests;
