//! Chromium's files read ahead of its start. Each of its processes wants all of them at once, and from a disk that
//! has not read them since the Mac started that takes many seconds. macOS keeps what was read for as long as the
//! memory is free, so nothing of Chromium is in the app or runs.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

static IS_READING: AtomicBool = AtomicBool::new(false);

/// Read them in the background, unless that is being done already.
pub fn read() {
    let Ok(frameworks) = super::chromium::frameworks() else {
        return;
    };
    if IS_READING.swap(true, Relaxed) {
        return;
    }
    std::thread::spawn(move || {
        for file in files(&frameworks) {
            // What can't be read is for the start to tell.
            let _ = fs::File::open(file).and_then(|mut it| io::copy(&mut it, &mut io::sink()));
        }
        IS_READING.store(false, Relaxed);
    });
}

/// The large ones first. The names of the languages are left out, of which Chromium reads one.
fn files(frameworks: &Path) -> Vec<PathBuf> {
    let framework = frameworks.join("Chromium Embedded Framework.framework");
    let mut all = vec![framework.join("Chromium Embedded Framework")];
    for folder in ["Resources", "Libraries"] {
        let inside = fs::read_dir(framework.join(folder)).into_iter().flatten();
        all.extend(
            inside
                .flatten()
                .map(|it| it.path())
                .filter(|it| it.is_file()),
        );
    }
    for kind in ["", " (GPU)", " (Renderer)"] {
        let name = format!("Servo Helper{kind}");
        all.push(frameworks.join(format!("{name}.app/Contents/MacOS/{name}")));
    }
    all
}
