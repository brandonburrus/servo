//! Claude Code: `claude -p`, which writes and reads one JSON object a line.
//!
//! What it wants to ask goes to a tool of an MCP server that it starts itself. That server
//! only joins it with a socket, at which Servo answers.

use std::collections::BTreeSet;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher as _, Hasher as _};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use servo_agent_plugin_sdk::{
    Error, ProgramDriver, ProgramLaunch, ProgramNews, ProgramQuestion, ProgramStep, ProgramWants,
    Result,
};

use super::{Start, below, object};

pub(super) const OLDEST: &str = "2.1.358";

pub(super) const ACCOUNT: &[&str] = &["auth", "status"];

/// The MCP server that its questions go to, and the tool there.
const SERVER: &str = "servo";
const TOOL: &str = "ask";

/// How long it may wait for an answer, in milliseconds: the owner can be away for days.
const ANSWER_WITHIN: &str = "2000000000";

/// What it is told when it wants to ask the owner something else than for permission.
const NO_ANSWERS: &str = "Nobody can answer a question while you work. If you need a decision, \
                          end with the question, and the reply comes as your next message.";

/// Whether its plan pays, by what it says of who is signed in.
pub(super) fn account((ended_well, said): (bool, &str)) -> Result<bool> {
    let said = object(said).unwrap_or_default();
    if !ended_well || said["loggedIn"] != true {
        return Err(Error::Invalid(
            "Claude Code is not signed in: run `claude` once and sign in there, then start the \
             agent again"
                .to_owned(),
        ));
    }
    Ok(said["authMethod"] == "claude.ai")
}

pub(super) fn launch(program: &Path, start: Start<'_>) -> ProgramLaunch {
    let mut env = start.env;
    let side = start.side.display().to_string();
    let mut joins = start.joins.into_iter();
    let command = joins.next().unwrap_or_default();
    let joined: Vec<String> = joins.chain([side]).collect();
    let servers = json!({ "mcpServers": { SERVER: { "command": command, "args": joined } } });
    let mut args: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        // A project's own settings can start programs and allow commands.
        "--setting-sources",
        "user",
        "--mcp-config",
        &servers.to_string(),
        "--permission-prompt-tool",
        &format!("mcp__{SERVER}__{TOOL}"),
    ]
    .map(str::to_owned)
    .to_vec();
    if let Some(session) = start.session {
        args.extend(["--resume".to_owned(), session.to_owned()]);
    }
    env.push(("MCP_TOOL_TIMEOUT".to_owned(), ANSWER_WITHIN.to_owned()));
    let driver = Claude {
        cwd: start.cwd.to_path_buf(),
        ..Claude::default()
    };
    ProgramLaunch::new(program, start.cwd, Box::new(driver))
        .with_args(args)
        .with_env(env)
        .with_side(Some(start.side))
}

/// One run of it.
#[derive(Debug, Default)]
struct Claude {
    cwd: PathBuf,
    session: Option<String>,
    /// The messages that no result was for yet.
    unanswered: BTreeSet<String>,
    /// The questions that wait, with what each would run.
    asked: Vec<Asked>,
    /// The last thing it said was that its plan has nothing left.
    limited: bool,
    /// When its plan has something left again, once it said so.
    until: Option<u64>,
}

#[derive(Debug)]
struct Asked {
    /// What the MCP client calls the request.
    request: Value,
    input: Value,
}

impl Asked {
    fn id(&self) -> String {
        self.request.to_string()
    }
}

/// A new name for a message, in the form that it wants.
fn message_id() -> String {
    let part = || RandomState::new().build_hasher().finish();
    let (high, low) = (part(), part());
    format!(
        "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
        high >> 32,
        (high >> 16) & 0xFFFF,
        high & 0xFFF,
        ((low >> 48) & 0x3FFF) | 0x8000,
        low & 0xFFFF_FFFF_FFFF
    )
}

impl ProgramDriver for Claude {
    fn tell(&mut self, text: &str) -> ProgramStep {
        let id = message_id();
        let line = json!({
            "type": "user",
            "uuid": id,
            "message": { "role": "user", "content": text },
        });
        self.unanswered.insert(id);
        ProgramStep::default().with_input(line.to_string())
    }

