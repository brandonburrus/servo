//! Codex: `codex app-server`, which speaks JSON-RPC over its input and output.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use servo_agent_plugin_sdk::{
    Error, ProgramDriver, ProgramLaunch, ProgramNews, ProgramQuestion, ProgramStep, ProgramWants,
    Result,
};

use super::{Start, below, object};

pub(super) const OLDEST: &str = "0.180.0";

pub(super) const ACCOUNT: &[&str] = &["login", "status"];

/// Whether its plan pays, by what it says of who is signed in.
pub(super) fn account((ended_well, said): (bool, &str)) -> Result<bool> {
    if !ended_well {
        return Err(Error::Invalid(
            "Codex is not signed in: run `codex login`, then start the agent again".to_owned(),
        ));
    }
    Ok(said.contains("ChatGPT"))
}

pub(super) fn launch(program: &Path, start: Start<'_>) -> ProgramLaunch {
    let driver = Codex {
        cwd: start.cwd.to_path_buf(),
        session: start.session.map(str::to_owned),
        ..Codex::default()
    };
    ProgramLaunch::new(program, start.cwd, Box::new(driver))
        .with_args(vec![
            "-c".to_owned(),
            untrusted(&start.project),
            "app-server".to_owned(),
        ])
        .with_env(start.env)
}

/// The setting that has it read nothing that a project says about it, whatever the owner
/// trusted: such a file can turn off its sandbox and its questions.
fn untrusted(folders: &[PathBuf]) -> String {
    let entries: Vec<String> = folders
        .iter()
        // A string of JSON is one of TOML too.
        .map(|folder| Value::from(folder.display().to_string()))
        .map(|folder| format!("{folder}={{trust_level=\"untrusted\"}}"))
        .collect();
    format!("projects={{{}}}", entries.join(","))
}

/// What a request was for, which its response goes on with.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Sent {
    Initialize,
    Config,
    Thread,
    Turn,
    /// A message for the turn at work, which can be over by the time it arrives.
    Steer(String),
    Other,
}

/// How far it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Stage {
    /// It has no conversation yet.
    #[default]
    Opening,
    Idle,
    /// A turn is asked for and not named yet.
    Starting,
    Working(String),
}

/// One run of it.
#[derive(Debug, Default)]
struct Codex {
    cwd: PathBuf,
    /// The conversation to go on with, and then the one at work.
    session: Option<String>,
    sent: BTreeMap<u64, Sent>,
    last: u64,
    stage: Stage,
    /// Messages for the next turn.
    waiting: VecDeque<String>,
    /// The questions that wait, by the name of the request.
    asked: BTreeMap<String, Asked>,
    /// The files of the changes that it wants to make.
    changes: BTreeMap<String, Vec<String>>,
    answer: Option<String>,
    /// When its plan has something left again, once it said so.
    until: Option<u64>,
}

#[derive(Debug)]
struct Asked {
    request: Value,
    kind: Kind,
}

#[derive(Debug)]
enum Kind {
    /// Answered with one word.
    Decision,
    /// Answered with what is allowed.
    Permissions(Value),
}

impl Codex {
    fn send(&mut self, step: ProgramStep, sent: Sent, method: &str, params: Value) -> ProgramStep {
        self.last += 1;
        self.sent.insert(self.last, sent);
        let request = json!({ "id": self.last, "method": method, "params": params });
        step.with_input(request.to_string())
    }

    /// Give it what waits, when it can take that.
    fn turn(&mut self, step: ProgramStep) -> ProgramStep {
        if self.stage != Stage::Idle || self.waiting.is_empty() {
            return step;
        }
        let texts: Vec<Value> = self.waiting.drain(..).map(|text| words(&text)).collect();
        self.stage = Stage::Starting;
        self.answer = None;
        let params = json!({ "threadId": self.session, "input": texts });
        self.send(step, Sent::Turn, "turn/start", params)
    }

    fn steer(&mut self, step: ProgramStep, turn: &str, text: &str) -> ProgramStep {
        let params = json!({
            "threadId": self.session,
            "expectedTurnId": turn,
            "input": [words(text)],
        });
        self.send(step, Sent::Steer(text.to_owned()), "turn/steer", params)
    }

