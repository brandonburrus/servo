use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

use tempfile::TempDir;

use super::*;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nthe rest of it";

fn here<'a>(has: &'a dyn Fn(&str) -> bool) -> Surroundings<'a> {
    Surroundings {
        macos: false,
        ssh: false,
        wayland: false,
        x11: false,
        has,
    }
}

/// A program that does `script`, beside a file `image` that holds a PNG.
fn fake(script: &str) -> (TempDir, PathBuf) {
    let dir = TempDir::new().expect("a folder");
    std::fs::write(dir.path().join("image"), PNG).expect("written");
    let program = dir.path().join("tool");
    let script = format!("#!/bin/sh\ncd \"$(dirname \"$0\")\" || exit 9\n{script}\n");
    std::fs::write(&program, script).expect("written");
    let runs = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(&program, runs).expect("it can run");
    (dir, program)
}

async fn reads(tool: Tool, script: &str) -> Result<Attachment, Warning> {
    let (_dir, program) = fake(script);
    tool.image_from(program.as_os_str(), 1, Duration::from_secs(30))
        .await
}

async fn refusal(tool: Tool, script: &str) -> String {
    reads(tool, script)
        .await
        .expect_err("it is refused")
        .message
}

#[test]
fn the_tool_is_the_one_of_the_system_and_none_reads_over_ssh() {
    let all = |_: &str| true;
    let none = |_: &str| false;
    let both = Surroundings {
        wayland: true,
        x11: true,
        ..here(&all)
    };
    assert_eq!(Tool::choose(&both), Ok(Tool::WlPaste));
    let x11_only = |name: &str| name == "xclip";
    let without = Surroundings {
        wayland: true,
        x11: true,
        ..here(&x11_only)
    };
    assert_eq!(Tool::choose(&without), Ok(Tool::Xclip));
    let mac = Surroundings {
        macos: true,
        ..here(&all)
    };
    assert_eq!(Tool::choose(&mac), Ok(Tool::Osascript));

    let far = Surroundings { ssh: true, ..mac };
    let refused = Tool::choose(&far).expect_err("it is the wrong clipboard");
    assert_eq!(
        refused.message,
        "The clipboard here is not the one you copied on"
    );
    for bare in [
        here(&all),
        Surroundings {
            x11: true,
            ..here(&none)
        },
    ] {
        let refused = Tool::choose(&bare).expect_err("there is no tool");
        assert_eq!(refused.message, "No clipboard tool was found");
    }
}

#[tokio::test]
async fn an_image_is_read_the_way_each_tool_gives_it() {
    let cases = [
        // AppKit's answer comes as text.
        (Tool::Osascript, "base64 < image | tr -d '\\n'; echo"),
        (
            Tool::WlPaste,
            "case \"$1\" in --list-types) echo text/html; echo image/png;; *) cat image;; esac",
        ),
        (
            Tool::Xclip,
            "case \"$4\" in TARGETS) echo TIMESTAMP; echo image/png;; image/png) cat image;; esac",
        ),
    ];
    for (tool, script) in cases {
        let image = reads(tool, script).await.expect("an image");
        assert_eq!(image.name(), "Pasted image 1.png", "{tool:?}");
        assert_eq!(image.bytes(), PNG, "{tool:?}");
    }
}

#[tokio::test]
async fn what_is_no_image_is_refused_with_what_it_is() {
    let nothing = "The clipboard holds no image";
    assert_eq!(refusal(Tool::Osascript, "echo").await, nothing);
    assert_eq!(refusal(Tool::WlPaste, "echo text/plain").await, nothing);
    // Nothing was ever copied.
    assert_eq!(refusal(Tool::WlPaste, "exit 1").await, nothing);
    // It says that it has one, and gives something else.
    assert_eq!(refusal(Tool::Xclip, "echo image/png").await, nothing);
    assert_eq!(
        refusal(Tool::Xclip, "echo image/bmp").await,
        "The clipboard image is image/bmp, which cannot be attached"
    );
}

#[tokio::test]
async fn a_tool_that_fails_or_hangs_says_so() {
    assert_eq!(
        refusal(Tool::Osascript, "echo 'not allowed' >&2; exit 1").await,
        "`osascript` could not read the clipboard: not allowed"
    );
    assert_eq!(
        refusal(Tool::Osascript, "echo '~~~'").await,
        "`osascript` could not read the clipboard: it printed something else"
    );
    let (_dir, program) = fake("exec sleep 60");
    let hangs = Tool::Xclip.image_from(program.as_os_str(), 1, Duration::from_millis(50));
    let refused = hangs.await.expect_err("it is not waited for");
    assert_eq!(refused.message, "`xclip` did not answer in 0 seconds");
    let gone = Tool::Xclip.image_from(OsStr::new("/nowhere/xclip"), 1, PATIENCE);
    let refused = gone.await.expect_err("there is none");
    assert!(
        refused
            .message
            .starts_with("`xclip` could not read the clipboard: "),
        "{refused:?}"
    );
}

/// More than can be attached is not read to its end.
#[tokio::test]
async fn an_image_that_never_ends_is_too_large() {
    let endless = "case \"$1\" in --list-types) echo image/png;; *) cat image; exec yes;; esac";
    let said = refusal(Tool::WlPaste, endless).await;
    assert!(
        said.ends_with("over the 32 MiB limit for one attachment"),
        "{said}"
    );
    let said = refusal(
        Tool::Osascript,
        "base64 < image | tr -d '\\n='; exec yes AAAA | tr -d '\\n'",
    )
    .await;
    assert!(
        said.ends_with("over the 32 MiB limit for one attachment"),
        "{said}"
    );
}
