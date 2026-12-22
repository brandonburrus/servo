//! Files a person attaches to a message: what each one is, and whether to take it.
//!
//! The kind comes from the file's own first bytes and never from its name, so a
//! PDF called `photo.png` is still a PDF and a text file called `scan.pdf` is
//! refused instead of sent to an endpoint that would reject it.

use std::fmt;

use servo_agent_sdk::{BlobRef, ContentPart};

use crate::config::Part;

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
#[derive(Clone, PartialEq, Eq)]
pub struct Attachment {
    name: String,
    bytes: Vec<u8>,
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

    /// The kind of input a config declares a model takes for this file.
    #[must_use]
    pub fn part(self) -> Part {
        match self {
            Self::Pdf => Part::Pdf,
            Self::Wav | Self::Mp3 => Part::Audio,
            Self::Png | Self::Jpeg | Self::Gif | Self::Webp => Part::Image,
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
            Self::Empty { name } => write!(f, "`{name}` is empty"),
            Self::TooLarge { name, bytes } => write!(
                f,
                "`{name}` is {} MiB, over the {} MiB limit for one attachment",
                bytes.div_ceil(1024 * 1024),
                MAX_BYTES / (1024 * 1024)
            ),
            Self::Unrecognized { name } => {
                write!(
                    f,
                    "`{name}` is not a PNG, JPEG, GIF, WebP, PDF, WAV, or MP3 file"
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
            bytes,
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
        self.bytes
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
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
    const JPEG: &[u8] = b"\xff\xd8\xff\xe0\0\x10JFIF";
    const GIF: &[u8] = b"GIF89a\x01\0\x01\0";
    const WEBP: &[u8] = b"RIFF\x24\0\0\0WEBPVP8 ";
    const PDF: &[u8] = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n";
    const WAV: &[u8] = b"RIFF\x24\0\0\0WAVEfmt ";
    const MP3_TAGGED: &[u8] = b"ID3\x04\0\0\0\0\0\x21";
    const MP3_FRAME: &[u8] = b"\xff\xfb\x90\x64\0\0\0\0";

    fn kind_of(bytes: &[u8]) -> Result<Kind, AttachmentError> {
        Attachment::new("file", bytes.to_vec()).kind()
    }

    #[test]
    fn each_accepted_kind_is_read_from_its_signature() {
        assert_eq!(kind_of(PNG), Ok(Kind::Png));
        assert_eq!(kind_of(JPEG), Ok(Kind::Jpeg));
        assert_eq!(kind_of(GIF), Ok(Kind::Gif));
        assert_eq!(kind_of(b"GIF87a\x01\0"), Ok(Kind::Gif));
        assert_eq!(kind_of(WEBP), Ok(Kind::Webp));
        assert_eq!(kind_of(PDF), Ok(Kind::Pdf));
        assert_eq!(kind_of(WAV), Ok(Kind::Wav));
        assert_eq!(kind_of(MP3_TAGGED), Ok(Kind::Mp3));
        assert_eq!(kind_of(MP3_FRAME), Ok(Kind::Mp3));
    }

    /// An MP3 with no `ID3` tag starts on a frame header: eleven bits of sync,
    /// a version that names something, Layer III, and a bitrate and sample rate
    /// the format defines.
    #[test]
    fn an_mp3_frame_sync_is_read_for_each_real_version_of_layer_three() {
        for second in [0xfb, 0xfa, 0xf3, 0xf2, 0xe3, 0xe2] {
            assert_eq!(
                kind_of(&[0xff, second, 0x90, 0x00]),
                Ok(Kind::Mp3),
                "{second:#x}"
            );
        }
        // Free-format bitrate and the highest defined rate and sample rate.
        for third in [0x00, 0xe8] {
            assert_eq!(
                kind_of(&[0xff, 0xfb, third, 0x00]),
                Ok(Kind::Mp3),
                "{third:#x}"
            );
        }
    }

    /// Every ID3v2 revision in use opens a tagged MP3.
    #[test]
    fn an_id3_tag_of_a_real_revision_is_read() {
        for version in [2, 3, 4] {
            assert_eq!(
                kind_of(&[b'I', b'D', b'3', version, 0, 0, 0, 0, 0, 0]),
                Ok(Kind::Mp3),
                "{version}"
            );
        }
    }

    /// A first byte of 0xff is a JPEG's and a thousand other formats' too, so the
    /// bytes after it have to be an MP3 frame header's: sync bits set, a version
    /// that is not the reserved 01, Layer III, a bitrate index that is not 1111,
    /// and a sample rate index that is not 11.
    #[test]
    fn random_bytes_that_start_with_0xff_are_not_audio() {
        for second in [
            0x00, 0x7f, 0xc0, 0xd8, 0xe0, 0xe1, 0xe8, 0xe9, 0xf1, 0xf5, 0xfd, 0xff,
        ] {
            assert!(
                matches!(
                    kind_of(&[0xff, second, 0x90, 0x00]),
                    Err(AttachmentError::Unrecognized { .. })
                ),
                "{second:#x}"
            );
        }
        for third in [0xf0, 0xfc, 0x0c, 0x9c] {
            assert!(
                matches!(
                    kind_of(&[0xff, 0xfb, third, 0x00]),
                    Err(AttachmentError::Unrecognized { .. })
                ),
                "{third:#x}"
            );
        }
        for bytes in [&b"\xff"[..], b"\xff\xfb"] {
            assert!(
                matches!(kind_of(bytes), Err(AttachmentError::Unrecognized { .. })),
                "{bytes:?}"
            );
        }
    }

    /// A UTF-16 text file opens on the byte-order mark `FF FE`, and a text file
    /// can open on the letters "ID3": neither is a recording.
    #[test]
    fn text_that_begins_like_an_mp3_is_not_audio() {
        for bytes in [
            &b"\xff\xfeh\0i\0\n\0"[..],
            b"ID3 is the tag format MP3 files carry.\n",
            b"ID3\x05\0\0\0\0\0\0",
            b"ID3\x01\0\0\0\0\0\0",
            b"ID3",
            b"ID",
            b"ID4\x04",
        ] {
            assert!(
                matches!(kind_of(bytes), Err(AttachmentError::Unrecognized { .. })),
                "{bytes:?}"
            );
        }
    }

    #[test]
    fn a_png_and_a_jpeg_are_still_images_beside_audio() {
        assert_eq!(kind_of(PNG), Ok(Kind::Png));
        assert_eq!(kind_of(JPEG), Ok(Kind::Jpeg));
        assert_eq!(kind_of(WEBP), Ok(Kind::Webp));
    }

    #[test]
    fn a_kind_names_its_media_type_and_the_input_a_config_declares_for_it() {
        assert_eq!(Kind::Png.media_type(), "image/png");
        assert_eq!(Kind::Jpeg.media_type(), "image/jpeg");
        assert_eq!(Kind::Gif.media_type(), "image/gif");
        assert_eq!(Kind::Webp.media_type(), "image/webp");
        assert_eq!(Kind::Pdf.media_type(), "application/pdf");
        assert_eq!(Kind::Wav.media_type(), "audio/wav");
        assert_eq!(Kind::Mp3.media_type(), "audio/mpeg");
        for audio in [Kind::Wav, Kind::Mp3] {
            assert_eq!(audio.part(), Part::Audio);
        }
        for image in [Kind::Png, Kind::Jpeg, Kind::Gif, Kind::Webp] {
            assert_eq!(image.part(), Part::Image);
        }
        assert_eq!(Kind::Pdf.part(), Part::Pdf);
    }

    /// The name is only a label: what the bytes are decides what is sent.
    #[test]
    fn the_kind_ignores_the_name() {
        assert_eq!(
            Attachment::new("report.txt", PDF.to_vec()).kind(),
            Ok(Kind::Pdf)
        );
        assert_eq!(
            Attachment::new("scan.pdf", b"just words".to_vec()).kind(),
            Err(AttachmentError::Unrecognized {
                name: "scan.pdf".to_owned()
            })
        );
    }

    #[test]
    fn a_truncated_or_near_miss_header_is_not_a_kind() {
        for bytes in [
            &b"\x89PNG"[..],
            b"\xff\xd8",
            b"GIF88a",
            b"RIFF\x24\0\0\0WAV",
            b"RIFF\x24\0\0\0AVI ",
            b"RIFF\x24\0\0\0WEB",
            b"%PDF",
            b" %PDF-1.7",
            b"<svg></svg>",
        ] {
            assert!(
                matches!(kind_of(bytes), Err(AttachmentError::Unrecognized { .. })),
                "{bytes:?}"
            );
        }
    }

    #[test]
    fn an_empty_file_is_refused_before_its_kind_is_asked() {
        assert_eq!(
            Attachment::new("blank.png", Vec::new()).kind(),
            Err(AttachmentError::Empty {
                name: "blank.png".to_owned()
            })
        );
    }

    #[test]
    fn the_size_limit_is_inclusive() {
        let mut at_limit = PNG.to_vec();
        at_limit.resize(MAX_BYTES, 0);
        assert_eq!(kind_of(&at_limit), Ok(Kind::Png));

        let mut over = PNG.to_vec();
        over.resize(MAX_BYTES + 1, 0);
        let error = kind_of(&over).expect_err("one byte over");
        assert_eq!(
            error,
            AttachmentError::TooLarge {
                name: "file".to_owned(),
                bytes: MAX_BYTES + 1
            }
        );
        assert_eq!(
            error.to_string(),
            "`file` is 33 MiB, over the 32 MiB limit for one attachment"
        );
    }

    #[test]
    fn each_refusal_names_the_file_and_what_was_wrong() {
        assert_eq!(
            AttachmentError::Empty {
                name: "blank.png".into()
            }
            .to_string(),
            "`blank.png` is empty"
        );
        assert_eq!(
            AttachmentError::Unrecognized {
                name: "notes.txt".into()
            }
            .to_string(),
            "`notes.txt` is not a PNG, JPEG, GIF, WebP, PDF, WAV, or MP3 file"
        );
    }

    #[test]
    fn every_refusal_says_what_to_do() {
        for error in [
            AttachmentError::Empty { name: "a".into() },
            AttachmentError::TooLarge {
                name: "a".into(),
                bytes: MAX_BYTES + 1,
            },
            AttachmentError::Unrecognized { name: "a".into() },
        ] {
            assert!(!error.hint().is_empty(), "{error}");
        }
        assert!(
            AttachmentError::Unrecognized { name: "a".into() }
                .hint()
                .contains("not its name")
        );
        assert!(
            AttachmentError::Unrecognized { name: "a".into() }
                .hint()
                .contains("WAV")
        );
    }

    #[test]
    fn a_name_is_one_printable_line_of_bounded_length() {
        assert_eq!(
            Attachment::new("  shot.png ", Vec::new()).name(),
            "shot.png"
        );
        assert_eq!(
            Attachment::new("a\nb\tc\u{1b}[0m", Vec::new()).name(),
            "a_b_c_[0m"
        );
        assert_eq!(Attachment::new("", Vec::new()).name(), "attachment");
        assert_eq!(Attachment::new("  \n ", Vec::new()).name(), "attachment");
        let long = "n".repeat(500);
        assert_eq!(
            Attachment::new(&long, Vec::new()).name().chars().count(),
            120
        );
        let wide = "é".repeat(500);
        assert_eq!(
            Attachment::new(&wide, Vec::new()).name().chars().count(),
            120
        );
    }

    #[test]
    fn a_kind_builds_the_part_the_log_records() {
        let blob = BlobRef::new("sha256:abc");
        assert_eq!(
            Kind::Png.content_part(blob.clone(), "shot.png"),
            ContentPart::Image {
                media_type: "image/png".to_owned(),
                blob: blob.clone(),
                name: Some("shot.png".to_owned()),
            }
        );
        assert_eq!(
            Kind::Pdf.content_part(blob.clone(), "spec.pdf"),
            ContentPart::Document {
                media_type: "application/pdf".to_owned(),
                blob,
                name: "spec.pdf".to_owned(),
            }
        );
        let blob = BlobRef::new("sha256:abc");
        assert_eq!(
            Kind::Wav.content_part(blob.clone(), "memo.wav"),
            ContentPart::Audio {
                media_type: "audio/wav".to_owned(),
                blob: blob.clone(),
                name: "memo.wav".to_owned(),
            }
        );
        assert_eq!(
            Kind::Mp3.content_part(blob.clone(), "memo.mp3"),
            ContentPart::Audio {
                media_type: "audio/mpeg".to_owned(),
                blob,
                name: "memo.mp3".to_owned(),
            }
        );
    }

    #[test]
    fn debug_prints_the_size_not_the_bytes() {
        let printed = format!("{:?}", Attachment::new("shot.png", PNG.to_vec()));
        assert!(printed.contains("shot.png"), "{printed}");
        assert!(printed.contains(&PNG.len().to_string()), "{printed}");
        assert!(!printed.contains("137"), "{printed}");
    }
}
