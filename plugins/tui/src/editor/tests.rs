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
            "exit 3; true exited with status 3".to_owned()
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

/// A file is opened at a line in the way that the editor takes one, always by its whole path
/// in an argument of its own.
#[test]
fn an_editor_that_is_known_is_told_the_line() {
    let args = |editor: &str, line| -> Vec<String> {
        at_line(editor, Path::new("/work/+q a.rs"), line)
            .into_iter()
            .map(|arg| arg.into_string().unwrap())
            .collect()
    };
    for editor in ["vi", "/usr/bin/vim -p", "nvim", "nano", "emacs -nw"] {
        assert_eq!(args(editor, Some(7)), ["+7", "/work/+q a.rs"], "{editor}");
    }
    assert_eq!(args("hx", Some(7)), ["/work/+q a.rs:7"]);
    assert_eq!(args("zed --wait", Some(7)), ["/work/+q a.rs:7"]);
    assert_eq!(args("code --wait", Some(7)), ["--goto", "/work/+q a.rs:7"]);
    assert_eq!(args("cursor", Some(7)), ["--goto", "/work/+q a.rs:7"]);
    assert_eq!(args("subl -w", Some(7)), ["/work/+q a.rs"]);
    assert_eq!(args("vim", None), ["/work/+q a.rs"]);
}

#[tokio::test]
async fn a_file_is_opened_as_it_is_and_a_failure_is_said() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let editor = format!("printf '%s|' > '{}'", out.display());
    let opened = open(&editor, Path::new("/work/$(x) y"), Some(2)).await;
    assert_eq!(opened, Ok(Edited::Saved(String::new())));
    assert_eq!(std::fs::read_to_string(out).unwrap(), "/work/$(x) y|");
    assert_eq!(
        open("exit 3;", Path::new("/work/a"), None).await,
        Ok(Edited::Failed("exit 3; exited with status 3".to_owned()))
    );
}
