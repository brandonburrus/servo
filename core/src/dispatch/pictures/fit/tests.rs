use image::codecs::gif::GifEncoder;
use image::codecs::webp::WebPEncoder;
use image::{Frame, GrayAlphaImage, ImageBuffer, Rgb, RgbImage, RgbaImage};

use super::*;

/// A picture whose pixels say where they are.
fn drawn(width: u32, height: u32) -> DynamicImage {
    let shade = |at: u32, of: u32| u8::try_from(at * 255 / of).expect("a shade");
    RgbImage::from_fn(width, height, |x, y| {
        Rgb([shade(x, width), shade(y, height), 0])
    })
    .into()
}

fn encoded(image: &DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, format).expect("it encodes");
    bytes.into_inner()
}

fn png(width: u32, height: u32) -> Vec<u8> {
    encoded(&drawn(width, height), ImageFormat::Png)
}

fn made(bytes: Vec<u8>) -> Result<Fitted> {
    fitted(&Picture::new("shot", bytes))
}

fn seen(fitted: &Fitted) -> DynamicImage {
    image::load_from_memory(fitted.file.bytes()).expect("what is sent is a picture")
}

fn why(result: Result<Fitted>) -> String {
    result.expect_err("it is refused").message().to_owned()
}

/// A PNG of this many pixels with none of them in it.
fn claims(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = png(1, 1);
    bytes[16..20].copy_from_slice(&width.to_be_bytes());
    bytes[20..24].copy_from_slice(&height.to_be_bytes());
    let sum = crc(&bytes[12..29]);
    bytes[29..33].copy_from_slice(&sum.to_be_bytes());
    bytes
}

fn crc(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |sum, byte| {
        (0..8).fold(sum ^ u32::from(*byte), |sum, _| {
            (sum >> 1) ^ (0xedb8_8320 & (0_u32.wrapping_sub(sum & 1)))
        })
    })
}

#[test]
fn only_a_picture_with_a_longer_side_is_made_smaller() {
    for (size, shown) in [
        ((1, 1), (1, 1)),
        ((1568, 20), (1568, 20)),
        ((20, 1568), (20, 1568)),
        ((3136, 100), (1568, 50)),
        ((100, 3136), (50, 1568)),
        ((5000, 1), (1568, 1)),
    ] {
        let fitted = made(png(size.0, size.1)).expect("it fits");
        assert_eq!((fitted.size, fitted.shown), (size, shown));
        assert_eq!(fitted.region, None);
        let image = seen(&fitted);
        assert_eq!((image.width(), image.height()), shown);
    }
}

#[test]
fn a_jpeg_stays_one_and_every_other_kind_becomes_a_png() {
    for (format, media_type) in [
        (ImageFormat::Png, "image/png"),
        (ImageFormat::Jpeg, "image/jpeg"),
        (ImageFormat::Gif, "image/png"),
        (ImageFormat::WebP, "image/png"),
    ] {
        let mut image = drawn(8, 4);
        if format == ImageFormat::Gif {
            image = image.into_rgba8().into();
        }
        let fitted = made(encoded(&image, format)).expect("it fits");
        let kind = fitted.file.kind().expect("a kind");
        assert_eq!(kind.media_type(), media_type, "{format:?}");
        assert_eq!(fitted.shown, (8, 4));
    }
}

#[test]
fn colors_deeper_than_8_bits_and_see_through_ones_are_kept_as_8_bits() {
    let deep: ImageBuffer<Rgb<u16>, Vec<u16>> = ImageBuffer::from_pixel(3, 3, Rgb([65535, 0, 0]));
    let fitted = made(encoded(&deep.into(), ImageFormat::Png)).expect("it fits");
    let image = seen(&fitted);
    assert_eq!(image.color(), image::ColorType::Rgb8);
    assert_eq!(image.into_rgb8().get_pixel(1, 1), &Rgb([255, 0, 0]));

    let clear = GrayAlphaImage::from_pixel(3, 3, image::LumaA([9, 0]));
    let fitted = made(encoded(&clear.into(), ImageFormat::Png)).expect("it fits");
    assert_eq!(seen(&fitted).color(), image::ColorType::La8);
}

