//! `servo session export`: a stored session as a file for somebody else.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use servo_agent_core::export::{Export, ExportError, Format, export, file_stem};
use servo_agent_core::{SessionStore, Sources};
use servo_agent_plugin_sdk::{ExportFormat, ExportRequest, SessionId};

use super::{fail, searching, sources, store_in};
use crate::args::{ExportArgs, Fail};
use crate::out::Out;
use crate::style;
use crate::table::{printable, printable_json};

/// The folder in Servo's home for what a surface exports.
pub(crate) const FOLDER: &str = "exports";

/// How many files of one title there can be.
const SAME_NAME: usize = 10_000;

const MORE_SECRETS: &str = "It can still hold secrets Servo doesn't know.";

pub(crate) fn run(args: &ExportArgs) -> Result<u8, Fail> {
    let sources = sources()?;
    let (store, _) = store_in(&sources)?;
    let id = store.resolve(&args.id).map_err(fail)?;
    let format = match args.json {
        true => Format::Json,
        false => Format::Markdown,
    };
    let how = how(&sources, format, args.thinking);
    let Some(path) = &args.out else {
        written(&store, &id, &how, &mut Out::stdout(), |error| {
            Fail::new(
                format!("the output could not be written: {error}"),
                "redirect stdout to a file or pipe",
            )
        })?;
        // What is written is all there is on standard output.
        crate::style::say(style::stderr(MORE_SECRETS));
        return Ok(0);
    };
    let file = create(path).map_err(|error| unwritten(path, &error))?;
    fill(&store, &id, &how, path, file)?;
    let said = format!(
        "Exported to {}. {MORE_SECRETS}",
        printable(&path.to_string_lossy())
    );
    Out::stdout().line(style::stdout(said))?;
    Ok(0)
}

/// Write the session `id` of `home` down as a surface asks, and say in which file.
pub(crate) fn to_home(
    home: &Path,
    store: &SessionStore,
    id: &SessionId,
    request: &ExportRequest,
) -> Result<PathBuf, Fail> {
    let sources = sources()?;
    let format = match request.format {
        ExportFormat::Json => Format::Json,
        _ => Format::Markdown,
    };
    let how = how(&sources, format, request.thinking);
    let exports = home.join(FOLDER);
    folder(&exports).map_err(|error| unwritten(&exports, &error))?;
    let (path, file) = match &request.file {
        Some(named) => {
            let path = match (named.strip_prefix("~"), &how.home) {
                (Ok(rest), Some(home)) => home.join(rest),
                _ => exports.join(named),
            };
            let file = create(&path).map_err(|error| unwritten(&path, &error))?;
            (path, file)
        }
        None => free(&exports, &file_stem(store, id, &how), format)?,
    };
    fill(store, id, &how, &path, file)?;
    Ok(path)
}

fn how(sources: &Sources, format: Format, thinking: bool) -> Export {
    let mut how = Export::default().with_secrets(searching::secrets(sources));
    how.format = format;
    how.thinking = thinking;
    let home = sources.env.get("HOME").filter(|home| !home.is_empty());
    how.home = home.map(PathBuf::from);
    how
}

/// A new file in `folder` with the first name after `stem` that none has.
fn free(folder: &Path, stem: &str, format: Format) -> Result<(PathBuf, File), Fail> {
    let extension = match format {
        Format::Markdown => "md",
        Format::Json => "jsonl",
    };
    let first = folder.join(format!("{stem}.{extension}"));
    let others = (2..=SAME_NAME).map(|n| folder.join(format!("{stem}-{n}.{extension}")));
    for path in std::iter::once(first.clone()).chain(others) {
        match create(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(unwritten(&path, &error)),
        }
    }
    Err(unwritten(&first, &io::ErrorKind::AlreadyExists.into()))
}

/// Write the session into the new `file` at `path`, which is not there any more when that
/// does not work out.
fn fill(
    store: &SessionStore,
    id: &SessionId,
    how: &Export,
    path: &Path,
    file: File,
) -> Result<(), Fail> {
    let mut out = io::BufWriter::new(file);
    let done = written(store, id, how, &mut out, |error| unwritten(path, &error));
    drop(out);
    if done.is_err() {
        // Why it failed says more than what is left.
        let _ = fs::remove_file(path);
    }
    done
}

fn written(
    store: &SessionStore,
    id: &SessionId,
    how: &Export,
    out: &mut impl Write,
    why: impl Fn(io::Error) -> Fail,
) -> Result<(), Fail> {
    let done = export(store, id, how, |text| {
        let text = match how.format {
            Format::Markdown => text,
            Format::Json => printable_json(text),
        };
        out.write_all(text.as_bytes())
    });
    match done {
        Ok(()) => out.flush().map_err(why),
        Err(ExportError::Store(error)) => Err(fail(error)),
        Err(ExportError::Took(error)) => Err(why(error)),
    }
}

/// Create the file at `path`, which only the owner can read.
fn create(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

/// Make the folder at `path` for the owner alone, unless it is there.
fn folder(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(path)
}

fn unwritten(path: &Path, error: &io::Error) -> Fail {
    let path = printable(&path.to_string_lossy());
    match error.kind() {
        io::ErrorKind::AlreadyExists => Fail::new(
            format!("{path} exists already"),
            "nothing was written; name a file that is not there yet",
        ),
        io::ErrorKind::NotFound => Fail::new(
            format!("the folder of {path} does not exist"),
            "nothing was written; make the folder first, or name another file",
        ),
        _ => Fail::new(
            format!("{path} could not be written: {error}"),
            "nothing was written; name a file that you may write",
        ),
    }
}

#[cfg(test)]
mod tests;