    fn read(&mut self, line: &str) -> ProgramStep {
        let step = ProgramStep::default();
        if line.trim().is_empty() {
            return step;
        }
        let Some(said) = object(line) else {
            return step.with_news(ProgramNews::Failed(format!(
                "Claude Code wrote something that is not JSON: {}",
                line.chars().take(200).collect::<String>()
            )));
        };
        let step = self.named(&said, step);
        // What an agent of its own does is part of the call that started it.
        if !said["parent_tool_use_id"].is_null() {
            return step;
        }
        match said["type"].as_str() {
            Some("assistant") => self.said(&said, step),
            Some("user") => ended(&said, step),
            Some("result") => self.result(&said, step),
            Some("rate_limit_event") => {
                let limit = &said["rate_limit_info"];
                self.until = limit["resetsAt"]
                    .as_u64()
                    .filter(|_| limit["status"] == "rejected");
                step
            }
            _ => step,
        }
    }

    fn read_side(&mut self, line: &str) -> ProgramStep {
        let step = ProgramStep::default();
        let Some(call) = object(line) else {
            return step;
        };
        let params = &call["params"];
        match call["method"].as_str() {
            Some("notifications/cancelled") => {
                let request = params["requestId"].to_string();
                let waited = self.asked.len();
                self.asked.retain(|asked| asked.id() != request);
                match self.asked.len() < waited {
                    true => step.with_news(ProgramNews::Withdrew(request)),
                    false => step,
                }
            }
            _ if call["id"].is_null() => step,
            Some("initialize") => step.with_side(reply(
                &call["id"],
                json!({
                    "protocolVersion": params["protocolVersion"],
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": SERVER, "version": env!("CARGO_PKG_VERSION") },
                }),
            )),
            Some("ping") => step.with_side(reply(&call["id"], json!({}))),
            Some("tools/list") => step.with_side(reply(
                &call["id"],
                json!({ "tools": [{
                    "name": TOOL,
                    "description": "Asks the user whether a tool may be used.",
                    "inputSchema": { "type": "object" },
                }] }),
            )),
            Some("tools/call") => self.asks(&call["id"], &params["arguments"], step),
            _ => {
                let error = json!({ "code": -32601, "message": "there is no such method" });
                let refused = json!({ "jsonrpc": "2.0", "id": call["id"], "error": error });
                step.with_side(refused.to_string())
            }
        }
    }

    fn answer(&mut self, id: &str, answer: std::result::Result<(), String>) -> ProgramStep {
        let step = ProgramStep::default();
        let Some(at) = self.asked.iter().position(|asked| asked.id() == id) else {
            return step;
        };
        let asked = self.asked.remove(at);
        step.with_side(match answer {
            Ok(()) => decided(
                &asked.request,
                json!({ "behavior": "allow", "updatedInput": asked.input }),
            ),
            Err(why) => refuse(&asked.request, &why),
        })
    }
}

impl Claude {
    /// Note the conversation that `said` is part of.
    fn named(&mut self, said: &Value, step: ProgramStep) -> ProgramStep {
        // Hooks of the owner can write before there is a conversation to go on with.
        let is_part = matches!(said["type"].as_str(), Some("assistant" | "result" | "user"))
            || said["subtype"] == "init";
        match said["session_id"].as_str() {
            Some(id) if is_part && self.session.as_deref() != Some(id) => {
                self.session = Some(id.to_owned());
                step.with_news(ProgramNews::Session(id.to_owned()))
            }
            _ => step,
        }
    }

    fn said(&mut self, said: &Value, mut step: ProgramStep) -> ProgramStep {
        self.limited = said["error"] == "rate_limit";
        // It says why it cannot go on as if its model had, and again in its result.
        if !said["error"].is_null() {
            return step;
        }
        for block in said["message"]["content"].as_array().into_iter().flatten() {
            match block["type"].as_str() {
                Some("text") => {
                    let text = block["text"].as_str().unwrap_or_default();
                    if !text.trim().is_empty() {
                        step = step.with_news(ProgramNews::Said(text.to_owned()));
                    }
                }
                Some("tool_use") => {
                    let tool = block["name"].as_str().unwrap_or_default();
                    let (what, about) = self.spelled(tool, &block["input"]);
                    step = step.with_news(ProgramNews::Began {
                        id: block["id"].as_str().unwrap_or_default().to_owned(),
                        what,
                        about,
                    });
                }
                _ => {}
            }
        }
        step
    }

