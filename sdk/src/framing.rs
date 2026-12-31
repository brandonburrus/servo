//! The lines that JSON-RPC messages travel in, for every end of a connection that speaks them:
//! a session's host, its surfaces, `servo rpc`, and an editor.
//!
//! One message goes on each line. One that is too long for a line travels as [`Piece`]s. What a
//! message says is for whoever reads it, since not every side names its calls alike.

use std::collections::BTreeMap;
use std::fmt;
use std::io;

use serde::de::DeserializeOwned;
use tokio::io::{AsyncBufReadExt as _, AsyncRead, BufReader};

use crate::protocol::RpcError;
use crate::protocol::connection::{INVALID_PARAMS, LINE_LIMIT, PIECE_SIZE, Piece};

/// How much is read at once.
pub const READ_SIZE: usize = 64 * 1024;

/// How many messages can be arriving in pieces at once: more than any side has waiting.
pub const OPEN_MOST: usize = 1024;

/// Why nothing more can be read. Each one ends the connection.
#[derive(Debug)]
#[non_exhaustive]
pub enum FrameError {
    Io(io::Error),
    /// A line is over this many bytes.
    LineTooLong(usize),
    MessageTooLong,
    NotJson(String),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "the connection failed: {error}"),
            Self::LineTooLong(most) => write!(f, "a line is over the {most} byte limit"),
            Self::MessageTooLong => f.write_str("the messages sent in pieces are over the limit"),
            Self::NotJson(error) => write!(f, "a line is not JSON: {error}"),
        }
    }
}

impl std::error::Error for FrameError {}

/// Reads the lines of one connection, and joins the messages that come in pieces.
pub struct Frames<R> {
    inner: BufReader<R>,
    /// The line being read, which outlives a [`next_line`](Self::next_line) dropped part way.
    line: Vec<u8>,
    /// `line` was given out whole, so the next one starts anew.
    is_given: bool,
    /// What has come of each message sent in pieces, by the sender's number for it.
    pieces: BTreeMap<u64, String>,
    /// The bytes in `pieces`.
    held: usize,
    line_limit: usize,
    message_limit: usize,
}

impl<R> fmt::Debug for Frames<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Frames")
            .field("held", &self.held)
            .finish_non_exhaustive()
    }
}

impl<R: AsyncRead + Unpin> Frames<R> {
    /// Read from `inner`, keeping at most `message_limit` bytes of messages that are still
    /// arriving in pieces. A line has at most [`LINE_LIMIT`] bytes.
    pub fn new(inner: R, message_limit: usize) -> Self {
        Self {
            inner: BufReader::with_capacity(READ_SIZE, inner),
            line: Vec::new(),
            is_given: false,
            pieces: BTreeMap::new(),
            held: 0,
            line_limit: LINE_LIMIT,
            message_limit,
        }
    }

    /// Read lines of up to `limit` bytes, from a side that knows nothing of pieces.
    #[must_use]
    pub fn with_line_limit(mut self, limit: usize) -> Self {
        self.line_limit = limit;
        self
    }

    /// The next line that has anything on it, or `None` once the other side has ended between
    /// two messages.
    ///
    /// Dropping it before it is done loses nothing, so it can be one branch of a `select!`.
    ///
    /// # Errors
    ///
    /// When nothing more can be read.
    pub async fn next_line(&mut self) -> Result<Option<&str>, FrameError> {
        loop {
            if std::mem::take(&mut self.is_given) {
                self.line.clear();
            }
            if !self.read_line().await? {
                return Ok(None);
            }
            self.is_given = true;
            if !self.line.trim_ascii().is_empty() {
                break;
            }
        }
        std::str::from_utf8(self.line.trim_ascii())
            .map(Some)
            .map_err(|error| FrameError::NotJson(error.to_string()))
    }

