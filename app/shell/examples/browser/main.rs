//! The browser of the app in a window of its own, for `test/browser.py`. It takes one JSON object for each
//! line on its input, with the name of a call and what it is given, and writes what the page would hear.

#[cfg(target_os = "macos")]
mod mac;

fn main() {
    #[cfg(target_os = "macos")]
    mac::main();
}
