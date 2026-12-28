//! Pure entry points for the out-of-workspace fuzz crate.
//!
//! These are compiled only with the default-off `fuzz` feature. Each function
//! calls the same parser or encoder the product uses; nothing here duplicates
//! the logic under test.

pub use crate::permissions::LineCheck;

/// Feed one chunk to the Chat Completions SSE parser.
///
/// Returns the complete event boundary the parser finds, if any, and the data
/// payload decoded from the whole buffer.
#[must_use]
pub fn sse(buffer: &[u8]) -> (Option<usize>, Option<String>) {
    crate::provider::fuzz_sse(buffer)
}

/// Render a shell result from arbitrary bytes and return the encoded block.
///
/// The shipped shell framing neutralises closing tags in output and escapes a
/// command's quotes and angle brackets before wrapping both in a `shell` block.
#[must_use]
pub fn shell_sentinel(data: &[u8]) -> String {
    let text = String::from_utf8_lossy(data);
    let command = crate::fold::neutralised(&text);
    crate::fold::shell_message_text(
        &command,
        Some(0),
        None,
        false,
        false,
        1,
        &text.replace('\0', ""),
    )
}

/// Apply one set or unset edit to a JSONC document, returning the new text.
///
/// The first byte chooses whether the edit sets or unsets; the rest is the
/// document. The key is fixed so every call exercises both create and replace.
///
/// # Errors
///
/// Returns the edit refusal when the document cannot be edited.
pub fn jsonc_edit(data: &[u8]) -> Result<String, String> {
    let (mode, rest) = data.split_first().ok_or_else(|| "empty input".to_owned())?;
    let text = String::from_utf8_lossy(rest);
    let key = vec!["tui".to_owned(), "bash_verbosity".to_owned()];
    let value = serde_json::json!({"a": [1, true, null, "quote\"x"]});
    if *mode % 2 == 0 {
        crate::config::fuzz_jsonc_edit(&text, &key, Some(&value))
    } else {
        crate::config::fuzz_jsonc_edit(&text, &key, None)
    }
}

/// Parse a JSONC document without editing it.
///
/// # Errors
///
/// Returns the parse error for invalid JSONC.
pub fn jsonc_parse(data: &[u8]) -> Result<String, String> {
    crate::config::fuzz_jsonc_parse(&String::from_utf8_lossy(data))
}

/// Parse a log with a possibly torn tail.
///
/// Returns the number of complete events read and the count of dropped trailing
/// bytes.
///
/// # Errors
///
/// Returns an error for a complete line that is corrupt or out of sequence.
pub fn torn_tail(data: &[u8]) -> Result<(usize, u64), String> {
    crate::store::fuzz_torn_tail(data)
}

/// Read whatever is in the folder `root` as an Agent Plugin, and hash it.
///
/// # Panics
///
/// When the name it comes to is not a valid one.
pub fn package(root: &std::path::Path) {
    crate::packages::fuzz::read(root);
}

/// Take `source` as what the owner typed to install an Agent Plugin.
///
/// # Panics
///
/// When it comes to an address that is not `https`.
pub fn package_source(source: &str) {
    crate::packages::fuzz::source(source);
}
