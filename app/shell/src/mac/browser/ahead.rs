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
    let kind = std::env::var("SERVO_TRY").unwrap_or_default();
    if kind == "none" {
        return;
    }
    let Ok(frameworks) = super::chromium::frameworks() else {
        return;
    };
    if IS_READING.swap(true, Relaxed) {
        return;
    }
    std::thread::spawn(move || {
        let began = std::time::Instant::now();
        eprintln!("TRY reads");
        let helpers = frameworks.clone();
        let warms = std::thread::spawn(move || {
            for name in ["", " (GPU)", " (Renderer)"] {
                if kind != "three" {
                    break;
                }
                let program =
                    helpers.join(format!("Servo Helper{name}.app/Contents/MacOS/Servo Helper{name}"));
                let _ = std::process::Command::new(program).output();
                eprintln!("TRY warm{name} {} ms", began.elapsed().as_millis());
            }
        });
        for file in files(&frameworks) {
            // What can't be read is for the start to tell.
            let _ = fs::File::open(file).and_then(|mut it| io::copy(&mut it, &mut io::sink()));
        }
        eprintln!("TRY read {} ms", began.elapsed().as_millis());
        let _ = warms.join();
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
