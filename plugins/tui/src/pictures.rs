//! The images of sent messages, and those that the model shows, drawn in the transcript where the terminal can.
//!
//! kitty and Ghostty show an image in place of cells of ordinary text: U+10EEEE, with
//! marks that say which row and column of the image the cell is, in a foreground colour
//! that is the image's number. So an image is laid out, scrolled, cut off and drawn over
//! as the text it is, and nothing but this file knows that it is more.
//!
//! What a picture takes is known when its message is laid out, from the first bytes of
//! the file, so nothing moves when it shows. Reading the whole file, and making it as
//! small as it is shown, happens on a thread of its own, one picture at a time. The rows
//! are blank until the terminal has it.
//!
//! The running mark is an image there too, in [`spinner`].
//!
//! There is one of these for the process, as there is one terminal, and because the rows
//! that name a picture are cached and outlive the frame that made them.

use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::io::{BufReader, Cursor, Read as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, TryLockError};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use image::codecs::png::{CompressionType, FilterType as Filter, PngEncoder};
use image::imageops::{self, FilterType};
use image::metadata::Orientation;
use image::{
    DynamicImage, ExtendedColorType, ImageDecoder as _, ImageEncoder as _, ImageReader, Limits,
    RgbaImage,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::Span;
use servo_agent_plugin_sdk::{BLOBS_DIR, BlobRef, SESSIONS_DIR, SessionId};
use tokio::sync::Notify;

use crate::notify::{Between, Known};

pub(crate) mod spinner;

/// The most cells a picture takes: enough to tell what a screenshot is of, and little
/// enough that the reply to it is on the same screen.
pub(crate) const WIDEST: usize = 60;
const TALLEST: usize = 16;

/// A picture is not drawn in less than this, where it would be a smear.
const NARROWEST: usize = 8;

/// The largest file that is read, which is the most that can be attached.
const LARGEST: u64 = 32 * 1024 * 1024;

/// The most pixels that are decoded. A small file can claim any number of them.
const MOST_PIXELS: u64 = 64_000_000;

/// How much one frame sends the terminal of a picture. A large one takes a few frames,
/// so that a slow connection holds up no key.
const PER_FRAME: usize = 256 * 1024;

/// The most that one escape carries, by the protocol.
const CHUNK: usize = 4096;

/// How many pictures the terminal is left holding. kitty and Ghostty both start dropping
/// some of their own accord at 320 MB, which is several times this many.
const HELD: usize = 32;

/// The character the terminal draws a piece of a picture in place of.
const PLACE: char = '\u{10eeee}';

/// The marks that number a row or a column, from zero. They are the first of the
/// protocol's own list, which has no order that could be written as a range.
const MARKS: [char; 64] = [
    '\u{305}', '\u{30d}', '\u{30e}', '\u{310}', '\u{312}', '\u{33d}', '\u{33e}', '\u{33f}',
    '\u{346}', '\u{34a}', '\u{34b}', '\u{34c}', '\u{350}', '\u{351}', '\u{352}', '\u{357}',
    '\u{35b}', '\u{363}', '\u{364}', '\u{365}', '\u{366}', '\u{367}', '\u{368}', '\u{369}',
    '\u{36a}', '\u{36b}', '\u{36c}', '\u{36d}', '\u{36e}', '\u{36f}', '\u{483}', '\u{484}',
    '\u{485}', '\u{486}', '\u{487}', '\u{592}', '\u{593}', '\u{594}', '\u{595}', '\u{597}',
    '\u{598}', '\u{599}', '\u{59c}', '\u{59d}', '\u{59e}', '\u{59f}', '\u{5a0}', '\u{5a1}',
    '\u{5a8}', '\u{5a9}', '\u{5ab}', '\u{5ac}', '\u{5af}', '\u{5c4}', '\u{610}', '\u{611}',
    '\u{612}', '\u{613}', '\u{614}', '\u{615}', '\u{616}', '\u{617}', '\u{657}', '\u{658}',
];

/// Whether this is a terminal that is known to show pictures.
static CAPABLE: AtomicBool = AtomicBool::new(false);

static STORE: LazyLock<Mutex<Store>> = LazyLock::new(Mutex::default);

/// The size of one cell, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Cell {
    pub(crate) width: u16,
    pub(crate) height: u16,
}

