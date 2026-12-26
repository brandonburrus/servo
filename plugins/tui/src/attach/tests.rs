use std::os::unix::fs::symlink;

use tempfile::TempDir;

use super::*;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nthe rest of it";

/// A folder that a session works in, `work`, with a home beside it, and what is denied in
/// that.
struct Disk {
    root: TempDir,
    places: Places,
}

impl Disk {
    fn new() -> Self {
        let root = TempDir::new().expect("a folder");
        for folder in ["work", "home/.ssh", "home/pictures"] {
            std::fs::create_dir_all(root.path().join(folder)).expect("made");
        }
        let places = Places {
            folder: Some(root.path().join("work")),
            denied: Some(vec![root.path().join("home/.ssh")]),
            home: Some(root.path().join("home")),
        };
        let disk = Self { root, places };
        disk.writes("work/shot.png", PNG);
        disk.writes("home/pictures/far.png", PNG);
        disk.writes("home/.ssh/key.png", PNG);
        disk
    }

    fn at(&self, path: &str) -> PathBuf {
        self.root.path().join(path)
    }

    fn writes(&self, path: &str, bytes: &[u8]) {
        std::fs::write(self.at(path), bytes).expect("written");
    }

    fn reads(&self, written: &str) -> Result<Attachment, Refused> {
        named(written, &self.places, Reach::Anywhere)
    }
}

#[test]
fn a_path_is_of_the_folder_of_the_root_or_of_the_home() {
    let disk = Disk::new();
    let far = disk.at("home/pictures/far.png");
    for written in ["shot.png", "./shot.png", "../work/shot.png"] {
        assert_eq!(
            disk.reads(written).map(|file| file.bytes().to_vec()),
            Ok(PNG.to_vec())
        );
    }
    for written in ["~/pictures/far.png", &far.to_string_lossy()] {
        let file = disk.reads(written).expect("it may be read");
        assert_eq!((file.name(), file.bytes()), ("far.png", PNG));
    }
}

#[test]
fn what_is_no_file_to_attach_is_told_from_what_is_not_there() {
    let disk = Disk::new();
    disk.writes("work/notes.png", b"only words");
    disk.writes("work/empty.txt", b"");
    disk.writes("work/empty.png", b"");
    assert_eq!(disk.reads("gone.png"), Err(Refused::Missing));
    assert_eq!(disk.reads("shot.png/x"), Err(Refused::Missing));
    for written in ["notes.png", "empty.txt", "../home/pictures"] {
        assert_eq!(disk.reads(written), Err(Refused::NotOne), "{written}");
    }
    let empty = disk.reads("empty.png").expect_err("it has nothing in it");
    assert_eq!(empty.said(), "empty.png is empty");
}

/// Sparse, so that neither takes room on the disk.
#[test]
fn a_file_over_the_limit_is_refused_and_one_at_it_is_not() {
    let disk = Disk::new();
    let most = MAX_ATTACHMENT_BYTES as u64;
    for (bytes, fits) in [(most, true), (most + 1, false)] {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(disk.at("work/shot.png"))
            .expect("it is there");
        file.set_len(bytes).expect("it grows");
        let read = disk.reads("shot.png");
        assert_eq!(read.is_ok(), fits, "{bytes}");
        if let Err(refused) = read {
            assert!(
                matches!(refused, Refused::File(AttachmentError::TooLarge { .. })),
                "{refused:?}"
            );
        }
    }
}

