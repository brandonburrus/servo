//! A message of the editor as Servo sends it.

use crate::acp::Content;

/// What the editor sent, in one text.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Message {
    pub(crate) text: String,
    /// What the owner wrote of it, when that is not all: nobody typed the text of a file.
    pub(crate) typed: Option<String>,
    pub(crate) images: Vec<Image>,
    /// Whether it is only text, so that it can be a command.
    pub(crate) is_plain: bool,
    /// What could not be sent.
    pub(crate) left_out: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Image {
    pub(crate) name: String,
    pub(crate) data_b64: String,
}

pub(crate) fn message(parts: Vec<Content>) -> Message {
    let mut message = Message {
        is_plain: true,
        ..Message::default()
    };
    let mut typed = String::new();
    // The files whose text is in the message, after what the owner wrote.
    let mut files = String::new();
    for part in parts {
        match part {
            Content::Text { text } => {
                message.text.push_str(&text);
                typed.push_str(&text);
                continue;
            }
            Content::ResourceLink { uri, .. } => message.text.push_str(&named(&uri)),
            Content::Resource { resource } => {
                let name = named(&resource.uri);
                match resource.text {
                    Some(text) => {
                        message.text.push_str(&name);
                        let text = crate::text::block(&text, "");
                        files.push_str(&format!("\n\n{name}:\n{text}"));
                    }
                    None => message.left_out.push(format!("{name} is not text")),
                }
            }
            Content::Image {
                data,
                mime_type,
                uri,
            } => {
                let kind = mime_type.strip_prefix("image/").unwrap_or("png");
                let own = uri.as_deref().map(named);
                let own = own.as_deref().and_then(|path| path.rsplit('/').next());
                let count = message.images.len() + 1;
                message.images.push(Image {
                    name: own
                        .filter(|name| name.contains('.'))
                        .map_or_else(|| format!("image-{count}.{kind}"), str::to_owned),
                    data_b64: data,
                });
            }
            Content::Unknown => message
                .left_out
                .push("Servo cannot read a part of it, such as a recording".to_owned()),
        }
        message.is_plain = false;
    }
    message.text.push_str(&files);
    message.typed = (message.text != typed).then_some(typed);
    message
}

/// The path that `uri` names, with the lines after it, or `uri` when it is no file.
fn named(uri: &str) -> String {
    let Some(rest) = uri.strip_prefix("file://") else {
        return uri.to_owned();
    };
    // Nothing or a host stands before the path.
    let path = rest.find('/').map_or(rest, |at| &rest[at..]);
    let (path, lines) = match path.split_once('#') {
        Some((path, lines)) => (path, Some(lines)),
        None => (path, None),
    };
    let path = decoded(path);
    match lines.filter(|lines| !lines.is_empty()) {
        Some(lines) => format!("{path}#{lines}"),
        None => path,
    }
}

/// `text` with each `%` and its two digits read as the byte they stand for.
fn decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let digits = (bytes[at] == b'%').then(|| text.get(at + 1..at + 3));
        let byte = digits
            .flatten()
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        out.push(byte.unwrap_or(bytes[at]));
        at += if byte.is_some() { 3 } else { 1 };
    }
    // Another encoding than UTF-8 names nothing that could be shown.
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

#[cfg(test)]
mod tests;
