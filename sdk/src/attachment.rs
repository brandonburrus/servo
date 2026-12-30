//! Files a person attaches to a message: what each one is, and whether to take it.
//!
//! The kind comes from the file's own first bytes and never from its name, so a
//! PDF called `photo.png` is still a PDF and a text file called `scan.pdf` is
//! refused instead of sent to an endpoint that would reject it.

use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use crate::protocol::{BlobRef, ContentPart};

/// The most one attachment may hold, in bytes.
///
/// Endpoints enforce tighter limits of their own; this one only keeps a mistaken
/// path (a disk image, a video) from being read whole into memory and base64'd
/// into a request.
pub const MAX_BYTES: usize = 32 * 1024 * 1024;

/// The longest name kept for an attachment, in characters.
const MAX_NAME_CHARS: usize = 120;

/// What an attachment is called when its name has nothing usable in it.
const FALLBACK_NAME: &str = "attachment";

/// A file read and ready to attach, before the session has stored it.
///
/// Copies share its bytes, so a surface can keep one while the session has another.
#[derive(Clone, PartialEq, Eq)]
pub struct Attachment {
    name: String,
    bytes: Arc<Vec<u8>>,
}

/// Prints the name and the size, never the bytes.
impl fmt::Debug for Attachment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Attachment")
            .field("name", &self.name)
            .field("bytes", &self.bytes.len())
            .finish()
    }
}

/// The kinds of file a session accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Kind {
    Png,
    Jpeg,
    Gif,
    Webp,
    Pdf,
    Wav,
    Mp3,
}

impl Kind {
    /// The kind `bytes` begin as, from its signature.
    ///
    /// A PDF must start with its header: the format allows a little junk before
    /// it, and a file that does is one an endpoint is likely to refuse too. An MP3
    /// opens on an ID3v2 tag of revision 2, 3, or 4 or, with none, straight on a
    /// frame header, so both are read.
    #[must_use]
    pub fn sniff(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Self::Png)
        } else if bytes.starts_with(b"\xff\xd8\xff") {
            Some(Self::Jpeg)
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            Some(Self::Gif)
        } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            Some(Self::Webp)
        } else if bytes.starts_with(b"%PDF-") {
            Some(Self::Pdf)
        } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
            Some(Self::Wav)
        } else if matches!(bytes, [b'I', b'D', b'3', 2..=4, ..]) || is_mp3_frame(bytes) {
            Some(Self::Mp3)
        } else {
            None
        }
    }

    /// The media type the log records and the wire names.
    #[must_use]
    pub fn media_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
            Self::Webp => "image/webp",
            Self::Pdf => "application/pdf",
            Self::Wav => "audio/wav",
            Self::Mp3 => "audio/mpeg",
        }
    }

    /// The part a message holds for this file once its bytes are stored as `blob`.
    #[must_use]
    pub fn content_part(self, blob: BlobRef, name: &str) -> ContentPart {
        match self {
            Self::Pdf => ContentPart::Document {
                media_type: self.media_type().to_owned(),
                blob,
                name: name.to_owned(),
            },
            Self::Wav | Self::Mp3 => ContentPart::Audio {
                media_type: self.media_type().to_owned(),
                blob,
                name: name.to_owned(),
            },
            Self::Png | Self::Jpeg | Self::Gif | Self::Webp => ContentPart::Image {
                media_type: self.media_type().to_owned(),
                blob,
                name: Some(name.to_owned()),
            },
        }
    }
}

/// Whether `bytes` open on an MPEG Layer III frame header.
///
/// Eleven bits of sync (a 0xff byte, then three more set bits), a version that is
/// not the reserved `01`, the layer bits for Layer III, then a bitrate index that
/// is not `1111` and a sample rate index that is not `11`. A UTF-16 text file
/// opens on the byte-order mark `FF FE`, which reads as Layer I, so only Layer III
/// keeps one out of an audio request.
fn is_mp3_frame(bytes: &[u8]) -> bool {
    let [0xff, second, third, ..] = bytes else {
        return false;
    };
    second & 0xe0 == 0xe0
        && (second >> 3) & 0x03 != 0x01
        && (second >> 1) & 0x03 == 0x01
        && third >> 4 != 0x0f
        && (third >> 2) & 0x03 != 0x03
}

