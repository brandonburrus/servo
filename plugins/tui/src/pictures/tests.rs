use std::time::Duration;

use super::*;

const CELL: Cell = Cell {
    width: 10,
    height: 20,
};

fn room() -> Room {
    Room::new(CELL, 40).expect("there is room")
}

/// A folder with a file `name`, a picture of `width` by `height` pixels.
fn folder_with(name: &str, width: u32, height: u32) -> (tempfile::TempDir, PathBuf) {
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join(name);
    let red = image::Rgb([200, 10, 10]);
    image::RgbImage::from_pixel(width, height, red)
        .save(&path)
        .expect("a picture");
    (folder, path)
}

fn shaped(columns: usize, rows: usize) -> Shape {
    Shape {
        columns,
        rows,
        width: 10,
        height: 20,
        cell: CELL,
    }
}

/// A store with a picture of each of `data`, all of them read, and their numbers.
fn holding(data: &[&str]) -> (Store, Vec<u32>) {
    let mut store = Store::default();
    let mut ids = Vec::new();
    for (at, data) in data.iter().enumerate() {
        let id = store.number(Path::new(&format!("/{at}")), shaped(1, 1));
        store.came(id, Some((*data).to_owned()));
        ids.push(id);
    }
    (store, ids)
}

fn on(ids: &[u32]) -> BTreeSet<u32> {
    ids.iter().copied().collect()
}

#[test]
fn a_picture_is_as_large_as_it_is_until_it_does_not_fit() {
    let of = |size, columns| {
        let shape = Shape::of(size, columns, room());
        (shape.columns, shape.rows, shape.width, shape.height)
    };
    assert_eq!(of((95, 41), 60), (10, 3, 95, 41), "never made larger");
    assert_eq!(of((1200, 300), 60), (60, 8, 600, 150), "held by its width");
    assert_eq!(of((1200, 300), 30), (30, 4, 300, 75), "in a narrow window");
    assert_eq!(of((400, 3200), 60), (4, 16, 40, 320), "held by its height");
    assert_eq!(of((1, 60_000), 60), (1, 16, 1, 320), "never nothing");
}

#[test]
fn a_picture_leaves_half_of_a_short_window() {
    let shape = Shape::of((400, 3200), 60, Room::new(CELL, 12).expect("there is room"));
    assert_eq!(shape.rows, 6);
    assert_eq!(Room::new(CELL, 1), None);
    let unsaid = Cell {
        width: 0,
        height: 0,
    };
    assert_eq!(Room::new(unsaid, 40), None, "of a terminal with no pixels");
}

#[test]
fn only_kitty_and_ghostty_themselves_show_pictures() {
    let shows = |known, set: &str| {
        is_in(known, |name| (name == set).then(|| "1".to_owned()));
        CAPABLE.load(Ordering::Relaxed)
    };
    assert!(shows(Known::Kitty, ""));
    assert!(shows(Known::Ghostty, ""));
    for other in [Known::WezTerm, Known::ITerm, Known::Other] {
        assert!(!shows(other, ""), "{other:?}");
    }
    for between in ["TMUX", "STY", "ZELLIJ", "NO_COLOR"] {
        assert!(!shows(Known::Ghostty, between), "{between}");
    }
    is_in(Known::Kitty, |_| None);
    assert_eq!(cell(), None, "until it has answered how it reports keys");
}

#[test]
fn a_name_from_the_log_is_a_file_of_the_session_or_none() {
    let folder = Path::new("/sessions/one");
    let hash = "a1".repeat(32);
    assert_eq!(
        kept(folder, &BlobRef::new(format!("sha256:{hash}"))),
        Some(folder.join("blobs").join(&hash))
    );
    for other in ["sha256:../../secret", "sha256:", "/etc/passwd", ""] {
        assert_eq!(kept(folder, &BlobRef::new(other)), None, "{other}");
    }
}

#[test]
fn a_session_that_cannot_say_where_it_is_kept_is_looked_for_in_the_store() {
    let id = SessionId::new("01ONE");
    assert_eq!(folder(Some("/here".into()), &id), Some("/here".into()));
    let found = folder(None, &id).expect("there is a home");
    assert!(found.ends_with("sessions/01ONE"), "{found:?}");
}