#[test]
fn a_picture_that_moves_shows_its_first_frame() {
    let mut bytes = Vec::new();
    let mut encoder = GifEncoder::new(&mut bytes);
    for color in [[255, 0, 0, 255], [0, 0, 255, 255]] {
        let frame = RgbaImage::from_pixel(4, 4, Rgba(color));
        encoder.encode_frame(Frame::new(frame)).expect("a frame");
    }
    drop(encoder);
    let gif = seen(&made(bytes).expect("it fits")).into_rgb8();
    assert_eq!(gif.get_pixel(0, 0), &Rgb([255, 0, 0]));

    let webp = seen(&made(moving_webp()).expect("it fits")).into_rgb8();
    assert_eq!(webp.get_pixel(0, 0), &Rgb([255, 0, 0]));
}

/// A WebP with a red frame and a blue one, put together from two still ones.
fn moving_webp() -> Vec<u8> {
    fn chunk(name: &[u8], data: &[u8]) -> Vec<u8> {
        let size = u32::try_from(data.len()).expect("small").to_le_bytes();
        let mut chunk = [name, &size, data].concat();
        chunk.resize(chunk.len().next_multiple_of(2), 0);
        chunk
    }
    let mut body = b"WEBP".to_vec();
    // It moves, and the canvas is 4 x 4, each counted from 0.
    body.extend(chunk(b"VP8X", &[2, 0, 0, 0, 3, 0, 0, 3, 0, 0]));
    body.extend(chunk(b"ANIM", &[0; 6]));
    for color in [[255, 0, 0], [0, 0, 255]] {
        let mut still = Vec::new();
        let pixels = RgbImage::from_pixel(4, 4, Rgb(color));
        WebPEncoder::new_lossless(&mut still)
            .write_image(&pixels, 4, 4, ExtendedColorType::Rgb8)
            .expect("a frame");
        let head = [0, 0, 0, 0, 0, 0, 3, 0, 0, 3, 0, 0, 100, 0, 0, 0];
        body.extend(chunk(b"ANMF", &[&head, &still[12..]].concat()));
    }
    chunk(b"RIFF", &body)
}

/// The start of a JPEG and an Exif part that says to turn it by a quarter, with a word in it
/// that stands for where the photo was taken.
fn turned_jpeg(width: u32, height: u32) -> Vec<u8> {
    let jpeg = encoded(&drawn(width, height), ImageFormat::Jpeg);
    let mut exif = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01".to_vec();
    exif.extend(b"\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0");
    exif.extend(b"Reykjavik");
    let size = u16::try_from(exif.len() + 2).expect("small").to_be_bytes();
    [&jpeg[..2], b"\xff\xe1", &size, &exif, &jpeg[2..]].concat()
}

#[test]
fn a_photo_is_turned_the_right_way_up_and_loses_its_exif_data() {
    let bytes = turned_jpeg(40, 20);
    let has = |bytes: &[u8], word: &[u8]| bytes.windows(word.len()).any(|part| part == word);
    assert!(has(&bytes, b"Reykjavik"));
    let fitted = made(bytes.clone()).expect("it fits");
    assert_eq!((fitted.size, fitted.shown), ((20, 40), (20, 40)));
    assert!(!has(fitted.file.bytes(), b"Reykjavik"));
    assert!(!has(fitted.file.bytes(), b"Exif"));

    let part = Picture::new("shot", bytes).with_region(PictureRegion::new(0, 30, 20, 10));
    let part = fitted_or_panic(&part);
    assert_eq!(
        part.shown,
        (20, 10),
        "a region counts in the turned picture"
    );
}

fn fitted_or_panic(picture: &Picture) -> Fitted {
    fitted(picture).expect("it fits")
}

#[test]
fn a_region_is_cut_out_before_the_picture_is_made_smaller() {
    let bytes = png(3000, 40);
    let of = |x, y, width, height| {
        fitted(
            &Picture::new("shot", bytes.clone())
                .with_region(PictureRegion::new(x, y, width, height)),
        )
    };
    let inside = of(2900, 10, 50, 20).expect("it is inside");
    assert_eq!((inside.size, inside.shown), ((3000, 40), (50, 20)));
    let [red, ..] = seen(&inside).into_rgb8().get_pixel(0, 0).0;
    assert!(red > 240, "it is the right end: {red}");

    let cut = of(2990, 30, 500, 500).expect("its corner is inside");
    assert_eq!(cut.region, Some(PictureRegion::new(2990, 30, 10, 10)));
    assert_eq!(cut.shown, (10, 10));

    let wide = of(0, 0, u32::MAX, u32::MAX).expect("it is cut");
    assert_eq!(wide.shown.0, LONGEST);

    for outside in [of(3000, 0, 5, 5), of(0, 40, 5, 5), of(0, 0, 0, 5)] {
        assert_eq!(
            why(outside),
            "the region is outside the picture, which is 3000 x 40"
        );
    }
}