    fn response(&mut self, said: &Value, step: ProgramStep) -> ProgramStep {
        let sent = said["id"].as_u64().and_then(|id| self.sent.remove(&id));
        let Some(sent) = sent else {
            return step;
        };
        if !said["error"].is_null() {
            let why = said["error"]["message"]
                .as_str()
                .unwrap_or("it gave no reason");
            return match sent {
                Sent::Steer(text) => {
                    self.waiting.push_back(text);
                    self.turn(step)
                }
                Sent::Other => step,
                _ => step.with_news(ProgramNews::Failed(format!("Codex could not start: {why}"))),
            };
        }
        let result = &said["result"];
        match sent {
            Sent::Initialize => {
                let step = step.with_input(json!({ "method": "initialized" }).to_string());
                let params = json!({ "includeLayers": true, "cwd": self.cwd });
                self.send(step, Sent::Config, "config/read", params)
            }
            Sent::Config => {
                if let Some(why) = follows_project(result) {
                    return step.with_news(ProgramNews::Failed(why));
                }
                let mut params = json!({ "cwd": self.cwd });
                let method = match &self.session {
                    Some(session) => {
                        params["threadId"] = json!(session);
                        "thread/resume"
                    }
                    None => "thread/start",
                };
                self.send(step, Sent::Thread, method, params)
            }
            Sent::Thread => {
                let Some(id) = result["thread"]["id"].as_str() else {
                    return step.with_news(ProgramNews::Failed(
                        "Codex did not say which conversation it began".to_owned(),
                    ));
                };
                self.session = Some(id.to_owned());
                self.stage = Stage::Idle;
                let step = step.with_news(ProgramNews::Session(id.to_owned()));
                self.turn(step)
            }
            Sent::Turn => {
                let id = result["turn"]["id"].as_str();
                self.began(id, step)
            }
            Sent::Steer(_) | Sent::Other => step,
        }
    }

    /// The turn that was asked for goes on under the name `id`.
    fn began(&mut self, id: Option<&str>, mut step: ProgramStep) -> ProgramStep {
        let Some(id) = id.filter(|_| self.stage == Stage::Starting) else {
            return step;
        };
        self.stage = Stage::Working(id.to_owned());
        for text in std::mem::take(&mut self.waiting) {
            step = self.steer(step, id, &text);
        }
        step
    }

    fn notified(&mut self, method: &str, params: &Value, step: ProgramStep) -> ProgramStep {
        // Agents of its own have conversations of their own.
        let thread = params["threadId"].as_str();
        if thread.is_some() && self.session.is_some() && thread != self.session.as_deref() {
            return step;
        }
        match method {
            "turn/started" => self.began(params["turn"]["id"].as_str(), step),
            "item/started" => self.item_began(&params["item"], step),
            "item/completed" => self.item_ended(&params["item"], step),
            "thread/tokenUsage/updated" => {
                let last = &params["tokenUsage"]["last"];
                let count = |name: &str| last[name].as_u64().unwrap_or_default();
                step.with_news(ProgramNews::Used {
                    input: count("inputTokens"),
                    output: count("outputTokens"),
                })
            }
            "account/rateLimits/updated" => {
                let limits = &params["rateLimits"];
                let used_up = ["primary", "secondary"]
                    .map(|name| &limits[name])
                    .into_iter()
                    .filter(|window| window["usedPercent"].as_u64() >= Some(100))
                    .filter_map(|window| window["resetsAt"].as_u64())
                    .max();
                self.until = used_up.or(self.until);
                step
            }
            "serverRequest/resolved" => {
                let request = params["requestId"].to_string();
                match self.asked.remove(&request) {
                    Some(_) => step.with_news(ProgramNews::Withdrew(request)),
                    None => step,
                }
            }
            "turn/completed" => self.completed(&params["turn"], step),
            _ => step,
        }
    }

    fn item_began(&mut self, item: &Value, step: ProgramStep) -> ProgramStep {
        let text = |name: &str| item[name].as_str().unwrap_or_default().to_owned();
        let id = text("id");
        let (what, about) = match item["type"].as_str() {
            Some("commandExecution") => (without_shell(&text("command")), String::new()),
            Some("fileChange") => {
                let files = item["changes"].as_array().into_iter().flatten();
                let files: Vec<String> = files
                    .filter_map(|change| change["path"].as_str())
                    .map(|path| below(&self.cwd, path))
                    .collect();
                let named = files.join(", ");
                self.changes.insert(id.clone(), files);
                (format!("edit {named}"), format!("Editing {named}"))
            }
            Some("mcpToolCall") => {
                let tool = format!("{} {}", text("server"), text("tool"));
                (tool.clone(), format!("Using {tool}"))
            }
            Some("webSearch") => {
                let query = text("query");
                (format!("search {query}"), format!("Searching for {query}"))
            }
            Some("collabAgentToolCall") => ("agent".to_owned(), "Working with agents".to_owned()),
            _ => return step,
        };
        step.with_news(ProgramNews::Began { id, what, about })
    }

