//! Records the triple this build was compiled for, so `servo --version` can say
//! it without asking anything at runtime.
//!
//! Cargo sets `TARGET` for build scripts only, and it is worth carrying: it is
//! the triple the binary was built for, which is not always the one it happens
//! to be running on.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!(
        "cargo:rustc-env=SERVO_TARGET={}",
        std::env::var("TARGET").unwrap_or_default()
    );
}
