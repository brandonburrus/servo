//! A picture that a command shows the model or the user, and what became of it.

/// A part of a picture, in the pixels of its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PictureRegion {
    /// How far its left edge is from the picture's.
    pub x: u32,
    /// How far its top edge is from the picture's.
    pub y: u32,
    /// How wide it is.
    pub width: u32,
    /// How high it is.
    pub height: u32,
}

impl PictureRegion {
    /// The part of `width` by `height` pixels whose top left corner is at `x`, `y`.
    #[must_use]
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

/// A picture for the model, as the bytes of its file.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Picture {
    /// What it is called in the conversation.
    pub name: String,
    /// A PNG, JPEG, GIF, or WebP file.
    pub bytes: Vec<u8>,
    /// The part to show, in place of all of it.
    pub region: Option<PictureRegion>,
}

/// Prints the size and never the bytes.
impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Picture")
            .field("name", &self.name)
            .field("bytes", &self.bytes.len())
            .field("region", &self.region)
            .finish()
    }
}

impl Picture {
    /// All of the picture in `bytes`.
    #[must_use]
    pub fn new(name: impl Into<String>, bytes: Vec<u8>) -> Self {
        Self {
            name: name.into(),
            bytes,
            region: None,
        }
    }

    /// Only this part of it. What reaches past an edge is cut there.
    #[must_use]
    pub const fn with_region(mut self, region: PictureRegion) -> Self {
        self.region = Some(region);
        self
    }
}

/// How a picture reaches the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ShownPicture {
    /// Its place among the pictures of the bash call, from 1.
    pub number: usize,
    /// The width and height of the file's picture, the right way up.
    pub size: (u32, u32),
    /// The part that is shown, cut at the edges, when only a part was asked for.
    pub region: Option<PictureRegion>,
    /// The width and height that the model gets.
    pub shown: (u32, u32),
}

impl ShownPicture {
    /// The picture at place `number`, of `size`, shown whole at the size `shown`.
    #[must_use]
    pub const fn new(number: usize, size: (u32, u32), shown: (u32, u32)) -> Self {
        Self {
            number,
            size,
            region: None,
            shown,
        }
    }

    /// Say that only this part of it is shown.
    #[must_use]
    pub const fn with_region(mut self, region: Option<PictureRegion>) -> Self {
        self.region = region;
        self
    }
}

/// A picture for the user, as the bytes of its file.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PictureToShow {
    /// What it is called in the conversation.
    pub name: String,
    /// A PNG, JPEG, GIF, or WebP file, which is kept as it is.
    pub bytes: Vec<u8>,
    /// What it shows, in a few words on one line.
    pub caption: Option<String>,
}

/// Prints the size and never the bytes.
impl std::fmt::Debug for PictureToShow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PictureToShow")
            .field("name", &self.name)
            .field("bytes", &self.bytes.len())
            .field("caption", &self.caption)
            .finish()
    }
}

impl PictureToShow {
    #[must_use]
    pub fn new(name: impl Into<String>, bytes: Vec<u8>) -> Self {
        Self {
            name: name.into(),
            bytes,
            caption: None,
        }
    }

    #[must_use]
    pub fn with_caption(mut self, caption: Option<String>) -> Self {
        self.caption = caption;
        self
    }
}

/// What became of the pictures that a command showed the user.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct PicturesForUser {
    /// For each, the width and height of its picture the right way up, or why it is not shown.
    pub pictures: Vec<crate::Result<(u32, u32)>>,
    /// Whether they can be laid over each other, when that was asked for.
    pub compared: bool,
}

impl PicturesForUser {
    #[must_use]
    pub const fn new(pictures: Vec<crate::Result<(u32, u32)>>, compared: bool) -> Self {
        Self { pictures, compared }
    }
}
