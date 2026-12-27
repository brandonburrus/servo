//! What happened beside a step: hooks that ran, hosts the sandbox blocked, and the Servo
//! commands that a script called.

use servo_agent_sdk::{EventPayload, HookPoint, InspectedStep, PagePart, Role};

use super::figures::{many, time};
use super::sheets::toned;

/// The record of a host that a command was kept from.
const NETWORK_DENIED: &str = "network.denied";
/// Why, in the words of the sandbox, when no rule names the host.
const NOT_ALLOWED: &str = "not on allowlist";

/// Whether `name` is one of the hooks of the person's config, and not a plugin.
pub(super) fn is_handler(name: &str) -> bool {
    ["command#", "http#"]
        .iter()
        .any(|kind| name.starts_with(kind))
}

/// The hook that refused the command of `step`: its name, how long it took, and why.
pub(super) fn refused_by(step: &InspectedStep) -> Option<(&str, u64, Option<&str>)> {
    let vetoed = step.events.iter().find_map(|event| match &event.payload {
        EventPayload::ToolVetoed { plugin, .. } => Some(plugin),
        _ => None,
    })?;
    step.events.iter().find_map(|event| match &event.payload {
        EventPayload::HookCompleted {
            event: HookPoint::ToolBefore,
            handler,
            outcome,
            duration_ms,
            reason,
        } if outcome == "denied" && handler == vetoed => {
            Some((handler.as_str(), *duration_ms, reason.as_deref()))
        }
        _ => None,
    })
}

/// The hooks that ran at `step`, apart from one that refused it.
pub(super) fn hooks(step: &InspectedStep) -> Vec<PagePart> {
    let refused = refused_by(step).is_some();
    let ran: Vec<PagePart> = step
        .events
        .iter()
        .filter_map(|event| match &event.payload {
            EventPayload::HookCompleted {
                event: point,
                handler,
                outcome,
                duration_ms,
                reason,
            } if !(refused && outcome == "denied") => {
                let mut said = format!("{handler}, {}", time(*duration_ms));
                if outcome != "continued" {
                    said = format!("{said}, {outcome}");
                }
                if let Some(reason) = reason {
                    said = format!("{said}: {reason}");
                }
                Some(PagePart::Field {
                    name: when(*point),
                    value: said,
                    tone: match outcome.as_str() {
                        "error" | "timeout" => Role::Alert,
                        "stopped" | "denied" => Role::Warn,
                        _ => Role::Prose,
                    },
                })
            }
            _ => None,
        })
        .collect();
    if ran.is_empty() {
        return ran;
    }
    let count = format!("{} ran", ran.len());
    let mut parts = vec![PagePart::heading_with("Hooks", count, Role::Prose)];
    parts.extend(ran);
    parts
}

/// When the hooks at `point` run, in a word or two.
fn when(point: HookPoint) -> String {
    let said = match point {
        HookPoint::ToolBefore => "Before",
        HookPoint::ToolAfter => "After",
        HookPoint::PermissionRequest => "Question",
        HookPoint::UserMessage => "Message",
        HookPoint::TurnStart => "Turn start",
        HookPoint::TurnEnd => "Turn end",
        point => return point.to_string(),
    };
    said.to_owned()
}

/// The hosts the command of `step` was kept from, each with why.
fn hosts(step: &InspectedStep) -> Vec<(String, &str)> {
    let mut hosts: Vec<(String, &str)> = Vec::new();
    for event in &step.events {
        let EventPayload::PluginEvent { kind, data, .. } = &event.payload else {
            continue;
        };
        if kind != NETWORK_DENIED {
            continue;
        }
        let text = |name: &str| data.get(name).and_then(serde_json::Value::as_str);
        let mut host = text("host").unwrap_or("unknown").to_owned();
        if let Some(port) = data.get("port").and_then(serde_json::Value::as_u64) {
            host = format!("{host}, port {port}");
        }
        // A command that tries again is refused again.
        if !hosts.iter().any(|(known, _)| *known == host) {
            hosts.push((host, text("reason").unwrap_or_default()));
        }
    }
    hosts
}

