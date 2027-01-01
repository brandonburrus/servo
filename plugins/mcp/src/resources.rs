//! What is made of the resources that servers send: the block that stands for one in a
//! message that a prompt makes, and the text that the model or the person reads.

use rmcp::model::ResourceContents;
use servo_agent_plugin_sdk::Reference;

use crate::escape::{escape, escape_line};
use crate::pictures::{Seen, is_picture};
use crate::render::{bytes_of, size_text};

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
    named.with_body(Some(text(contents, &[])))
}

/// What a resource holds, as text, with what `seen` says became of each picture in it.
pub(crate) fn text(contents: &[ResourceContents], seen: &[Seen]) -> String {
    let mut seen = seen.iter();
    let parts = contents.iter().map(|part| match part {
        ResourceContents::TextResourceContents { text, .. } => escape(text).into_owned(),
        ResourceContents::BlobResourceContents {
            mime_type, blob, ..
        } => {
            let seen = is_picture(mime_type.as_deref())
                .then(|| seen.next())
                .flatten();
            let became = match seen {
                Some(Seen::Shown(number)) => format!("picture {number}"),
                Some(Seen::Not(why)) => format!("not shown: {why}"),
                None => "not read".to_owned(),
            };
            sized(mime_type.as_deref().unwrap_or("binary data"), blob, &became)
        }
        _ => "[something Servo cannot read]".to_owned(),
    });
    parts.collect::<Vec<_>>().join("\n\n")
}

/// What stands for data that is not text.
pub(crate) fn unread(mime_type: &str, data: &str) -> String {
    sized(mime_type, data, "not read")
}

fn sized(mime_type: &str, data: &str, became: &str) -> String {
    format!(
        "[{}, {}, {became}]",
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
