//! Reading context files: capped, deduplicated, and found without walking the
//! whole tree.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::imports::Importer;

/// How much of one file the model is shown: the spec's `bytes / 4` token
/// estimate, and a line count, whichever is hit first.
///
/// One file cannot crowd the system prompt out of the context window, and a file
/// of very short lines cannot either. The byte cap is the guard for a line far
/// longer than prose; the line cap normally decides, and the cut lands on a line
/// boundary unless the first line alone is longer than the byte cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Limits {
    pub(crate) bytes: usize,
    pub(crate) lines: usize,
}

impl Limits {
    pub(crate) fn new(tokens: usize, lines: usize) -> Self {
        Self {
            bytes: tokens.saturating_mul(4),
            lines,
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::new(crate::DEFAULT_MAX_TOKENS, crate::DEFAULT_MAX_LINES)
    }
}

/// Directory entries the startup scan reads before it gives up. A bound rather than
/// a depth limit: a shallow monorepo and a deep one both stay cheap. Past it the
/// answer is "no nested files", which only costs the one-line hint in the prompt.
const SCAN_LIMIT: usize = 20_000;

/// The file that is read in place of the `AGENTS.md` beside it, as Codex does.
pub(crate) const OVERRIDE: &str = "AGENTS.override.md";
/// The one it stands for.
pub(crate) const OVERRIDDEN: &str = "AGENTS.md";

const SKIPPED_DIRS: [&str; 2] = ["target", "node_modules"];

/// How many bytes are read at a time while a file is scanned.
const CHUNK: usize = 8 * 1024;

/// The start of a text within [`Limits`], and how long the whole of it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Excerpt {
    pub(crate) text: String,
    /// The whole text's length in bytes.
    pub(crate) total: u64,
    /// How the excerpt stops short of the whole text, or `None` when it is whole.
    pub(crate) cut: Option<Cut>,
}

/// How an excerpt stops short, which decides the footer that names the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cut {
    /// Whole lines were kept: `shown` of the text's `total` lines are in it.
    Lines { shown: u64, total: u64 },
    /// The first line alone was longer than the byte cap, so it was cut mid-line.
    Bytes { shown: u64, total: u64 },
}

impl Excerpt {
    /// Whether the excerpt is only the start of the text.
    pub(crate) fn truncated(&self) -> bool {
        self.cut.is_some()
    }

    /// The text under a header, with a footer saying where the rest is when it was cut.
    pub(crate) fn render(&self, label: &str) -> String {
        let mut out = self.text.trim_end().to_owned();
        match self.cut {
            Some(Cut::Lines { shown, total }) => out.push_str(&format!(
                "\n[truncated: shown {shown} of {total} lines; read {label} for the rest]"
            )),
            Some(Cut::Bytes { shown, total }) => out.push_str(&format!(
                "\n[truncated: shown {shown} of {total} bytes; read {label} for the rest]"
            )),
            None => {}
        }
        out
    }
}

/// How many lines `bytes` holds: one per newline, plus a last one when the text
/// does not end in a newline.
pub(crate) fn lines_of(bytes: &[u8]) -> u64 {
    let newlines = bytes.iter().filter(|&&byte| byte == b'\n').count() as u64;
    newlines + u64::from(!bytes.is_empty() && !bytes.ends_with(b"\n"))
}

/// Cap a text already in memory, cutting on a line and a character boundary.
#[cfg(test)]
pub(crate) fn cap(text: &str, limits: Limits) -> Excerpt {
    cap_of(text, limits, text.len() as u64, lines_of(text.as_bytes()))
}

#[cfg(feature = "fuzz")]
pub(crate) fn fuzz_excerpt(text: &str, tokens: usize, lines: usize, label: &str) -> String {
    cap_of(
        text,
        Limits::new(tokens, lines),
        text.len() as u64,
        lines_of(text.as_bytes()),
    )
    .render(label)
}

/// [`cap`] for a text that is itself only the start of something `total` bytes and
/// `total_lines` lines long.
pub(crate) fn cap_of(text: &str, limits: Limits, total: u64, total_lines: u64) -> Excerpt {
    let clipped = clip(text, limits);
    let cut = if clipped.byte_cut {
        Some(Cut::Bytes {
            shown: clipped.text.len() as u64,
            total,
        })
    } else {
        let shown = lines_of(clipped.text.as_bytes());
        (shown < total_lines).then_some(Cut::Lines {
            shown,
            total: total_lines,
        })
    };
    Excerpt {
        text: clipped.text,
        total,
        cut,
    }
}

