//! Making a picture fit: small enough for any provider, and with nothing in it but what
//! can be seen.

use std::io::Cursor;
use std::sync::{Arc, LazyLock};

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as Filter, PngEncoder};
use image::imageops::FilterType;
use image::{
    DynamicImage, ExtendedColorType, ImageDecoder as _, ImageEncoder, ImageError, ImageFormat,
    ImageReader, Limits, Rgba,
};
use servo_agent_plugin_sdk::{Attachment, AttachmentKind, Error, Picture, PictureRegion, Result};
use tokio::sync::Semaphore;

/// The longest side that is sent. Providers scale a larger one down themselves, or refuse it.
const LONGEST: u32 = 1568;

/// The largest file that is read, which is the most that can be attached.
pub(crate) const LARGEST: usize = 32 * 1024 * 1024;

/// The most pixels that are decoded. A small file can claim any number of them.
const MOST_PIXELS: u64 = 64_000_000;

/// The most memory that a decoder may take: those pixels with 16 bits for each of four
/// colors.
const MOST_MEMORY: u64 = MOST_PIXELS * 8;

/// How good a JPEG is, and what is tried when that is too large: noise is, at this size.
const JPEG_QUALITIES: [u8; 3] = [85, 60, 30];

/// The largest file that is sent. Some providers take 5 MB for a picture, counted in base64.
const LARGEST_SENT: usize = 3_750_000;

/// The largest color profile that is kept. Those of screens and cameras have a few KiB.
const LARGEST_PROFILE: usize = 256 * 1024;

/// The longest side that is scaled well. On the way the scaler holds a row of this many pixels
/// for each row it makes, in 16 bytes each.
const LONGEST_SCALED: u32 = 4 * LONGEST;

/// One picture is decoded at a time in the process, however many agents look at one.
static DECODING: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(1)));

/// A picture that fits, and the sizes it has and had.
#[derive(Debug)]
pub(super) struct Fitted {
    pub(super) file: Attachment,
    pub(super) size: (u32, u32),
    pub(super) region: Option<PictureRegion>,
    pub(super) shown: (u32, u32),
}

/// Make `picture` fit.
pub(super) async fn fit(picture: Picture) -> Result<Fitted> {
    alone(move || fitted(&picture)).await
}

/// The width and height of the picture in `bytes`, the right way up, once all of it could be
/// decoded. The bytes come back with them.
pub(super) async fn measured(bytes: Vec<u8>) -> Result<((u32, u32), Vec<u8>)> {
    alone(move || {
        let (_, image, _) = decoded(&bytes)?;
        Ok(((image.width(), image.height()), bytes))
    })
    .await
}

/// Do `work` when no other picture is decoded, away from the session's own threads.
async fn alone<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    let broken = || Error::Invalid("it could not be decoded".to_owned());
    let permit = Arc::clone(&DECODING).acquire_owned().await;
    tokio::task::spawn_blocking(move || {
        // Held in here, because the work goes on when nobody waits for it any more.
        let _permit = permit;
        work()
    })
    .await
    .unwrap_or_else(|_| Err(broken()))
}

fn format_of(bytes: &[u8]) -> Option<ImageFormat> {
    match AttachmentKind::sniff(bytes)? {
        AttachmentKind::Png => Some(ImageFormat::Png),
        AttachmentKind::Jpeg => Some(ImageFormat::Jpeg),
        AttachmentKind::Gif => Some(ImageFormat::Gif),
        AttachmentKind::Webp => Some(ImageFormat::WebP),
        _ => None,
    }
}

fn undecoded(error: &ImageError) -> Error {
    Error::Invalid(match error {
        ImageError::Limits(_) => too_many_pixels(),
        ImageError::Unsupported(_) => "it is of a kind that Servo cannot decode".to_owned(),
        // What a decoder says is about its own insides.
        _ => "it could not be decoded, so the file is damaged or cut off".to_owned(),
    })
}

fn too_many_pixels() -> String {
    format!(
        "it has more than {} million pixels",
        MOST_PIXELS / 1_000_000
    )
}

/// A file's picture the right way up, and its color profile.
fn decoded(bytes: &[u8]) -> Result<(ImageFormat, DynamicImage, Option<Vec<u8>>)> {
    if bytes.len() > LARGEST {
        return Err(Error::Invalid(format!(
            "it is over {} MiB",
            LARGEST / (1024 * 1024)
        )));
    }
    let format = format_of(bytes)
        .ok_or_else(|| Error::Invalid("it is not a PNG, JPEG, GIF, or WebP picture".to_owned()))?;
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_alloc = Some(MOST_MEMORY);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|error| undecoded(&error))?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MOST_PIXELS {
        return Err(Error::Invalid(too_many_pixels()));
    }
    // Neither is worth losing the picture over.
    let turn = decoder.orientation().ok();
    let profile = decoder.icc_profile().ok().flatten();
    let profile = profile.filter(|profile| profile.len() <= LARGEST_PROFILE);
    let mut image = DynamicImage::from_decoder(decoder).map_err(|error| undecoded(&error))?;
    if let Some(turn) = turn {
        image.apply_orientation(turn);
    }
    Ok((format, image, profile))
}

