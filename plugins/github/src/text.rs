//! What GitHub says, as it may be shown and sent: strangers wrote it.

use servo_agent_plugin_sdk::display_safe;

/// The most of a body that the model is given, in bytes.
pub(crate) const BODY_MAX: usize = 8 * 1024;
/// The longest title, in characters.
pub(crate) const TITLE_MAX: usize = 200;
/// The longest address, in bytes.
const URL_MAX: usize = 2 * 1024;

const CUT: char = '…';

/// `title` on one line, with nothing in it that changes how a line is drawn.
pub(crate) fn title(title: &str) -> String {
    let line: Vec<&str> = title.split_whitespace().collect();
    let line = line.join(" ");
    let clean = display_safe(&line);
    let clean = clean.trim();
    if clean.chars().count() <= TITLE_MAX {
        return clean.to_owned();
    }
    let kept = clean.chars().take(TITLE_MAX - 1);
    kept.chain(std::iter::once(CUT)).collect()
}

/// The start of `body` that the model is given, or `None` for one that says nothing.
pub(crate) fn body(body: &str) -> Option<String> {
    if body.trim().is_empty() {
        return None;
    }
    if body.len() <= BODY_MAX {
        return Some(body.to_owned());
    }
    let kept = body.floor_char_boundary(BODY_MAX - CUT.len_utf8());
    Some(format!("{}{CUT}", &body[..kept]))
}

/// `url`, if it is the address of a page.
pub(crate) fn url(url: &str) -> Option<&str> {
    let is_page = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .is_some_and(|rest| !rest.is_empty() && !rest.starts_with('/'));
    let plain = url.len() <= URL_MAX && url.bytes().all(|byte| byte.is_ascii_graphic());
    (is_page && plain).then_some(url)
}

#[cfg(test)]
mod tests;
