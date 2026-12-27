//! The resources of the servers as names after an `@`, such as `@docs:guide://money`.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use rmcp::model::ResourceContents;
use servo_agent_sdk::{Completion, Completions, Error, NameSource, Reference, Result};

use crate::connection::{Connections, Server};
use crate::escape::{escape, escape_line};
use crate::offers::{Offers, ResourceInfo};
use crate::render::{bytes_of, size_text};

/// The most rows one question is answered with.
const ROWS: usize = 50;

/// Names `<server>:<address>`.
pub(crate) struct Resources {
    connections: Arc<Connections>,
}

impl Resources {
    pub(crate) fn new(connections: Arc<Connections>) -> Self {
        Self { connections }
    }

    /// The server that `name` starts with, and what follows its colon.
    fn split<'a>(&self, name: &'a str) -> Option<(Arc<Server>, &'a str)> {
        let (server, address) = name.split_once(':')?;
        let server = self.connections.get(server)?;
        server.entry().approved.then_some((server, address))
    }

    /// The rows for what is typed after a server's colon.
    fn of_server(&self, server: &Arc<Server>, typed: &str) -> Completions {
        let cwd = self
            .connections
            .cwd_or(&std::env::current_dir().unwrap_or_default());
        // Typing its name is what a server waits for to be started.
        let unknown = server.unknown();
        if unknown {
            server.wake(cwd.clone());
        }
        let offers = server.offers();
        let mut rows = matching(server.name(), &offers, typed);
        let mut reading = unknown;
        for template in offers.resources.iter().filter(|resource| resource.template) {
            let Some(place) = place(&template.uri, typed) else {
                continue;
            };
            let Place {
                before,
                name,
                value,
                given,
            } = place;
            match server.suggestions(cwd.clone(), &template.uri, name, value, given) {
                Some(values) => rows.extend(
                    values
                        .into_iter()
                        .filter(|value| nameable(value))
                        .map(|value| {
                            let address = format!("{}:{before}{value}", server.name());
                            Completion::new(address, detail(server.name(), template))
                                .with_label(escape_line(&value))
                        }),
                ),
                None => reading = true,
            }
        }
        rows.truncate(ROWS);
        Completions::new(rows).with_reading(reading)
    }
}

#[async_trait]
impl NameSource for Resources {
    fn id(&self) -> &str {
        "mcp"
    }

    fn holds(&self, name: &str, _quoted: bool) -> bool {
        self.split(name).is_some()
    }

    async fn complete(&self, typed: &str) -> Completions {
        if let Some((server, typed)) = self.split(typed) {
            return self.of_server(&server, typed);
        }
        let mut rows = Vec::new();
        for server in self.connections.approved() {
            let offers = server.offers();
            if offers.resources.is_empty() {
                continue;
            }
            if !typed.is_empty() && server.name().starts_with(&typed.to_lowercase()) {
                rows.push(Completion::new(
                    format!("{}:", server.name()),
                    "Resources of this MCP server",
                ));
            }
            rows.extend(matching(server.name(), &offers, typed));
        }
        rows.truncate(ROWS);
        Completions::new(rows)
    }

    async fn resolve(&self, name: &str) -> Result<Option<Reference>> {
        let (server, address) = self
            .split(name)
            .ok_or_else(|| Error::Invalid(format!("{name} names no MCP server")))?;
        if address.is_empty() {
            return Err(Error::Invalid(format!(
                "it names no resource of the {} server",
                server.name()
            )));
        }
        let cwd = self
            .connections
            .cwd_or(&std::env::current_dir().unwrap_or_default());
        let answer = server.read(&cwd, address).await?;
        let offers = server.offers();
        let title = offers.resource(address).map(ResourceInfo::label);
        let contents = &answer.contents;
        Ok(Some(reference(server.name(), address, title, contents)))
    }
}

