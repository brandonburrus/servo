//! Writing a prompt in the person's own editor.
//!
//! The draft goes to a file, `$VISUAL` (else `$EDITOR`) is run on it the way a shell
//! would run it so an editor with arguments works, and what the file holds when the
//! editor exits cleanly is the new draft. The terminal is the editor's while it
//! runs; handing it over and taking it back is the surface's, not this module's.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// The editor to run: `$VISUAL`, else `$EDITOR`, and an empty value is unset.
pub(crate) fn resolve(var: impl Fn(&str) -> Option<String>) -> Option<String> {
    ["VISUAL", "EDITOR"]
        .iter()
        .filter_map(|name| var(name))
        .find(|value| !value.trim().is_empty())
}

/// What came of running the editor.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Edited {
    /// The editor exited cleanly: this is the draft now, with the one line break
    /// editors end a file with taken off.
    Saved(String),
    /// The editor exited with a failure, so the draft is left as it was.
    Failed(String),
}

/// Run `editor` on a file holding `draft`.
///
/// The file is the person's own prompt, so it is made for them alone (`0600`) and
/// refused rather than reused if something is already there, and it is removed
/// again whatever happened.
pub(crate) async fn run(editor: &str, draft: &str) -> Result<Edited, String> {
    let file = create(draft).map_err(|error| format!("the draft could not be written: {error}"))?;
    let outcome = edit(editor, &file).await;
    let _ = std::fs::remove_file(&file);
    outcome
}

async fn edit(editor: &str, file: &Path) -> Result<Edited, String> {
    // The path is an argument and never part of the command text, and an editor
    // with arguments of its own (`code --wait`) is still one command to the shell.
    let status = tokio::process::Command::new("sh")
        .arg("-c")
        .arg(format!("{editor} \"$1\""))
        .arg("sh")
        .arg(file)
        .status()
        .await
        .map_err(|error| format!("`{editor}` could not start: {error}"))?;
    if !status.success() {
        return Ok(Edited::Failed(match status.code() {
            Some(code) => format!("`{editor}` exited with status {code}"),
            None => format!("`{editor}` was stopped by a signal"),
        }));
    }
    let text = std::fs::read_to_string(file)
        .map_err(|error| format!("what `{editor}` wrote could not be read: {error}"))?;
    let text = text.strip_suffix('\n').unwrap_or(&text);
    Ok(Edited::Saved(
        text.strip_suffix('\r').unwrap_or(text).to_owned(),
    ))
}

/// A new file in the temporary directory holding `draft`, readable by its owner
/// only.
fn create(draft: &str) -> std::io::Result<PathBuf> {
    use std::io::Write;
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "servo-prompt-{}-{}.md",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&path)?;
    file.write_all(draft.as_bytes())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        }
    }

    /// `$VISUAL` is the editor for a full screen and `$EDITOR` the fallback, and a
    /// variable that is set to nothing is not set.
    #[test]
    fn the_editor_is_visual_then_editor_and_empty_is_unset() {
        assert_eq!(
            resolve(env(&[("VISUAL", "code --wait"), ("EDITOR", "vi")])).as_deref(),
            Some("code --wait")
        );
        assert_eq!(
            resolve(env(&[("VISUAL", "  "), ("EDITOR", "vi")])).as_deref(),
            Some("vi")
        );
        assert_eq!(resolve(env(&[("EDITOR", "")])), None);
        assert_eq!(resolve(env(&[])), None);
    }

    /// An editor that changes the file changes the draft: it is given the draft to
    /// start from, and what it leaves is read back with the line break it ended the
    /// file with taken off.
    #[tokio::test]
    async fn what_the_editor_leaves_is_the_new_draft() {
        // Shouts the file in place: it can only do that if it was given the draft.
        let shout = r#"f() { tr a-z A-Z < "$1" > "$1.out" && mv "$1.out" "$1"; }; f"#;
        assert_eq!(
            run(shout, "make it loud\nsecond line").await,
            Ok(Edited::Saved("MAKE IT LOUD\nSECOND LINE".to_owned()))
        );
        assert_eq!(
            run("printf 'rewritten\\n\\n' >", "").await,
            Ok(Edited::Saved("rewritten\n".to_owned())),
            "one line break comes off and no more"
        );
        assert_eq!(
            run("printf 'crlf\\r\\n' >", "").await,
            Ok(Edited::Saved("crlf".to_owned()))
        );
        assert_eq!(
            run("true", "kept").await,
            Ok(Edited::Saved("kept".to_owned()))
        );
        assert_eq!(
            run(": >", "emptied").await,
            Ok(Edited::Saved(String::new())),
            "emptying the file is a draft that is empty"
        );
    }

    /// An editor that fails leaves the draft alone and says how it failed, and one
    /// that cannot start is a problem with the editor named.
    #[tokio::test]
    async fn a_failed_editor_is_said_and_changes_nothing() {
        assert_eq!(
            run("exit 3; true", "draft").await,
            Ok(Edited::Failed(
                "`exit 3; true` exited with status 3".to_owned()
            ))
        );
        let killed = run(r#"kill -9 $$; true"#, "draft").await;
        assert!(
            matches!(&killed, Ok(Edited::Failed(why)) if why.contains("stopped by a signal")),
            "{killed:?}"
        );
        assert!(
            matches!(
                run("/nonexistent/editor-that-is-not-there", "draft").await,
                Ok(Edited::Failed(why)) if why.contains("status 127")
            ),
            "the shell reports a command it cannot find"
        );
    }

    /// The draft's file is the person's alone and is gone when the editor is.
    #[tokio::test]
    async fn the_draft_file_is_private_and_removed() {
        let notes = tempfile::tempdir().expect("somewhere to note things");
        let seen = notes.path().join("seen");
        // Notes the path it was handed and the mode the file has, which are the
        // only things that can be known about a file that is gone afterwards.
        let probe = format!(
            r#"note() {{ printf '%s\n' "$1" > '{0}'; ls -l "$1" >> '{0}'; }}; note"#,
            seen.display()
        );
        run(&probe, "secret").await.expect("the editor ran");
        let noted = std::fs::read_to_string(&seen).expect("the editor noted its file");
        let (path, listing) = noted.split_once('\n').expect("a path and a listing");
        assert!(
            listing.starts_with("-rw-------"),
            "readable by its owner alone: {listing}"
        );
        assert!(!Path::new(path).exists(), "{path} is left behind");
        assert!(
            path.contains("servo-prompt-") && path.ends_with(".md"),
            "{path}"
        );
    }
}
