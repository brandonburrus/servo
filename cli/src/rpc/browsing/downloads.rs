//! What the browser downloaded for a session, on its way to the session's own folder.
//!
//! Chromium writes a file below `~/.servo/browser`, which no command can reach. The folder of the
//! session belongs to its commands, and one of them could have put a link there that leads out of
//! it. So a file is moved by the folders that were opened, and never by a path.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use nix::errno::Errno;
use nix::fcntl::{AtFlags, OFlag, open, openat, renameat};
use nix::sys::stat::{Mode, fstatat, mkdirat};
use servo_agent_plugin_sdk::protocol::rpc::{TakeDownload, TakenDownload};
use servo_agent_plugin_sdk::{BROWSER_DIR, ErrorCode, RpcError, SESSION_TMP_DIR, SESSIONS_DIR};

use super::tabs::has;
use crate::rpc::App;
use crate::rpc::workspaces::{Result, beside};

const FOLDER: &str = "downloads";
const NAME_MOST: usize = 120;

fn waiting(home: &Path) -> PathBuf {
    home.join(BROWSER_DIR).join(FOLDER)
}

pub(in crate::rpc) async fn take(app: Arc<App>, asked: TakeDownload) -> Result<TakenDownload> {
    let home = app.home.clone();
    beside(move || {
        let refuse = |why: String| {
            let hint = "try the download again";
            RpcError::of(ErrorCode::Other, why, hint)
        };
        if !has(&home, &asked.id) || !is_plain(&asked.file) {
            return Err(refuse("there is no such download".to_owned()));
        }
        let tmp = home.join(SESSIONS_DIR).join(asked.id.as_str());
        let moved = moved(
            &waiting(&home),
            &asked.file,
            &tmp.join(SESSION_TMP_DIR),
            &asked.name,
        );
        let path = moved.map_err(|error| refuse(format!("the file could not be kept: {error}")))?;
        Ok(TakenDownload::new(path.to_string_lossy()))
    })
    .await
}

/// Whether `file` names something right in the folder.
fn is_plain(file: &str) -> bool {
    !file.is_empty()
        && file
            .chars()
            .all(|it| it.is_ascii_alphanumeric() || it == '-')
}

/// Move `file` of the folder `from` into the downloads in `tmp`, as `name` or something like it.
fn moved(from: &Path, file: &str, tmp: &Path, name: &str) -> io::Result<PathBuf> {
    if !fs::symlink_metadata(from.join(file))?.is_file() {
        return Err(io::Error::other("it is not a file"));
    }
    let flags = OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
    let from = open(from, flags, Mode::empty())?;
    let own = open(tmp, flags, Mode::empty())?;
    match mkdirat(&own, FOLDER, Mode::S_IRWXU) {
        Ok(()) | Err(Errno::EEXIST) => {}
        Err(error) => return Err(error.into()),
    }
    let to = openat(&own, FOLDER, flags, Mode::empty())?;
    let name = named(name);
    for at in 1..1000 {
        let name = numbered(&name, at);
        match fstatat(&to, name.as_str(), AtFlags::AT_SYMLINK_NOFOLLOW) {
            Ok(_) => continue,
            Err(Errno::ENOENT) => {}
            Err(error) => return Err(error.into()),
        }
        renameat(&from, file, &to, name.as_str())?;
        return Ok(tmp.join(FOLDER).join(name));
    }
    Err(io::Error::other("there are too many files with this name"))
}

/// `name`, which a site chose, as one that leads nowhere and hides nothing.
fn named(name: &str) -> String {
    let is_kept = |it: &char| {
        !it.is_control()
            && !matches!(it, '/' | '\\' | ':' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    let name: String = name.chars().filter(is_kept).collect();
    let name = name.trim().trim_start_matches(['.', '-', ' ']);
    let (stem, end) = parts(name);
    let end: String = end.chars().take(20).collect();
    let stem: String = stem.chars().take(NAME_MOST - 20).collect();
    match stem.is_empty() {
        true => format!("download{end}"),
        false => format!("{stem}{end}"),
    }
}

/// The name and its extension, with the dot.
fn parts(name: &str) -> (&str, &str) {
    let at = name.rfind('.').filter(|at| *at > 0).unwrap_or(name.len());
    name.split_at(at)
}

fn numbered(name: &str, at: usize) -> String {
    let (stem, end) = parts(name);
    match at {
        1 => name.to_owned(),
        _ => format!("{stem}-{at}{end}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn folders() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let root = tempfile::tempdir().expect("a folder");
        let (from, tmp) = (root.path().join("from"), root.path().join("tmp"));
        fs::create_dir(&from).expect("made");
        fs::create_dir(&tmp).expect("made");
        fs::write(from.join("d1"), "one").expect("written");
        fs::write(from.join("d2"), "two").expect("written");
        (root, from, tmp)
    }

    #[test]
    fn a_file_goes_into_the_downloads_and_takes_no_others_place() {
        let (_root, from, tmp) = folders();
        let first = moved(&from, "d1", &tmp, "a.zip").expect("moved");
        let second = moved(&from, "d2", &tmp, "a.zip").expect("moved");
        assert_eq!(first, tmp.join("downloads/a.zip"));
        assert_eq!(second, tmp.join("downloads/a-2.zip"));
        assert_eq!(fs::read_to_string(first).expect("read"), "one");
        assert_eq!(fs::read_to_string(second).expect("read"), "two");
        assert!(!from.join("d1").exists());
        assert!(moved(&from, "d1", &tmp, "a.zip").is_err());
    }

    #[test]
    fn a_link_that_a_command_made_leads_nowhere() {
        let (root, from, tmp) = folders();
        let out = root.path().join("out");
        fs::create_dir(&out).expect("made");
        symlink(&out, tmp.join(FOLDER)).expect("linked");
        assert!(moved(&from, "d1", &tmp, "a.zip").is_err());
        assert_eq!(fs::read_dir(&out).expect("read").count(), 0);
        // One in the place of the file is left alone too.
        fs::remove_file(tmp.join(FOLDER)).expect("removed");
        fs::create_dir(tmp.join(FOLDER)).expect("made");
        symlink(out.join("x"), tmp.join("downloads/a.zip")).expect("linked");
        let path = moved(&from, "d1", &tmp, "a.zip").expect("moved");
        assert_eq!(path, tmp.join("downloads/a-2.zip"));
        assert_eq!(fs::read_dir(&out).expect("read").count(), 0);
    }

    #[test]
    fn a_name_is_one_plain_name() {
        for (name, is) in [
            ("a b.tar.gz", "a b.tar.gz"),
            ("../../.zshrc", "zshrc"),
            (".env", "env"),
            ("", "download"),
            ("a\u{202e}gpj.exe", "agpj.exe"),
            ("a\n/b.txt", "ab.txt"),
        ] {
            assert_eq!(named(name), is, "{name:?}");
        }
        assert!(named(&"ü".repeat(500)).chars().count() <= NAME_MOST);
        assert!(!is_plain("../x") && !is_plain("") && is_plain("d-1"));
    }
}
