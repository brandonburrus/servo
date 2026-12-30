//! The module that scripts import to read how their group stands and to answer.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const MODULE: &str = include_str!("servo_workflow.py");

/// The variables with which a script of the run in `dir` finds the module, once that is there.
///
/// It is in the folder of the run, which no command can change, and as old as the Servo that
/// runs the script.
pub(crate) fn env(dir: &Path) -> io::Result<Vec<(String, String)>> {
    let folder: PathBuf = dir.join("python");
    let file = folder.join("servo_workflow.py");
    if fs::read(&file).ok().as_deref() != Some(MODULE.as_bytes()) {
        fs::create_dir_all(&folder)?;
        let new = folder.join("servo_workflow.py.new");
        fs::write(&new, MODULE)?;
        fs::rename(new, file)?;
    }
    Ok(vec![
        ("PYTHONPATH".to_owned(), folder.display().to_string()),
        // It has nowhere to put them.
        ("PYTHONDONTWRITEBYTECODE".to_owned(), "1".to_owned()),
    ])
}

/// Whether there is a `python3` that a script could run with.
pub(crate) fn is_there() -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|folder| folder.join("python3").is_file())
}