    fn item_ended(&mut self, item: &Value, step: ProgramStep) -> ProgramStep {
        let id = item["id"].as_str().unwrap_or_default().to_owned();
        let failed = matches!(item["status"].as_str(), Some("failed" | "declined"));
        let output = match item["type"].as_str() {
            Some("agentMessage") => {
                let text = item["text"].as_str().unwrap_or_default().trim().to_owned();
                if text.is_empty() {
                    return step;
                }
                self.answer = Some(text.clone());
                return step.with_news(ProgramNews::Said(text));
            }
            Some("commandExecution") => item["aggregatedOutput"].as_str().unwrap_or_default(),
            Some("fileChange") => {
                self.changes.remove(&id);
                ""
            }
            Some("mcpToolCall" | "webSearch" | "collabAgentToolCall") => {
                item["error"]["message"].as_str().unwrap_or_default()
            }
            _ => return step,
        };
        let failed = failed || item["exitCode"].as_i64().is_some_and(|code| code != 0);
        let output = output.to_owned();
        step.with_news(ProgramNews::Ended { id, output, failed })
    }

    fn completed(&mut self, turn: &Value, mut step: ProgramStep) -> ProgramStep {
        self.stage = Stage::Idle;
        for (request, _) in std::mem::take(&mut self.asked) {
            step = step.with_news(ProgramNews::Withdrew(request));
        }
        if turn["status"] == "failed" {
            let error = &turn["error"];
            let why = error["message"].as_str().unwrap_or("Codex could not go on");
            return step.with_news(match error["codexErrorInfo"].as_str() {
                Some("usageLimitExceeded") => ProgramNews::Limited {
                    why: why.to_owned(),
                    until: self.until,
                },
                _ => ProgramNews::Failed(why.to_owned()),
            });
        }
        if turn["status"] == "interrupted" {
            return step.with_news(ProgramNews::Failed("its turn was interrupted".to_owned()));
        }
        // What it could not take any more while it ended comes back as an error.
        let steering = self
            .sent
            .values()
            .any(|sent| matches!(sent, Sent::Steer(_)));
        if !self.waiting.is_empty() || steering {
            return self.turn(step);
        }
        step.with_news(ProgramNews::Done(self.answer.take()))
    }

    /// `command` as the line that does the same from the folder of the agent, when it runs
    /// in `folder`.
    fn line(&self, command: &str, folder: Option<String>) -> String {
        let line = without_shell(command);
        match folder.filter(|folder| !folder.is_empty() && Path::new(folder) != self.cwd) {
            Some(folder) => format!("cd {}; {line}", quoted(&folder)),
            None => line,
        }
    }

    /// It asks something, as the request `id`.
    fn asks(&mut self, method: &str, id: &Value, params: &Value, step: ProgramStep) -> ProgramStep {
        let text = |name: &str| params[name].as_str().map(str::to_owned);
        let mut kind = Kind::Decision;
        let wants = match method {
            "item/commandExecution/requestApproval" => match text("command") {
                Some(command) => ProgramWants::Run(self.line(&command, text("cwd"))),
                None => ProgramWants::Use {
                    tool: "the network".to_owned(),
                    input: params["networkApprovalContext"]["host"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                },
            },
            "item/fileChange/requestApproval" => {
                let files = params["itemId"]
                    .as_str()
                    .and_then(|item| self.changes.get(item).cloned());
                ProgramWants::Edit(files.unwrap_or_default())
            }
            "item/permissions/requestApproval" => {
                kind = Kind::Permissions(params["permissions"].clone());
                ProgramWants::Use {
                    tool: "more access".to_owned(),
                    input: params["permissions"].to_string(),
                }
            }
            "item/tool/requestUserInput" => {
                return step.with_input(answered(id, json!({ "answers": {} })));
            }
            "mcpServer/elicitation/request" => {
                return step.with_input(answered(id, json!({ "action": "decline" })));
            }
            _ => {
                let error = json!({ "code": -32601, "message": "Servo does not answer this" });
                return step.with_input(json!({ "id": id, "error": error }).to_string());
            }
        };
        let name = id.to_string();
        let question = ProgramQuestion::new(name.clone(), wants, text("reason"));
        let request = id.clone();
        self.asked.insert(name, Asked { request, kind });
        step.with_news(ProgramNews::Asks(question))
    }
}

impl ProgramDriver for Codex {
    fn begin(&mut self) -> ProgramStep {
        let client = json!({
            "name": "servo",
            "title": "Servo",
            "version": env!("CARGO_PKG_VERSION"),
        });
        self.send(
            ProgramStep::default(),
            Sent::Initialize,
            "initialize",
            json!({ "clientInfo": client }),
        )
    }