/// What pictures may take: `None` in a terminal that shows none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Room {
    cell: Cell,
    rows: usize,
}

/// Go by what the terminal is, with `variable` to read the environment.
///
/// It is not asked, because the answer would arrive as typed characters. Its name says
/// what it can do, and nothing in between passes the pictures on: tmux and screen are
/// told by [`Known`], and Zellij leaves the name of the terminal it runs in.
pub(crate) fn is_in(known: Known, variable: impl Fn(&str) -> Option<String>) {
    let set = |name| variable(name).is_some_and(|value| !value.is_empty());
    let shows = matches!(known, Known::Kitty | Known::Ghostty);
    // The number of a picture is a colour, and with `NO_COLOR` none is written.
    let behind = Between::of(|name| variable(name).unwrap_or_default());
    let between = behind.is_some() || set("NO_COLOR");
    CAPABLE.store(shows && !between, Ordering::Relaxed);
}

/// Whether the terminal shows pictures and says so.
///
/// A terminal that goes by a capable one's name and does not answer how it reports keys
/// is another one in between, such as mosh: both capable ones answer.
fn capable() -> bool {
    CAPABLE.load(Ordering::Relaxed) && crate::terminal::enhanced_keys()
}

/// The size of the terminal's cells, in one that shows pictures.
pub(crate) fn cell() -> Option<Cell> {
    if !capable() {
        return None;
    }
    let size = crossterm::terminal::window_size().ok()?;
    Some(Cell {
        width: size.width.checked_div(size.columns)?,
        height: size.height.checked_div(size.rows)?,
    })
}

impl Room {
    /// The room in a surface of `height` rows. `None` when it has too few, or when the
    /// terminal does not say how large its cells are.
    pub(crate) fn new(cell: Cell, height: u16) -> Option<Self> {
        let rows = TALLEST.min(usize::from(height) / 2);
        (cell.width > 0 && cell.height > 0 && rows > 0).then_some(Self { cell, rows })
    }
}

/// Where the session in the folder `dir` keeps `blob`.
pub(crate) fn kept(dir: &Path, blob: &BlobRef) -> Option<PathBuf> {
    let name = blob.as_str().strip_prefix("sha256:")?;
    // It comes out of a log, and must not name a file anywhere else.
    let hash = name.len() == 64 && name.bytes().all(|byte| byte.is_ascii_hexdigit());
    hash.then(|| dir.join(BLOBS_DIR).join(name))
}

/// The folder of the session `id`: `dir`, when its handle can say. That of a session in
/// another process cannot.
pub(crate) fn folder(dir: Option<PathBuf>, id: &SessionId) -> Option<PathBuf> {
    dir.or_else(|| Some(crate::history::home()?.join(SESSIONS_DIR).join(id.as_str())))
}

/// The rows that the picture in the file `path` is shown on in `width` cells, or none for
/// one that cannot be shown.
pub(crate) fn rows(path: &Path, width: usize, room: Room) -> Vec<Span<'static>> {
    let columns = WIDEST.min(width);
    if columns < NARROWEST {
        return Vec::new();
    }
    let mut store = store();
    let Some(size) = store.size(path) else {
        return Vec::new();
    };
    let shape = Shape::of(size, columns, room);
    let id = store.number(path, shape);
    let [_, red, green, blue] = id.to_be_bytes();
    let style = Style::new().fg(Color::Rgb(red, green, blue));
    let row = |row: usize| {
        let cells = MARKS.iter().take(shape.columns);
        let text = cells.flat_map(|column| [PLACE, MARKS[row], *column]);
        Span::styled(text.collect::<String>(), style)
    };
    (0..shape.rows).map(row).collect()
}

/// The cells a picture takes, and the pixels of it in them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Shape {
    columns: usize,
    rows: usize,
    width: u32,
    height: u32,
    cell: Cell,
}