/// How many hosts the command of `step` was kept from.
pub(super) fn blocked(step: &InspectedStep) -> usize {
    hosts(step).len()
}

pub(super) fn blocked_details(step: &InspectedStep) -> Vec<PagePart> {
    let hosts = hosts(step);
    if hosts.is_empty() {
        return Vec::new();
    }
    let mut parts = vec![toned("Blocked by the sandbox", Role::Warn)];
    for (host, why) in &hosts {
        parts.push(PagePart::field("Host", host.as_str()));
        parts.push(PagePart::field(
            "Why",
            match *why {
                NOT_ALLOWED => "It is not on the allowlist",
                why => why,
            },
        ));
    }
    if hosts.iter().any(|(_, why)| *why == NOT_ALLOWED) {
        parts.push(PagePart::note(
            "To let commands reach a host, add it to `sandbox.network.allow` in your config.",
        ));
    }
    parts
}

/// A Servo command that ran inside the command of a step.
pub(super) struct Called {
    line: String,
    /// Its exit code and how long it took, once it ended.
    came: Option<(i32, u64)>,
}

/// The Servo commands that the command of `step` called. One that is all of the command is
/// not listed, because the step itself says everything about it.
pub(super) fn calls(step: &InspectedStep, line: Option<&str>) -> Vec<Called> {
    let mut calls: Vec<(&servo_agent_sdk::InvocationId, Called)> = Vec::new();
    for event in &step.events {
        match &event.payload {
            EventPayload::CommandInvoked {
                invocation_id,
                name,
                argv,
                ..
            } => {
                let words = std::iter::once(name).chain(argv).map(|word| spelled(word));
                calls.push((
                    invocation_id,
                    Called {
                        line: words.collect::<Vec<_>>().join(" "),
                        came: None,
                    },
                ));
            }
            EventPayload::CommandFinished {
                invocation_id,
                exit_code,
                duration_ms,
            } => {
                if let Some((_, call)) = calls.iter_mut().find(|(id, _)| *id == invocation_id) {
                    call.came = Some((*exit_code, *duration_ms));
                }
            }
            _ => {}
        }
    }
    let alone = |call: &Called| {
        let name = call.line.split(' ').next().unwrap_or_default();
        let line = line.unwrap_or_default().trim();
        let script = line.contains(['\n', ';', '|', '&', '$', '`']);
        !script && line.split(' ').next() == Some(name)
    };
    match calls.as_slice() {
        [(_, only)] if alone(only) => Vec::new(),
        _ => calls.into_iter().map(|(_, call)| call).collect(),
    }
}

/// `word` as it would be typed.
fn spelled(word: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "-_./:=@,+%".contains(c);
    match !word.is_empty() && word.chars().all(plain) {
        true => word.to_owned(),
        false => format!("'{}'", word.replace('\'', "'\\''")),
    }
}

pub(super) fn called_details(calls: &[Called]) -> Vec<PagePart> {
    if calls.is_empty() {
        return Vec::new();
    }
    let bad = |call: &&Called| call.came.is_some_and(|(code, _)| code != 0);
    let mut said = many(calls.len() as u64, "Servo command");
    let failed = calls.iter().filter(bad).count();
    if failed > 0 {
        said = format!("{said}, {failed} failed");
    }
    let mut parts = vec![PagePart::heading_with("What it called", said, Role::Prose)];
    parts.extend(calls.iter().map(|call| {
        PagePart::text(match call.came {
            Some((0, took)) => format!("✓ {}  {}", call.line, time(took)),
            Some((code, took)) => {
                format!("✗ {}  exit {code}, {}", call.line, time(took))
            }
            None => format!("· {}  no result", call.line),
        })
    }));
    parts
}
