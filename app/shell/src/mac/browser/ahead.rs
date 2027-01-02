//! Chromium's files read ahead of its start. Each of its processes wants all of them at once, and from a disk that
//! has not read them since the Mac started that takes many seconds. macOS keeps what was read for as long as the
//! memory is free, so nothing of Chromium is in the app or runs.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

/// For so long nothing else is likely to have taken their memory.
const STAYS: Duration = Duration::from_secs(60);
static READ_AT: Mutex<Option<Instant>> = Mutex::new(None);

/// Read them in the background, unless that was done just now.
pub fn read() {
    let Ok(frameworks) = super::chromium::frameworks() else {
        return;
    };
    let Ok(mut at) = READ_AT.lock() else {
        return;
    };
    if at.is_some_and(|it| it.elapsed() < STAYS) {
        return;
    }
    *at = Some(Instant::now());
    std::thread::spawn(move || {
        for file in files(&frameworks) {
            // What can't be read is for the start to tell.
            let _ = fs::File::open(file).and_then(|mut it| io::copy(&mut it, &mut io::sink()));
        }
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
