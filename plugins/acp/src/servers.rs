//! The MCP servers that an editor sends, as Servo takes them.

use servo_agent_plugin_sdk::protocol::connection::{GivenServer, ServerReached, ServersGiven};

use crate::acp::{McpServer, Named, Remote};
use crate::text;

pub(crate) fn given(servers: Vec<McpServer>) -> Vec<GivenServer> {
    let servers = servers.into_iter().filter_map(|server| match server {
        McpServer::Program {
            name,
            command,
            args,
            env,
        } => {
            let env = named(env);
            Some(GivenServer::new(
                name,
                ServerReached::Stdio { command, args, env },
            ))
        }
        McpServer::Remote {
            how,
            name,
            url,
            headers,
        } => {
            let headers = named(headers);
            let reached = match how {
                Remote::Http => ServerReached::Http { url, headers },
                Remote::Sse => ServerReached::Sse { url, headers },
            };
            Some(GivenServer::new(name, reached))
        }
        McpServer::Other {} => None,
    });
    servers.collect()
}

/// What the chat says of the servers, each with its command and what runs or where it is, or
/// with why it is left out.
pub(crate) fn said(given: &ServersGiven) -> Option<String> {
    if given.waits {
        return Some("The editor's MCP servers are there once this turn is over.".to_owned());
    }
    let lines: Vec<String> = given
        .servers
        .iter()
        .map(|server| match &server.command {
            Some(command) => format!("- {}: {}", text::code(command), text::code(&server.detail)),
            None => format!(
                "- {} is left out: {}",
                text::code(&server.name),
                text::plain(&server.detail)
            ),
        })
        .collect();
    let lines = lines.join("\n");
    (!lines.is_empty()).then(|| format!("MCP servers:\n\n{lines}"))
}

fn named(values: Vec<Named>) -> std::collections::BTreeMap<String, String> {
    let values = values.into_iter();
    values.map(|value| (value.name, value.value)).collect()
}

#[cfg(test)]
mod tests;