fn fitted(picture: &Picture) -> Result<Fitted> {
    let (format, mut image, profile) = decoded(&picture.bytes)?;
    let size = (image.width(), image.height());
    let region = picture
        .region
        .map(|region| inside(region, size))
        .transpose()?;
    if let Some(part) = region {
        image = image.crop_imm(part.x, part.y, part.width, part.height);
    }
    if image.width().max(image.height()) > 4 * LONGEST_SCALED {
        // It holds nothing but the pixels it makes.
        image = image.thumbnail(LONGEST_SCALED, LONGEST_SCALED);
    }
    if image.width().max(image.height()) > LONGEST {
        image = image.resize(LONGEST, LONGEST, FilterType::CatmullRom);
    }
    let image = eight_bits(image);
    let shown = (image.width(), image.height());
    let profile = profile.filter(|profile| describes(profile, &image));
    let bytes = written(image, format, profile)
        .map_err(|error| Error::Other(format!("it could not be made to fit: {error}")))?;
    Ok(Fitted {
        file: Attachment::new(&picture.name, bytes),
        size,
        region,
        shown,
    })
}

/// The part of a picture of this size that `region` covers.
fn inside(region: PictureRegion, (width, height): (u32, u32)) -> Result<PictureRegion> {
    let PictureRegion { x, y, .. } = region;
    if x >= width || y >= height || region.width == 0 || region.height == 0 {
        return Err(Error::Invalid(format!(
            "the region is outside the picture, which is {width} x {height}"
        )));
    }
    Ok(PictureRegion::new(
        x,
        y,
        region.width.min(width - x),
        region.height.min(height - y),
    ))
}

/// The same picture with 8 bits for each color, which is what every encoder here takes.
fn eight_bits(image: DynamicImage) -> DynamicImage {
    let color = image.color();
    match (color.has_color(), color.has_alpha()) {
        (true, true) => image.into_rgba8().into(),
        (true, false) => image.into_rgb8().into(),
        (false, true) => image.into_luma_alpha8().into(),
        (false, false) => image.into_luma8().into(),
    }
}

/// Whether a color profile is about the colors that the picture has now. That of a printed
/// JPEG is not, once its four inks were decoded to three colors.
fn describes(profile: &[u8], image: &DynamicImage) -> bool {
    let space: &[u8] = if image.color().has_color() {
        b"RGB "
    } else {
        b"GRAY"
    };
    profile.get(16..20) == Some(space)
}

fn written(
    image: DynamicImage,
    format: ImageFormat,
    profile: Option<Vec<u8>>,
) -> std::result::Result<Vec<u8>, ImageError> {
    if format == ImageFormat::Jpeg {
        return jpeg(&image, profile);
    }
    let mut bytes = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut bytes, CompressionType::Default, Filter::Adaptive);
    encode(encoder, &image, profile.clone())?;
    if bytes.len() > LARGEST_SENT {
        return jpeg(&on_white(image), profile);
    }
    Ok(bytes)
}

fn jpeg(
    image: &DynamicImage,
    profile: Option<Vec<u8>>,
) -> std::result::Result<Vec<u8>, ImageError> {
    let mut bytes = Vec::new();
    for quality in JPEG_QUALITIES {
        bytes.clear();
        let encoder = JpegEncoder::new_with_quality(&mut bytes, quality);
        encode(encoder, image, profile.clone())?;
        if bytes.len() <= LARGEST_SENT {
            break;
        }
    }
    Ok(bytes)
}

fn encode(
    mut encoder: impl ImageEncoder,
    image: &DynamicImage,
    profile: Option<Vec<u8>>,
) -> std::result::Result<(), ImageError> {
    if let Some(profile) = profile {
        // One that the format has no room for is left out.
        let _ = encoder.set_icc_profile(profile);
    }
    encoder.write_image(
        image.as_bytes(),
        image.width(),
        image.height(),
        ExtendedColorType::from(image.color()),
    )
}

/// The picture as it looks on a white page, for a format that has no see-through pixels.
fn on_white(image: DynamicImage) -> DynamicImage {
    let color = image.color();
    if !color.has_alpha() {
        return image;
    }
    let mut pixels = image.into_rgba8();
    for Rgba([red, green, blue, alpha]) in pixels.pixels_mut() {
        let seen = u16::from(*alpha);
        for value in [red, green, blue] {
            let mixed = (u16::from(*value) * seen + 255 * (255 - seen)) / 255;
            *value = u8::try_from(mixed).unwrap_or(u8::MAX);
        }
    }
    let flat = DynamicImage::from(pixels);
    if color.has_color() {
        flat.into_rgb8().into()
    } else {
        flat.into_luma8().into()
    }
}

#[cfg(test)]
mod tests;
