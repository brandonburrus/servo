//! Reading a line that is one command written out, and nothing else.
//!
//! A session that has only some commands runs only lines like that. What is refused here could
//! still be harmless, so the answer is short enough to be certain of: no expansion, no operator,
//! and no second command gets through because bash reads it differently.

/// One command with every word written out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Literal {
    /// Its words, never none.
    pub(crate) words: Vec<String>,
    /// What the line gives it to read.
    pub(crate) stdin: Option<String>,
}

impl Literal {
    pub(crate) fn name(&self) -> &str {
        self.words.first().map(String::as_str).unwrap_or_default()
    }
}

/// `line`, when it is one command with every word written out. At most one here-document with a
/// quoted end may follow the words, and nothing after that.
pub(crate) fn literal(line: &str) -> Option<Literal> {
    let line = line.trim_matches([' ', '\t', '\n']);
    let mut words = Vec::new();
    let mut stdin = None;
    let mut rest = line;
    loop {
        rest = rest.trim_start_matches([' ', '\t']);
        if let Some(next) = rest.strip_prefix("\\\n") {
            rest = next;
            continue;
        }
        if rest.is_empty() {
            break;
        }
        if let Some(document) = rest.strip_prefix("<<") {
            stdin = Some(body_of(document.trim_start_matches([' ', '\t']))?);
            break;
        }
        let (word, after) = word(rest)?;
        words.push(word);
        rest = after;
    }
    // An assignment is no command.
    let is_command = words.first().is_some_and(|name| !name.contains('='));
    is_command.then_some(Literal { words, stdin })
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
            '"' => rest = double_quoted(after, &mut word)?,
            // The way to write a quote between two quoted parts.
            '\\' if after.starts_with('\'') => {
                word.push('\'');
                rest = &after[1..];
            }
            // A line that goes on is one line.
            '\\' if after.starts_with('\n') => rest = &after[1..],
            _ if first.is_ascii_alphanumeric() || "-_./:=@%+,".contains(first) => {
                word.push(first);
                rest = after;
            }
            _ => return None,
        }
    }
    (!word.contains('\0')).then_some((word, rest))
}

/// Read a part between double quotes into `word`, from behind the first quote, and answer what
/// follows the last one. A `!` is only that: bash looks into its history for a person alone.
fn double_quoted<'a>(text: &'a str, word: &mut String) -> Option<&'a str> {
    let mut chars = text.char_indices();
    while let Some((at, next)) = chars.next() {
        match next {
            '"' => return Some(&text[at + 1..]),
            '$' | '`' => return None,
            '\\' => match chars.next()?.1 {
                escaped @ ('$' | '`' | '"' | '\\') => word.push(escaped),
                '\n' => {}
                other => word.extend(['\\', other]),
            },
            _ => word.push(next),
        }
    }
    None
}

/// What the here-document says whose `<<` stands before `text`, when its end is quoted and
/// nothing follows it.
fn body_of(text: &str) -> Option<String> {
    let quote = text.chars().next().filter(|first| "'\"".contains(*first))?;
    let (tag, body) = text[1..].split_once(quote)?;
    let is_plain = !tag.is_empty() && tag.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let body = body.trim_start_matches([' ', '\t']).strip_prefix('\n')?;
    let mut lines = body.split('\n');
    let mut said = String::new();
    loop {
        let line = lines.next()?;
        if line == tag {
            break;
        }
        said.push_str(line);
        said.push('\n');
    }
    (is_plain && !said.contains('\0') && lines.next().is_none()).then_some(said)
}

#[cfg(test)]
mod tests {
    use super::literal;

    #[test]
    fn a_line_that_is_written_out_is_read_as_its_words() {
        let words = |line: &str| {
            let read = literal(line).unwrap_or_else(|| panic!("{line} is refused"));
            read.words
        };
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
        assert_eq!(
            words("mcp-jira --text \"Thanks! \\\"5 \\$\\\" a\\nb\" \\\n  --key \\\n A\\\n1"),
            ["mcp-jira", "--text", "Thanks! \"5 $\" a\\nb", "--key", "A1"]
        );
    }

    #[test]
    fn a_here_document_is_what_the_command_reads() {
        let stdin = |line: &str| literal(line).expect("a literal line").stdin;
        assert_eq!(stdin("mcp-jira a"), None);
        assert_eq!(stdin("mcp-jira <<'A'\nA").as_deref(), Some(""));
        assert_eq!(
            stdin("mcp-jira <<'A'\n$x `y` \\\n\n A\nA").as_deref(),
            Some("$x `y` \\\n\n A\n")
        );
    }

    /// Bash itself says what the words of a line are, so the two cannot drift apart.
    #[cfg(unix)]
    #[test]
    fn bash_reads_the_same_words() {
        for line in [
            r#"show a 'b c' "d e" f"g"'h'"#,
            r#"show 'It'\''s' "a \" b" "\$x" "\`y\`" "\\" "\n" "wow!" "!!""#,
            "show a \\\n b\\\nc \"d\\\ne\"",
            "show --a=b '' @x %1 +1 a,b :/ ./c",
            "show 'two\nlines' \"and\nhere\"",
        ] {
            let script = format!("show() {{ printf '%s\\0' show \"$@\"; }}\n{line}");
            let printed = std::process::Command::new("bash")
                .args(["-c", &script])
                .output()
                .expect("bash runs");
            let printed = String::from_utf8(printed.stdout).expect("text");
            let told: Vec<&str> = printed.split_terminator('\0').collect();
            assert_eq!(literal(line).expect("a literal line").words, told, "{line}");
        }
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
            "mcp-jira \"open",
            "mcp-jira \"open\\\"",
            "mcp-jira \"a\\\\$HOME\"",
            "mcp-jira a\\",
            "mcp-jira \\\n; ls",
            "mcp-jira a\\\n$(ls)",
            "f() { ls; }",
            "mcp-jira >(ls)",
            "mcp-jira <(ls)",
            "mcp-jira || ls",
            "mcp-jira\r\nls",
            "mcp-jira 2>&1",
            "[[ -f x ]]",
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
