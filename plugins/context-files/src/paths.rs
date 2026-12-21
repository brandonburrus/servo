//! Which workspace paths a bash command names.
//!
//! This is a guess made from the command line, not from what the command did: the
//! plugin sits in a hook, and a hook sees a string. The guess only decides which
//! context files to attach, so a wrong answer costs a missing or extra attachment
//! and never a wrong command. It reads the command the way a shell would, as far
//! as that changes which paths are meant: quoting, `cd` and subshells, `-C dir`
//! flags, redirections, heredocs, globs, and `$PWD`. It does not run anything, so
//! variables, command substitution, and aliases are out of reach.

use std::fs;
use std::path::{Component, Path, PathBuf};

use globset::GlobBuilder;
use servo_agent_sdk::resolve_dir;

/// More paths than this in one command is a generated list, not something a
/// person pointed at.
const MAX_PATHS: usize = 64;
/// Matches one glob word may add, and entries a glob walk reads before it stops.
const MAX_GLOB_MATCHES: usize = 32;
const GLOB_WALK_LIMIT: usize = 2_000;
const SKIPPED_DIRS: [&str; 3] = [".git", "target", "node_modules"];
/// Flags whose value is the directory the rest of the command runs against.
const DIRECTORY_FLAGS: [&str; 7] = [
    "-C",
    "--directory",
    "--work-tree",
    "--cwd",
    "--workdir",
    "--chdir",
    "--prefix",
];

/// The workspace paths `command` names, absolute and lexically normalized.
///
/// Relative words resolve against the call's `dir` (relative to `root`) and then
/// against wherever a `cd` earlier in the command has moved to. A path counts
/// when it exists, or when it could be created: its parent exists and it looks
/// like a file or a nested path. Anything that resolves outside `root` is dropped:
/// a context file from outside the workspace is not this repository's.
pub(crate) fn touched(
    command: &str,
    dir: Option<&str>,
    root: &Path,
    home: Option<&Path>,
) -> Vec<PathBuf> {
    touched_with_home(command, dir, root, home.map(Path::to_path_buf))
}

fn touched_with_home(
    command: &str,
    dir: Option<&str>,
    root: &Path,
    home: Option<PathBuf>,
) -> Vec<PathBuf> {
    let roots = Roots::new(root);
    let Some(start) = roots.inside(&normalize(&resolve_dir(root, dir, home.as_deref()))) else {
        return Vec::new();
    };
    let mut scan = Scan {
        roots,
        home,
        found: Vec::new(),
        walked: 0,
    };
    // Where the command starts is touched even when it names nothing: `dir: sub`
    // with `ls` is as much about `sub` as `cd sub && ls`.
    if start.is_dir() {
        scan.add(start.clone());
    }
    let mut cwd = Some(start);
    let mut directories: Vec<Option<PathBuf>> = Vec::new();
    let mut saved: Vec<(Option<PathBuf>, Vec<Option<PathBuf>>)> = Vec::new();
    let mut words: Vec<Word> = Vec::new();
    let mut targets: Vec<Word> = Vec::new();
    let mut redirect = false;
    let mut skip = false;
    for token in lex(command) {
        match token {
            Token::Word(word) if skip => {
                skip = false;
                drop(word);
            }
            Token::Word(word) if redirect => {
                redirect = false;
                targets.push(word);
            }
            Token::Word(word) => words.push(word),
            Token::Redirect => redirect = true,
            Token::Skip => skip = true,
            Token::Separator | Token::Open | Token::Close => {
                scan.segment(&mut words, &mut targets, &mut cwd, &mut directories);
                redirect = false;
                skip = false;
                match token {
                    Token::Open => saved.push((cwd.clone(), directories.clone())),
                    Token::Close => {
                        if let Some((outer, stack)) = saved.pop() {
                            cwd = outer;
                            directories = stack;
                        }
                    }
                    _ => {}
                }
            }
        }
        if scan.found.len() >= MAX_PATHS {
            break;
        }
    }
    scan.segment(&mut words, &mut targets, &mut cwd, &mut directories);
    scan.found.truncate(MAX_PATHS);
    scan.found
}

/// The workspace root as the caller spelled it and as the filesystem does, so an
/// absolute path that went through a symlink (`/var` and `/private/var` on macOS)
/// still lands inside it.
struct Roots {
    root: PathBuf,
    canonical: Option<PathBuf>,
}

impl Roots {
    fn new(root: &Path) -> Self {
        let canonical = fs::canonicalize(root).ok().filter(|real| real != root);
        Self {
            root: root.to_path_buf(),
            canonical,
        }
    }

