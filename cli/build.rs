//! Records the triple, release notes, and docs pages this build was compiled
//! with, so `servo --version`, `/changelog`, and `servo docs` can answer without
//! asking at runtime.
//!
//! Cargo sets `TARGET` for build scripts only, and it is worth carrying: it is
//! the triple the binary was built for, which is not always the one it happens
//! to be running on.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!(
        "cargo:rustc-env=SERVO_TARGET={}",
        env::var("TARGET").unwrap_or_default()
    );

    let version = env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let changelog_dir = manifest_dir.join("changelog");
    let snapshot = changelog_dir.join(format!("{version}.md"));
    println!("cargo:rerun-if-changed={}", changelog_dir.display());
    println!("cargo:rerun-if-changed={}", snapshot.display());

    let contents = fs::read_to_string(&snapshot)
        .ok()
        .filter(|contents| valid_snapshot(contents, &version));
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap_or_default());
    let generated = match contents {
        Some(contents) => {
            format!("pub(crate) const CHANGELOG: Option<&str> = Some({contents:?});\n")
        }
        None => "pub(crate) const CHANGELOG: Option<&str> = None;\n".to_owned(),
    };
    if let Err(error) = fs::write(out_dir.join("changelog.rs"), generated) {
        panic!("could not write embedded changelog: {error}");
    }
    embed_docs(&manifest_dir.join("docs"), &out_dir);
}

/// The manual `servo docs` reads. `docs` is a link to the site's current pages,
/// which `cargo package` follows, so a published crate carries a copy of its own.
fn embed_docs(docs: &Path, out_dir: &Path) {
    let mut pages = Vec::new();
    collect(docs, docs, &mut pages);
    assert!(
        !pages.is_empty(),
        "no docs pages under {}: is the link to docs/content/latest there?",
        docs.display()
    );
    pages.sort();
    let entries: String = pages
        .iter()
        .map(|(name, path)| format!("    ({name:?}, include_str!({path:?})),\n"))
        .collect();
    let generated = format!("const PAGES: &[(&str, &str)] = &[\n{entries}];\n");
    if let Err(error) = fs::write(out_dir.join("docs.rs"), generated) {
        panic!("could not write embedded docs: {error}");
    }
}

/// Every page under `dir`, as its name under `root` and its path.
fn collect(root: &Path, dir: &Path, pages: &mut Vec<(String, String)>) {
    // A directory's own change is a page added or removed; a page's own is seen
    // through `include_str!`.
    println!("cargo:rerun-if-changed={}", dir.display());
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        if path.is_dir() {
            collect(root, &path, pages);
        } else if path
            .extension()
            .is_some_and(|ext| ext == "mdx" || ext == "md")
            && let Ok(name) = path.with_extension("").strip_prefix(root)
        {
            pages.push((name.display().to_string(), path.display().to_string()));
        }
    }
}

fn valid_snapshot(contents: &str, version: &str) -> bool {
    let mut lines = contents.lines().filter(|line| !line.trim().is_empty());
    let heading = format!("## [{version}]");
    lines
        .next()
        .is_some_and(|line| line.trim_start().starts_with(&heading))
}