    /// Add `piece` to its message, and give that back once it is whole.
    ///
    /// # Errors
    ///
    /// When more is on its way than may be held.
    pub fn join(&mut self, piece: Piece) -> Result<Option<String>, FrameError> {
        self.held += piece.data.len();
        if self.held > self.message_limit {
            return Err(FrameError::MessageTooLong);
        }
        let mut message = self.pieces.remove(&piece.id).unwrap_or_default();
        // Each takes room even while there is nothing in it.
        if self.pieces.len() >= OPEN_MOST {
            return Err(FrameError::MessageTooLong);
        }
        message.push_str(&piece.data);
        if !piece.last {
            self.pieces.insert(piece.id, message);
            return Ok(None);
        }
        self.held -= message.len();
        Ok(Some(message))
    }

    /// Read up to the end of a line into `self.line`. `false` is the end of input.
    async fn read_line(&mut self) -> Result<bool, FrameError> {
        loop {
            let read = self.inner.fill_buf().await.map_err(FrameError::Io)?;
            if read.is_empty() {
                if self.line.is_empty() && self.pieces.is_empty() {
                    return Ok(false);
                }
                return Err(FrameError::Io(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "it ended in the middle of a message",
                )));
            }
            let newline = read.iter().position(|byte| *byte == b'\n');
            let taken = newline.unwrap_or(read.len());
            if self.line.len() + taken > self.line_limit {
                return Err(FrameError::LineTooLong(self.line_limit));
            }
            self.line.extend_from_slice(&read[..taken]);
            self.inner.consume(newline.map_or(taken, |at| at + 1));
            if newline.is_some() {
                return Ok(true);
            }
        }
    }
}

/// The piece of the message `json`, which its sender numbers `id`, that comes after the first
/// `sent` bytes. The next one starts after its `data`.
#[must_use]
pub fn piece_of(id: u64, json: &str, sent: usize) -> Piece {
    let rest = &json[sent..];
    let data = &rest[..rest.floor_char_boundary(PIECE_SIZE)];
    Piece::new(id, data, data.len() == rest.len())
}

/// Read what a call is given, from the text of its parameters.
///
/// # Errors
///
/// With what is wrong with it, which can quote a value.
pub fn read_params<T: DeserializeOwned>(params: &str) -> Result<T, RpcError> {
    serde_json::from_str(params).map_err(|error| {
        let problem = format!("the parameters could not be read: {error}");
        RpcError::with_code(INVALID_PARAMS, problem)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_long_message_is_cut_and_joined() {
        let long = "é".repeat(PIECE_SIZE);
        let mut frames = Frames::new(&b""[..], 2 * PIECE_SIZE);
        let (mut sent, mut pieces) = (0, 0);
        let whole = loop {
            let piece = piece_of(7, &long, sent);
            sent += piece.data.len();
            pieces += 1;
            if let Some(whole) = frames.join(piece).expect("it fits") {
                break whole;
            }
        };
        assert_eq!((whole == long, pieces), (true, 2));
        assert!(frames.next_line().await.expect("it ended").is_none());
    }

    #[tokio::test]
    async fn an_end_within_a_message_is_an_error() {
        let mut frames = Frames::new(&b"\n"[..], 100);
        let joined = frames.join(Piece::new(1, "half", false)).expect("it fits");
        assert_eq!(joined, None);
        let error = frames.next_line().await.expect_err("half is missing");
        assert!(matches!(error, FrameError::Io(_)), "{error}");
    }

    #[tokio::test]
    async fn a_side_can_have_longer_lines() {
        let line = format!(" {}\nnext\n", "x".repeat(LINE_LIMIT));
        let refused = Frames::new(line.as_bytes(), 0).next_line().await.is_err();
        assert!(refused);
        let mut frames = Frames::new(line.as_bytes(), 0).with_line_limit(2 * LINE_LIMIT);
        let read = frames.next_line().await.expect("it fits").expect("a line");
        assert_eq!(read.len(), LINE_LIMIT);
        let next = frames.next_line().await.expect("it goes on");
        assert_eq!(next, Some("next"));
    }
}