    /// `path` spelled under the caller's root, or `None` when it is outside.
    fn inside(&self, path: &Path) -> Option<PathBuf> {
        if path.starts_with(&self.root) {
            return Some(path.to_path_buf());
        }
        let real = self.canonical.as_ref()?;
        let rest = path.strip_prefix(real).ok()?;
        Some(self.root.join(rest))
    }
}

struct Scan {
    roots: Roots,
    home: Option<PathBuf>,
    found: Vec<PathBuf>,
    /// Directory entries read by every glob in this command, together.
    walked: usize,
}

impl Scan {
    fn add(&mut self, path: PathBuf) {
        // The workspace root itself says nothing about where in it the model is working.
        if path != self.roots.root && self.found.len() < MAX_PATHS && !self.found.contains(&path) {
            self.found.push(path);
        }
    }

    /// One simple command: the words and the redirection targets between two
    /// separators. A `cd` moves `cwd` for everything after it.
    fn segment(
        &mut self,
        words: &mut Vec<Word>,
        targets: &mut Vec<Word>,
        cwd: &mut Option<PathBuf>,
        directories: &mut Vec<Option<PathBuf>>,
    ) {
        let words = std::mem::take(words);
        let targets = std::mem::take(targets);
        let mut first = 0;
        while first < words.len() {
            let word = &words[first];
            if !word.quoted
                && (is_assignment(&word.text)
                    || matches!(
                        word.text.as_str(),
                        "then"
                            | "do"
                            | "{"
                            | "}"
                            | "else"
                            | "elif"
                            | "if"
                            | "while"
                            | "until"
                            | "for"
                            | "fi"
                            | "done"
                            | "!"
                    ))
            {
                first += 1;
            } else {
                break;
            }
        }
        if first == words.len() {
            return;
        }
        let mut base = cwd.clone();

        let name = words
            .get(first)
            .filter(|w| !w.quoted)
            .map(|w| w.text.as_str());
        if matches!(name, Some("cd" | "pushd" | "popd")) {
            if name == Some("popd") {
                if let Some(previous) = directories.pop() {
                    if let Some(dir) = &previous
                        && dir.is_dir()
                    {
                        self.add(dir.clone());
                    }
                    *cwd = previous;
                } else {
                    *cwd = None;
                }
                return;
            }
            let argument = words[first + 1..].iter().find(|w| !w.text.starts_with('-'));
            let target = match argument {
                Some(word) if word.text == "-" => None,
                Some(word) => self.resolve(&word.text, base.as_deref()),
                None if name == Some("cd") => self.home.clone().and_then(|home| {
                    let home = normalize(&home);
                    self.roots.inside(&home)
                }),
                None => None,
            }
            .filter(|dir| dir.is_dir());
            if let Some(dir) = target {
                if name == Some("pushd") {
                    directories.push(base);
                }
                self.add(dir.clone());
                *cwd = Some(dir);
            } else {
                *cwd = None;
            }
            return;
        }

        let mut index = first;
        while index < words.len() {
            let word = &words[index];
            index += 1;
            if index - 1 == first && !word.text.contains('/') {
                continue;
            }
            let (flag, inline) = match word.text.split_once('=') {
                Some((flag, value)) if !word.quoted => (flag, Some(value)),
                _ => (word.text.as_str(), None),
            };
            if DIRECTORY_FLAGS.contains(&flag) {
                let value = match inline {
                    Some(value) => Some(value),
                    None => {
                        let next = words.get(index).map(|next| next.text.as_str());
                        if next.is_some() {
                            index += 1;
                        }
                        next
                    }
                };
                if let Some(dir) = value.and_then(|value| self.resolve(value, base.as_deref()))
                    && dir.is_dir()
                {
                    self.add(dir.clone());
                    base = Some(dir);
                }
                continue;
            }
            self.consider(word, base.as_deref());
        }
        for target in &targets {
            self.consider(target, base.as_deref());
        }
    }

    /// `word` with `$PWD` and a leading `~` filled in, or `None` when it names
    /// a variable or substitution that cannot be known from here.
    fn expand(&self, word: &str, base: Option<&Path>) -> Option<String> {
        let mut word = if word.contains("$PWD") || word.contains("${PWD}") {
            let here = base?.to_string_lossy();
            word.replace("${PWD}", &here).replace("$PWD", &here)
        } else {
            word.to_owned()
        };
        if word == "~" || word.starts_with("~/") {
            let home = self.home.as_ref()?;
            word = format!("{}{}", home.to_string_lossy(), &word[1..]);
        }
        let known = !word.is_empty() && !word.contains(['$', '`']) && !word.starts_with('~');
        known.then_some(word)
    }

