//! Records the triple and the docs pages this build was compiled with, so
//! `servo --version` and `servo docs` can answer without asking at runtime.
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

    // The release workflow sets it, so that a release binary knows that it is one and may
    // replace itself. Nothing reads it when servo runs.
    println!("cargo:rerun-if-env-changed=SERVO_RELEASE_BUILD");
    println!("cargo:rustc-check-cfg=cfg(servo_release)");
    if env::var_os("SERVO_RELEASE_BUILD").is_some_and(|value| !value.is_empty()) {
        println!("cargo:rustc-cfg=servo_release");
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap_or_default());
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
