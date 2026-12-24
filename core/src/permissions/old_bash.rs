//! Where bash 3.2, which macOS still ships as `bash`, reads a line in its own way.
//!
//! A newer bash parses what is inside a `$(...)` to find its end. The old one only
//! pairs parentheses and quotes, and does not know a here-document, or a comment
//! between double quotes. So in `"$(a # )"; rm x; echo "` it runs `rm`, where the
//! parser sees a comment. It also expands braces before it looks at what is around
//! them. Nobody can say which bash will read the line, so where the two differ it
//! is unreadable.

/// Whether bash 3.2 reads the substitution whose text starts `rest` as `body`,
/// once. Elsewhere there is no such bash to disagree with.
pub(super) fn agrees(rest: &str, body: &str, quoted: bool) -> bool {
    if !cfg!(target_os = "macos") {
        return true;
    }
    if quoted && splits(body) {
        return false;
    }
    !(body.contains('#') || body.contains("<<")) || end(rest, quoted) == Some(body.len())
}

/// Whether bash 3.2 finds a brace expression in a substitution between double
/// quotes. To that, a double quote inside ends the one outside.
pub(super) fn splits(body: &str) -> bool {
    let mut bytes = body.bytes().enumerate();
    let mut quoted = true;
    let mut before = 0;
    while let Some((at, byte)) = bytes.next() {
        match byte {
            b'\\' => {
                bytes.next();
            }
            b'"' => quoted = !quoted,
            b'{' if !quoted && before != b'$' => {
                let rest = &body[at..];
                if rest.contains(',') || rest.contains("..") {
                    return true;
                }
            }
            _ => {}
        }
        before = byte;
    }
    false
}

/// The same for a substitution that is known to be somewhere in `text`, when
/// where cannot be said.
pub(super) fn agrees_without_source(text: &str) -> bool {
    !cfg!(target_os = "macos") || !(text.contains('#') || text.contains("<<"))
}

/// Whether bash 3.2 runs a process substitution as it is written. It expands
/// braces first, so `<(a {b,c})` is `<(a b) <(a c)` to it.
pub(super) fn agrees_on_process(written: &str) -> bool {
    !cfg!(target_os = "macos") || !written.contains('{')
}

/// Where the `)` that ends a substitution is, counted as bash 3.2 does.
fn end(rest: &str, quoted: bool) -> Option<usize> {
    let mut scan = Scan {
        bytes: rest.as_bytes(),
        at: 0,
    };
    scan.pair(b'(', b')', quoted, true)?;
    Some(scan.at - 1)
}

struct Scan<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Scan<'_> {
    /// Move past the `close` that pairs with an `open` already read. `quoted` is
    /// whether double quotes are around it.
    fn pair(&mut self, open: u8, close: u8, quoted: bool, command: bool) -> Option<()> {
        let mut depth = 1_usize;
        let mut dollar = false;
        let mut comment = false;
        let start = self.at;
        loop {
            let byte = *self.bytes.get(self.at)?;
            let first = self.at == start;
            let before = self.bytes.get(self.at.wrapping_sub(1)).copied();
            self.at += 1;
            if comment {
                comment = byte != b'\n';
                continue;
            }
            if command
                && !quoted
                && byte == b'#'
                && (first || matches!(before, Some(b'\n' | b' ' | b'\t')))
            {
                comment = true;
                continue;
            }
            let after_dollar = std::mem::replace(&mut dollar, byte == b'$');
            if byte == close {
                depth -= 1;
                if depth == 0 {
                    return Some(());
                }
            } else if byte == open {
                depth += 1;
            } else if byte == b'\\' && open != b'\'' {
                self.at += 1;
            } else if open == b'\'' || open == b'`' {
                // Nothing else means anything in there.
            } else if open == b'"' {
                match byte {
                    b'`' => self.pair(b'`', b'`', quoted, false)?,
                    b'(' if after_dollar => self.pair(b'(', b')', true, true)?,
                    b'{' if after_dollar => self.pair(b'{', b'}', true, false)?,
                    b'[' if after_dollar => self.pair(b'[', b']', true, false)?,
                    _ => {}
                }
            } else {
                match byte {
                    b'\'' if after_dollar => self.escaped_quote()?,
                    b'\'' => self.pair(b'\'', b'\'', quoted, false)?,
                    b'"' => self.pair(b'"', b'"', true, false)?,
                    b'`' => self.pair(b'`', b'`', quoted, false)?,
                    _ => {}
                }
            }
        }
    }

    /// Move past the end of a `$'`, in which a backslash escapes.
    fn escaped_quote(&mut self) -> Option<()> {
        loop {
            let byte = *self.bytes.get(self.at)?;
            self.at += if byte == b'\\' { 2 } else { 1 };
            if byte == b'\'' {
                return Some(());
            }
        }
    }
}