impl Shape {
    /// A picture of `size` pixels as large as it is, or as `columns` and `room` allow.
    fn of((width, height): (u32, u32), columns: usize, room: Room) -> Self {
        let cell = room.cell;
        let most = |cells: usize, pixels: u16| cells as f64 * f64::from(pixels);
        let across = most(columns, cell.width) / f64::from(width);
        let down = most(room.rows, cell.height) / f64::from(height);
        let scale = across.min(down).min(1.0);
        let scaled = |pixels: u32| ((f64::from(pixels) * scale).round() as u32).max(1);
        let (width, height) = (scaled(width), scaled(height));
        let cells = |pixels: u32, of: u16| pixels.div_ceil(u32::from(of)) as usize;
        Self {
            columns: cells(width, cell.width).min(columns),
            rows: cells(height, cell.height).min(room.rows),
            width,
            height,
            cell,
        }
    }
}

/// One picture at one size, which is what the terminal has a number for.
struct Picture {
    path: PathBuf,
    shape: Shape,
    state: State,
    /// The last frame it was on screen in.
    seen: u64,
}

enum State {
    /// Not read, or let go of since.
    Named,
    Reading,
    /// Read, with how much of it the terminal has.
    Read {
        data: Arc<str>,
        sent: usize,
    },
    Unreadable,
}

impl Picture {
    fn is_there(&self) -> bool {
        matches!(&self.state, State::Read { data, sent } if *sent == data.len())
    }
}

#[derive(Default)]
struct Store {
    /// The pixels of each file, once one was laid out.
    sizes: HashMap<PathBuf, (u32, u32)>,
    numbers: HashMap<(PathBuf, Shape), u32>,
    pictures: HashMap<u32, Picture>,
    /// The one the terminal has a part of. The rest has to come before anything else.
    sending: Option<u32>,
    reading: bool,
    frame: u64,
    /// The size of the last frame. A frame of another size was cleared first.
    area: Rect,
    spins: spinner::Spins,
}

fn store() -> MutexGuard<'static, Store> {
    STORE.lock().unwrap_or_else(|poison| poison.into_inner())
}

impl Store {
    fn size(&mut self, path: &Path) -> Option<(u32, u32)> {
        if let Some(size) = self.sizes.get(path) {
            return Some(*size);
        }
        let size = measured(path)?;
        self.sizes.insert(path.to_path_buf(), size);
        Some(size)
    }

    fn number(&mut self, path: &Path, shape: Shape) -> u32 {
        let next = u32::try_from(self.pictures.len() + 1).unwrap_or(u32::MAX);
        let key = (path.to_path_buf(), shape);
        let id = *self.numbers.entry(key).or_insert(next);
        self.pictures.entry(id).or_insert_with(|| Picture {
            path: path.to_path_buf(),
            shape,
            state: State::Named,
            seen: 0,
        });
        id
    }

    /// What the terminal is sent before a frame that shows the pictures `on_screen`.
    fn sends(&mut self, on_screen: &BTreeSet<u32>) -> String {
        self.frame += 1;
        for id in on_screen {
            if let Some(picture) = self.pictures.get_mut(id) {
                picture.seen = self.frame;
            }
        }
        let mut out = String::new();
        let mut left = PER_FRAME;
        let begun = self.sending.into_iter();
        for id in begun.chain(on_screen.iter().copied()).collect::<Vec<_>>() {
            if left == 0 {
                break;
            }
            let Some(picture) = self.pictures.get_mut(&id) else {
                continue;
            };
            let Shape { columns, rows, .. } = picture.shape;
            let State::Read { data, sent } = &mut picture.state else {
                continue;
            };
            while *sent < data.len() && left > 0 {
                let to = data.len().min(*sent + CHUNK);
                let more = u8::from(to < data.len());
                // Told to answer nothing, since an answer would be read as typed keys.
                out.push_str("\x1b_Gq=2,");
                if *sent == 0 {
                    out.push_str(&format!("a=T,U=1,f=100,i={id},c={columns},r={rows},"));
                }
                out.push_str(&format!("m={more};{}\x1b\\", &data[*sent..to]));
                left = left.saturating_sub(to - *sent);
                *sent = to;
            }
            self.sending = (*sent < data.len()).then_some(id);
        }
        if self.sending.is_none() {
            out.push_str(&self.lets_go());
        }
        out
    }