#[test]
fn a_picture_is_laid_out_as_cells_that_name_their_place() {
    let (_folder, path) = folder_with("a.png", 200, 40);
    let rows = rows(&path, 60, room());
    let texts: Vec<&str> = rows.iter().map(|row| &*row.content).collect();
    assert_eq!(texts.len(), 2);
    assert!(texts[0].starts_with("\u{10eeee}\u{305}\u{305}\u{10eeee}\u{305}\u{30d}"));
    assert!(texts[1].starts_with("\u{10eeee}\u{30d}\u{305}\u{10eeee}\u{30d}\u{30d}"));
    assert_eq!(rows[0].width(), 20);
    assert_eq!(rows[0].style.fg, rows[1].style.fg);
    assert_eq!(
        super::rows(&path, 60, room()),
        rows,
        "the same number again"
    );
    assert_ne!(super::rows(&path, 10, room())[0].style.fg, rows[0].style.fg);
}

#[test]
fn what_cannot_be_shown_takes_no_rows() {
    let (folder, path) = folder_with("a.png", 200, 40);
    let none = |path: &Path, width| assert!(rows(path, width, room()).is_empty(), "{path:?}");
    none(&path, NARROWEST - 1);
    none(&folder.path().join("missing.png"), 60);
    none(folder.path(), 60);
    let other = folder.path().join("other.png");
    std::fs::write(&other, "not a picture").expect("a file");
    none(&other, 60);
    // A header that claims more pixels than are decoded.
    let mut claims = std::fs::read(&path).expect("the picture");
    claims[16..24].copy_from_slice(&[0, 1, 0, 0, 0, 1, 0, 0]);
    std::fs::write(&other, claims).expect("a file");
    none(&other, 60);
    std::os::unix::fs::symlink(&path, folder.path().join("link.png")).expect("a link");
    none(&folder.path().join("link.png"), 60);
}

#[test]
fn every_kind_that_can_be_attached_is_drawn() {
    for name in ["a.png", "a.jpg", "a.gif", "a.webp"] {
        let (_folder, path) = folder_with(name, 95, 41);
        let shape = Shape::of(measured(&path).expect("its size"), 60, room());
        let png = drawn(&path, shape).expect("a picture");
        let page = image::load_from_memory(&png).expect("a PNG").into_rgba8();
        assert_eq!(page.dimensions(), (100, 60), "{name} fills its cells");
        let [red, green, _, alpha] = page.get_pixel(50, 20).0;
        assert!(
            red > 180 && green < 40 && alpha == 255,
            "{name} is its colour"
        );
        assert_eq!(page.get_pixel(97, 20).0[3], 0, "{name} has nothing beside");
    }
}

#[test]
fn a_photo_is_shown_the_way_up_it_was_taken() {
    let folder = tempfile::tempdir().expect("a folder");
    let path = folder.path().join("a.jpg");
    let mut bytes = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut bytes);
    // One entry: the orientation, 6, which is a quarter turn.
    let exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
    encoder.set_exif_metadata(exif.to_vec()).expect("its Exif");
    encoder
        .encode_image(&image::RgbImage::new(200, 40))
        .expect("a photo");
    std::fs::write(&path, bytes).expect("a file");
    assert_eq!(measured(&path), Some((40, 200)));
    let shape = Shape::of((40, 200), 60, room());
    assert!(drawn(&path, shape).is_some());
}

#[test]
fn a_picture_that_ends_early_is_not_drawn() {
    let (_folder, path) = folder_with("a.png", 95, 41);
    let whole = std::fs::read(&path).expect("the picture");
    std::fs::write(&path, &whole[..40]).expect("a file");
    assert_eq!(drawn(&path, shaped(10, 3)), None);
}

#[test]
fn a_picture_is_sent_once_in_chunks_that_ask_for_no_answer() {
    let data = "x".repeat(CHUNK + 5);
    let (mut store, ids) = holding(&[&data]);
    let sent = store.sends(&on(&ids));
    let first = format!(
        "\x1b_Gq=2,a=T,U=1,f=100,i=1,c=1,r=1,m=1;{}\x1b\\",
        &data[5..]
    );
    assert_eq!(sent, format!("{first}\x1b_Gq=2,m=0;xxxxx\x1b\\"));
    assert_eq!(store.sends(&on(&ids)), "");
    store.forget();
    assert_eq!(store.sends(&on(&ids)), sent, "again once it was cleared");
}

#[test]
fn a_large_picture_takes_several_frames_and_is_finished_first() {
    let large = "x".repeat(PER_FRAME + 1);
    let (mut store, ids) = holding(&["small", &large]);
    let first = store.sends(&on(&ids[1..]));
    assert!(!first.contains("m=0;"));
    assert!(!store.pictures[&ids[1]].is_there());
    // It is off the screen by now, and the terminal still waits for the rest of it.
    let second = store.sends(&on(&ids[..1]));
    assert!(second.starts_with("\x1b_Gq=2,m=0;x\x1b\\\x1b_Gq=2,a=T,"));
    assert!(ids.iter().all(|id| store.pictures[id].is_there()));
}

