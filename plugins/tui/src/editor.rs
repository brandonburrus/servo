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
mod tests;
