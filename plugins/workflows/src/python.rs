//! The module that scripts import to read how their group stands and to answer.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use servo_agent_plugin_sdk::helpers::files::{Replace, Sync};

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
        // Several groups can be at this together, and each puts a whole one there.
        Replace::new(&file)
            .synced(Sync::Not)
            .write(MODULE.as_bytes())?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_that_begin_together_all_find_the_module() {
        for _ in 0..50 {
            let dir = tempfile::tempdir().unwrap();
            let begin = std::sync::Barrier::new(8);
            std::thread::scope(|scope| {
                let ask = || {
                    begin.wait();
                    env(dir.path())
                };
                let asked: Vec<_> = (0..8).map(|_| scope.spawn(ask)).collect();
                for one in asked {
                    one.join().unwrap().unwrap();
                }
            });
            let files = fs::read_dir(dir.path().join("python")).unwrap();
            assert_eq!(files.count(), 1);
        }
    }
}
