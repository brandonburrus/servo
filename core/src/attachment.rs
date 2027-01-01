//! Files a person attaches to a message, and what a config declares it takes.

use servo_agent_plugin_sdk::AttachmentKind;

use crate::config::Part;

/// The part a config declares for an attachment kind.
#[must_use]
pub fn part(kind: AttachmentKind) -> Part {
    match kind {
        AttachmentKind::Pdf => Part::Pdf,
        AttachmentKind::Wav | AttachmentKind::Mp3 => Part::Audio,
        AttachmentKind::Png | AttachmentKind::Jpeg | AttachmentKind::Gif | AttachmentKind::Webp => {
            Part::Image
        }
        // A kind the SDK gains later is judged by its media type. What is
        // neither a picture nor a sound is a document, so it needs `pdf`.
        other => match other.media_type().split_once('/') {
            Some(("image", _)) => Part::Image,
            Some(("audio", _)) => Part::Audio,
            _ => Part::Pdf,
        },
    }
}
