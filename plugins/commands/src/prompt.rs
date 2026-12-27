//! The text of a system prompt, by the contribution that wrote each part.

use servo_agent_sdk::PromptSection;

/// `text` cut before each of `sections`, each piece with the id of its section:
/// one under the other they are the lines of `text` again. Sections that do not
/// each begin a line of it, in order, name nothing. `servo session inspect` has
/// its own copy, because this crate depends on the SDK alone.
pub(crate) fn pieces<'a>(
    text: &'a str,
    sections: &'a [PromptSection],
) -> Vec<(Option<&'a str>, &'a str)> {
    let whole = vec![(None, text)];
    let mut pieces = Vec::with_capacity(sections.len() + 1);
    let (mut from, mut id) = (0, None);
    for section in sections {
        if section.start > from || id.is_some() {
            let before = text.get(from..section.start);
            let Some(before) = before.and_then(|piece| piece.strip_suffix('\n')) else {
                return whole;
            };
            pieces.push((id, before));
        }
        (from, id) = (section.start, Some(section.id.as_str()));
    }
    let Some(rest) = text.get(from..) else {
        return whole;
    };
    pieces.push((id, rest));
    pieces
}

#[cfg(test)]
mod tests;
