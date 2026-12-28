//! Read-only access to the session event log on disk.
//!
//! Plugins and tools that need records from a session the host is not driving
//! use this reader instead of spelling the store layout again. It carries the
//! store's committed-record rule (a record exists only once its newline is
//! written), the refusal to read through a link, and the schema-version gate.

use std::fmt;
use std::fs::{File, Metadata};
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};

use super::event::{MIN_EVENT_SCHEMA_VERSION, log_schema};

/// Why a log could not be read.
#[derive(Debug)]
#[non_exhaustive]
pub enum LogReadError<E> {
    /// The file could not be opened or read.
    Io(io::Error),
    /// The path is a symbolic link or names one.
    Link(PathBuf),
    /// The log was written by a newer schema version than this build reads.
    NewerLog {
        schema_version: u32,
        written_by: Option<String>,
    },
    /// The log's schema version is older than the supported minimum.
    UnsupportedSchema { schema_version: u32 },
    /// One complete record line could not be read or parsed.
    Corrupt { line: usize, reason: String },
    /// The visitor rejected a record.
    Visitor(E),
}

impl<E: fmt::Display> fmt::Display for LogReadError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "{error}"),
            Self::Link(path) => write!(f, "log {} is a link", path.display()),
            Self::NewerLog {
                schema_version,
                written_by,
            } => match written_by {
                Some(version) => write!(
                    f,
                    "log schema version {schema_version} was written by servo {version}, newer than this build"
                ),
                None => write!(
                    f,
                    "log schema version {schema_version} is newer than this build"
                ),
            },
            Self::UnsupportedSchema { schema_version } => {
                write!(f, "unsupported event schema version {schema_version}")
            }
            Self::Corrupt { line, reason } => write!(f, "line {line}: {reason}"),
            Self::Visitor(error) => write!(f, "{error}"),
        }
    }
}

impl<E: fmt::Debug + fmt::Display> std::error::Error for LogReadError<E> {}

/// Open the file `named` describes, never through a symbolic link.
///
/// `named` comes from `symlink_metadata`. On Unix `O_NOFOLLOW` keeps a link
/// swapped in after that from being opened at all, and the descriptor must be
/// the file that was inspected. The store only appends to an existing log, so no
/// legitimate write changes which file the name holds.
fn open_inspected<E>(path: &Path, named: &Metadata) -> Result<File, LogReadError<E>> {
    let link = || LogReadError::Link(path.to_path_buf());
    if named.file_type().is_symlink() {
        return Err(link());
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path).map_err(|error| {
        #[cfg(unix)]
        if error.raw_os_error() == Some(libc::ELOOP) {
            return link();
        }
        LogReadError::Io(error)
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let opened = file.metadata().map_err(LogReadError::Io)?;
        if (opened.dev(), opened.ino()) != (named.dev(), named.ino()) {
            return Err(link());
        }
    }
    Ok(file)
}

/// Open the regular file at `path` to read, never through a symbolic link.
#[cfg(feature = "plugin")]
pub(crate) fn open_regular(path: &Path) -> io::Result<File> {
    let named = std::fs::symlink_metadata(path)?;
    let refused = |why| io::Error::new(io::ErrorKind::InvalidInput, why);
    if !named.is_file() && !named.is_symlink() {
        return Err(refused("it is not a regular file"));
    }
    open_inspected::<std::convert::Infallible>(path, &named).map_err(|error| match error {
        LogReadError::Io(error) => error,
        _ => refused("it is a symbolic link, which is not followed"),
    })
}

/// Visit every committed record line of the log at `path`, without the
/// trailing newline.
///
/// Bytes after the last newline are a torn tail and are ignored. The whole
/// file is read only if the name itself is that file; a symlink is reported as
/// [`LogReadError::Link`] rather than read. Schema gating happens before the
/// visitor sees a record, so a log from a newer build is named rather than
/// decoded field by field.
///
/// # Errors
///
/// Returns an I/O error, a link, an unsupported or newer schema, a corrupt
/// complete line, or the visitor's own error.
pub fn visit_committed<E>(
    path: &Path,
    mut visitor: impl FnMut(usize, &[u8]) -> Result<(), E>,
) -> Result<(), LogReadError<E>> {
    let named = std::fs::symlink_metadata(path).map_err(LogReadError::Io)?;
    let file = open_inspected(path, &named)?;
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    let mut index = 0usize;
    loop {
        line.clear();
        if reader
            .read_until(b'\n', &mut line)
            .map_err(LogReadError::Io)?
            == 0
        {
            break;
        }
        if !line.ends_with(b"\n") {
            break;
        }
        line.pop();
        index += 1;
        match log_schema(&line) {
            Ok(Some(schema)) => {
                if schema.version > super::event::EVENT_SCHEMA_VERSION {
                    return Err(LogReadError::NewerLog {
                        schema_version: schema.version,
                        written_by: schema.written_by,
                    });
                }
                if schema.version < MIN_EVENT_SCHEMA_VERSION {
                    return Err(LogReadError::UnsupportedSchema {
                        schema_version: schema.version,
                    });
                }
            }
            Ok(None) => {}
            Err(error) => {
                return Err(LogReadError::Corrupt {
                    line: index,
                    reason: error.to_string(),
                });
            }
        }
        visitor(index, &line).map_err(LogReadError::Visitor)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
