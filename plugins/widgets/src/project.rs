//! The project of a session, and what of it stays closed to every widget.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// More places than this that stay closed, and the project is not opened at all.
const CLOSED_MOST: usize = 1_000;
/// How deep a folder without git is looked through for files that often hold secrets.
const DEEPEST: usize = 6;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Project {
    pub(crate) root: PathBuf,
    /// What is below `root` and stays closed.
    pub(crate) closed: Vec<PathBuf>,
}

impl Project {
    /// The project that work in `cwd` is about. `denied` is what the session's own commands
    /// can't read. There is none in a folder that holds `servo_home`, such as the owner's
    /// home folder.
    pub(crate) fn of(
        cwd: &Path,
        denied: &[PathBuf],
        servo_home: &Path,
    ) -> Result<Option<Self>, String> {
        let real = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let cwd = real(cwd);
        let root = git(&cwd, &["rev-parse", "--show-toplevel"]);
        let is_git = root.is_some();
        let root = root.map_or_else(|| cwd.clone(), |root| real(Path::new(root.trim_end())));
        if real(servo_home).starts_with(&root) || root.parent().is_none() {
            return Ok(None);
        }
        let mut closed: BTreeSet<PathBuf> = denied
            .iter()
            .filter(|path| path.starts_with(&root))
            .cloned()
            .collect();
        if is_git {
            let ignored = [
                "ls-files",
                "--others",
                "--ignored",
                "--exclude-standard",
                "--directory",
                "-z",
            ];
            let ignored = git(&root, &ignored).ok_or("git did not say which files it ignores")?;
            let ignored = ignored.split('\0').filter(|path| !path.is_empty());
            closed.extend(ignored.map(|path| root.join(path.trim_end_matches('/'))));
            closed.extend(sign_in(&root));
        }
        secrets(&root, 0, &mut closed);
        // What is below a closed folder is closed with it.
        let mut kept: Vec<PathBuf> = Vec::with_capacity(closed.len());
        for path in closed {
            if !kept.last().is_some_and(|last| path.starts_with(last)) {
                kept.push(path);
            }
        }
        if kept.len() > CLOSED_MOST {
            return Err(format!(
                "git ignores files in more than {CLOSED_MOST} places of this project"
            ));
        }
        Ok(Some(Self { root, closed: kept }))
    }
}

/// The settings of the repository, when a password is in them.
fn sign_in(root: &Path) -> Option<PathBuf> {
    let file = root.join(".git/config");
    let text = fs::read_to_string(&file).ok()?;
    let has_one = text.lines().any(|line| {
        let after = line.split_once("://").map(|(_, rest)| rest);
        let host = after.and_then(|rest| rest.split('/').next());
        line.to_ascii_lowercase().contains("extraheader") || host.is_some_and(|it| it.contains('@'))
    });
    has_one.then_some(file)
}

/// Add the files whose name says that they hold secrets, also where git has them.
fn secrets(at: &Path, depth: usize, closed: &mut BTreeSet<PathBuf>) {
    let Ok(entries) = fs::read_dir(at) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let path = entry.path();
        if closed.contains(&path) {
            continue;
        }
        if is_secret(&name) {
            closed.insert(path);
        } else if depth < DEEPEST
            && name != ".git"
            && name != "node_modules"
            && entry.file_type().is_ok_and(|kind| kind.is_dir())
        {
            secrets(&path, depth + 1, closed);
        }
    }
}

fn is_secret(name: &str) -> bool {
    let example = ["example", "sample", "template", "dist"];
    let env = name.strip_prefix(".env");
    env.is_some_and(|rest| {
        (rest.is_empty() || rest.starts_with('.'))
            && !example.iter().any(|word| rest.ends_with(word))
    }) || matches!(name, ".npmrc" | ".netrc" | ".pypirc")
}

/// What `git` prints in `at`. No setting of the repository has it start a program.
pub(crate) fn git(at: &Path, args: &[&str]) -> Option<String> {
    let said = Command::new("git")
        .args(["--no-optional-locks", "-c", "core.fsmonitor=false"])
        .args(["-c", "core.untrackedCache=false"])
        .arg("-C")
        .arg(at)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    said.status.success().then_some(())?;
    String::from_utf8(said.stdout).ok()
}

/// The branch that is checked out in `at`.
pub(crate) fn branch(at: &Path) -> Option<String> {
    let branch = git(at, &["symbolic-ref", "--short", "--quiet", "HEAD"])?;
    let branch = branch.trim();
    (!branch.is_empty()).then(|| branch.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository() -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        let at = home.path().join("shop");
        fs::create_dir_all(at.join("src")).unwrap();
        fs::create_dir_all(at.join("target/debug")).unwrap();
        assert!(git(home.path(), &["init", "--quiet", "shop"]).is_some());
        fs::write(at.join(".gitignore"), "target\nnotes.txt\n").unwrap();
        fs::write(at.join("notes.txt"), "x").unwrap();
        fs::write(at.join("target/debug/x"), "x").unwrap();
        fs::write(at.join("src/a.rs"), "x").unwrap();
        fs::write(at.join("src/.env.local"), "x").unwrap();
        fs::write(at.join(".env.example"), "x").unwrap();
        home
    }

    #[test]
    fn what_git_ignores_and_what_holds_secrets_stays_closed() {
        let home = repository();
        let at = home.path().join("shop").canonicalize().unwrap();
        let denied = [at.join("private"), PathBuf::from("/elsewhere")];
        let servo = home.path().join(".servo");
        let project = Project::of(&at.join("src"), &denied, &servo)
            .unwrap()
            .unwrap();
        assert_eq!(project.root, at);
        let closed = ["notes.txt", "private", "src/.env.local", "target"];
        assert_eq!(project.closed, closed.map(|path| at.join(path)));

        let config = at.join(".git/config");
        let mut text = fs::read_to_string(&config).unwrap();
        text.push_str("[remote \"origin\"]\n\turl = https://me:token@example.com/a\n");
        fs::write(&config, text).unwrap();
        let project = Project::of(&at, &[], &servo).unwrap().unwrap();
        assert!(project.closed.contains(&config));
    }

    #[test]
    fn a_folder_with_servos_own_in_it_is_no_project() {
        let home = tempfile::tempdir().unwrap();
        let servo = home.path().join(".servo");
        fs::create_dir(&servo).unwrap();
        assert_eq!(Project::of(home.path(), &[], &servo).unwrap(), None);
        let below = home.path().join("notes");
        fs::create_dir(&below).unwrap();
        fs::write(below.join(".env"), "x").unwrap();
        let project = Project::of(&below, &[], &servo).unwrap().unwrap();
        assert_eq!(project.closed, [below.canonicalize().unwrap().join(".env")]);
    }
}