    /// `word` as an absolute path inside the workspace, without checking it exists.
    fn resolve(&self, word: &str, base: Option<&Path>) -> Option<PathBuf> {
        let word = self.expand(word, base)?;
        let path = Path::new(&word);
        let joined = if path.is_absolute() {
            path.to_path_buf()
        } else {
            base?.join(path)
        };
        self.roots.inside(&normalize(&joined))
    }

    /// Decide whether one word is a path, and note what it names.
    fn consider(&mut self, word: &Word, base: Option<&Path>) {
        let Some(text) = value_of(&word.text) else {
            return;
        };
        if text.is_empty() || text.contains("://") || looks_like_scp(text) {
            return;
        }
        // Quoting one part of a word does not stop the shell expanding the rest.
        if let Some(pattern) = word.pattern.as_deref().and_then(value_of)
            && let Some(pattern) = self.expand(pattern, base)
            && has_meta(&pattern)
        {
            self.glob(&pattern, base);
            return;
        }
        let Some(text) = self.expand(text, base) else {
            return;
        };
        let text = text.as_str();
        if text.chars().any(char::is_whitespace) && !self.exists(text, base) {
            // A commit message or a search phrase, not a file name.
            return;
        }
        let Some(path) = self.resolve(text, base) else {
            return;
        };
        // A quoted pattern (`find -name '*.rs'`) is for the command, not a file name;
        // only a file that really has such a name (`app/[id]/page.tsx`) is one.
        let pattern = word.quoted && text.contains(META);
        let creatable =
            !pattern && looks_creatable(text) && path.parent().is_some_and(Path::is_dir);
        if path.exists() || creatable {
            self.add(path);
        }
    }

    fn exists(&self, word: &str, base: Option<&Path>) -> bool {
        self.resolve(word, base).is_some_and(|path| path.exists())
    }

    /// Expand a glob word against the filesystem, as the shell would have.
    ///
    /// The directory the pattern starts from counts as touched even when nothing
    /// matches, because naming it is what a person did.
    fn glob(&mut self, word: &str, base: Option<&Path>) {
        let mut literal: Vec<String> = Vec::new();
        let mut rest: Vec<&str> = Vec::new();
        for part in word.split('/') {
            if rest.is_empty() && !has_meta(part) {
                literal.push(unescape(part));
            } else {
                rest.push(part);
            }
        }
        let mut prefix = literal.join("/");
        if prefix.is_empty() {
            prefix = if word.starts_with('/') { "/" } else { "." }.to_owned();
        }
        let Some(dir) = self.resolve(&prefix, base) else {
            return;
        };
        if !dir.is_dir() {
            return;
        }
        self.add(dir.clone());
        let pattern = rest.join("/");
        let Ok(glob) = GlobBuilder::new(&pattern).literal_separator(true).build() else {
            return;
        };
        let matcher = glob.compile_matcher();
        let recursive = pattern.contains('/');
        let mut stack = vec![dir.clone()];
        let mut matched = 0;
        while let Some(here) = stack.pop() {
            if self.walked >= GLOB_WALK_LIMIT {
                return;
            }
            let Ok(entries) = fs::read_dir(&here) else {
                continue;
            };
            for entry in entries.flatten() {
                self.walked += 1;
                if self.walked > GLOB_WALK_LIMIT || matched >= MAX_GLOB_MATCHES {
                    return;
                }
                let path = entry.path();
                let Ok(relative) = path.strip_prefix(&dir) else {
                    continue;
                };
                if matcher.is_match(relative) {
                    matched += 1;
                    self.add(path.clone());
                }
                let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
                let skipped = SKIPPED_DIRS.contains(&entry.file_name().to_string_lossy().as_ref());
                if recursive && is_dir && !skipped {
                    stack.push(path);
                }
            }
        }
    }
}

/// Characters the shell expands in a word.
const META: [char; 4] = ['*', '?', '[', '{'];

/// Whether a pattern part has an unescaped glob character; `\*` is a plain star.
fn has_meta(part: &str) -> bool {
    let mut chars = part.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                chars.next();
            }
            ch if META.contains(&ch) => return true,
            _ => {}
        }
    }
    false
}

/// A pattern part with its escapes removed, as the literal name it spells.
fn unescape(part: &str) -> String {
    let mut out = String::new();
    let mut chars = part.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => out.extend(chars.next()),
            other => out.push(other),
        }
    }
    out
}

/// What a word names once a `--flag=` or `VAR=` prefix is set aside, or `None`
/// for a bare flag, which names nothing.
fn value_of(word: &str) -> Option<&str> {
    if word.starts_with('-') {
        return word.split_once('=').map(|(_, value)| value);
    }
    match word.split_once('=') {
        Some((name, value)) if is_identifier(name) => Some(value),
        _ => Some(word),
    }
}

