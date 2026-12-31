//! Reading a line that is one command written out, and nothing else.
//!
//! A session that has one command only runs lines like that. What is refused here could still
//! be harmless, so the answer is short enough to be certain of: no expansion, no operator, and
//! no second command gets through because bash reads it differently.

/// The words of `line`, when it is one command with every word written out. At most one
/// here-document with a quoted end may follow them, and nothing after that.
pub(crate) fn literal(line: &str) -> Option<Vec<String>> {
    let line = line.trim_matches([' ', '\t', '\n']);
    let mut words = Vec::new();
    let mut rest = line;
    loop {
        rest = rest.trim_start_matches([' ', '\t']);
        if rest.is_empty() {
            break;
        }
        if let Some(document) = rest.strip_prefix("<<") {
            if !is_document(document.trim_start_matches([' ', '\t'])) {
                return None;
            }
            break;
        }
        let (word, after) = word(rest)?;
        words.push(word);
        rest = after;
    }
    // An assignment is no command.
    let is_command = words.first().is_some_and(|name| !name.contains('='));
    is_command.then_some(words)
}

/// The word that `text` starts with, and what follows it.
fn word(text: &str) -> Option<(String, &str)> {
    let mut word = String::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let after = &rest[first.len_utf8()..];
        match first {
            ' ' | '\t' => break,
            '\'' => {
                let (inside, after) = after.split_once('\'')?;
                word.push_str(inside);
                rest = after;
            }
            '"' => {
                let (inside, after) = after.split_once('"')?;
                if inside.contains(['$', '`', '\\', '!']) {
                    return None;
                }
                word.push_str(inside);
                rest = after;
            }
            // The way to write a quote between two quoted parts.
            '\\' if after.starts_with('\'') => {
                word.push('\'');
                rest = &after[1..];
            }
            _ if first.is_ascii_alphanumeric() || "-_./:=@%+,".contains(first) => {
                word.push(first);
                rest = after;
            }
            _ => return None,
        }
    }
    (!word.contains('\0')).then_some((word, rest))
}

/// Whether `text`, which follows `<<`, is a here-document with a quoted end and nothing after it.
fn is_document(text: &str) -> bool {
    let Some(quote) = text.chars().next().filter(|first| "'\"".contains(*first)) else {
        return false;
    };
    let Some((tag, body)) = text[1..].split_once(quote) else {
        return false;
    };
    let is_plain = !tag.is_empty() && tag.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let Some(body) = body.trim_start_matches([' ', '\t']).strip_prefix('\n') else {
        return false;
    };
    let mut lines = body.split('\n');
    is_plain && lines.any(|line| line == tag) && lines.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::literal;

    #[test]
    fn a_line_that_is_written_out_is_read_as_its_words() {
        let words = |line: &str| literal(line).unwrap_or_else(|| panic!("{line} is refused"));
        assert_eq!(words("mcp-jira"), ["mcp-jira"]);
        assert_eq!(
            words("  mcp-jira edit --key API-42 --text 'It'\\''s $5; `now`' \"a b\"\n"),
            [
                "mcp-jira",
                "edit",
                "--key",
                "API-42",
                "--text",
                "It's $5; `now`",
                "a b"
            ]
        );
        let line = "mcp-jira edit --json - <<'END'\n{\"text\": \"$(date)\"}\nEND 2\nEND\n";
        assert_eq!(words(line), ["mcp-jira", "edit", "--json", "-"]);
        assert_eq!(words("mcp-jira a <<\"X\"\nX"), ["mcp-jira", "a"]);
        assert_eq!(words("mcp-jira ''"), ["mcp-jira", ""]);
    }

    #[test]
    fn anything_else_is_refused() {
        for line in [
            "",
            "A=1 mcp-jira",
            "A=1",
            "mcp-jira; ls",
            "mcp-jira && ls",
            "mcp-jira | cat",
            "mcp-jira &",
            "mcp-jira > file",
            "mcp-jira < file",
            "mcp-jira\nls",
            "(mcp-jira)",
            "! mcp-jira",
            "mcp-jira $HOME",
            "mcp-jira \"$HOME\"",
            "mcp-jira \"`ls`\"",
            "mcp-jira $(ls)",
            "mcp-jira *",
            "mcp-jira ~/x",
            "mcp-jira {a,b}",
            "mcp-jira # why",
            "mcp-jira a\\ b",
            "mcp-jira 'open",
            "mcp-jira $'a'",
            "mcp-jira <<END\n$(ls)\nEND",
            "mcp-jira <<'END' --more\nEND",
            "mcp-jira <<'END",
            "mcp-jira <<'END'\ntext",
            "mcp-jira <<'END'\ntext\nEND\nls",
            "mcp-jira <<'END' | sh\nls\nEND",
            "mcp-jira <<-'END'\nls\nEND",
            "mcp-jira <<<'text'",
            "mcp-jira <<'A' <<'B'\nA\nB",
        ] {
            assert_eq!(literal(line), None, "{line}");
        }
    }
}
