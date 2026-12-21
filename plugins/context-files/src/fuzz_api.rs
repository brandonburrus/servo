//! Pure parser entry points for the out-of-workspace fuzz crate.
//!
//! Compiled only with the default-off `fuzz` feature. Each function calls the
//! production parser the plugin uses.

/// Parse one rule document under the selected front-matter convention.
///
/// `copilot` selects Copilot `applyTo` rules; otherwise Cursor `globs` rules
/// are parsed. Returns the parsed mode's debug form, the trimmed body, and
/// the front-matter byte count.
///
/// # Errors
///
/// Returns the parser refusal for broken front matter or invalid globs.
pub fn parse_rule(data: &[u8], copilot: bool) -> Result<(String, String, usize), String> {
    crate::rules::fuzz_parse(&String::from_utf8_lossy(data), copilot)
}

/// Cap and render a piece of context-file text.
///
/// The first two bytes select token and line limits; the rest is the body.
#[must_use]
pub fn render_excerpt(data: &[u8]) -> String {
    let Some((&first, rest)) = data.split_first() else {
        return String::new();
    };
    let Some((&second, body)) = rest.split_first() else {
        return String::new();
    };
    let tokens = usize::from(first) + 1;
    let lines = usize::from(second) + 1;
    crate::files::fuzz_excerpt(&String::from_utf8_lossy(body), tokens, lines, "AGENTS.md")
}
