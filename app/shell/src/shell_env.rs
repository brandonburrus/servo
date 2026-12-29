//! The environment of the owner's login shell. An app that Finder starts has almost none, so tools
//! would not be found and keys in variables would be gone. It is kept in memory only.

use std::{
    io::Read as _,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

pub struct Read {
    pub environment: Vec<(String, String)>,
    /// Whether the shell answered. Otherwise it is the app's own environment.
    pub is_of_shell: bool,
}

const LIMIT: Duration = Duration::from_secs(10);
/// What says where the shell itself runs is of no use to what the app starts.
const OF_THE_SHELL: [&str; 4] = ["PWD", "OLDPWD", "SHLVL", "_"];

pub fn read() -> Read {
    let program = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    match ask(&program, LIMIT) {
        Some(environment) => Read {
            environment,
            is_of_shell: true,
        },
        None => Read {
            environment: std::env::vars_os()
                .filter_map(|(name, it)| Some((name.into_string().ok()?, it.into_string().ok()?)))
                .collect(),
            is_of_shell: false,
        },
    }
}

fn ask(program: &str, limit: Duration) -> Option<Vec<(String, String)>> {
    let mark = format!("servo-{}-{:?}", std::process::id(), Instant::now())
        .replace(|c: char| !c.is_alphanumeric(), "-");
    // Startup files can print, so the environment stands between two marks.
    let line = format!("printf '%s\\0' {mark}; /usr/bin/env -0; printf '%s\\0' {mark}");
    let mut shell = Command::new(program)
        .args(["-l", "-i", "-c", &line])
        .current_dir(std::env::home_dir()?)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut output = shell.stdout.take()?;
    let (send, parts) = mpsc::channel();
    thread::spawn(move || {
        let mut part = [0; 8192];
        while let Ok(n @ 1..) = output.read(&mut part) {
            if send.send(part[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let until = Instant::now() + limit;
    let end = format!("{mark}\0").into_bytes();
    let mut text = Vec::new();
    // What the shell left running can hold the output open after the second mark.
    let found = loop {
        let Ok(part) = parts.recv_timeout(until.saturating_duration_since(Instant::now())) else {
            break None;
        };
        text.extend(part);
        if let Some(found) = between(&text, &end) {
            break Some(parsed(found));
        }
    };
    // An interactive shell can hold on to the terminate signal, so it is killed.
    let _ = shell.kill();
    let _ = shell.wait();
    found
}

fn between<'a>(text: &'a [u8], mark: &[u8]) -> Option<&'a [u8]> {
    let find = |from: usize| {
        Some(
            from + text
                .get(from..)?
                .windows(mark.len())
                .position(|it| it == mark)?,
        )
    };
    let first = find(0)? + mark.len();
    Some(&text[first..find(first)?])
}

fn parsed(text: &[u8]) -> Vec<(String, String)> {
    text.split(|it| *it == 0)
        .filter_map(|entry| {
            let entry = String::from_utf8_lossy(entry);
            let (name, value) = entry.split_once('=')?;
            (!name.is_empty() && !OF_THE_SHELL.contains(&name)).then(|| (name.into(), value.into()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_stands_between_the_marks() {
        let text = b"welcome\nm\0A=1\0B=x=y\nz\0PWD=/\0=no\0m\0bye";
        let found = parsed(between(text, b"m\0").unwrap());
        assert_eq!(
            found,
            [("A".into(), "1".into()), ("B".into(), "x=y\nz".into())]
        );
    }

    #[test]
    fn nothing_is_found_without_the_second_mark() {
        assert_eq!(between(b"m\0A=1\0", b"m\0"), None);
        assert_eq!(between(b"", b"m\0"), None);
    }

    #[test]
    fn a_shell_that_does_not_start_or_answer_gives_nothing() {
        assert!(ask("/nowhere/shell", LIMIT).is_none());
        // `true` ends without a word.
        assert!(ask("/usr/bin/true", LIMIT).is_none());
    }

    #[test]
    fn a_shell_gives_its_environment() {
        let found = ask("/bin/sh", LIMIT).unwrap();
        assert!(found.iter().any(|(name, _)| name == "PATH"));
        assert!(
            found
                .iter()
                .all(|(name, _)| !OF_THE_SHELL.contains(&name.as_str()))
        );
    }
}
