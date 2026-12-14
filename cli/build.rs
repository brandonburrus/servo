//! Records where this build came from, so `servo --version` can say it without
//! asking anything at runtime.
//!
//! The commit is read from Git when the crate is built inside its repository and
//! is `unknown` otherwise: a source tarball from crates.io carries no history,
//! and a version line that guessed would be worse than one that admits it. The
//! target comes from cargo, which is the triple the binary was compiled for
//! rather than the one it happens to be running on.

use std::env;
use std::path::Path;
use std::process::{Command, Stdio};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!(
        "cargo:rustc-env=SERVO_TARGET={}",
        env::var("TARGET").unwrap_or_default()
    );

    let manifest_dir = env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let manifest = Path::new(&manifest_dir);
    let commit =
        git(manifest, &["rev-parse", "--short=7", "HEAD"]).unwrap_or_else(|| "unknown".to_owned());
    println!("cargo:rustc-env=SERVO_COMMIT={commit}");

    // A new commit is a new input, and cargo's own cache has no reason to notice:
    // nothing the crate compiles changes when HEAD moves.
    if let Some(git_dir) = git(manifest, &["rev-parse", "--absolute-git-dir"]) {
        println!("cargo:rerun-if-changed={git_dir}/HEAD");
    }
}

/// One line from `git`, or nothing when Git is missing, silent, or unhappy.
fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (!text.is_empty()).then_some(text)
}