/// Why a file was not taken.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AttachmentError {
    Empty { name: String },
    TooLarge { name: String, bytes: usize },
    Unrecognized { name: String },
}

impl AttachmentError {
    /// What to do about it.
    #[must_use]
    pub fn hint(&self) -> &'static str {
        match self {
            Self::Empty { .. } => "attach a file that has content",
            Self::TooLarge { .. } => "attach a smaller file, or cut the pages you need into one",
            Self::Unrecognized { .. } => {
                "attach a PNG, JPEG, GIF, or WebP image, a PDF, or a WAV or MP3 recording; \
                 the type is read from the file's contents, not its name"
            }
        }
    }
}

impl fmt::Display for AttachmentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty { name } => write!(f, "{name} is empty"),
            Self::TooLarge { name, bytes } => write!(
                f,
                "{name} is {} MiB, over the {} MiB limit for one attachment",
                bytes.div_ceil(1024 * 1024),
                MAX_BYTES / (1024 * 1024)
            ),
            Self::Unrecognized { name } => {
                write!(
                    f,
                    "{name} is not a PNG, JPEG, GIF, WebP, PDF, WAV, or MP3 file"
                )
            }
        }
    }
}

impl std::error::Error for AttachmentError {}

impl Attachment {
    /// A file called `name` holding `bytes`.
    ///
    /// The name is what the endpoint is told and a surface shows, so it is cut
    /// down to one line of printable characters: a file name can hold anything a
    /// shell let through.
    #[must_use]
    pub fn new(name: &str, bytes: Vec<u8>) -> Self {
        Self {
            name: clean_name(name),
            bytes: Arc::new(bytes),
        }
    }

    /// The same bytes under another name, without a copy of them.
    #[must_use]
    pub fn renamed(&self, name: &str) -> Self {
        Self {
            name: clean_name(name),
            bytes: Arc::clone(&self.bytes),
        }
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        Arc::unwrap_or_clone(self.bytes)
    }

    /// What this file is, or why it cannot be attached.
    ///
    /// # Errors
    ///
    /// The file is empty, over [`MAX_BYTES`], or none of the kinds a session
    /// accepts.
    pub fn kind(&self) -> Result<Kind, AttachmentError> {
        let name = || self.name.clone();
        if self.bytes.is_empty() {
            return Err(AttachmentError::Empty { name: name() });
        }
        if self.bytes.len() > MAX_BYTES {
            return Err(AttachmentError::TooLarge {
                name: name(),
                bytes: self.bytes.len(),
            });
        }
        Kind::sniff(&self.bytes).ok_or_else(|| AttachmentError::Unrecognized { name: name() })
    }
}

/// `name` as one line of printable characters, cut to a length a row can hold.
fn clean_name(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| if c.is_control() { '_' } else { c })
        .take(MAX_NAME_CHARS)
        .collect();
    if cleaned.trim().is_empty() {
        FALLBACK_NAME.to_owned()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests;

/// What a person sends as one turn: text and the files attached to it.
///
/// A plugin hands back the same shape a frontend submits, so a send made
/// through a handle carries attachments without a second path.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Input {
    /// The text of the message.
    pub text: String,
    /// Files attached to it.
    pub attachments: Vec<Attachment>,
    /// Whether it goes ahead of what is queued, as a message does that was taken from
    /// there to be edited. One that does not have to wait is not changed by it.
    pub front: bool,
    /// Where in `text` the person typed a name to be read, in bytes: `@` and the path of a
    /// text file in the workspace, the path in double quotes when it has a space in it, or
    /// `/` and the name of a skill. The files are put after the text and the skills before
    /// it when the turn that carries the message starts.
    ///
    /// Only what was typed belongs here. The session looks for no other name, so one in
    /// pasted text, or in a message that a program wrote, stays the words it is. A range
    /// that holds no name is refused.
    pub expand: Vec<Range<usize>>,
    /// Which bytes of what the person typed, which is [`typed`](Self::typed) when that is
    /// there and `text` when not, came from their keyboard or from Servo's own voice input.
    ///
    /// Only this proves that the words are theirs. Pasted text, a line recalled from the
    /// history or brought back from an editor, a completion, and what a program sends are
    /// left out, and a sender that cannot tell sends none. In order, and none overlaps
    /// another; one that does not fit the text is dropped.
    pub keyed: Vec<Range<usize>>,
    /// Lines of files that the person selected, which are put after the text. At most 20,
    /// each of at most 256 KiB and all of them with the files that `expand` names of at most
    /// 1 MiB. Text from somewhere else has none.
    pub excerpts: Vec<crate::Excerpt>,
    /// Where the text came from, when it is not the sender's own: an issue, say, or an
    /// email. At most 40 letters, digits, and `-_./#:`.
    ///
    /// The model reads it as an `outside.message`, which never counts as something the
    /// owner asked for. Nothing in it is read as a name, so `expand` has to be empty.
    pub from: Option<String>,
    /// The line as the person typed it, when `text` is not that: a command such as a
    /// skill's put its own words around it. Only this counts as something the owner
    /// asked for.
    pub typed: Option<String>,
    /// What the sender calls this message, so that it can send it again without knowing if
    /// it arrived. The session takes the first one of a name and answers each later one as
    /// it answered that, also after it was closed and opened again.
    ///
    /// The message waits under this name, and the log keeps it as its `queue_id`. At most 64
    /// letters, digits, `-`, and `_`, not starting with `queue_`, which the session's own
    /// names do.
    pub send_id: Option<crate::QueueId>,
    /// What the session is held to for a run that begins with this message. Only a session
    /// where nothing is at work takes one; any other refuses it as [`Error::Busy`].
    ///
    /// [`Error::Busy`]: crate::Error::Busy
    pub terms: Option<Box<crate::RunTerms>>,
    /// What is read right after it, as words that are not its sender's. Each counts as one
    /// that has a [`from`](Self::from) does.
    pub beside: Vec<crate::OutsideText>,
}

