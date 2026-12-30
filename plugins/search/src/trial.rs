//! Exa's free trial: the one request that it takes, and the ways it answers.
//!
//! It is Exa's MCP server, which takes a call without a key and without a session.

use serde_json::{Value, json};

use crate::arguments::Query;
use crate::http::Failure;
use crate::services::{self, EXCERPT, Request, Sends, Service, put_hosts, start};
use crate::text::Found;

/// The server lists this tool only when it is asked for.
const FILTERED: &str = "/mcp?tools=web_search_advanced_exa";
const LIMITED: &str = "ai.exa/rateLimited";
const NOTHING: &str = "No search results found.";

pub(crate) fn request(query: &Query) -> Request {
    let filtered = query.since.is_some() || !query.sites.is_empty() || !query.excluded.is_empty();
    let (path, name, arguments) = if filtered {
        let mut arguments = json!({
            "query": query.words,
            "numResults": query.limit,
            "enableHighlights": true,
            "highlightsMaxCharacters": EXCERPT,
        });
        put_hosts(&mut arguments, query, "includeDomains", "excludeDomains");
        if let Some(since) = query.since {
            arguments["startPublishedDate"] = start(since).into();
        }
        (FILTERED, "web_search_advanced_exa", arguments)
    } else {
        let arguments = json!({
            "query": query.words,
            "numResults": query.limit,
            // It asks for one, and gets the same for everybody.
            "objective": "Find web pages that match the query.",
        });
        ("/mcp", "web_search_exa", arguments)
    };
    Request {
        path,
        key: None,
        sends: Sends::Json(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments },
        })),
        is_page: false,
    }
}

/// The results in the body of a reply with the status 200, at most `limit`.
pub(crate) fn results(body: &[u8], limit: usize) -> Result<Vec<Found>, Failure> {
    let unread = || Failure::NoAnswer("its reply could not be read".to_owned());
    let result = result(body).ok_or_else(unread)?;
    let is = |value: Option<&Value>| value.and_then(Value::as_bool).unwrap_or_default();
    if is(result.get("isError")) {
        let meta = result.get("_meta");
        return Err(match is(meta.and_then(|meta| meta.get(LIMITED))) {
            true => Failure::Limit,
            // What it says is a stranger's text, so nobody is told it.
            false => Failure::NoAnswer("it answered with an error".to_owned()),
        });
    }
    let text = result.pointer("/content/0/text").and_then(Value::as_str);
    let text = text.ok_or_else(unread)?;
    let found = match serde_json::from_str(text) {
        Ok(reply) => services::results(Service::Trial, &reply, limit),
        Err(_) => as_text(text, limit).or_else(|| text.contains(NOTHING).then(Vec::new)),
    };
    found.ok_or_else(unread)
}

/// The result of the call, from a body that is one message or a stream of events with it.
fn result(body: &[u8]) -> Option<Value> {
    let text = std::str::from_utf8(body).ok()?;
    let read = |text: &str| {
        let mut message: Value = serde_json::from_str(text).ok()?;
        message.get_mut("result").map(Value::take)
    };
    read(text).or_else(|| {
        let mut lines = text.lines();
        lines.find_map(|line| read(line.strip_prefix("data:")?))
    })
}

/// The results in a text of blocks. An excerpt can hold what separates them, so only a block
/// that starts as each does is one of its own.
fn as_text(text: &str, limit: usize) -> Option<Vec<Found>> {
    let mut blocks: Vec<String> = Vec::new();
    for block in text.split("\n\n---\n\n") {
        let starts = block.starts_with("Title: ") && block.contains("\nURL: ");
        match blocks.last_mut() {
            Some(last) if !starts => {
                last.push('\n');
                last.push_str(block);
            }
            _ => blocks.push(block.to_owned()),
        }
    }
    // A notice of the server's can come before the first.
    let first = blocks.first_mut()?;
    if !first.starts_with("Title: ") {
        let at = first.find("\nTitle: ")?;
        first.drain(..=at);
    }
    let read = |block: &String| {
        let mut lines = block.lines();
        let title = lines.next()?.strip_prefix("Title: ")?;
        let url = lines.next()?.strip_prefix("URL: ")?;
        let mut date = None;
        let mut excerpt = String::new();
        while let Some(line) = lines.next() {
            if let Some(day) = line.strip_prefix("Published: ") {
                date = Some(day);
            } else if let Some(start) = line
                .strip_prefix("Highlights:")
                .or_else(|| line.strip_prefix("Text: "))
            {
                excerpt.push_str(start);
                for line in lines.by_ref() {
                    excerpt.push('\n');
                    excerpt.push_str(line);
                }
            }
        }
        let title = if title == "N/A" { "" } else { title };
        Found::new(title, url, date, &excerpt)
    };
    let found: Vec<_> = blocks.iter().filter_map(read).take(limit).collect();
    Some(found)
}

#[cfg(test)]
mod tests;