#[test]
fn what_cannot_be_decoded_says_why() {
    assert_eq!(
        why(made(claims(100_000, 100_000))),
        "it has more than 64 million pixels"
    );
    assert_eq!(
        why(made(b"%PDF-1.7".to_vec())),
        "it is not a PNG, JPEG, GIF, or WebP picture"
    );
    assert_eq!(why(made(vec![0; LARGEST + 1])), "it is over 32 MiB");
    let mut cut = png(200, 200);
    cut.truncate(cut.len() / 2);
    assert_eq!(
        why(made(cut)),
        "it could not be decoded, so the file is damaged or cut off"
    );
}

#[test]
fn a_color_profile_stays_when_it_is_about_the_colors_that_are_sent() {
    let with_profile = |space: &[u8]| {
        let mut profile = vec![7; 128];
        profile[16..20].copy_from_slice(space);
        let mut bytes = Vec::new();
        let mut encoder = PngEncoder::new(&mut bytes);
        encoder
            .set_icc_profile(profile.clone())
            .expect("it takes one");
        let pixels = drawn(4, 4);
        encoder
            .write_image(pixels.as_bytes(), 4, 4, ExtendedColorType::Rgb8)
            .expect("it encodes");
        (profile, made(bytes).expect("it fits"))
    };
    let kept = |fitted: &Fitted| {
        let bytes = Cursor::new(fitted.file.bytes());
        let mut decoder = ImageReader::with_format(bytes, ImageFormat::Png)
            .into_decoder()
            .expect("a picture");
        decoder.icc_profile().expect("it can be read")
    };
    let (profile, fitted) = with_profile(b"RGB ");
    assert_eq!(kept(&fitted), Some(profile));
    let (_, fitted) = with_profile(b"CMYK");
    assert_eq!(kept(&fitted), None);
}

#[test]
fn a_png_that_providers_would_refuse_goes_as_a_jpeg() {
    let mut noise = 1_u32;
    let image = RgbaImage::from_fn(1400, 1400, |_, _| {
        noise ^= noise << 13;
        noise ^= noise >> 17;
        noise ^= noise << 5;
        let [red, green, blue, _] = noise.to_le_bytes();
        Rgba([red, green, blue, 255])
    });
    let fitted = made(encoded(&image.into(), ImageFormat::Png)).expect("it fits");
    let kind = fitted.file.kind().expect("a kind");
    assert_eq!(kind.media_type(), "image/jpeg");
    assert!(fitted.file.bytes().len() < LARGEST_SENT);

    let clear = on_white(RgbaImage::from_pixel(1, 1, Rgba([0, 0, 0, 0])).into());
    assert_eq!(clear.into_rgb8().get_pixel(0, 0), &Rgb([255, 255, 255]));
    let gray = on_white(GrayAlphaImage::from_pixel(1, 1, image::LumaA([0, 255])).into());
    assert_eq!(gray.into_luma8().get_pixel(0, 0), &image::Luma([0]));
}

/// A session sends what it has with every request, so one that is refused would end it.
#[test]
fn a_color_profile_cannot_make_a_picture_too_large() {
    let mut profile = vec![7; LARGEST_PROFILE + 1];
    profile[16..20].copy_from_slice(b"RGB ");
    let pixels = drawn(4, 4);
    for format in [ImageFormat::Png, ImageFormat::Jpeg] {
        let mut bytes = Vec::new();
        match format {
            ImageFormat::Png => encode(PngEncoder::new(&mut bytes), &pixels, Some(profile.clone())),
            _ => encode(JpegEncoder::new(&mut bytes), &pixels, Some(profile.clone())),
        }
        .expect("it encodes");
        let fitted = made(bytes).expect("it fits");
        assert!(fitted.file.bytes().len() < LARGEST_PROFILE, "{format:?}");
    }
}

#[test]
fn a_very_long_picture_is_made_smaller_too() {
    let fitted = made(png(40_000, 1)).expect("it fits");
    assert_eq!((fitted.size, fitted.shown), ((40_000, 1), (LONGEST, 1)));
}
