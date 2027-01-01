//! The pictures in what a server sends, shown to the model.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rmcp::model::{CallToolResult, ContentBlock, ResourceContents};
use servo_agent_plugin_sdk::{CommandIo, Picture};

use crate::escape::escape_line;
use crate::render::bytes_of;

/// The largest picture that is decoded, which is the most that a session takes.
const LARGEST: usize = 32 * 1024 * 1024;

/// What became of a picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Seen {
    /// The model sees it, at this place among the pictures of its `bash` call.
    Shown(usize),
    /// It does not, and why.
    Not(String),
}

/// One picture as it was sent: base64.
pub(crate) struct Sent<'a>(&'a str);

/// The pictures of a tool's result, in its order.
pub(crate) fn of_result(result: &CallToolResult) -> Vec<Sent<'_>> {
    let sent = result.content.iter().filter_map(|block| match block {
        ContentBlock::Image(image) => Some(Sent(&image.data)),
        ContentBlock::Resource(embedded) => of_resource(&embedded.resource),
        _ => None,
    });
    sent.collect()
}

/// The pictures of a resource, in its order.
pub(crate) fn of_contents(contents: &[ResourceContents]) -> Vec<Sent<'_>> {
    contents.iter().filter_map(of_resource).collect()
}

fn of_resource(contents: &ResourceContents) -> Option<Sent<'_>> {
    match contents {
        ResourceContents::BlobResourceContents {
            mime_type, blob, ..
        } if is_picture(mime_type.as_deref()) => Some(Sent(blob)),
        _ => None,
    }
}

/// Whether the server says that this is a picture. What it really is, its bytes say.
pub(crate) fn is_picture(mime_type: Option<&str>) -> bool {
    mime_type
        .and_then(|kind| kind.get(..6))
        .is_some_and(|kind| kind.eq_ignore_ascii_case("image/"))
}

/// Show the model each of `sent`, and say what became of it.
pub(crate) async fn show(sent: Vec<Sent<'_>>, io: &mut CommandIo) -> Vec<Seen> {
    let mut seen = Vec::with_capacity(sent.len());
    for (index, Sent(data)) in sent.into_iter().enumerate() {
        // Asked each time, because the call can end or be filled in between.
        let shown = match io.picture_refusal().map_or_else(|| decoded(data), Err) {
            Err(why) => Err(why),
            Ok(bytes) => {
                let picture = Picture::new(format!("picture-{}", index + 1), bytes);
                let shown = io.pictures(vec![picture]).await.pop();
                match shown {
                    Some(Ok(shown)) => Ok(shown.number),
                    Some(Err(error)) => Err(error.message().to_owned()),
                    None => Err("nothing came back".to_owned()),
                }
            }
        };
        seen.push(match shown {
            Ok(number) => Seen::Shown(number),
            Err(why) => Seen::Not(escape_line(&why)),
        });
    }
    seen
}

fn decoded(data: &str) -> Result<Vec<u8>, String> {
    if bytes_of(data) > LARGEST {
        return Err(format!("it is over {} MiB", LARGEST / (1024 * 1024)));
    }
    STANDARD
        .decode(data)
        .map_err(|_| "it is not valid base64".to_owned())
}

#[cfg(test)]
mod tests;
