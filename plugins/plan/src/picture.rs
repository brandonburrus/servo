//! How large a picture is, from its first bytes.

/// The width and the height in pixels of a PNG, JPEG, GIF, or WebP.
pub(crate) fn size(bytes: &[u8]) -> Option<(u32, u32)> {
    let be = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let be16 = |at: usize| Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?).into());
    let le16 = |at: usize| Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?).into());
    let le24 = |at: usize| {
        let three = bytes.get(at..at + 3)?;
        Some(u32::from_le_bytes([three[0], three[1], three[2], 0]))
    };
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some((be(16)?, be(20)?));
    }
    if bytes.starts_with(b"GIF8") {
        return Some((le16(6)?, le16(8)?));
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return match bytes.get(12..16)? {
            b"VP8 " => Some((le16(26)? & 0x3fff, le16(28)? & 0x3fff)),
            b"VP8L" => {
                let bits = u32::from_le_bytes(bytes.get(21..25)?.try_into().ok()?);
                Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
            }
            b"VP8X" => Some((le24(24)? + 1, le24(27)? + 1)),
            _ => None,
        };
    }
    if !bytes.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let mut at = 2;
    loop {
        if *bytes.get(at)? != 0xff {
            return None;
        }
        match *bytes.get(at + 1)? {
            // One can be filled up before its marker.
            0xff => at += 1,
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                return Some((be16(at + 7)?, be16(at + 5)?));
            }
            _ => at += 2 + usize::try_from(be16(at + 2)?).ok()?,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::size;

    #[test]
    fn each_kind_says_its_size() {
        let png = [
            b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".as_slice(),
            &[0, 0, 4, 0x60, 0, 0, 1, 0x7c],
        ]
        .concat();
        assert_eq!(size(&png), Some((1120, 380)));
        assert_eq!(size(b"GIF89a\x03\0\x02\x01"), Some((3, 258)));
        let jpeg = [
            [0xff, 0xd8, 0xff, 0xe0, 0, 4, 1, 1].as_slice(),
            &[0xff, 0xff, 0xc0, 0, 17, 8, 0, 9, 0, 7],
        ]
        .concat();
        assert_eq!(size(&jpeg), Some((7, 9)));
        let webp = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0\x03\0\0\x04\0\0";
        assert_eq!(size(webp), Some((4, 5)));
        for broken in [&png[..18], b"GIF89a", &jpeg[..9], b"text", b""] {
            assert_eq!(size(broken), None);
        }
    }
}
