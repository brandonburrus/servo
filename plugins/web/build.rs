//! Packs the files of the page into the crate, each compressed by itself.
//!
//! `page` is a link to what `npm run build` makes in `app/page`, which `cargo package` follows.
//! Git ignores those files, so a build without them works and has no page.

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::GzEncoder;

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap_or_default()).join("page");
    // Cargo counts a watched path that is missing as changed, and would compile this crate and
    // `servo` again on every build. The crate's own directory holds the link, and Cargo sees
    // there when the page has been built.
    let watched = if root.is_dir() { "page" } else { "." };
    println!("cargo:rerun-if-changed={watched}");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap_or_default());
    let mut files = Vec::new();
    if root.is_dir() {
        collect(&root, &root, &mut files)?;
    }
    files.sort();
    let mut list = String::from("&[\n");
    for (at, name) in files.iter().enumerate() {
        let packed = out.join(format!("{at}.gz"));
        let mut to = GzEncoder::new(fs::File::create(&packed)?, Compression::best());
        to.write_all(&fs::read(root.join(name))?)?;
        to.finish()?;
        let (path, media) = (format!("/{name}"), media(name));
        writeln!(
            list,
            "File {{ path: {path:?}, media: {media:?}, packed: include_bytes!({packed:?}) }},"
        )
        .map_err(io::Error::other)?;
    }
    list.push(']');
    fs::write(out.join("page.rs"), list)
}

fn collect(root: &Path, dir: &Path, files: &mut Vec<String>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            collect(root, &path, files)?;
        } else if let Some(name) = path.strip_prefix(root).ok().and_then(Path::to_str) {
            files.push(name.to_owned());
        }
    }
    Ok(())
}

/// What a browser is told that a file is. It believes nothing else, so one that is missing
/// here would not load.
fn media(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|(_, end)| end) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "webmanifest") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("ttf") => "font/ttf",
        Some("woff2") => "font/woff2",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}