/// Whether `path` resolves, through any links, to somewhere inside `root`.
///
/// A repository can contain a symlink to any file the user can read. What it
/// points at is not the repository's, so it is never read as context: a link whose
/// target stays inside the workspace is fine, one that leaves it is skipped.
pub(crate) fn contained(root: &Path, path: &Path) -> bool {
    match (fs::canonicalize(root), fs::canonicalize(path)) {
        (Ok(root), Ok(path)) => path.starts_with(root),
        _ => false,
    }
}

/// `bytes` as text, trimming an incomplete character at a cut and refusing
/// anything else that is not UTF-8.
fn decode(mut bytes: Vec<u8>, truncated: bool) -> Option<String> {
    let valid = match std::str::from_utf8(&bytes) {
        Ok(_) => bytes.len(),
        // An incomplete character at the cut is fine; at the end of the file it is not text.
        Err(error) if error.error_len().is_none() && truncated => error.valid_up_to(),
        Err(_) => return None,
    };
    bytes.truncate(valid);
    String::from_utf8(bytes).ok()
}

/// At most `max` bytes from the start of a text file, the file's whole length,
/// and how many lines it has.
///
/// A cut prefix ends on a line boundary, so a rule's body never ends in half a
/// line. `None` when the file is missing, not a file, or not text.
pub(crate) fn read_prefix(path: &Path, max: usize) -> Option<(String, u64, u64)> {
    let mut file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let total = meta.len();
    let mut bytes = Vec::new();
    file.by_ref()
        .take(max as u64 + 4)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.contains(&0) {
        return None;
    }
    let mut newlines = bytes.iter().filter(|&&byte| byte == b'\n').count() as u64;
    let mut last = bytes.last().copied();
    let cut = total > max as u64;
    if cut {
        // The rest of the file is counted for its lines and then let go.
        let mut rest = [0u8; CHUNK];
        loop {
            let read = file.read(&mut rest).ok()?;
            if read == 0 {
                break;
            }
            newlines += rest[..read].iter().filter(|&&byte| byte == b'\n').count() as u64;
            last = Some(rest[read - 1]);
        }
        bytes.truncate(max);
        // A prefix that stops mid-line gives back only the lines it completed.
        match bytes.iter().rposition(|&byte| byte == b'\n') {
            Some(end) => bytes.truncate(end + 1),
            None => bytes.clear(),
        }
    }
    let text = decode(bytes, cut)?;
    let lines = newlines + u64::from(last.is_some_and(|byte| byte != b'\n'));
    Some((text, total, lines))
}

/// A clipped start of `text`, and whether the byte cap split its first line.
struct Clipped {
    text: String,
    byte_cut: bool,
}

/// The first `limits.lines` lines of `text`, then at most `limits.bytes` bytes of
/// those, ending on a line boundary unless the first line alone is longer than
/// the byte cap.
fn clip(text: &str, limits: Limits) -> Clipped {
    let mut end = 0;
    let mut taken = 0;
    for line in text.split_inclusive('\n') {
        if taken == limits.lines {
            break;
        }
        let next = end + line.len();
        if next <= limits.bytes {
            end = next;
            taken += 1;
            continue;
        }
        if line.ends_with('\n') && next - 1 <= limits.bytes {
            // The line's own text fits under the cap; its newline does not.
            end = next - 1;
            taken += 1;
        }
        break;
    }
    if taken == 0 && !text.is_empty() {
        let mut cut = limits.bytes.min(text.len());
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        return Clipped {
            text: text[..cut].to_owned(),
            byte_cut: true,
        };
    }
    Clipped {
        text: text[..end].to_owned(),
        byte_cut: false,
    }
}

/// The start of a file, or `None` when it is missing, not a file, or not text.
///
/// The file is read once in chunks, so memory is the excerpt and one chunk. The
/// read covers the whole file because the footer names how many lines it has.
pub(crate) fn excerpt(path: &Path, limits: Limits) -> Option<Excerpt> {
    let file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    scan(file, limits, meta.len())
}