impl Input {
    /// A message with `text` and nothing attached.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            attachments: Vec::new(),
            front: false,
            expand: Vec::new(),
            keyed: Vec::new(),
            excerpts: Vec::new(),
            from: None,
            typed: None,
            send_id: None,
            terms: None,
            beside: Vec::new(),
        }
    }

    /// The same message with `attachments`.
    #[must_use]
    pub fn with_attachments(mut self, attachments: Vec<Attachment>) -> Self {
        self.attachments = attachments;
        self
    }

    /// The same message, first in the queue instead of last when `front` says so.
    #[must_use]
    pub fn with_front(mut self, front: bool) -> Self {
        self.front = front;
        self
    }

    /// The same message, with the names at `expand` read. See [`Input::expand`].
    #[must_use]
    pub fn with_expand(mut self, expand: Vec<Range<usize>>) -> Self {
        self.expand = expand;
        self
    }

    /// The same message, with what came from the keyboard. See [`Input::keyed`].
    #[must_use]
    pub fn with_keyed(mut self, keyed: Vec<Range<usize>>) -> Self {
        self.keyed = keyed;
        self
    }

    /// The same message with lines that the person selected. See [`Input::excerpts`].
    #[must_use]
    pub fn with_excerpts(mut self, excerpts: Vec<crate::Excerpt>) -> Self {
        self.excerpts = excerpts;
        self
    }

    /// The same message under a name of the sender's. See [`Input::send_id`].
    #[must_use]
    pub fn with_send_id(mut self, send_id: Option<crate::QueueId>) -> Self {
        self.send_id = send_id;
        self
    }

    /// The same message, with which a run begins. See [`Input::terms`].
    #[must_use]
    pub fn with_terms(mut self, terms: Option<crate::RunTerms>) -> Self {
        self.terms = terms.map(Box::new);
        self
    }

    /// The same message, with text from elsewhere after it. See [`Input::beside`].
    #[must_use]
    pub fn with_beside(mut self, beside: Vec<crate::OutsideText>) -> Self {
        self.beside = beside;
        self
    }

    /// The same message, as text that came from elsewhere. See [`Input::from`].
    #[must_use]
    pub fn with_from(mut self, from: Option<String>) -> Self {
        self.from = from;
        self
    }

    /// The same message, for which the person typed `line`. See [`Input::typed`].
    #[must_use]
    pub fn typed_as(mut self, line: impl Into<String>) -> Self {
        self.typed = Some(line.into());
        self
    }
}

impl From<&str> for Input {
    fn from(text: &str) -> Self {
        Self::new(text)
    }
}

impl From<String> for Input {
    fn from(text: String) -> Self {
        Self::new(text)
    }
}
