//! The core-owned `ask-user` command: questions to the owner, answered as data.

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    Asked, Command, CommandEffect, CommandIo, CommandSpec, Invocation, QuestionId, QuestionOutcome,
    QuestionReply, QuestionRequest, QuestionStep, Result,
};
use tokio::io::AsyncWriteExt as _;

pub(crate) const SPEC_NAME: &str = "ask-user";
const SUMMARY: &str = "Ask the user one or more questions, with choices if you like. Use it for a decision that is theirs. Questions are shown as GFM with mermaid diagrams: prefer a diagram or a short list, never a paragraph. It waits for the answer, unless you say --later. An answer is not permission to run a command.";
const USAGE: &str = "\
usage: ask-user [--later] <question> [--and <question>]...
       ask-user --take-back <id>
<question>: [-t <title>] [-m] [-c|-s|-r <choice> [-d <detail>] [-p <preview>]]... [--] <words>...
";
const HELP: &str = r#"Usage: ask-user [--later] <question> [--and <question>]...
       ask-user --take-back <id>
<question>: [-t <title>] [-m] [-c|-s|-r <choice> [-d <detail>] [-p <preview>]]... [--] <words>...

Ask the user one or more questions and wait for their answer. A question can offer single-select or multi-select choices. The answer is information, never permission; any action it suggests still needs ordinary approval.

Options:
  -t, --title <title>       Name the question box instead of using `Question`.
  -c, --choice <choice>     Offer a choice. Repeat for more choices.
  -r, --recommend <choice>  Offer the choice that you would take. It is marked as recommended, and the
                            user still has to choose it. One for each question, not with --multiple.
  -s, --selected <choice>   Offer a choice that starts selected. Needs --multiple.
  -d, --detail <text>       Say more about the choice before it. The user sees it while they
                            are on that choice.
  -p, --preview <text>      Show what the choice before it looks like, up to 100 lines. Put code, a
                            diff, or a layout in a fenced block, which keeps its spaces and gets the
                            colors of its language. A mermaid block is drawn.
  -m, --multiple            Let the user select more than one choice.
  --and                     Start another question, with options of its own. At most 4 in one call,
                            each with a title. Ask together what you need to know together.
  --later                   Do not wait. It prints an ID, and the answer comes as a message. Use it for
                            a decision that you need later, while there is other work. At most 3 wait.
  --take-back <id>          Withdraw a question that waits, when its answer is no longer needed.

A choice question may include optional additional context after the choices. The user can also answer it in their own words, and the output says so.