    /// What a use of `tool` is, and the same in a few words.
    fn spelled(&self, tool: &str, input: &Value) -> (String, String) {
        let text = |name: &str| input[name].as_str().map(str::to_owned);
        let file = || {
            ["file_path", "notebook_path"]
                .iter()
                .find_map(|name| text(name))
                .map(|path| below(&self.cwd, &path))
        };
        let (doing, on) = match tool {
            "Bash" => {
                let about = text("description").unwrap_or_default();
                return (text("command").unwrap_or_default(), about);
            }
            "Read" => ("Reading", file()),
            "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => ("Editing", file()),
            "Grep" | "Glob" => ("Looking for", text("pattern")),
            "WebFetch" => ("Reading", text("url")),
            "WebSearch" => ("Searching for", text("query")),
            "Task" | "Agent" => ("Waiting for an agent:", text("description")),
            _ => ("", None),
        };
        match on {
            Some(on) => (format!("{tool} {on}"), format!("{doing} {on}")),
            None => (tool.to_owned(), format!("Using {tool}")),
        }
    }

    fn result(&mut self, said: &Value, mut step: ProgramStep) -> ProgramStep {
        let usage = &said["usage"];
        let count = |name: &str| usage[name].as_u64().unwrap_or_default();
        let input = count("input_tokens")
            .saturating_add(count("cache_creation_input_tokens"))
            .saturating_add(count("cache_read_input_tokens"));
        let output = count("output_tokens");
        if input > 0 || output > 0 {
            step = step.with_news(ProgramNews::Used { input, output });
        }
        let text = said["result"].as_str().unwrap_or_default().trim();
        if said["is_error"] == true {
            let errors = said["errors"].as_array().into_iter().flatten();
            let errors: Vec<&str> = errors.filter_map(Value::as_str).collect();
            let why = match (text, errors.join("; ")) {
                ("", said) if said.is_empty() => "Claude Code could not go on".to_owned(),
                ("", said) => said,
                (text, _) => text.to_owned(),
            };
            let limited = self.limited || said["api_error_status"] == 429;
            return step.with_news(match limited {
                true => ProgramNews::Limited {
                    why,
                    until: self.until,
                },
                false => ProgramNews::Failed(why),
            });
        }
        match said["user_message_uuids"].as_array() {
            Some(answered) => {
                for id in answered.iter().filter_map(Value::as_str) {
                    self.unanswered.remove(id);
                }
            }
            None => self.unanswered.clear(),
        }
        if !self.unanswered.is_empty() {
            return step;
        }
        let answer = Some(text.to_owned()).filter(|text| !text.is_empty());
        step.with_news(ProgramNews::Done(answer))
    }

    /// It wants to know whether it may use a tool.
    fn asks(&mut self, request: &Value, asked: &Value, step: ProgramStep) -> ProgramStep {
        let input = asked["input"].clone();
        let tool = asked["tool_name"].as_str().unwrap_or_default();
        let text = |name: &str| input[name].as_str().map(str::to_owned);
        let mut reason = None;
        let wants = match tool {
            "AskUserQuestion" => return step.with_side(refuse(request, NO_ANSWERS)),
            "Bash" => {
                reason = text("description");
                ProgramWants::Run(text("command").unwrap_or_default())
            }
            "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => {
                let path = text("file_path").or_else(|| text("notebook_path"));
                let path = path.unwrap_or_default();
                ProgramWants::Edit(vec![below(&self.cwd, &path)])
            }
            _ => ProgramWants::Use {
                tool: tool.to_owned(),
                input: input.to_string(),
            },
        };
        let asked = Asked {
            request: request.clone(),
            input,
        };
        let question = ProgramQuestion::new(asked.id(), wants, reason);
        self.asked.push(asked);
        step.with_news(ProgramNews::Asks(question))
    }
}

/// What its tools gave back.
fn ended(said: &Value, mut step: ProgramStep) -> ProgramStep {
    for block in said["message"]["content"].as_array().into_iter().flatten() {
        if block["type"] != "tool_result" {
            continue;
        }
        let output = match &block["content"] {
            Value::String(text) => text.clone(),
            Value::Array(parts) => {
                let texts = parts.iter().filter_map(|part| part["text"].as_str());
                texts.collect::<Vec<_>>().join("\n")
            }
            _ => String::new(),
        };
        step = step.with_news(ProgramNews::Ended {
            id: block["tool_use_id"].as_str().unwrap_or_default().to_owned(),
            output,
            failed: block["is_error"] == true,
        });
    }
    step
}

fn reply(request: &Value, result: Value) -> String {
    json!({ "jsonrpc": "2.0", "id": request, "result": result }).to_string()
}

/// The answer to a question, which the tool gives as text.
fn decided(request: &Value, decision: Value) -> String {
    let text = decision.to_string();
    reply(
        request,
        json!({ "content": [{ "type": "text", "text": text }] }),
    )
}

fn refuse(request: &Value, why: &str) -> String {
    decided(request, json!({ "behavior": "deny", "message": why }))
}

#[cfg(test)]
mod tests;