    fn tell(&mut self, text: &str) -> ProgramStep {
        let step = ProgramStep::default();
        if let Stage::Working(turn) = self.stage.clone() {
            return self.steer(step, &turn, text);
        }
        self.waiting.push_back(text.to_owned());
        self.turn(step)
    }

    fn read(&mut self, line: &str) -> ProgramStep {
        let step = ProgramStep::default();
        if line.trim().is_empty() {
            return step;
        }
        let Some(said) = object(line) else {
            return step.with_news(ProgramNews::Failed(format!(
                "Codex wrote something that is not JSON: {}",
                line.chars().take(200).collect::<String>()
            )));
        };
        match (said["method"].as_str(), &said["id"]) {
            (Some(method), Value::Null) => self.notified(method, &said["params"], step),
            (Some(method), id) => self.asks(method, id, &said["params"], step),
            (None, _) => self.response(&said, step),
        }
    }

    fn answer(&mut self, id: &str, answer: std::result::Result<(), String>) -> ProgramStep {
        let step = ProgramStep::default();
        let Some(asked) = self.asked.remove(id) else {
            return step;
        };
        let result = match (&answer, asked.kind) {
            (Ok(()), Kind::Decision) => json!({ "decision": "accept" }),
            (Err(_), Kind::Decision) => json!({ "decision": "decline" }),
            (Ok(()), Kind::Permissions(all)) => json!({ "permissions": all }),
            (Err(_), Kind::Permissions(_)) => json!({ "permissions": {} }),
        };
        let step = step.with_input(answered(&asked.request, result));
        // Its protocol has no place for a reason.
        match (answer, self.stage.clone()) {
            (Err(why), Stage::Working(turn)) => {
                self.steer(step, &turn, &format!("That was not allowed: {why}"))
            }
            _ => step,
        }
    }

    fn interrupt(&mut self) -> ProgramStep {
        let step = ProgramStep::default();
        let Stage::Working(turn) = self.stage.clone() else {
            return step;
        };
        let params = json!({ "threadId": self.session, "turnId": turn });
        self.send(step, Sent::Other, "turn/interrupt", params)
    }
}

/// Why it is not used, when it follows a file of the project in what it may do.
fn follows_project(config: &Value) -> Option<String> {
    let layers = config["layers"].as_array();
    let Some(layers) = layers else {
        return Some("Codex did not say which settings it follows, so it is not used".to_owned());
    };
    let layer = layers.iter().find(|layer| {
        layer["name"]["type"] == "project"
            && layer["disabledReason"].is_null()
            && layer["config"]
                .as_object()
                .is_none_or(|config| !config.is_empty())
    })?;
    let folder = layer["name"]["dotCodexFolder"].as_str().unwrap_or(".codex");
    Some(format!(
        "Codex would follow the settings in {folder}, which could turn off its sandbox and its \
         questions, so it is not used here"
    ))
}

fn words(text: &str) -> Value {
    json!({ "type": "text", "text": text })
}

fn answered(id: &Value, result: Value) -> String {
    json!({ "id": id, "result": result }).to_string()
}

/// `text` as one word of a line.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Where a shell is one of the computer's own.
const SHELLS_AT: [&str; 5] = [
    "",
    "/bin",
    "/usr/bin",
    "/usr/local/bin",
    "/opt/homebrew/bin",
];

/// A command without the shell that it is run by: `/bin/bash -lc 'ls -a'` is `ls -a`. A shell
/// at any other place could be another program, so that one stays.
fn without_shell(command: &str) -> String {
    let inner = ["-lc ", "-c "].iter().find_map(|flag| {
        let (shell, rest) = command.split_once(flag)?;
        let shell = shell.trim();
        let (folder, name) = shell.rsplit_once('/').unwrap_or(("", shell));
        // One in `/` has the same empty folder as one that is only named.
        let is_shell = ["sh", "bash", "zsh"].contains(&name)
            && SHELLS_AT.contains(&folder)
            && !shell.starts_with(&format!("/{name}"));
        is_shell.then_some(rest)
    });
    let Some(inner) = inner else {
        return command.to_owned();
    };
    let quoted = |quote: char| {
        let inner = inner.strip_prefix(quote)?.strip_suffix(quote)?;
        (!inner.contains([quote, '\\'])).then(|| inner.to_owned())
    };
    let is_plain = |text: &str| !text.contains(['\'', '"', '\\', ' ']);
    quoted('\'')
        .or_else(|| quoted('"').filter(|inner| !inner.contains(['$', '`'])))
        .or_else(|| is_plain(inner).then(|| inner.to_owned()))
        .unwrap_or_else(|| command.to_owned())
}

#[cfg(test)]
mod tests;