/// A link, another spelling of a folder above, and the denied path itself being a link are
/// all the same file.
#[test]
fn a_denied_file_is_refused_however_it_is_reached() {
    let disk = Disk::new();
    symlink(disk.at("home/.ssh/key.png"), disk.at("work/link.png")).expect("linked");
    symlink(disk.at("home/.ssh"), disk.at("work/keys")).expect("linked");
    for written in [
        "~/.ssh/key.png",
        "link.png",
        "keys/key.png",
        "~/pictures/../.ssh/key.png",
    ] {
        assert_eq!(disk.reads(written), Err(Refused::Denied), "{written}");
    }

    // The denied path is a link to the folder that the file is in.
    symlink(disk.at("home/pictures"), disk.at("home/private")).expect("linked");
    let mut places = disk.places.clone();
    places.denied = Some(vec![disk.at("home/private")]);
    assert_eq!(
        named("~/pictures/far.png", &places, Reach::Anywhere),
        Err(Refused::Denied)
    );
    // One file, and it is linked to by another name.
    places.denied = Some(vec![disk.at("work/shot.png")]);
    std::fs::hard_link(disk.at("work/shot.png"), disk.at("work/other.png")).expect("linked");
    assert_eq!(
        named("other.png", &places, Reach::Anywhere),
        Err(Refused::Denied)
    );
}

#[test]
fn only_the_folder_is_in_reach_when_the_rest_is_not_known_to_be_meant() {
    let disk = Disk::new();
    let far = |places: &Places, reach| named("~/pictures/far.png", places, reach);
    assert_eq!(far(&disk.places, Reach::Folder), Err(Refused::NotTyped));
    assert!(named("shot.png", &disk.places, Reach::Folder).is_ok());
    // It is a text mention, about which the session has its own rule.
    disk.writes("home/pictures/notes.txt", b"words");
    assert_eq!(
        named("~/pictures/notes.txt", &disk.places, Reach::Folder),
        Err(Refused::NotOne)
    );
    // A link in the folder leads out of it.
    symlink(disk.at("home/pictures/far.png"), disk.at("work/far.png")).expect("linked");
    assert_eq!(
        named("far.png", &disk.places, Reach::Folder),
        Err(Refused::NotTyped)
    );

    let silent = Places {
        denied: None,
        ..disk.places.clone()
    };
    assert_eq!(far(&silent, Reach::Anywhere), Err(Refused::Unknown));
    assert!(named("shot.png", &silent, Reach::Anywhere).is_ok());
}

/// What is read is what was opened, and only while the path still leads to it.
#[test]
fn a_file_that_is_swapped_or_written_to_while_it_is_read_is_refused() {
    let disk = Disk::new();
    let shot = disk.at("work/shot.png");
    let reads = |meanwhile: &dyn Fn()| {
        disk.writes("work/shot.png", PNG);
        let read = read_beside(&shot, &disk.places, Reach::Anywhere, meanwhile);
        std::fs::remove_file(&shot).expect("there is one");
        read
    };
    assert!(reads(&|| {}).is_ok());
    let link = reads(&|| {
        std::fs::remove_file(&shot).expect("there is one");
        symlink(disk.at("home/.ssh/key.png"), &shot).expect("linked");
    });
    assert_eq!(link, Err(Refused::Changed));
    let other = reads(&|| {
        disk.writes("work/next.png", PNG);
        std::fs::rename(disk.at("work/next.png"), &shot).expect("moved");
    });
    assert_eq!(other, Err(Refused::Changed));
}

/// A pipe has nobody at its other end, and opening it must not wait for them.
#[test]
fn a_pipe_is_not_waited_on() {
    let disk = Disk::new();
    let mode = nix::sys::stat::Mode::S_IRWXU;
    nix::unistd::mkfifo(&disk.at("work/pipe.png"), mode).expect("made");
    assert_eq!(disk.reads("pipe.png"), Err(Refused::NotOne));
}

#[test]
fn the_same_bytes_take_up_room_on_a_line_once() {
    let large = |fill: u8| {
        let mut bytes = vec![fill; MAX_ATTACHMENT_BYTES];
        bytes[..8].copy_from_slice(&PNG[..8]);
        Attachment::new(&format!("{fill}.png"), bytes)
    };
    let files: Vec<Attachment> = (0..5).map(large).collect();
    let held: Vec<&Attachment> = files[..4].iter().collect();
    assert_eq!(without_room(&held, &files[..4]), None);
    let over = without_room(&held, &files).expect("the fifth is too much");
    assert_eq!(over.name(), "4.png");
    assert_eq!(
        over_the_line(over).message,
        "4.png would put this line over 128 MiB of files"
    );
}
