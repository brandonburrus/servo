//! Linux records through the program its sound system ships, so that the static build
//! links no sound library.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::Stdio;

use tokio::io::AsyncReadExt as _;
use tokio::process::Command;
use tokio::sync::mpsc::unbounded_channel;

use super::{Deaf, Open};

const RATE: u32 = 16_000;

/// What records, in the order they are tried. Each writes bare samples to its output.
const RECORDERS: [(&str, &[&str]); 2] = [
    (
        "parecord",
        &[
            "--raw",
            "--rate=16000",
            "--channels=1",
            "--format=s16le",
            "--latency-msec=50",
        ],
    ),
    (
        "arecord",
        &["-q", "-t", "raw", "-f", "S16_LE", "-r", "16000", "-c", "1"],
    ),
];

pub(super) fn open(path: Option<&OsStr>) -> Result<Open, Deaf> {
    let Some((program, args)) = RECORDERS
        .iter()
        .find_map(|(name, args)| Some((find(name, path?)?, args)))
    else {
        return Err(Deaf::Failed(
            "neither parecord nor arecord is installed".to_owned(),
        ));
    };
    let mut child = Command::new(program)
        .args(*args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| Deaf::Failed(error.to_string()))?;
    let Some(mut heard) = child.stdout.take() else {
        return Err(Deaf::Failed("the recorder has no output".to_owned()));
    };
    let (say, samples) = unbounded_channel();
    tokio::spawn(async move {
        let mut buffer = vec![0; 3200];
        let mut have = 0;
        while let Ok(read @ 1..) = heard.read(&mut buffer[have..]).await {
            have += read;
            let whole = have - have % 2;
            let chunk = buffer[..whole]
                .chunks_exact(2)
                .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
                .collect();
            buffer.copy_within(whole..have, 0);
            have -= whole;
            if say.send(chunk).is_err() {
                return;
            }
        }
    });
    Ok(Open {
        rate: RATE,
        samples,
        on: Box::new(child),
    })
}

fn find(name: &str, path: &OsStr) -> Option<PathBuf> {
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|file| file.is_file())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn recorder(script: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("arecord");
        std::fs::write(&file, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        dir
    }

    #[tokio::test]
    async fn samples_arrive_as_they_are_recorded_and_end_with_the_recorder() {
        // The second sample is cut in two by the pause.
        let dir = recorder(r"printf '\001\000\002'; sleep 0.1; printf '\001'");
        let mut open = open(Some(dir.path().as_os_str())).unwrap();
        assert_eq!(open.rate, 16_000);
        let mut heard = Vec::new();
        while let Some(chunk) = open.samples.recv().await {
            heard.extend(chunk);
        }
        assert_eq!(heard, [1, 258]);
    }

    #[tokio::test]
    async fn a_machine_without_a_recorder_says_which_ones_it_looked_for() {
        let dir = tempfile::tempdir().unwrap();
        let why = open(Some(dir.path().as_os_str())).err();
        assert_eq!(
            why,
            Some(Deaf::Failed(
                "neither parecord nor arecord is installed".to_owned()
            ))
        );
        assert!(open(None).is_err());
    }
}