    /// Drop the pictures that were on screen the longest ago, past the most that are held.
    fn lets_go(&mut self) -> String {
        let read = |picture: &Picture| matches!(picture.state, State::Read { .. });
        let held = self.pictures.iter().filter(|(_, picture)| read(picture));
        let mut held: Vec<_> = held.map(|(id, picture)| (picture.seen, *id)).collect();
        let over = held.len().saturating_sub(HELD);
        held.sort_unstable();
        let mut out = String::new();
        for (seen, id) in held.into_iter().take(over) {
            if seen == self.frame {
                break;
            }
            if let Some(picture) = self.pictures.get_mut(&id) {
                picture.state = State::Named;
                out.push_str(&deletes(id));
            }
        }
        out
    }

    /// The next of the pictures `on_screen` to read, unless one is being read.
    fn next(&mut self, on_screen: &BTreeSet<u32>) -> Option<(u32, PathBuf, Shape)> {
        if self.reading {
            return None;
        }
        let id = on_screen.iter().copied().find(|id| {
            let picture = self.pictures.get(id);
            picture.is_some_and(|picture| matches!(picture.state, State::Named))
        })?;
        let picture = self.pictures.get_mut(&id)?;
        picture.state = State::Reading;
        self.reading = true;
        Some((id, picture.path.clone(), picture.shape))
    }

    fn came(&mut self, id: u32, data: Option<String>) {
        self.reading = false;
        if let Some(picture) = self.pictures.get_mut(&id) {
            picture.state = match data {
                Some(data) => State::Read {
                    data: data.into(),
                    sent: 0,
                },
                None => State::Unreadable,
            };
        }
    }

    /// The terminal has none of them any more.
    fn forget(&mut self) {
        self.sending = None;
        self.spins.forget();
        for picture in self.pictures.values_mut() {
            if let State::Read { sent, .. } = &mut picture.state {
                *sent = 0;
            }
        }
    }

    /// Ends a picture that was sent in part, or what comes next would be taken for the
    /// rest of it.
    fn ends(&mut self) -> &'static str {
        match self.sending.take() {
            Some(_) => "\x1b_Gq=2,m=0;\x1b\\",
            None => "",
        }
    }
}

fn deletes(id: u32) -> String {
    format!("\x1b_Gq=2,a=d,d=I,i={id}\x1b\\")
}

/// What to send the terminal before `buffer` is drawn, and whether there is more to send
/// after it. Pieces of a picture that the terminal does not have yet become blanks.
///
/// `came` is told when one was read, which is when another frame is worth drawing.
pub(crate) fn show(buffer: &mut Buffer, came: &Arc<Notify>) -> (String, bool) {
    if !CAPABLE.load(Ordering::Relaxed) {
        return (String::new(), false);
    }
    let place = |symbol: &str| symbol.starts_with(PLACE);
    let number = |color: Color| match color {
        Color::Rgb(red, green, blue) => Some(u32::from_be_bytes([0, red, green, blue])),
        _ => None,
    };
    let cells = buffer.content.iter();
    let on_screen: BTreeSet<u32> = cells
        .filter(|cell| place(cell.symbol()))
        .filter_map(|cell| number(cell.fg))
        .collect();
    let mut store = store();
    let mut sends = String::new();
    if std::mem::replace(&mut store.area, buffer.area) != buffer.area {
        sends.push_str(store.ends());
        store.forget();
    }
    sends.push_str(&store.sends(&on_screen));
    // One in somebody's words names none of them, and becomes a blank too.
    for cell in &mut buffer.content {
        if place(cell.symbol()) {
            let picture = number(cell.fg).and_then(|id| store.pictures.get(&id));
            if !picture.is_some_and(Picture::is_there) {
                cell.set_symbol(" ");
            }
        }
    }
    if let Some((id, path, shape)) = store.next(&on_screen) {
        let came = Arc::clone(came);
        let read = move || {
            let data = drawn(&path, shape).map(|png| STANDARD.encode(png));
            self::store().came(id, data);
            came.notify_one();
        };
        // Not on the runtime's blocking pool, which is waited for when the process ends.
        let thread = std::thread::Builder::new().name("pictures".to_owned());
        if thread.spawn(read).is_err() {
            store.came(id, None);
        }
    }
    let unsent = |id| {
        store.pictures.get(id).is_some_and(|picture| {
            matches!(picture.state, State::Read { .. }) && !picture.is_there()
        })
    };
    let more = store.sending.is_some() || on_screen.iter().any(unsent);
    (sends, more)
}

