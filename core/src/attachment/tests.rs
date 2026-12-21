use super::*;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
const JPEG: &[u8] = b"\xff\xd8\xff\xe0\0\x10JFIF";
const GIF: &[u8] = b"GIF89a\x01\0\x01\0";
const WEBP: &[u8] = b"RIFF\x24\0\0\0WEBPVP8 ";
const PDF: &[u8] = b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n";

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
}

#[test]
fn a_kind_names_its_media_type_and_the_input_a_config_declares_for_it() {
    assert_eq!(Kind::Png.media_type(), "image/png");
    assert_eq!(Kind::Jpeg.media_type(), "image/jpeg");
    assert_eq!(Kind::Gif.media_type(), "image/gif");
    assert_eq!(Kind::Webp.media_type(), "image/webp");
    assert_eq!(Kind::Pdf.media_type(), "application/pdf");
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
        b"RIFF\x24\0\0\0WAVE",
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
        "`notes.txt` is not a PNG, JPEG, GIF, WebP, or PDF file"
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
}

#[test]
fn debug_prints_the_size_not_the_bytes() {
    let printed = format!("{:?}", Attachment::new("shot.png", PNG.to_vec()));
    assert!(printed.contains("shot.png"), "{printed}");
    assert!(printed.contains(&PNG.len().to_string()), "{printed}");
    assert!(!printed.contains("137"), "{printed}");
}