/// `VAR=value` before a command, which sets a variable for that command.
fn is_assignment(word: &str) -> bool {
    word.split_once('=')
        .is_some_and(|(name, _)| is_identifier(name))
}

fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

/// `git@host:org/repo.git`: a remote, not a path.
fn looks_like_scp(word: &str) -> bool {
    word.split_once('@').is_some_and(|(_, rest)| {
        rest.split('/')
            .next()
            .is_some_and(|host| host.contains(':'))
    })
}

/// A word that does not exist yet is still a path when it reads like one: it has
/// a `/`, or an extension of the shape `rs`, `md`, `tsx` (and not `1.5`).
fn looks_creatable(word: &str) -> bool {
    if word.contains('/') {
        return true;
    }
    Path::new(word)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            (1..=8).contains(&ext.len())
                && ext.chars().all(|ch| ch.is_ascii_alphanumeric())
                && !ext.chars().all(|ch| ch.is_ascii_digit())
        })
}

/// Resolve `.` and `..` without touching the filesystem, so a path that does not
/// exist yet (`touch src/new.rs`) still resolves.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

struct Word {
    text: String,
    /// Whether any part was quoted.
    quoted: bool,
    /// The word as a glob, with quoted wildcard characters escaped, when any
    /// wildcard was left unquoted.
    pattern: Option<String>,
}

enum Token {
    Word(Word),
    /// `&&`, `||`, `;`, `|`, `&`, a newline, or a backtick: where one command ends.
    Separator,
    Open,
    Close,
    /// `>`, `>>`, `<`, `&>`: the next word is a file.
    Redirect,
    /// `<<<`: the next word is data, not a path.
    Skip,
}

/// Read a command line into words and operators.
///
/// Not a shell: it knows quotes, escapes, the operators above, and heredocs (whose
/// bodies are text, not arguments), and nothing about expansion.
fn lex(source: &str) -> Vec<Token> {
    let mut lexer = Lexer {
        chars: source.chars().collect(),
        at: 0,
        tokens: Vec::new(),
        word: String::new(),
        pattern: String::new(),
        meta: false,
        started: false,
        quoted: false,
        heredoc_next: None,
        heredocs: Vec::new(),
    };
    lexer.run();
    lexer.tokens
}

struct Lexer {
    chars: Vec<char>,
    at: usize,
    tokens: Vec<Token>,
    word: String,
    /// The same word as a glob pattern: quoted wildcards escaped.
    pattern: String,
    /// Whether an unquoted wildcard went into `pattern`.
    meta: bool,
    started: bool,
    quoted: bool,
    /// After `<<`: whether the delimiter word that follows strips leading tabs.
    heredoc_next: Option<bool>,
    /// Delimiters whose bodies start after the next newline.
    heredocs: Vec<(String, bool)>,
}

impl Lexer {
    fn peek(&self, offset: usize) -> Option<char> {
        self.chars.get(self.at + offset).copied()
    }

    fn flush(&mut self) {
        if !self.started {
            return;
        }
        let text = std::mem::take(&mut self.word);
        let quoted = std::mem::take(&mut self.quoted);
        let pattern = std::mem::take(&mut self.pattern);
        let meta = std::mem::take(&mut self.meta);
        self.started = false;
        match self.heredoc_next.take() {
            Some(strip) => self.heredocs.push((text, strip)),
            None => self.tokens.push(Token::Word(Word {
                text,
                quoted,
                pattern: meta.then_some(pattern),
            })),
        }
    }

    /// A character the shell would read as itself or as a wildcard.
    fn push(&mut self, ch: char) {
        self.started = true;
        self.word.push(ch);
        self.pattern.push(ch);
        self.meta |= META.contains(&ch);
    }

    /// A character that was quoted or escaped, so it is never a wildcard.
    fn push_quoted(&mut self, ch: char) {
        self.started = true;
        self.word.push(ch);
        if META.contains(&ch) || ch == '\\' {
            self.pattern.push('\\');
        }
        self.pattern.push(ch);
    }

