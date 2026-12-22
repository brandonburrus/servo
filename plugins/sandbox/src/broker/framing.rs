//! Where a request's headers and body end, as untrusted bytes claim it.

use std::io::{Read, Write};

pub(crate) enum FramingError {
    BadRequest,
    Unsupported,
}

pub(crate) enum Framing {
    Empty,
    ContentLength(u64),
    Chunked,
}

impl Framing {
    /// Copy the body this framing describes, as it arrives, into `out`.
    pub(crate) fn copy_body<R: Read, W: Write>(
        &self,
        reader: &mut BodyReader<'_, R>,
        out: &mut W,
    ) -> std::io::Result<()> {
        match self {
            Self::Empty => Ok(()),
            Self::ContentLength(length) => reader.copy_exact(*length, out),
            Self::Chunked => copy_chunked(reader, out),
        }
    }
}

pub(crate) fn request_framing(headers: &[&str]) -> std::result::Result<Framing, FramingError> {
    let mut content_length = None;
    let mut transfer_encoding = Vec::new();
    for line in headers {
        if line.is_empty() {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(FramingError::BadRequest);
        };
        let name = name.trim();
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(FramingError::BadRequest);
            }
            let Ok(length) = value.parse::<u64>() else {
                return Err(FramingError::BadRequest);
            };
            if content_length.is_some_and(|previous| previous != length) {
                return Err(FramingError::BadRequest);
            }
            content_length = Some(length);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            transfer_encoding.push(value);
        }
    }
    if !transfer_encoding.is_empty() {
        if content_length.is_some() {
            return Err(FramingError::BadRequest);
        }
        return match transfer_encoding.as_slice() {
            [value] if value.eq_ignore_ascii_case("chunked") => Ok(Framing::Chunked),
            _ => Err(FramingError::Unsupported),
        };
    }
    Ok(match content_length {
        Some(length) => Framing::ContentLength(length),
        None => Framing::Empty,
    })
}

pub(crate) struct BodyReader<'a, R> {
    stream: &'a mut R,
    pending: Vec<u8>,
    offset: usize,
}

impl<'a, R: Read> BodyReader<'a, R> {
    pub(crate) fn new(stream: &'a mut R, pending: Vec<u8>) -> Self {
        Self {
            stream,
            pending,
            offset: 0,
        }
    }

    fn fill(&mut self) -> std::io::Result<bool> {
        if self.offset < self.pending.len() {
            return Ok(true);
        }
        self.pending.clear();
        self.offset = 0;
        let mut buffer = [0_u8; 4096];
        let read = self.stream.read(&mut buffer)?;
        if read == 0 {
            return Ok(false);
        }
        self.pending.extend_from_slice(&buffer[..read]);
        Ok(true)
    }

    fn copy_exact<W: Write>(&mut self, mut remaining: u64, out: &mut W) -> std::io::Result<()> {
        while remaining > 0 {
            if !self.fill()? {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "truncated request body",
                ));
            }
            let available = (self.pending.len() - self.offset) as u64;
            let take = available.min(remaining) as usize;
            let start = self.offset;
            out.write_all(&self.pending[start..start + take])?;
            self.offset += take;
            remaining -= take as u64;
        }
        Ok(())
    }

    fn read_line(&mut self) -> std::io::Result<Vec<u8>> {
        let mut line = Vec::new();
        loop {
            if !self.fill()? {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "truncated chunked request body",
                ));
            }
            let byte = self.pending[self.offset];
            self.offset += 1;
            line.push(byte);
            if line.len() > 8192 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "chunked framing line too long",
                ));
            }
            if byte == b'\n' {
                if line.len() < 2 || line[line.len() - 2] != b'\r' {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "chunked framing line must end in CRLF",
                    ));
                }
                line.truncate(line.len() - 2);
                return Ok(line);
            }
        }
    }
}

fn copy_chunked<R: Read, W: Write>(
    reader: &mut BodyReader<'_, R>,
    out: &mut W,
) -> std::io::Result<()> {
    let invalid =
        |message: &'static str| std::io::Error::new(std::io::ErrorKind::InvalidData, message);
    loop {
        let line = reader.read_line()?;
        let size_token = line.split(|byte| *byte == b';').next().unwrap_or_default();
        let size_text =
            std::str::from_utf8(size_token).map_err(|_| invalid("invalid chunk size"))?;
        let size_text = size_text.trim();
        if size_text.is_empty() || !size_text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(invalid("invalid chunk size"));
        }
        let size = u64::from_str_radix(size_text, 16).map_err(|_| invalid("invalid chunk size"))?;
        out.write_all(&line)?;
        out.write_all(b"\r\n")?;
        if size == 0 {
            loop {
                let trailer = reader.read_line()?;
                out.write_all(&trailer)?;
                out.write_all(b"\r\n")?;
                if trailer.is_empty() {
                    return Ok(());
                }
            }
        }
        reader.copy_exact(size, out)?;
        if !reader.read_line()?.is_empty() {
            return Err(invalid("chunk data must end in CRLF"));
        }
        out.write_all(b"\r\n")?;
    }
}

pub(crate) fn valid_header_line(line: &str) -> bool {
    if line.is_empty() || line.contains(['\r', '\n', '\0']) {
        return false;
    }
    let Some((name, value)) = line.split_once(':') else {
        return false;
    };
    let valid_name = !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte > b' ' && byte < 0x7f && byte != b':');
    let valid_value = !value
        .bytes()
        .any(|byte| (byte < 0x20 && byte != b'\t') || byte == 0x7f);
    valid_name && valid_value
}
