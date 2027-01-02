//! When the model hears of `image`.
//!
//! The index of commands in the prompt leaves it out: most sessions have no picture. The
//! model is told once a picture file is named in what it reads or runs.

use servo_agent_plugin_sdk::{ContentPart, Message};

/// What a model can do with a picture file, which says what it is told, once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hears {
    /// It can look at one and show it to the user.
    Both,
    /// It is an agent, whom no user looks at.
    View,
    /// It takes no pictures.
    Show,
}

impl Hears {
    pub(crate) const fn note(self) -> &'static str {
        match self {
            Self::Both => {
                "A picture file was named above. `image view <path>` shows you a PNG, JPEG, GIF, \
                 or WebP file, `image show <path>` shows it to the user, and `image --help` says \
                 more."
            }
            Self::View => {
                "A picture file was named above. `image view <path>` shows you a PNG, JPEG, GIF, \
                 or WebP file, and `image --help` says more."
            }
            Self::Show => {
                "A picture file was named above. `image show <path>` shows a PNG, JPEG, GIF, or \
                 WebP file to the user, and `image --help` says more."
            }
        }
    }
}

const ENDINGS: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];

/// Whether `message` names a picture file: what the user wrote, what a command printed, or
/// the command itself, which can have made one without a word.
pub(crate) fn names_picture(message: &Message) -> bool {
    match message {
        Message::User { content, .. }
        | Message::Outside { content, .. }
        | Message::Tool { content, .. } => content.iter().any(|part| match part {
            ContentPart::Text { text } => is_picture_in(text),
            _ => false,
        }),
        Message::Assistant { .. } => {
            let calls = message.tool_calls();
            calls.iter().any(|call| is_picture_in(&call.arguments_raw))
        }
        _ => false,
    }
}

/// Whether the model knows the command already, because it ran it.
pub(crate) fn is_known(message: &Message) -> bool {
    matches!(message, Message::Assistant { .. })
        && message.tool_calls().iter().any(|call| {
            let raw = &call.arguments_raw;
            raw.contains("image view ") || raw.contains("image show ")
        })
}

/// Whether `text` has the name of a picture file. An address on the web and a pattern such
/// as `*.png` name none.
fn is_picture_in(text: &str) -> bool {
    text.match_indices('.').any(|(at, _)| {
        let (before, after) = (&text[..at], &text[at + 1..]);
        let end = after
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(after.len());
        let ending = &after[..end];
        // `shot.png.bak` and `logo.png_old` are no pictures.
        let goes_on = after[end..].strip_prefix('.').map_or_else(
            || after[end..].starts_with(['_', '-']),
            |more| more.starts_with(|c: char| c.is_alphanumeric()),
        );
        let named = before.ends_with(|c: char| c.is_alphanumeric() || "_-)]".contains(c));
        named
            && !goes_on
            && ENDINGS.iter().any(|it| ending.eq_ignore_ascii_case(it))
            && !is_address(before)
    })
}

/// Whether the word that `before` ends in is an address on the web.
fn is_address(before: &str) -> bool {
    let word = before.rfind(|c: char| c.is_whitespace() || "\"'`<>()[]".contains(c));
    let word = word.map_or(before, |at| &before[at..]);
    word.contains("://")
}

#[cfg(test)]
mod tests {
    use super::*;
    use servo_agent_plugin_sdk::{AssistantBlock, CallId, ToolCall};

    #[test]
    fn a_picture_file_is_found_in_what_commands_print() {
        for text in [
            "shot.png",
            "wrote /tmp/out/chart.PNG",
            "Saved to 'a b.jpeg'.",
            "see ./x/y_1.webp, and more",
            "{\"command\":\"python plot.py > plot.gif\"}",
            "photo (1).jpg",
            "https://a.example/x.png and shot.jpg",
        ] {
            assert!(is_picture_in(text), "{text}");
        }
    }

    #[test]
    fn what_is_no_picture_file_is_left_alone() {
        for text in [
            "",
            "png",
            "find . -name '*.png'",
            "matches .png only",
            "shot.png.bak",
            "logo.png_old",
            "image.pngs",
            "![x](https://a.example/logo.png)",
            "a.txt b.svg c.pdf",
        ] {
            assert!(!is_picture_in(text), "{text}");
        }
    }

    #[test]
    fn a_model_that_ran_the_command_knows_it() {
        let ran = |command: &str| {
            let arguments = serde_json::json!({ "command": command }).to_string();
            let call = ToolCall::new(CallId::new("call_1"), "bash".to_owned(), arguments);
            Message::assistant_blocks(vec![AssistantBlock::ToolCall(call)])
        };
        for command in ["image view a.png", "cd x && image show -c 'a b' a.png"] {
            assert!(is_known(&ran(command)), "{command}");
        }
        for command in ["docker image ls a.png", "image --help", "cat image.png"] {
            assert!(!is_known(&ran(command)), "{command}");
        }
    }

    #[test]
    fn a_model_is_told_only_of_what_it_can_do() {
        let names = |hears: Hears| {
            let note = hears.note();
            (note.contains("`image view "), note.contains("`image show "))
        };
        assert_eq!(names(Hears::Both), (true, true));
        assert_eq!(names(Hears::View), (true, false));
        assert_eq!(names(Hears::Show), (false, true));
    }
}
