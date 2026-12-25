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
fn a_kind_names_its_media_type() {
    assert_eq!(Kind::Png.media_type(), "image/png");
    assert_eq!(Kind::Jpeg.media_type(), "image/jpeg");
    assert_eq!(Kind::Gif.media_type(), "image/gif");
    assert_eq!(Kind::Webp.media_type(), "image/webp");
    assert_eq!(Kind::Pdf.media_type(), "application/pdf");
    assert_eq!(Kind::Wav.media_type(), "audio/wav");
    assert_eq!(Kind::Mp3.media_type(), "audio/mpeg");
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
        "file is 33 MiB, over the 32 MiB limit for one attachment"
    );
}

#[test]
fn each_refusal_names_the_file_and_what_was_wrong() {
    assert_eq!(
        AttachmentError::Empty {
            name: "blank.png".into()
        }
        .to_string(),
        "blank.png is empty"
    );
    assert_eq!(
        AttachmentError::Unrecognized {
            name: "notes.txt".into()
        }
        .to_string(),
        "notes.txt is not a PNG, JPEG, GIF, WebP, PDF, WAV, or MP3 file"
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

#[test]
fn an_input_carries_its_text_and_attachments() {
    let shot = Attachment::new("shot.png", PNG.to_vec());
    let input = Input::new("look").with_attachments(vec![shot.clone()]);
    assert_eq!(input.text, "look");
    assert_eq!(input.attachments, vec![shot]);
    assert_eq!(Input::from("hi"), Input::new("hi"));
    assert_eq!(Input::from(String::from("hi")), Input::new("hi"));
    assert!(Input::default().attachments.is_empty());
}

#[test]
fn an_input_goes_behind_what_waits_unless_it_says_otherwise() {
    assert!(!Input::new("hi").front);
    assert!(Input::new("hi").with_front(true).front);
    assert!(!Input::new("hi").with_front(true).with_front(false).front);
}

/// Text that nobody marked names nothing, whatever it looks like.
#[test]
fn an_input_names_only_what_its_ranges_say() {
    assert!(Input::new("read @notes.txt").expand.is_empty());
    let typed = 5..15;
    let input = Input::new("read @notes.txt").with_expand(vec![typed]);
    assert_eq!(&input.text[input.expand[0].clone()], "@notes.txt");
}

#[test]
fn an_input_is_the_senders_own_unless_it_says_where_it_came_from() {
    assert_eq!(Input::new("hi").from, None);
    let from = Input::new("hi").with_from(Some("acme/app#7".to_owned()));
    assert_eq!(from.from.as_deref(), Some("acme/app#7"));
    assert_eq!(from.with_from(None), Input::new("hi"));
}