    fn run(&mut self) {
        while let Some(ch) = self.peek(0) {
            self.at += 1;
            match ch {
                '\'' => self.single_quoted(),
                '"' => self.double_quoted(),
                '\\' => match self.peek(0) {
                    Some('\n') => self.at += 1,
                    Some(next) => {
                        self.at += 1;
                        self.push_quoted(next);
                    }
                    None => {}
                },
                ' ' | '\t' => self.flush(),
                '\n' => {
                    self.flush();
                    self.tokens.push(Token::Separator);
                    self.skip_heredoc_bodies();
                }
                ';' | '`' | '|' => {
                    self.flush();
                    self.tokens.push(Token::Separator);
                }
                '&' => {
                    self.flush();
                    if self.peek(0) == Some('>') {
                        self.at += 1;
                        if self.peek(0) == Some('>') {
                            self.at += 1;
                        }
                        self.tokens.push(Token::Redirect);
                    } else {
                        self.tokens.push(Token::Separator);
                    }
                }
                '#' if !self.started => self.skip_comment(),
                '(' => {
                    self.flush();
                    self.tokens.push(Token::Open);
                }
                ')' => {
                    self.flush();
                    self.tokens.push(Token::Close);
                }
                '>' | '<' => self.redirection(ch),
                other => self.push(other),
            }
        }
        self.flush();
    }

    /// A `#` at the start of a word comments out the rest of the line.
    fn skip_comment(&mut self) {
        while let Some(ch) = self.peek(0) {
            if ch == '\n' {
                return;
            }
            self.at += 1;
        }
    }

    fn single_quoted(&mut self) {
        self.started = true;
        self.quoted = true;
        while let Some(ch) = self.peek(0) {
            self.at += 1;
            if ch == '\'' {
                return;
            }
            self.push_quoted(ch);
        }
    }

    fn double_quoted(&mut self) {
        self.started = true;
        self.quoted = true;
        while let Some(ch) = self.peek(0) {
            self.at += 1;
            match ch {
                '"' => return,
                '\\' if matches!(self.peek(0), Some('"' | '\\' | '$' | '`')) => {
                    if let Some(next) = self.peek(0) {
                        self.at += 1;
                        self.push_quoted(next);
                    }
                }
                other => self.push_quoted(other),
            }
        }
    }

    /// `>`, `>>`, `2>`, `>&2`, `<`, `<<EOF`, `<<-EOF`, `<<<`, `<(...)`.
    fn redirection(&mut self, ch: char) {
        // A number straight before the operator is a file descriptor, not a word.
        if self.started && !self.quoted && self.word.chars().all(|c| c.is_ascii_digit()) {
            self.word.clear();
            self.pattern.clear();
            self.meta = false;
            self.started = false;
        } else {
            self.flush();
        }
        if ch == '<' && self.peek(0) == Some('<') {
            self.at += 1;
            if self.peek(0) == Some('<') {
                self.at += 1;
                self.tokens.push(Token::Skip);
            } else {
                let strip = self.peek(0) == Some('-');
                if strip {
                    self.at += 1;
                }
                self.heredoc_next = Some(strip);
            }
            return;
        }
        if ch == '>' && matches!(self.peek(0), Some('>' | '|')) {
            self.at += 1;
        }
        match self.peek(0) {
            // `>&2`, `2>&1`, `<&3`: a descriptor, nothing to read.
            Some('&') => {
                self.at += 1;
                while matches!(self.peek(0), Some(c) if c.is_ascii_digit() || c == '-') {
                    self.at += 1;
                }
            }
            // `<(cmd)` and `>(cmd)`: a command, not a file.
            Some('(') => {}
            _ => self.tokens.push(Token::Redirect),
        }
    }

