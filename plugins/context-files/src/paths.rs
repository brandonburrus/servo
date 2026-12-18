//! Which workspace paths a bash command names.
//!
//! This is a guess made from the command line, not from what the command did: the
//! plugin sits in a hook, and a hook sees a string. The guess only decides which
//! context files to attach, so a wrong answer costs a missing or extra attachment
//! and never a wrong command.

use std::path::{Component, Path, PathBuf};

use servo_agent_sdk::resolve_dir;

/// More paths than this in one command is a generated list, not something a
/// person pointed at.
const MAX_PATHS: usize = 64;

/// Characters a shell reads as separators or redirections, which `shlex` leaves
/// glued to the neighbouring word (`cat a.rs>out`, `ls;pwd`).
const SHELL_PUNCTUATION: [char; 6] = [';', '|', '&', '<', '>', '('];

/// The workspace paths `command` names, absolute and lexically normalized.
///
/// Relative words are resolved against `dir` (the call's own directory, which is
/// relative to `root`) and then `root`. A word counts when it has a `/` or an
/// extension, or already exists, so `cat src/lib.rs` and `touch new.rs` count and
/// `ls` and `-la` do not. Anything that resolves outside `root` is dropped: a
/// context file from outside the workspace is not this repository's.
pub(crate) fn touched(command: &str, dir: Option<&str>, root: &Path) -> Vec<PathBuf> {
    let base = normalize(&resolve_dir(root, dir, None));
    if !base.starts_with(root) {
        return Vec::new();
    }
    let words = shlex::split(command)
        .unwrap_or_else(|| command.split_whitespace().map(str::to_owned).collect());
    let mut found: Vec<PathBuf> = Vec::new();
    for word in words {
        for piece in word.split(SHELL_PUNCTUATION) {
            // `--out=path` and `VAR=path`: the path is what follows the first `=`.
            let piece = piece.split_once('=').map_or(piece, |(_, value)| value);
            if piece.is_empty() || piece.starts_with('-') || piece.contains("://") {
                continue;
            }
            let candidate = base.join(piece);
            let looks_like_path =
                piece.contains('/') || Path::new(piece).extension().is_some() || candidate.exists();
            if !looks_like_path {
                continue;
            }
            let path = normalize(&candidate);
            if path.starts_with(root) && !found.contains(&path) {
                found.push(path);
                if found.len() == MAX_PATHS {
                    return found;
                }
            }
        }
    }
    found
}

/// Resolve `.` and `..` without touching the filesystem, so a path that does not
/// exist yet (`touch src/new.rs`) still resolves.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touched_in(command: &str, dir: Option<&str>) -> Vec<String> {
        let root = Path::new("/work");
        touched(command, dir, root)
            .iter()
            .map(|path| {
                path.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    }

    #[test]
    fn plain_arguments_with_a_slash_or_extension_are_paths() {
        assert_eq!(
            touched_in("cat src/lib.rs README.md", None),
            ["src/lib.rs", "README.md"]
        );
        assert_eq!(touched_in("ls -la", None), Vec::<String>::new());
        assert_eq!(touched_in("cargo test -p core", None), Vec::<String>::new());
    }

    #[test]
    fn quotes_redirections_and_equals_forms_are_understood() {
        assert_eq!(
            touched_in("cat \"my dir/a b.txt\"", None),
            ["my dir/a b.txt"]
        );
        assert_eq!(touched_in("echo hi>out/log.txt", None), ["out/log.txt"]);
        assert_eq!(
            touched_in("rustc --out-dir=build/x main.rs", None),
            ["build/x", "main.rs"]
        );
        assert_eq!(
            touched_in("a.rs;b.rs&&c.rs|d.rs", None),
            ["a.rs", "b.rs", "c.rs", "d.rs"]
        );
    }

    #[test]
    fn the_calls_directory_is_the_base_for_relative_words() {
        assert_eq!(
            touched_in("cat lib.rs", Some("crates/x")),
            ["crates/x/lib.rs"]
        );
        assert_eq!(
            touched_in("cat ../y/lib.rs", Some("crates/x")),
            ["crates/y/lib.rs"]
        );
    }

    #[test]
    fn paths_outside_the_workspace_and_urls_are_dropped() {
        assert!(touched_in("cat ../../etc/passwd /etc/hosts", None).is_empty());
        assert!(touched_in("cat a.rs", Some("../elsewhere")).is_empty());
        assert!(touched_in("curl https://example.com/a.json", None).is_empty());
    }

    #[test]
    fn an_absolute_path_inside_the_workspace_counts_once() {
        assert_eq!(touched_in("cat /work/a.rs a.rs ./a.rs", None), ["a.rs"]);
    }

    #[test]
    fn an_unbalanced_quote_falls_back_to_whitespace_words() {
        assert_eq!(touched_in("echo 'oops src/a.rs", None), ["src/a.rs"]);
    }

    #[test]
    fn a_generated_list_is_bounded() {
        let command = (0..200)
            .map(|n| format!("f{n}.txt"))
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(touched_in(&command, None).len(), MAX_PATHS);
    }
}
