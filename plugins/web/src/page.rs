//! The files of the page, as the build found them.

use crate::server::File;

/// Empty in a build without the page.
pub const PAGE: &[File] = include!(concat!(env!("OUT_DIR"), "/page.rs"));
