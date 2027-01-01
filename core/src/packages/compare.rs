//! How the files of two versions of a package differ, line by line.
//!
//! Git compares them, in a repository of its own that has nothing else in it. Neither what a
//! package says of its files in a `.gitattributes` nor a filter of the owner has a part in it.

use std::fs;
use std::io::Write as _;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::process::{Command, Stdio};

use servo_agent_plugin_sdk::changes::AROUND;
use servo_agent_plugin_sdk::changes::git::{self as changes, Problem};
use servo_agent_plugin_sdk::{ChangedFile, FileDiff};

use super::files::FileChanges;
use super::git;

/// The most files whose lines are compared.
const MOST: usize = 200;

/// One file that differs, with its lines when it is among the first [`MOST`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Compared {
    pub file: ChangedFile,
    pub diff: Option<FileDiff>,
}

/// How each of the files that `changed` names differs between `old` and `new`, with `scratch`,
/// which must not exist, to work in.
pub(super) fn compare(
    scratch: &Path,
    old: &Path,
    new: &Path,
    changed: &FileChanges,
) -> Result<Vec<Compared>, String> {
    git::scratch(scratch).map_err(|error| error.problem().to_owned())?;
    let repository = Repository { scratch };
    repository.run(&["init", "--quiet", "--bare", "--template=", "."], b"")?;
    let before = changed.changed.iter().chain(&changed.removed);
    let after = changed.changed.iter().chain(&changed.added);
    let before = repository.tree(old, before)?;
    let after = repository.tree(new, after)?;
    let run = |args: &[&str], stdin: &[u8]| repository.run(args, stdin);
    let files = changes::files(run, &before, &after).map_err(said)?;
    let compared = files.into_iter().enumerate().map(|(at, file)| {
        let diff = match at < MOST {
            true => Some(changes::hunks(run, &file, AROUND).map_err(said)?),
            false => None,
        };
        Ok(Compared { file, diff })
    });
    compared.collect()
}

fn said(problem: Problem<String>) -> String {
    match problem {
        Problem::Git(problem) => problem,
        Problem::Unreadable(problem) => problem.to_owned(),
        _ => "git could not compare them".to_owned(),
    }
}

struct Repository<'a> {
    scratch: &'a Path,
}

impl Repository<'_> {
    fn run(&self, args: &[&str], stdin: &[u8]) -> Result<Vec<u8>, String> {
        let mut command: Command = git::alone(self.scratch);
        command.args(args);
        if stdin.is_empty() {
            return git::run_bytes(command);
        }
        // From a file, so that git never waits for input while this waits for its output.
        let input = self.scratch.join("input");
        let read = fs::write(&input, stdin).and_then(|()| fs::File::open(&input));
        command.stdin(Stdio::from(read.map_err(|error| error.to_string())?));
        git::run_bytes(command)
    }

    /// The tree of `paths` as they are in `root`.
    fn tree<'p>(
        &self,
        root: &Path,
        paths: impl Iterator<Item = &'p String>,
    ) -> Result<String, String> {
        let mut entries: Vec<(&str, &str, Option<String>)> = Vec::new();
        let mut asked = Vec::new();
        for path in paths {
            let file = root.join(path);
            let Ok(meta) = fs::symlink_metadata(&file) else {
                continue;
            };
            if meta.is_symlink() {
                let target = fs::read_link(&file).map_err(|error| error.to_string())?;
                let id = self.object(target.as_os_str().as_bytes())?;
                entries.push((path, "120000", Some(id)));
            } else if meta.is_file() {
                let mode = match super::files::is_executable(&meta) {
                    true => "100755",
                    false => "100644",
                };
                // The list that git reads has one path on each line.
                match file.as_os_str().as_bytes().contains(&b'\n') {
                    true => {
                        let content = fs::read(&file).map_err(|error| error.to_string())?;
                        entries.push((path, mode, Some(self.object(&content)?)));
                    }
                    false => {
                        writeln!(asked, "{}", file.display()).map_err(|error| error.to_string())?;
                        entries.push((path, mode, None));
                    }
                }
            }
        }
        let made = match asked.is_empty() {
            true => Vec::new(),
            false => {
                let args = ["hash-object", "-w", "--no-filters", "--stdin-paths"];
                self.run(&args, &asked)?
            }
        };
        let made = String::from_utf8_lossy(&made).into_owned();
        let mut made = made.lines();
        let mut index = Vec::new();
        for (path, mode, id) in &entries {
            let id = match id {
                Some(id) => id.as_str(),
                None => made.next().ok_or("git left out a file")?,
            };
            write!(index, "{mode} {id}\t{path}\0").map_err(|error| error.to_string())?;
        }
        self.run(&["read-tree", "--empty"], b"")?;
        if !index.is_empty() {
            self.run(&["update-index", "-z", "--index-info"], &index)?;
        }
        let tree = self.run(&["write-tree"], b"")?;
        Ok(String::from_utf8_lossy(&tree).trim().to_owned())
    }

    fn object(&self, content: &[u8]) -> Result<String, String> {
        let id = self.run(&["hash-object", "-w", "--stdin"], content)?;
        Ok(String::from_utf8_lossy(&id).trim().to_owned())
    }
}

#[cfg(test)]
mod tests {
    use servo_agent_plugin_sdk::ChangeStatus;

    use super::super::testing::write;
    use super::*;

    #[test]
    fn each_file_that_differs_is_compared_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (dir.path().join("old"), dir.path().join("new"));
        let attributes = (".gitattributes", "* -diff text eol=crlf\n");
        write(&old, &[attributes, ("a.md", "one\ntwo\n"), ("gone", "x\n")]);
        write(&new, &[attributes, ("a.md", "one\n2\n"), ("a\nb", "new\n")]);
        std::os::unix::fs::symlink("a.md", new.join("link")).unwrap();
        let changed = FileChanges {
            added: vec!["a\nb".to_owned(), "link".to_owned()],
            changed: vec!["a.md".to_owned()],
            removed: vec!["gone".to_owned()],
        };

        let compared = compare(&dir.path().join("work"), &old, &new, &changed).unwrap();

        let files: Vec<_> = compared
            .iter()
            .map(|compared| {
                let counts = compared.file.counts.unwrap();
                let file = &compared.file;
                (&*file.path, file.status, counts.added, counts.removed)
            })
            .collect();
        assert_eq!(
            files,
            [
                ("a\nb", ChangeStatus::Added, 1, 0),
                ("a.md", ChangeStatus::Modified, 1, 1),
                ("gone", ChangeStatus::Deleted, 0, 1),
                ("link", ChangeStatus::Added, 1, 0),
            ]
        );
        let Some(FileDiff::Hunks { hunks }) = &compared[1].diff else {
            panic!("{:?}", compared[1]);
        };
        assert_eq!(hunks[0].lines.len(), 3);
    }
}
