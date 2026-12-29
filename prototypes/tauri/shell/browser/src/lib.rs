//! Chromium in a view that lies under the page. The page leaves an opening where it is, so whatever
//! the page draws there, such as a menu, is on top. See `layer` for how the pointer finds its way.
//!
//! All of it runs on the main thread.

mod application;
mod chromium;
mod layer;
mod pump;

pub use chromium::Seen;
pub use layer::Place;

use objc2::MainThreadMarker;
use std::path::PathBuf;

pub struct Options {
    /// Where Chromium keeps its files.
    pub folder: PathBuf,
    /// `Servo Tauri Helper`: Chromium finds the others by this name.
    pub helper: PathBuf,
    pub background: u32,
}

/// Open an address, and start Chromium when this is the first.
pub fn open(address: &str, options: &Options, seen: impl Fn(Seen) + 'static) -> Result<(), String> {
    let main = MainThreadMarker::new().ok_or("The browser belongs to the main thread")?;
    if chromium::go(address) {
        return Ok(());
    }
    let page = layer::page(main).ok_or("There is no page to lie under")?;
    application::prepare(main);
    chromium::start(options)?;
    let under = layer::put_under(&page, main)?;
    chromium::create(&under, address, options, Box::new(seen))
}

pub fn place(place: Place) {
    if let Some(main) = MainThreadMarker::new() {
        layer::place(place, main);
    }
}

pub enum Step {
    Back,
    Forward,
    Reload,
    Stop,
}

pub fn step(step: &Step) {
    chromium::step(step);
}

/// Close the page and end Chromium's processes. The app is about to end.
pub fn end() {
    chromium::end();
}