/// Take in that the terminal's screen was cleared, and all its pictures with it. The
/// answer is what it has to be sent first.
pub(crate) fn cleared() -> &'static str {
    let mut store = store();
    let ends = store.ends();
    store.forget();
    ends
}

/// What has the terminal free the pictures it holds, for whoever gives it back.
///
/// A panic can come from in here, so one that has the store leaves the terminal to free
/// them itself, which it does when it needs the room.
pub(crate) fn given_back() -> String {
    let mut store = match STORE.try_lock() {
        Ok(store) => store,
        Err(TryLockError::Poisoned(poison)) => poison.into_inner(),
        Err(TryLockError::WouldBlock) => return String::new(),
    };
    let mut out = store.ends().to_owned();
    out.push_str(&store.spins.deletes());
    for (id, picture) in &store.pictures {
        if matches!(picture.state, State::Read { sent, .. } if sent > 0) {
            out.push_str(&deletes(*id));
        }
    }
    store.forget();
    out
}

/// The file at `path`, when it is one that may be read.
fn open(path: &Path) -> Option<BufReader<File>> {
    // Looked at before it is opened: opening a pipe would wait for its other end.
    let file = std::fs::symlink_metadata(path).ok()?;
    (file.is_file() && file.len() <= LARGEST).then_some(())?;
    Some(BufReader::new(File::open(path).ok()?))
}

/// The pixels of the picture at `path`, the way up it is shown.
fn measured(path: &Path) -> Option<(u32, u32)> {
    let mut decoder = ImageReader::new(open(path)?)
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let (width, height) = decoder.dimensions();
    let fits = u64::from(width) * u64::from(height) <= MOST_PIXELS;
    if width == 0 || height == 0 || !fits {
        return None;
    }
    Some(match decoder.orientation() {
        Ok(
            Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH,
        ) => (height, width),
        _ => (width, height),
    })
}

/// The picture at `path` as the PNG that fills the cells of `shape`: at its top left,
/// with nothing around it, so the terminal has nothing to scale or to centre.
fn drawn(path: &Path, shape: Shape) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    open(path)?.take(LARGEST).read_to_end(&mut bytes).ok()?;
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(MOST_PIXELS * 8);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    // What the colours mean. One of another kind than what is written here, such as that
    // of a printed photo, was gone by when the pixels became these.
    let profile = decoder.icc_profile().ok().flatten();
    let profile = profile.filter(|profile| profile.get(16..20) == Some(b"RGB "));
    let mut picture = DynamicImage::from_decoder(decoder).ok()?;
    picture.apply_orientation(orientation);
    let mut picture = picture.into_rgba8();
    if picture.dimensions() != (shape.width, shape.height) {
        let filter = FilterType::Triangle;
        picture = imageops::resize(&picture, shape.width, shape.height, filter);
    }
    let across = u32::try_from(shape.columns).ok()? * u32::from(shape.cell.width);
    let down = u32::try_from(shape.rows).ok()? * u32::from(shape.cell.height);
    let mut page = RgbaImage::new(across, down);
    imageops::replace(&mut page, &picture, 0, 0);
    let mut png = Vec::new();
    let mut encoder =
        PngEncoder::new_with_quality(&mut png, CompressionType::Fast, Filter::Adaptive);
    if let Some(profile) = profile {
        // Without it the colours are a little off, which is no reason to show nothing.
        let _ = encoder.set_icc_profile(profile);
    }
    encoder
        .write_image(&page, across, down, ExtendedColorType::Rgba8)
        .ok()?;
    Some(png)
}

#[cfg(test)]
mod tests;