/// The start of `file` within `limits`, given that the file is `total` bytes long.
fn scan(mut file: File, limits: Limits, total: u64) -> Option<Excerpt> {
    let cap = limits.bytes;
    let mut excerpt: Vec<u8> = Vec::new();
    let mut line_start = 0;
    let mut complete = 0u64;
    let mut filling = true;
    let mut byte_cut = false;
    let mut newlines = 0u64;
    let mut scanned = 0u64;
    let mut last = None;
    let mut buf = [0u8; CHUNK];
    loop {
        let read = file.read(&mut buf).ok()?;
        if read == 0 {
            break;
        }
        for &byte in &buf[..read] {
            scanned += 1;
            // A NUL where a small file's prefix would reach is not text.
            if scanned <= cap as u64 + 4 && byte == 0 {
                return None;
            }
            if byte == b'\n' {
                newlines += 1;
            }
            last = Some(byte);
            if !filling {
                continue;
            }
            if byte == b'\n' {
                if excerpt.len() < cap {
                    excerpt.push(byte);
                    line_start = excerpt.len();
                    complete += 1;
                    if complete == limits.lines as u64 {
                        filling = false;
                    }
                } else {
                    // The line's own text filled the cap; the newline is past it.
                    filling = false;
                }
            } else if excerpt.len() < cap {
                excerpt.push(byte);
            } else {
                // This line runs past the cap, so it is not a whole line to show.
                if complete == 0 {
                    byte_cut = true;
                } else {
                    excerpt.truncate(line_start);
                }
                filling = false;
            }
        }
    }
    let total_lines = newlines + u64::from(last.is_some_and(|byte| byte != b'\n'));
    let truncated = (excerpt.len() as u64) < total;
    let text = decode(excerpt, truncated)?;
    let shown = lines_of(text.as_bytes());
    let cut = if byte_cut {
        Some(Cut::Bytes {
            shown: text.len() as u64,
            total,
        })
    } else if shown < total_lines {
        Some(Cut::Lines {
            shown,
            total: total_lines,
        })
    } else {
        None
    };
    Some(Excerpt { text, total, cut })
}

/// What was read already, so that a file or a text reached twice is shown once.
#[derive(Debug, Default)]
pub(crate) struct Seen {
    paths: HashSet<PathBuf>,
    texts: HashSet<String>,
}

impl Seen {
    /// The file at `path`, whose links are followed to `canonical`, unless it has
    /// nothing to say that was not read before.
    ///
    /// A `CLAUDE.md` that is a symlink to `AGENTS.md` is one file, and two different
    /// files with the same text are one instruction, not two.
    fn take(&mut self, path: &Path, canonical: PathBuf, limits: Limits) -> Option<Excerpt> {
        if self.has(&canonical) {
            return None;
        }
        self.add(canonical, excerpt(path, limits)?)
    }

    /// Whether the file at `canonical` was read.
    pub(crate) fn has(&self, canonical: &Path) -> bool {
        self.paths.contains(canonical)
    }

    /// Take the file at `canonical` for read, without its text.
    pub(crate) fn skip(&mut self, canonical: PathBuf) {
        self.paths.insert(canonical);
    }

    /// `excerpt` of the file at `canonical`, unless its text is empty or was read before.
    pub(crate) fn add(&mut self, canonical: PathBuf, excerpt: Excerpt) -> Option<Excerpt> {
        self.paths.insert(canonical);
        if excerpt.text.trim().is_empty() {
            return None;
        }
        // Only a whole file can be the same instruction as another: two files that
        // merely start alike differ in what the model is told to go and read.
        if !excerpt.truncated() && !self.texts.insert(excerpt.text.clone()) {
            return None;
        }
        Some(excerpt)
    }
}

/// A file as the model is shown it.
#[derive(Clone, Debug)]
pub(crate) struct Shown {
    pub(crate) path: PathBuf,
    /// What the model knows it by: its path below the workspace root.
    pub(crate) label: String,
    pub(crate) excerpt: Excerpt,
    /// What of its imports was not read, one line each.
    pub(crate) notes: Vec<String>,
}

impl Shown {
    pub(crate) fn new(root: &Path, path: PathBuf, excerpt: Excerpt) -> Self {
        let label = path.strip_prefix(root).unwrap_or(&path);
        Self {
            label: label.to_string_lossy().replace('\\', "/"),
            path,
            excerpt,
            notes: Vec::new(),
        }
    }

    /// The text for the model, with a line for each import that was not read.
    pub(crate) fn render(&self) -> String {
        let mut text = self.excerpt.render(&self.label);
        for note in &self.notes {
            text.push('\n');
            text.push_str(note);
        }
        text
    }
}

