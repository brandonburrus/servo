//! Records the triple and release notes this build was compiled with, so
//! `servo --version` and `/changelog` can answer without asking at runtime.
//!
//! Cargo sets `TARGET` for build scripts only, and it is worth carrying: it is
//! the triple the binary was built for, which is not always the one it happens
//! to be running on.

use std::env;
use std::fs;
use std::path::PathBuf;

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
}

fn valid_snapshot(contents: &str, version: &str) -> bool {
    let mut lines = contents.lines().filter(|line| !line.trim().is_empty());
    let heading = format!("## [{version}]");
    lines
        .next()
        .is_some_and(|line| line.trim_start().starts_with(&heading))
}