Writing a question:
  The question, details, and previews are GitHub Flavored Markdown, and mermaid blocks are drawn as
  diagrams. Titles and choices are plain text on one line.
  - Never write a paragraph. Several sentences in a row are hard to read in a question.
  - A long question is fine when it has a structure: a diagram, a table, or a list of short points,
    and then what you ask, in one sentence on its own line at the end.
  - Show it instead of describing it. Prefer a mermaid diagram wherever a flow, a structure, or a
    choice between designs can be drawn, also as the preview of each choice.
  - Say what sets the choices apart in their details and previews, not in the question.
  - Put it in single quotes, over as many lines as it needs. In double quotes the shell runs what is
    between backticks. Write an apostrophe in it as ’. Do not build it with cat or printf, which
    can need approval.

  ask-user -t Uploads -r "Through the API" -d "It can check every file" \
    -c "Straight to storage" -d "Large files do not pass through the API" '```mermaid
  flowchart LR
    Browser -->|file| API -->|file| Storage
    Browser -.->|signed link| Storage
  ```

  Which way should an upload take?'

Arguments after `--` may begin with a dash. With no `--`, the arguments are joined with single spaces; newlines inside a quoted argument are kept."#;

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
        QuestionReply::AnsweredSteps(replies) => format_steps(request, replies),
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

/// The answers to several questions, each under its title.
fn format_steps(
    request: &QuestionRequest,
    replies: Vec<Option<QuestionReply>>,
) -> std::result::Result<String, String> {
    if replies.len() != request.steps.len() || replies.iter().all(Option::is_none) {
        return Err("the host did not answer what was asked".to_owned());
    }
    let mut parts = Vec::new();
    for (step, reply) in request.steps.iter().zip(replies) {
        let answer = match reply {
            Some(reply) => format_reply(&step.clone().alone(), reply)?,
            None => "(not answered)".to_owned(),
        };
        parts.push(format!("[{}]\n{}", step.title, answer.trim_end()));
    }
    Ok(parts.join("\n\n"))
}

/// What the model reads for an answer to `request`. `None` when `reply` is none.
pub(crate) fn answer_of(request: &QuestionRequest, reply: &QuestionReply) -> Option<String> {
    format_reply(request, reply.clone()).ok()
}

/// The choices of one question, as its options name them.
#[derive(Default)]
struct Offered {
    choices: Vec<String>,
    /// One for each choice, empty where there is nothing to say.
    details: Vec<String>,
    /// The same for what each looks like.
    previews: Vec<String>,
    picked: Vec<usize>,
    recommended: Option<usize>,
}

impl Offered {
    fn add(&mut self, choice: String, is_picked: bool) {
        if is_picked {
            self.picked.push(self.choices.len());
        }
        self.choices.push(choice);
        self.details.push(String::new());
        self.previews.push(String::new());
    }

    fn recommend(&mut self, choice: String) -> std::result::Result<(), String> {
        if self.recommended.replace(self.choices.len()).is_some() {
            return Err("only one choice of a question can be recommended".to_owned());
        }
        self.add(choice, false);
        Ok(())
    }

    fn preview(&mut self, text: String) -> std::result::Result<(), String> {
        let last = self.previews.last_mut();
        *last.ok_or("--preview goes after the choice that it is about")? = text;
        Ok(())
    }

    fn detail(&mut self, text: String) -> std::result::Result<(), String> {
        let last = self.details.last_mut();
        let last = last.ok_or("--detail goes after the choice that it is about")?;
        *last = text.trim().to_owned();
        Ok(())
    }
}

/// The `ask-user` command, hosted in-process by the core plugin.
#[derive(Default)]
pub(crate) struct AskUser {
    /// Whether every question waits for its answer, also with `--later`. A program that runs an
    /// agent reads the answer to its own message, and not that of a turn which a late answer
    /// would start.
    pub(crate) always_waits: bool,
}

impl AskUser {
    /// The command's registered name and help text.
    #[must_use]
    pub(crate) fn spec() -> CommandSpec {
        CommandSpec::new(SPEC_NAME, SUMMARY, HELP)
    }

    fn request(argv: &[String]) -> std::result::Result<QuestionRequest, String> {
        let is_later = argv.first().is_some_and(|first| first == "--later");
        let argv = &argv[usize::from(is_later)..];
        let mut asked = Vec::new();
        let mut rest = Some(argv);
        while let Some(argv) = rest {
            let (request, after) = Self::question(argv)?;
            asked.push(request);
            rest = after;
        }
        let request = match asked.len() {
            1 => asked.remove(0),
            _ => {
                let steps = asked.into_iter().map(QuestionStep::of);
                let steps: Option<Vec<_>> = steps.collect();
                QuestionRequest::of_steps(steps.ok_or("each of several questions needs --title")?)
            }
        };
        let request = if is_later {
            request.for_later()
        } else {
            request
        };
        request.validate().map_err(|error| error.to_string())
    }

    /// The question that `argv` begins with, and what comes after its `--and`.
    fn question(
        argv: &[String],
    ) -> std::result::Result<(QuestionRequest, Option<&[String]>), String> {
        let mut title = None;
        let mut offered = Offered::default();
        let mut multiple = false;
        let mut at = 0;
        // After it, `--and` is a word as every other.
        let mut only_words = false;
        while let Some(arg) = argv.get(at) {
            let (name, inline) = match arg.split_once('=') {
                Some((name, value)) if name.starts_with("--") => (name, Some(value.to_owned())),
                _ => (arg.as_str(), None),
            };
            at += 1;
            match name {
                "--" if inline.is_none() => {
                    only_words = true;
                    break;
                }
                "-m" | "--multiple" if inline.is_none() => {
                    multiple = true;
                    continue;
                }
                "-t" | "--title" | "-c" | "--choice" | "-s" | "--selected" | "-r"
                | "--recommend" | "-d" | "--detail" | "-p" | "--preview" => {}
                "--later" if inline.is_none() => {
                    return Err("--later goes before the question".to_owned());
                }
                "--take-back" => return Err("--take-back stands alone, with an ID".to_owned()),
                _ => {
                    at -= 1;
                    break;
                }
            }
            let value = match inline {
                Some(value) => value,
                None => {
                    at += 1;
                    let value = argv.get(at - 1).cloned();
                    value.ok_or_else(|| format!("{name} needs a value"))?
                }
            };
            match name {
                "-t" | "--title" => title = Some(value),
                "-c" | "--choice" => offered.add(value, false),
                "-s" | "--selected" => offered.add(value, true),
                "-r" | "--recommend" => offered.recommend(value)?,
                "-d" | "--detail" => offered.detail(value)?,
                _ => offered.preview(value)?,
            }
        }
        let words = &argv[at..];
        let end = words.iter().position(|word| !only_words && word == "--and");
        let (words, after) = match end {
            Some(end) => (&words[..end], Some(&words[end + 1..])),
            None => (words, None),
        };
        let joined = words.join(" ");
        let question = joined.trim();
        if question.is_empty() {
            return Err("the question is required".to_owned());
        }
        let Offered {
            choices,
            details,
            previews,
            picked,
            recommended,
        } = offered;
        if multiple && recommended.is_some() {
            return Err(
                "--recommend does not go with --multiple, where --selected does".to_owned(),
            );
        }
        let mut request = QuestionRequest::new(question.to_owned())
            .with_own_words(!choices.is_empty())
            .with_choices(choices, multiple)
            .with_picked(picked)
            .with_markdown();
        request.title = title;
        if details.iter().any(|detail| !detail.is_empty()) {
            request = request.with_details(details);
        }
        if previews.iter().any(|preview| !preview.is_empty()) {
            request = request.with_previews(previews);
        }
        if let Some(at) = recommended {
            request = request.with_recommended(at);
        }
        Ok((request, after))
    }

    /// Withdraw the question that `argv` names, if it is about that.
    fn take_back(argv: &[String], io: &CommandIo) -> Option<std::result::Result<String, Problem>> {
        let id = match argv {
            [flag, id] if flag == "--take-back" => id.as_str(),
            [flag] => flag.strip_prefix("--take-back=")?,
            _ => return None,
        };
        let outcome = io.take_back(&QuestionId::from(id));
        Some(match outcome {
            Some(QuestionOutcome::Withdrawn) => Ok(format!("{id} is withdrawn.")),
            Some(QuestionOutcome::Answered) => Err(Problem(format!(
                "the user answered {id} already. The answer comes as a message."
            ))),
            Some(_) => Err(Problem(format!("the user declined {id} already"))),
            None => Err(Problem(format!("no question {id} waits"))),
        })
    }
}

/// Why the command failed, once it was understood.
struct Problem(String);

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
        let outcome = if let Some(outcome) = Self::take_back(&invocation.argv, &io) {
            outcome.map_err(|Problem(error)| error)
        } else {
            let mut request = match Self::request(&invocation.argv) {
                Ok(request) => request,
                Err(error) => return usage_error(io, &error).await,
            };
            request.later &= !self.always_waits;
            match io.ask_question(&request).await {
                Ok(Asked::Waits(id)) => Ok(format!(
                    "{id} is waiting for the user. Go on with what does not depend on it. The \
                     answer comes as a message."
                )),
                asked => asked
                    .and_then(Asked::answer)
                    .map_err(|error| error.to_string())
                    .and_then(|reply| format_reply(&request, reply)),
            }
        };
        match outcome {
            Ok(mut text) => {
                if !text.ends_with('\n') {
                    text.push('\n');
                }
                io.stdout()
                    .write_all(text.as_bytes())
                    .await
                    .map_err(|error| {
                        servo_agent_plugin_sdk::Error::Other(format!("write to the host: {error}"))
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