/// The file that takes the place of the `AGENTS.md` at `path`, when there is one beside it
/// that says something.
pub(crate) fn overriding(root: &Path, path: &Path) -> Option<PathBuf> {
    if path.file_name()? != "AGENTS.md" {
        return None;
    }
    let file = path.with_file_name(OVERRIDE);
    // Most folders have none, and this is all it costs them.
    let is_file = fs::metadata(&file).is_ok_and(|there| there.is_file() && there.len() > 0);
    (is_file && contained(root, &file)).then_some(file)
}

/// The root files that exist, in list order and each before what it imports, without what
/// `read` has already.
pub(crate) fn root_files(
    root: &Path,
    names: &[String],
    importer: &Importer<'_>,
    limits: Limits,
    read: &mut Seen,
) -> Vec<Shown> {
    let mut found = Vec::new();
    for name in names {
        let mut path = root.join(name);
        if let Some(file) = overriding(root, &path) {
            // Another name of the replaced file, or an import of it, must not bring it back.
            if let Ok(replaced) = fs::canonicalize(&path) {
                read.skip(replaced);
            }
            path = file;
        }
        let Ok(canonical) = fs::canonicalize(&path) else {
            continue;
        };
        if !contained(root, &canonical) {
            continue;
        }
        if let Some(excerpt) = read.take(&path, canonical, limits) {
            let file = Shown::new(root, path, excerpt);
            found.extend(importer.with_imports(file, read));
        }
    }
    found
}

/// The user's own files in the Servo home, labelled with the whole path, because the
/// model works in another directory.
///
/// A link is followed wherever it leads: the home is the user's writing and no
/// command in the sandbox can write it, and dotfiles are often kept elsewhere.
pub(crate) fn user_files(home: &Path, limits: Limits, read: &mut Seen) -> Vec<Shown> {
    crate::USER_FILES
        .iter()
        .filter_map(|name| {
            let path = home.join(name);
            let canonical = fs::canonicalize(&path).ok()?;
            let excerpt = read.take(&path, canonical, limits)?;
            Some(Shown {
                label: path.to_string_lossy().into_owned(),
                path,
                excerpt,
                notes: Vec::new(),
            })
        })
        .collect()
}

/// Whether any of `names` exists in a subdirectory of `root`.
pub(crate) fn has_nested(root: &Path, names: &[String]) -> bool {
    if names.is_empty() {
        return false;
    }
    let is_wanted = |name: &str| {
        let is_listed = |name: &str| names.iter().any(|wanted| wanted == name);
        is_listed(name) || (name == OVERRIDE && is_listed(OVERRIDDEN))
    };
    let mut seen = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > SCAN_LIMIT {
                return false;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if kind.is_dir() {
                if !name.starts_with('.') && !SKIPPED_DIRS.contains(&&*name) {
                    stack.push(entry.path());
                }
            } else if dir != root && is_wanted(&name) {
                return true;
            }
        }
    }
    false
}

/// The files in `folder` and below it, without what a start of Servo skips.
pub(crate) fn below(root: &Path, folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut seen = 0;
    let mut stack = vec![folder.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            seen += 1;
            if seen > SCAN_LIMIT {
                return found;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let is_skipped = name.starts_with('.') && folder == root;
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => {
                    if !is_skipped && !SKIPPED_DIRS.contains(&&*name) {
                        stack.push(entry.path());
                    }
                }
                Ok(_) => found.push(entry.path()),
                Err(_) => {}
            }
        }
    }
    found.sort();
    found
}

/// The nearest directory at or above `path` that exists, never above `root`.
pub(crate) fn nearest_dir(root: &Path, path: &Path) -> PathBuf {
    let mut here = path;
    loop {
        if here.is_dir() {
            return here.to_path_buf();
        }
        match here.parent() {
            Some(parent) if parent.starts_with(root) => here = parent,
            _ => return root.to_path_buf(),
        }
    }
}

/// The context files between `root` (exclusive) and the directory `path` is in,
/// shallowest first, so a deeper file reads as the more specific one.
pub(crate) fn nested_for(root: &Path, path: &Path, names: &[String]) -> Vec<PathBuf> {
    let dir = nearest_dir(root, path);
    let Ok(below) = dir.strip_prefix(root) else {
        return Vec::new();
    };
    let mut here = root.to_path_buf();
    let mut found = Vec::new();
    for part in below.components() {
        here.push(part);
        for name in names {
            let candidate = here.join(name);
            let candidate = overriding(root, &candidate).unwrap_or(candidate);
            if candidate.is_file() {
                found.push(candidate);
            }
        }
    }
    found
}

#[cfg(test)]
mod tests;
