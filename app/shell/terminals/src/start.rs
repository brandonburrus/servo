//! How a shell is started: as the owner's login shell, and with the marks around its commands.

use crate::Open;
use portable_pty::CommandBuilder;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// The files that have each shell mark its commands, which are the app's own. Nothing of the owner's is changed.
const FILES: [(&str, &str); 3] = [
    ("zsh/.zshenv", include_str!("../marks/zsh/.zshenv")),
    ("bash.sh", include_str!("../marks/bash.sh")),
    ("fish.fish", include_str!("../marks/fish.fish")),
];

pub fn command(open: &Open) -> CommandBuilder {
    let mut it = CommandBuilder::new(&open.shell);
    it.cwd(&open.folder);
    it.env("TERM", "xterm-256color");
    it.env("COLORTERM", "truecolor");
    it.env("TERM_PROGRAM", "Servo");
    it.env_remove("TERM_PROGRAM_VERSION");
    // Finder gives an app none, and programs would take what is not ASCII for something else.
    if ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .all(|name| it.get_env(name).is_none())
    {
        it.env("LANG", "en_US.UTF-8");
    }
    let name = Path::new(&open.shell)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let marks = written(&open.marks).ok();
    match (name.as_ref(), marks) {
        ("zsh", Some(files)) => {
            if let Some(own) = it.get_env("ZDOTDIR").map(ToOwned::to_owned) {
                it.env("SERVO_ZDOTDIR", own);
            }
            it.env("ZDOTDIR", files.join("zsh"));
            it.arg("-l");
        }
        // A login shell reads no such file, so the file does what one would.
        ("bash", Some(files)) => {
            it.arg("--init-file");
            it.arg(files.join("bash.sh"));
            it.arg("-i");
        }
        ("fish", Some(files)) => {
            let path = files
                .join("fish.fish")
                .to_string_lossy()
                .replace('\\', "\\\\")
                .replace('\'', "\\'");
            it.args(["-l", "-C", &format!("source '{path}'")]);
        }
        _ => it.arg("-l"),
    }
    it
}

fn written(folder: &Path) -> io::Result<PathBuf> {
    for (name, text) in FILES {
        let path = folder.join(name);
        if fs::read_to_string(&path).is_ok_and(|it| it == text) {
            continue;
        }
        fs::create_dir_all(path.parent().unwrap_or(folder))?;
        // Another terminal can start with the old one meanwhile.
        let new = path.with_extension("new");
        fs::write(&new, text)?;
        fs::rename(new, path)?;
    }
    Ok(folder.to_owned())
}