    /// Consume the heredoc bodies that begin on the line after this newline.
    fn skip_heredoc_bodies(&mut self) {
        for (delimiter, strip) in std::mem::take(&mut self.heredocs) {
            while self.at < self.chars.len() {
                let end = self.chars[self.at..]
                    .iter()
                    .position(|&c| c == '\n')
                    .map_or(self.chars.len(), |offset| self.at + offset);
                let line: String = self.chars[self.at..end].iter().collect();
                self.at = (end + 1).min(self.chars.len());
                let line = if strip {
                    line.trim_start_matches('\t')
                } else {
                    &line
                };
                if line == delimiter {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A scratch workspace with a few real files, and the paths a command touched
    /// there as workspace-relative strings.
    struct Workspace {
        _dir: tempfile::TempDir,
        root: PathBuf,
    }

    impl Workspace {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = fs::canonicalize(dir.path()).unwrap();
            for file in [
                "README.md",
                "src/lib.rs",
                "src/main.rs",
                "src/deep/mod.rs",
                "crates/x/lib.rs",
                "crates/y/lib.rs",
                "my dir/a b.txt",
            ] {
                let path = root.join(file);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, "x").unwrap();
            }
            Self { _dir: dir, root }
        }

        fn touched(&self, command: &str) -> Vec<String> {
            self.touched_in(command, None)
        }

        fn touched_in(&self, command: &str, dir: Option<&str>) -> Vec<String> {
            touched(command, dir, &self.root, None)
                .iter()
                .map(|path| {
                    path.strip_prefix(&self.root)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect()
        }
    }

    #[test]
    fn plain_arguments_that_exist_are_paths_and_flags_are_not() {
        let ws = Workspace::new();
        assert_eq!(
            ws.touched("cat src/lib.rs README.md"),
            ["src/lib.rs", "README.md"]
        );
        assert!(ws.touched("ls -la").is_empty());
        assert!(ws.touched("cargo test -p core").is_empty());
        assert_eq!(ws.touched("./src/main.rs --flag"), ["src/main.rs"]);
    }

    #[test]
    fn a_new_file_counts_only_when_its_parent_exists() {
        let ws = Workspace::new();
        assert_eq!(ws.touched("touch src/new.rs"), ["src/new.rs"]);
        assert_eq!(ws.touched("echo hi > src/out.txt"), ["src/out.txt"]);
        assert!(
            ws.touched("cat nowhere/at/all.rs").is_empty(),
            "no such parent"
        );
        assert!(ws.touched("echo 1.5 v2 example").is_empty());
    }

    #[test]
    fn quotes_escapes_and_whitespace_in_names() {
        let ws = Workspace::new();
        assert_eq!(ws.touched("cat \"my dir/a b.txt\""), ["my dir/a b.txt"]);
        assert_eq!(ws.touched("cat my\\ dir/a\\ b.txt"), ["my dir/a b.txt"]);
        assert!(
            ws.touched("git commit -m \"fix src/new thing.rs\"")
                .is_empty()
        );
    }

    #[test]
    fn redirections_equals_forms_and_descriptors() {
        let ws = Workspace::new();
        assert_eq!(ws.touched("echo hi>src/out.txt"), ["src/out.txt"]);
        assert_eq!(ws.touched("cargo run 2>src/err.log 1>&2"), ["src/err.log"]);
        assert_eq!(
            ws.touched("rustc --out-dir=src/deep src/main.rs"),
            ["src/deep", "src/main.rs"]
        );
        assert_eq!(ws.touched("cat < src/lib.rs"), ["src/lib.rs"]);
        assert_eq!(
            ws.touched("RUST_LOG=debug cargo run --manifest-path=crates/x/lib.rs"),
            ["crates/x/lib.rs"]
        );
    }

    #[test]
    fn separators_pipes_and_background_jobs_split_commands() {
        let ws = Workspace::new();
        assert_eq!(
            ws.touched("cat README.md; cat src/lib.rs&&cat src/main.rs|wc -l||true &"),
            ["README.md", "src/lib.rs", "src/main.rs"]
        );
    }

    #[test]
    fn cd_moves_what_the_following_words_mean() {
        let ws = Workspace::new();
        assert_eq!(
            ws.touched("cd crates/x && cat lib.rs"),
            ["crates/x", "crates/x/lib.rs"]
        );
        assert_eq!(
            ws.touched("cd src; cd deep; cat mod.rs"),
            ["src", "src/deep", "src/deep/mod.rs"]
        );
        assert_eq!(
            ws.touched("cd src && cd .. && cat README.md"),
            ["src", "README.md"]
        );
    }

    #[test]
    fn a_subshell_keeps_its_cd_to_itself() {
        let ws = Workspace::new();
        assert_eq!(
            ws.touched("(cd crates/x && cat lib.rs) && cat README.md"),
            ["crates/x", "crates/x/lib.rs", "README.md"]
        );
    }

    #[test]
    fn directory_flags_set_the_base_for_that_command() {
        let ws = Workspace::new();
        assert_eq!(
            ws.touched("git -C crates/y diff lib.rs"),
            ["crates/y", "crates/y/lib.rs"]
        );
        assert_eq!(
            ws.touched("make --directory=crates/x lib.rs"),
            ["crates/x", "crates/x/lib.rs"]
        );
        assert_eq!(
            ws.touched("tar -C crates/x -xf a.tar"),
            ["crates/x", "crates/x/a.tar"]
        );
        // The next command is back where it started.
        assert_eq!(
            ws.touched("git -C crates/y status && cat README.md"),
            ["crates/y", "README.md"]
        );
    }

    #[test]
    fn the_calls_directory_is_where_the_command_starts() {
        let ws = Workspace::new();
        assert_eq!(
            ws.touched_in("cat lib.rs", Some("crates/x")),
            ["crates/x", "crates/x/lib.rs"]
        );
        assert_eq!(
            ws.touched_in("cat ../y/lib.rs", Some("crates/x")),
            ["crates/x", "crates/y/lib.rs"]
        );
        assert!(ws.touched_in("cat lib.rs", Some("../elsewhere")).is_empty());
    }

    #[test]
    fn globs_expand_against_the_filesystem() {
        let ws = Workspace::new();
        let mut shallow = ws.touched("cat src/*.rs");
        shallow.sort();
        assert_eq!(shallow, ["src", "src/lib.rs", "src/main.rs"]);
        let deep = ws.touched("ls src/**/*.rs");
        assert!(deep.contains(&"src/deep/mod.rs".to_owned()), "{deep:?}");
        assert!(
            ws.touched("ls crates/*/lib.rs")
                .contains(&"crates/y/lib.rs".to_owned())
        );
        assert_eq!(ws.touched("ls nothing/*.rs"), Vec::<String>::new());
    }

    #[test]
    fn quoting_part_of_a_word_does_not_stop_the_rest_expanding() {
        let ws = Workspace::new();
        let mut found = ws.touched("cat \"my dir\"/*.txt");
        found.sort();
        assert_eq!(found, ["my dir", "my dir/a b.txt"]);
        let mut found = ws.touched("cat src/\"*\".rs");
        found.sort();
        assert_eq!(
            found,
            Vec::<String>::new(),
            "a quoted star is a literal star"
        );
    }

    #[test]
    fn the_starting_directory_is_touched_even_when_the_command_names_nothing() {
        let ws = Workspace::new();
        assert_eq!(ws.touched_in("ls -la", Some("crates/x")), ["crates/x"]);
        assert!(ws.touched_in("ls -la", None).is_empty());
    }

    #[test]
    fn a_tilde_directory_means_the_home_the_shell_has() {
        let ws = Workspace::new();
        let relative = |command: &str, dir: Option<&str>, home: Option<PathBuf>| -> Vec<String> {
            touched_with_home(command, dir, &ws.root, home)
                .iter()
                .map(|path| {
                    path.strip_prefix(&ws.root)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect()
        };
        let home = Some(ws.root.clone());
        assert_eq!(
            relative("ls", Some("~/crates/x"), home.clone()),
            ["crates/x"]
        );
        assert_eq!(
            relative("cat ~/src/lib.rs", None, home.clone()),
            ["src/lib.rs"]
        );
        let found: Vec<String> = touched("cat ~/src/lib.rs", None, &ws.root, Some(&ws.root))
            .iter()
            .map(|path| {
                path.strip_prefix(&ws.root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(found, ["src/lib.rs"]);
        assert!(
            relative("cat ~/src/lib.rs", None, None).is_empty(),
            "no home, no guess"
        );
    }

    #[test]
    fn a_quoted_pattern_is_not_expanded() {
        let ws = Workspace::new();
        assert_eq!(ws.touched("find src -name '*.rs'"), ["src"]);
        assert_eq!(ws.touched("grep -r \"fn *\" src"), ["src"]);
    }

    #[test]
    fn heredoc_bodies_and_here_strings_are_text() {
        let ws = Workspace::new();
        assert_eq!(
            ws.touched(
                "cat > src/new.rs <<'EOF'\nsee src/lib.rs and README.md\nEOF\ncat src/main.rs"
            ),
            ["src/new.rs", "src/main.rs"]
        );
        assert_eq!(
            ws.touched("cat <<-END\n\tsrc/lib.rs\n\tEND\n"),
            Vec::<String>::new()
        );
        assert_eq!(ws.touched("grep x <<< src/lib.rs"), Vec::<String>::new());
    }

    #[test]
    fn pwd_is_the_one_variable_that_is_known() {
        let ws = Workspace::new();
        assert_eq!(ws.touched("cat $PWD/src/lib.rs"), ["src/lib.rs"]);
        assert_eq!(ws.touched("cat ${PWD}/src/lib.rs"), ["src/lib.rs"]);
        assert!(
            ws.touched("cat $HOME/src/lib.rs $(pwd)/src/lib.rs ~/src/lib.rs")
                .is_empty()
        );
    }

    #[test]
    fn urls_remotes_and_paths_outside_the_workspace_are_dropped() {
        let ws = Workspace::new();
        assert!(ws.touched("curl https://example.com/a.json").is_empty());
        assert!(
            ws.touched("git clone git@github.com:org/repo.git")
                .is_empty()
        );
        assert!(ws.touched("cat ../../etc/passwd /etc/hosts").is_empty());
    }

    #[test]
    fn an_absolute_path_inside_the_workspace_counts_once() {
        let ws = Workspace::new();
        let abs = ws.root.join("src/lib.rs");
        assert_eq!(
            ws.touched(&format!("cat {} src/lib.rs ./src/lib.rs", abs.display())),
            ["src/lib.rs"]
        );
    }

    #[test]
    fn a_workspace_reached_through_a_symlinked_root_still_matches() {
        let ws = Workspace::new();
        let holder = tempfile::tempdir().unwrap();
        let link = holder.path().join("ctx-link");
        std::os::unix::fs::symlink(&ws.root, &link).unwrap();
        let found = touched(
            &format!("cat {}/src/lib.rs", ws.root.display()),
            None,
            &link,
            None,
        );
        assert_eq!(found, [link.join("src/lib.rs")]);
    }

    #[test]
    fn an_unbalanced_quote_still_yields_what_was_before_it() {
        let ws = Workspace::new();
        assert_eq!(ws.touched("cat src/lib.rs 'oops README.md"), ["src/lib.rs"]);
    }

    #[test]
    fn everyday_commands_name_the_paths_a_person_would_point_at() {
        let ws = Workspace::new();
        assert!(
            ws.touched("cargo test -p servo-agent-core --lib prompt::tests -- --nocapture")
                .is_empty()
        );
        assert_eq!(ws.touched("grep -rn \"TODO\" src | head -20"), ["src"]);
        assert_eq!(ws.touched("git diff HEAD~1 -- src/lib.rs"), ["src/lib.rs"]);
        assert_eq!(ws.touched("sed -i '' 's/a/b/' src/lib.rs"), ["src/lib.rs"]);
        let mut looped = ws.touched("for f in src/*.rs; do wc -l $f; done");
        looped.sort();
        assert_eq!(looped, ["src", "src/lib.rs", "src/main.rs"]);
    }

    #[test]
    fn comments_quotes_and_compound_keywords_keep_commands_apart() {
        let ws = Workspace::new();
        assert_eq!(
            ws.touched("echo hi # don't'\ncat src/lib.rs"),
            ["src/lib.rs"]
        );
        assert_eq!(ws.touched("cat src/lib.rs # it's fine\n"), ["src/lib.rs"]);
        assert_eq!(ws.touched("echo 'a # b' src/lib.rs"), ["src/lib.rs"]);
        assert_eq!(ws.touched("cat src/#not-a-comment"), ["src/#not-a-comment"]);
        assert_eq!(
            ws.touched("if true; then cd crates/x && cat lib.rs; fi"),
            ["crates/x", "crates/x/lib.rs"]
        );
        assert_eq!(
            ws.touched("for f in README.md; do cd src && cat lib.rs; done"),
            ["README.md", "src", "src/lib.rs"]
        );
        assert_eq!(
            ws.touched("{ cd src && cat lib.rs; }"),
            ["src", "src/lib.rs"]
        );
    }

    #[test]
    fn unresolvable_cd_forgets_the_directory_and_popd_restores_it() {
        let ws = Workspace::new();
        let relative = |command: &str, home: Option<PathBuf>| -> Vec<String> {
            touched_with_home(command, None, &ws.root, home)
                .iter()
                .map(|path| {
                    path.strip_prefix(&ws.root)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect()
        };
        assert!(relative("cd \"$VAR\" && cat lib.rs", None).is_empty());
        assert!(relative("cd && cat lib.rs", None).is_empty());
        assert!(relative("cd - && cat lib.rs", None).is_empty());
        assert_eq!(
            relative("cd && cat lib.rs", Some(ws.root.join("crates/x"))),
            ["crates/x", "crates/x/lib.rs"]
        );
        assert_eq!(
            ws.touched("pushd src && pushd deep && popd && cat lib.rs"),
            ["src", "src/deep", "src/lib.rs"]
        );
        assert_eq!(
            ws.touched("pushd crates/x && cat lib.rs && popd && cat crates/x/lib.rs"),
            ["crates/x", "crates/x/lib.rs"]
        );
    }

    #[test]
    fn one_directory_walk_budget_covers_every_glob_in_the_command() {
        let ws = Workspace::new();
        let many = ws.root.join("many");
        fs::create_dir_all(&many).unwrap();
        for n in 0..(GLOB_WALK_LIMIT + 1) {
            fs::write(many.join(format!("{n:04}.txt")), "x").unwrap();
        }
        assert!(
            ws.touched("ls many/*.nope many/*.txt")
                .iter()
                .all(|path| path == "many"),
            "the second glob must not walk past the command's shared budget"
        );
    }

    #[test]
    fn a_generated_list_is_bounded() {
        let ws = Workspace::new();
        let command = (0..200)
            .map(|n| format!("src/f{n}.txt"))
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(ws.touched(&command).len(), MAX_PATHS);
    }
}