/// Whether an address can be typed after an `@` as it is.
pub(crate) fn nameable(address: &str) -> bool {
    !address.is_empty()
        && !address.chars().any(|c| {
            c.is_control() || matches!(c, '"' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

/// The resources whose address, name, or title holds `typed`, those that start with it first.
fn matching(server: &str, offers: &Offers, typed: &str) -> Vec<Completion> {
    let typed = typed.to_lowercase();
    let mut found: Vec<(bool, &ResourceInfo)> = offers
        .resources
        .iter()
        .filter(|resource| nameable(resource.fixed_part()) || resource.template)
        .filter_map(|resource| {
            let texts = [resource.fixed_part(), &resource.name, resource.label()];
            let texts = texts.map(str::to_lowercase);
            // The whole of a template's fixed part is typed: what follows is suggested.
            if resource.template && texts[0] == typed && !typed.is_empty() {
                return None;
            }
            let starts = texts.iter().any(|text| text.starts_with(&typed));
            (starts || texts.iter().any(|text| text.contains(&typed))).then_some((starts, resource))
        })
        .collect();
    found.sort_by_key(|(starts, _)| !starts);
    let rows = found.into_iter().map(|(_, resource)| {
        Completion::new(
            format!("{server}:{}", resource.fixed_part()),
            detail(server, resource),
        )
        .with_label(escape_line(resource.label()))
    });
    rows.collect()
}

/// What a row says beside a resource's title.
fn detail(server: &str, resource: &ResourceInfo) -> String {
    let first = resource
        .description
        .lines()
        .find(|line| !line.trim().is_empty());
    match first {
        Some(line) => format!("{server}: {}", escape_line(line)),
        None => format!("{server}: {}", escape_line(&resource.uri)),
    }
}

/// The place in an address that is being typed.
#[derive(Debug, PartialEq, Eq)]
struct Place<'a> {
    /// The address up to it.
    before: &'a str,
    /// What the template calls it.
    name: &'a str,
    /// What is typed of it.
    value: &'a str,
    /// The places before it, filled in.
    given: HashMap<String, String>,
}

/// Where in the address `template` a person is who has typed `typed`, when that is one of its
/// places. Only the plain `{name}` and `{+name}` are followed; for any other the person types
/// the address without suggestions.
fn place<'a>(template: &'a str, typed: &'a str) -> Option<Place<'a>> {
    let mut given = HashMap::new();
    let mut template = template;
    let mut at = 0;
    loop {
        let (fixed, after) = template.split_once('{')?;
        at += typed[at..].starts_with(fixed).then_some(fixed.len())?;
        let (name, after) = after.split_once('}')?;
        let name = name.strip_prefix('+').unwrap_or(name);
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
        if name.is_empty() || !name.chars().all(plain) {
            return None;
        }
        let next = after.split('{').next().unwrap_or_default();
        let ends = (!next.is_empty()).then(|| typed[at..].find(next)).flatten();
        let Some(ends) = ends else {
            return Some(Place {
                before: &typed[..at],
                name,
                value: &typed[at..],
                given,
            });
        };
        given.insert(name.to_owned(), typed[at..at + ends].to_owned());
        at += ends;
        template = after;
    }
}

/// The block that stands for a resource, before what it holds.
pub(crate) fn named(server: &str, uri: &str, title: Option<&str>) -> Reference {
    let mut reference = Reference::new("resource")
        .with_attribute("server", server)
        .with_attribute("uri", escape_line(uri));
    if let Some(title) = title.filter(|title| *title != uri) {
        reference = reference.with_attribute("title", escape_line(title));
    }
    reference
}

/// The resource at `uri` with the text it holds. What is not text is named with its size.
pub(crate) fn reference(
    server: &str,
    uri: &str,
    title: Option<&str>,
    contents: &[ResourceContents],
) -> Reference {
    let named = named(server, uri, title);
    if let [
        ResourceContents::BlobResourceContents {
            mime_type, blob, ..
        },
    ] = contents
    {
        let mime_type = mime_type.as_deref().unwrap_or("binary data");
        return named
            .with_attribute("type", escape_line(mime_type))
            .with_attribute("size", size_text(bytes_of(blob)));
    }
    named.with_body(Some(text(contents)))
}

/// What a resource holds, as text.
pub(crate) fn text(contents: &[ResourceContents]) -> String {
    let parts = contents.iter().map(|part| match part {
        ResourceContents::TextResourceContents { text, .. } => escape(text).into_owned(),
        ResourceContents::BlobResourceContents {
            mime_type, blob, ..
        } => unread(mime_type.as_deref().unwrap_or("binary data"), blob),
        _ => "[something Servo cannot read]".to_owned(),
    });
    parts.collect::<Vec<_>>().join("\n\n")
}

/// What stands for data that is not text.
pub(crate) fn unread(mime_type: &str, data: &str) -> String {
    format!(
        "[{}, {}, not read]",
        escape_line(mime_type),
        size_text(bytes_of(data))
    )
}

/// The address that a server gives for what it sent.
pub(crate) fn uri_of(contents: &ResourceContents) -> Option<&str> {
    match contents {
        ResourceContents::TextResourceContents { uri, .. }
        | ResourceContents::BlobResourceContents { uri, .. } => Some(uri),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