#[test]
fn one_that_was_sent_in_part_is_ended_before_the_screen_goes() {
    let large = "x".repeat(PER_FRAME + 1);
    let (mut store, ids) = holding(&[&large]);
    store.sends(&on(&ids));
    assert_eq!(store.ends(), "\x1b_Gq=2,m=0;\x1b\\");
    assert_eq!(store.ends(), "", "once");
}

#[test]
fn the_ones_seen_the_longest_ago_are_let_go_of() {
    let (mut store, mut ids) = (Store::default(), Vec::new());
    let mut last = String::new();
    for at in 0..=HELD {
        let id = store.number(Path::new(&format!("/{at}")), shaped(1, 1));
        store.came(id, Some("data".to_owned()));
        ids.push(id);
        last = store.sends(&on(&[id, ids[0]]));
    }
    assert!(store.pictures[&ids[0]].is_there(), "it is still on screen");
    assert!(!store.pictures[&ids[1]].is_there());
    assert!(last.ends_with(&deletes(ids[1])), "{last}");
    let next = store.next(&on(&ids[1..2])).expect("it is read again");
    assert_eq!(next.0, ids[1]);
}

#[test]
fn all_that_is_on_screen_is_held_however_many_they_are() {
    let many = vec!["data"; HELD + 2];
    let (mut store, ids) = holding(&many);
    store.sends(&on(&ids));
    assert!(ids.iter().all(|id| store.pictures[id].is_there()));
}

#[test]
fn one_picture_is_read_at_a_time_and_a_bad_one_once() {
    let mut store = Store::default();
    let first = store.number(Path::new("/a"), shaped(1, 1));
    let second = store.number(Path::new("/b"), shaped(1, 1));
    let both = on(&[first, second]);
    assert_eq!(store.next(&both).map(|next| next.0), Some(first));
    assert!(store.next(&both).is_none());
    store.came(first, None);
    assert_eq!(store.next(&both).map(|next| next.0), Some(second));
    store.came(second, None);
    assert!(store.next(&both).is_none());
}

/// A frame of 20 cells by 4 with the picture `rows` in it.
fn frame(rows: &[Span<'static>]) -> Buffer {
    let mut buffer = Buffer::empty(Rect::new(0, 0, 20, 4));
    for (at, row) in rows.iter().enumerate() {
        buffer.set_span(0, at as u16, row, 20);
    }
    buffer
}

#[tokio::test]
async fn the_cells_are_blank_until_the_terminal_has_the_picture() {
    is_in(Known::Ghostty, |_| None);
    let (_folder, path) = folder_with("a.png", 200, 40);
    let rows = rows(&path, 60, room());
    let came = Arc::new(Notify::new());
    let shows = |buffer: &mut Buffer| {
        let (sent, more) = show(buffer, &came);
        let shown = buffer
            .content
            .iter()
            .any(|cell| cell.symbol().contains(PLACE));
        (sent, more, shown)
    };

    assert_eq!(shows(&mut frame(&rows)), (String::new(), false, false));
    tokio::time::timeout(Duration::from_secs(30), came.notified())
        .await
        .expect("it is read");
    let (sent, more, shown) = shows(&mut frame(&rows));
    assert!(sent.contains("a=T,U=1"), "{sent}");
    assert_eq!((more, shown), (false, true));
    assert_eq!(shows(&mut frame(&rows)), (String::new(), false, true));

    // A window of another size was cleared, and the terminal lost it.
    let mut wider = Buffer::empty(Rect::new(0, 0, 30, 4));
    wider.set_span(0, 0, &rows[0], 30);
    assert!(shows(&mut wider).0.contains("a=T,U=1"));

    assert_eq!(given_back(), deletes(1));
    assert_eq!(given_back(), "", "once");
    assert_eq!(cleared(), "");
}

#[test]
fn a_cell_that_names_no_picture_of_ours_is_blank() {
    is_in(Known::Ghostty, |_| None);
    let came = Arc::new(Notify::new());
    let mark = "\u{10eeee}\u{305}\u{305}";
    for style in [Style::new(), Style::new().fg(Color::Rgb(0, 0, 9))] {
        let mut buffer = frame(&[Span::styled(mark, style)]);
        let (sent, _) = show(&mut buffer, &came);
        assert_eq!(sent, "");
        assert_eq!(buffer.content[0].symbol(), " ");
    }
}
