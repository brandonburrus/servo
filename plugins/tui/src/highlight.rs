//! Syntax highlighting for fenced code blocks.
//!
//! The grammars are syntect's, loaded with `two-face` so TypeScript and TSX are
//! among them, but the starting point is not a theme: a syntect theme is a list
//! of scope patterns whose order decides what wins, and that ordering is what
//! made the old highlighter paint a function call's arguments as functions and
//! leave TypeScript unhighlighted entirely. What a token is is decided here,
//! from its scope stack and the little context the stack does not carry, and
//! then handed to the palette as one semantic group ([`Group`], the SDK's
//! `Code`), which is what the active theme gives a tone. That is the same
//! division nvim's tree-sitter highlighter makes, which is why the result
//! matches the captures taken from the author's editor.

use std::cell::RefCell;
use std::collections::HashMap;
use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxSet};

use servo_agent_plugin_sdk::palette::Code as Group;

/// One run of a highlighted line, already grouped the way the scheme paints it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Styled {
    pub text: String,
    pub group: Group,
}

/// The language-specific rules a scope stack alone cannot express.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lang {
    TypeScript,
    Tsx,
    JavaScript,
    Python,
    Json,
    Rust,
    CSharp,
    Toml,
    Diff,
    Plain,
    Other,
}

impl Lang {
    fn of(syntax_name: &str) -> Lang {
        match syntax_name {
            "TypeScript" => Lang::TypeScript,
            "TypeScriptReact" => Lang::Tsx,
            "JavaScript" => Lang::JavaScript,
            "Python" => Lang::Python,
            "JSON" => Lang::Json,
            "Rust" => Lang::Rust,
            "C#" => Lang::CSharp,
            "TOML" => Lang::Toml,
            "Diff" => Lang::Diff,
            "Plain Text" => Lang::Plain,
            _ => Lang::Other,
        }
    }

    fn is_script(self) -> bool {
        matches!(self, Lang::TypeScript | Lang::Tsx | Lang::JavaScript)
    }
}

// How many source lines this thread has highlighted, which a test holds to the
// rows a draw shows.
#[cfg(test)]
thread_local! {
    pub(crate) static HIGHLIGHTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A parser that can keep going where the last line left off.
///
/// A live code block grows a line at a time, so re-reading it from the first
/// line on every frame is quadratic in the length of the snippet. The state
/// after each completed line is enough to pick up at the next one, and cloning
/// it gives the preview of a line still being written without committing it.
#[derive(Clone)]
pub(crate) struct Highlighter {
    lang: Lang,
    state: ParseState,
    stack: ScopeStack,
    /// Whether a diff is past a `@@` line, after which `---` and `+++` open a
    /// removed or an added line and no longer name a file.
    in_hunk: bool,
}

impl Highlighter {
    /// A highlighter for a fenced block in `language`.
    pub(crate) fn new(syntaxes: &SyntaxSet, language: &str) -> Self {
        let lower = language.to_ascii_lowercase();
        let token = match lower.as_str() {
            "csharp" | "c_sharp" | "c-sharp" => "cs",
            _ => lower.as_str(),
        };
        let syntax = if token.is_empty() {
            syntaxes.find_syntax_plain_text()
        } else {
            syntaxes
                .find_syntax_by_token(token)
                .unwrap_or_else(|| syntaxes.find_syntax_plain_text())
        };
        Self {
            lang: Lang::of(&syntax.name),
            state: ParseState::new(syntax),
            stack: ScopeStack::new(),
            in_hunk: false,
        }
    }

    /// Highlights one line from the current state. `None` marks a line the
    /// parser refused, which the caller draws plain rather than guessing at.
    pub(crate) fn line(&mut self, line: &str, syntaxes: &SyntaxSet) -> Option<Vec<Styled>> {
        #[cfg(test)]
        HIGHLIGHTED.with(|lines| lines.set(lines.get() + 1));
        if self.lang == Lang::Diff {
            return Some(self.diff_line(line));
        }
        let ops = match self.state.parse_line(line, syntaxes) {
            Ok(ops) => ops,
            Err(_) => return None,
        };
        let mut styled = Vec::new();
        let mut at = 0;
        for (offset, op) in ops {
            let end = offset.min(line.len());
            if end > at {
                push_chunk(&mut styled, &self.stack, line, at, end, self.lang);
                at = end;
            }
            let _ = self.stack.apply(&op);
        }
        if at < line.len() {
            push_chunk(&mut styled, &self.stack, line, at, line.len(), self.lang);
        }
        Some(styled)
    }

    /// A diff is coloured a line at a time. What matters about a line is whether it
    /// was added or removed, so no word on it is read as code.
    fn diff_line(&mut self, line: &str) -> Vec<Styled> {
        if line.is_empty() {
            return Vec::new();
        }
        let names_file = !self.in_hunk
            && ["+++", "---", "index "]
                .iter()
                .any(|start| line.starts_with(start));
        let group = if line.starts_with("diff ") {
            self.in_hunk = false;
            Group::PreProc
        } else if line.starts_with("@@") {
            self.in_hunk = true;
            Group::Type
        } else if names_file {
            Group::PreProc
        } else if line.starts_with('+') {
            Group::Variable
        } else if line.starts_with('-') {
            Group::Error
        } else {
            Group::Normal
        };
        vec![Styled {
            text: line.to_owned(),
            group,
        }]
    }
}

/// Highlights every line of a block. `None` marks a line the parser refused,
/// which the caller draws plain rather than guessing at.
pub(crate) fn lines(
    syntaxes: &SyntaxSet,
    language: &str,
    source: &[String],
) -> Vec<Option<Vec<Styled>>> {
    let mut highlighter = Highlighter::new(syntaxes, language);
    let mut out = Vec::with_capacity(source.len());
    for line in source {
        out.push(highlighter.line(line, syntaxes));
    }
    out
}

fn push_chunk(
    out: &mut Vec<Styled>,
    stack: &ScopeStack,
    line: &str,
    start: usize,
    end: usize,
    lang: Lang,
) {
    let text = &line[start..end];
    let group = classify(lang, text.trim(), stack.as_slice(), line, start, end);
    if group != Group::Normal {
        out.push(Styled {
            text: text.to_owned(),
            group,
        });
        return;
    }
    let mut segment = 0;
    let mut kind = None;
    for (index, ch) in text.char_indices() {
        let next = segment_kind(ch);
        if let Some(current) = kind {
            if current != next {
                push_segment(out, stack, line, start + segment, start + index, lang);
                segment = index;
                kind = Some(next);
            }
        } else {
            kind = Some(next);
            segment = index;
        }
    }
    if kind.is_some() {
        push_segment(out, stack, line, start + segment, end, lang);
    }
}

fn segment_kind(ch: char) -> u8 {
    if ch.is_whitespace() {
        0
    } else if ch.is_alphanumeric() || ch == '_' || ch == '$' {
        1
    } else {
        2
    }
}

fn push_segment(
    out: &mut Vec<Styled>,
    stack: &ScopeStack,
    line: &str,
    start: usize,
    end: usize,
    lang: Lang,
) {
    let text = &line[start..end];
    let group = classify(lang, text, stack.as_slice(), line, start, end);
    out.push(Styled {
        text: text.to_owned(),
        group,
    });
}

/// Sorts one token into the scheme's group.
///
/// The stack is read from the outside in, but most questions are asked by
/// prefix: a scope path says what a scope *is*, not where it sits, and
/// `keyword.control.import.from.python` is a keyword whichever grammar produced
/// it. The exceptions are the ones where the language's own query file changes
/// the link, and those are the branches below.
fn classify(
    lang: Lang,
    token: &str,
    stack: &[Scope],
    line: &str,
    start: usize,
    end: usize,
) -> Group {
    if token.is_empty() {
        return Group::Normal;
    }
    let has = |prefix: &'static str| has_scope(stack, prefix);
    let ident = is_ident(token);

    if has("invalid") {
        return Group::Error;
    }
    if lang == Lang::Plain {
        return Group::Normal;
    }
    // A JSX tag's brackets are prose-toned in the tree-sitter captures, while
    // the `=` and braces around attributes are still delimiters.
    if lang == Lang::Tsx && has("punctuation.definition.tag") {
        return Group::Normal;
    }
    // Interpolation delimiters sit inside a string scope, so they have to be
    // asked about before the string does.
    if has("punctuation.definition.template-expression") {
        return match lang {
            Lang::JavaScript => Group::Type,
            _ => Group::Special,
        };
    }
    if has("punctuation.section.interpolation") {
        return match lang {
            Lang::JavaScript | Lang::Python => Group::Type,
            _ => Group::Delimiter,
        };
    }
    if has("string.regexp") {
        if has("punctuation.definition.string") {
            return Group::Delimiter;
        }
        if has("keyword.other") {
            return match lang {
                Lang::TypeScript => Group::Keyword,
                _ => Group::Type,
            };
        }
        return Group::Regex;
    }
    if has("comment.block.documentation") && lang == Lang::Python {
        return Group::String;
    }
    if has("comment") {
        return Group::Comment;
    }
    if has("meta.annotation") && lang == Lang::Python {
        return Group::PreProc;
    }
    if lang == Lang::Json && has("meta.mapping.key") {
        return Group::Variable;
    }
    // A nested literal inside an interpolation is still a string; the outer
    // string's own scope, however, also wraps the embedded code, so it must not
    // swallow that code.
    if has("storage.type.string") && lang == Lang::Python {
        return Group::String;
    }
    if has("string.quoted") || has("constant.other.placeholder") {
        return Group::String;
    }
    if has("string.template") && !has("meta.template.expression") {
        return Group::String;
    }
    if has("string.interpolated") && !has("meta.interpolation") {
        return Group::String;
    }
    if has("meta.string.interpolated") && !has("meta.interpolation") {
        return Group::String;
    }
    if has("constant.numeric") {
        return Group::Constant;
    }

    let group = match lang {
        Lang::TypeScript | Lang::Tsx | Lang::JavaScript => {
            classify_script(lang, token, stack, line, start, end)
        }
        Lang::Python => classify_python(token, stack, line, start, end),
        Lang::Rust => classify_rust(token, stack, line, end),
        Lang::CSharp => classify_csharp(token, stack, line, end),
        Lang::Json => classify_json(token, stack),
        Lang::Toml => classify_toml(token, stack),
        Lang::Diff | Lang::Plain | Lang::Other => classify_other(token, stack),
    };

    // `new Map()` makes a constructor of a builtin that is otherwise a type or
    // call; the grammar's own scopes can name the call, not the `new`.
    if lang.is_script()
        && ident
        && preceded_by_new(line, start)
        && matches!(group, Group::Function | Group::Type)
    {
        return match lang {
            Lang::TypeScript => Group::Keyword,
            _ => Group::Type,
        };
    }
    group
}

fn classify_script(
    lang: Lang,
    token: &str,
    stack: &[Scope],
    line: &str,
    start: usize,
    end: usize,
) -> Group {
    let has = |prefix: &'static str| has_scope(stack, prefix);
    let is_ts = lang == Lang::TypeScript;
    let ident = is_ident(token);

    if has("keyword.control") || has("keyword.declaration") {
        return Group::Keyword;
    }
    if has("keyword.operator.optional") {
        return Group::Special;
    }
    if has("keyword.operator.ternary") {
        return match lang {
            Lang::TypeScript => Group::Delimiter,
            _ => Group::Keyword,
        };
    }
    if has("keyword.operator.new")
        || has("keyword.operator.word")
        || has("keyword.operator.expression")
        || has("keyword.other")
    {
        return Group::Keyword;
    }
    if has("keyword.operator") {
        return Group::Delimiter;
    }
    if has("storage.type.function.arrow") {
        return Group::Delimiter;
    }
    if has("storage.modifier") || has("storage.type") {
        return Group::Keyword;
    }
    if has("support.type.builtin") {
        return if is_ts {
            Group::Keyword
        } else if matches!(token, "true" | "false") {
            Group::Constant
        } else {
            Group::Type
        };
    }
    if has("support.type") {
        return Group::Type;
    }
    if has("constant.language.boolean") {
        return if is_ts {
            Group::Keyword
        } else {
            Group::Constant
        };
    }
    if has("constant.language.null") || has("constant.language.undefined") {
        return if is_ts { Group::Keyword } else { Group::Type };
    }
    if has("variable.language.this") {
        return if is_ts { Group::Keyword } else { Group::Type };
    }
    if has("support.class.console") {
        return if is_ts { Group::Keyword } else { Group::Type };
    }
    if has("support.class.builtin") {
        if has("new.expr") || preceded_by_new(line, start) {
            return if is_ts { Group::Keyword } else { Group::Type };
        }
        if followed_by_call(line, end) {
            return Group::Function;
        }
        return Group::Type;
    }
    if has("entity.name.tag") {
        return Group::Function;
    }
    if has("entity.other.attribute-name") {
        return Group::Variable;
    }
    if has("entity.name.function") || has("support.function") || has("variable.function") {
        return Group::Function;
    }
    if has("entity.name.class")
        || has("entity.name.type")
        || has("entity.name.interface")
        || has("entity.name.alias")
    {
        return Group::Type;
    }
    if has("variable.type") || (has("meta.function-call.constructor") && ident) {
        return Group::Type;
    }
    if has("variable") || has("meta.definition.variable") {
        return Group::Variable;
    }
    if has("punctuation") {
        return Group::Delimiter;
    }
    if has("constant.other") {
        return Group::Constant;
    }
    if has("entity.name") {
        return if followed_by_call(line, end) {
            Group::Function
        } else if starts_upper(token) {
            Group::Type
        } else {
            Group::Variable
        };
    }
    if ident {
        if has("support.type.object") || has("support.class") {
            return Group::Type;
        }
        if token == "console" {
            return if is_ts { Group::Keyword } else { Group::Type };
        }
        if token == "this" {
            return if is_ts { Group::Keyword } else { Group::Type };
        }
        if matches!(token, "null" | "undefined") {
            return if is_ts { Group::Keyword } else { Group::Type };
        }
        if matches!(token, "true" | "false") {
            return if is_ts {
                Group::Keyword
            } else {
                Group::Constant
            };
        }
        if followed_by_call(line, end) {
            return Group::Function;
        }
        return if starts_upper(token) {
            Group::Type
        } else {
            Group::Variable
        };
    }
    if is_punctuation(token) {
        return Group::Delimiter;
    }
    Group::Normal
}

fn classify_python(token: &str, stack: &[Scope], line: &str, start: usize, end: usize) -> Group {
    let has = |prefix: &'static str| has_scope(stack, prefix);
    let ident = is_ident(token);

    if has("storage.type.string") {
        return Group::String;
    }
    if has("keyword.operator.logical") {
        return Group::Keyword;
    }
    if has("keyword.operator") {
        return Group::Delimiter;
    }
    if has("keyword") || has("storage") {
        return Group::Keyword;
    }
    if has("meta.import-source") {
        return Group::Type;
    }
    if has("support.type") || has("support.function.builtin") || has("support.variable.magic") {
        return Group::Type;
    }
    if has("variable.annotation") {
        return Group::PreProc;
    }
    if has("constant.language") {
        return if token == "None" {
            Group::Type
        } else {
            Group::Constant
        };
    }
    if has("variable.language") {
        return Group::Type;
    }
    if has("entity.name.class") {
        return Group::Type;
    }
    if has("entity.name.function") {
        return Group::Function;
    }
    if has("variable.function") {
        return if starts_upper(token) {
            Group::Type
        } else {
            Group::Function
        };
    }
    if has("variable.parameter") || has("variable") {
        return if matches!(token, "self" | "cls") {
            Group::Type
        } else {
            Group::Variable
        };
    }
    if has("meta.statement.import") && ident {
        if previous_word(line, start) == "as" {
            return Group::Variable;
        }
        if line.trim_start().starts_with("from ") {
            return if starts_upper(token) {
                Group::Type
            } else {
                Group::Variable
            };
        }
        return Group::Type;
    }
    if has("punctuation") {
        return Group::Delimiter;
    }
    if ident {
        if matches!(token, "self" | "cls" | "None") {
            return Group::Type;
        }
        if matches!(token, "True" | "False") {
            return Group::Constant;
        }
        if followed_by_call(line, end) {
            return if starts_upper(token) {
                Group::Type
            } else {
                Group::Function
            };
        }
        return if starts_upper(token) {
            Group::Type
        } else {
            Group::Variable
        };
    }
    if is_punctuation(token) {
        return Group::Delimiter;
    }
    Group::Normal
}

fn classify_rust(token: &str, stack: &[Scope], line: &str, end: usize) -> Group {
    let has = |prefix: &'static str| has_scope(stack, prefix);
    let ident = is_ident(token);

    if has("keyword.operator") {
        return Group::Delimiter;
    }
    if has("keyword") || has("storage.modifier") {
        return Group::Keyword;
    }
    if has("storage.type") {
        return if is_rust_keyword(token) {
            Group::Keyword
        } else {
            Group::Type
        };
    }
    if has("support.type")
        || has("entity.name.struct")
        || has("entity.name.impl")
        || has("entity.name.enum")
        || has("entity.name.trait")
        || has("entity.name.type")
    {
        return Group::Type;
    }
    if has("entity.name.function") || has("support.function") || has("support.macro") {
        return Group::Function;
    }
    if has("variable") {
        return Group::Variable;
    }
    if has("constant.language") {
        return Group::Constant;
    }
    if has("meta.path") && ident {
        return Group::Type;
    }
    if has("punctuation") {
        return Group::Delimiter;
    }
    if ident {
        if followed_by_call(line, end) {
            return Group::Function;
        }
        return if starts_upper(token) {
            Group::Type
        } else {
            Group::Variable
        };
    }
    if is_punctuation(token) {
        return Group::Delimiter;
    }
    Group::Normal
}

fn classify_csharp(token: &str, stack: &[Scope], line: &str, end: usize) -> Group {
    let has = |prefix: &'static str| has_scope(stack, prefix);
    let ident = is_ident(token);

    if has("keyword.operator.logical")
        || has("keyword.operator.word")
        || has("keyword.operator.expression")
        || has("keyword.other")
    {
        return Group::Keyword;
    }
    if has("keyword.operator") {
        return Group::Delimiter;
    }
    if has("storage.modifier") {
        return Group::Keyword;
    }
    if has("storage.type") {
        if has("storage.type.class")
            || has("storage.type.struct")
            || has("storage.type.interface")
            || has("storage.type.enum")
            || has("storage.type.record")
            || has("storage.type.namespace")
            || has("storage.type.delegate")
            || has("storage.type.function")
        {
            return Group::Keyword;
        }
        return Group::Type;
    }
    if has("keyword") {
        return Group::Keyword;
    }
    if has("entity.name.function") || has("support.function") || has("variable.function") {
        return Group::Function;
    }
    if has("entity.name.type")
        || has("entity.name.class")
        || has("entity.name.struct")
        || has("entity.name.interface")
        || has("entity.name.enum")
        || has("entity.other.inherited-class")
        || has("support.type")
    {
        return Group::Type;
    }
    if has("constant.language") {
        return Group::Constant;
    }
    if has("variable") {
        return Group::Variable;
    }
    if has("punctuation") {
        return Group::Delimiter;
    }
    if ident {
        if followed_by_call(line, end) {
            return Group::Function;
        }
        return if starts_upper(token) {
            Group::Type
        } else {
            Group::Variable
        };
    }
    if is_punctuation(token) {
        return Group::Delimiter;
    }
    Group::Normal
}

fn classify_json(token: &str, stack: &[Scope]) -> Group {
    let has = |prefix: &'static str| has_scope(stack, prefix);
    if has("constant.language") {
        return if token == "null" {
            Group::Type
        } else {
            Group::Constant
        };
    }
    if has("punctuation") {
        return Group::Delimiter;
    }
    if is_ident(token) {
        return Group::Variable;
    }
    Group::Normal
}

fn classify_toml(token: &str, stack: &[Scope]) -> Group {
    let has = |prefix: &'static str| has_scope(stack, prefix);
    if has("entity.name.table") || has("entity.name.tag") {
        return Group::Variable;
    }
    if has("constant.language") {
        return Group::Constant;
    }
    if has("punctuation") {
        return Group::Delimiter;
    }
    if is_ident(token) {
        return Group::Variable;
    }
    Group::Normal
}

fn classify_other(token: &str, stack: &[Scope]) -> Group {
    let has = |prefix: &'static str| has_scope(stack, prefix);
    if has("keyword.operator.logical") {
        return Group::Keyword;
    }
    if has("keyword.operator") {
        return Group::Delimiter;
    }
    if has("keyword") || has("storage") {
        return Group::Keyword;
    }
    if has("entity.name.function") || has("support.function") || has("variable.function") {
        return Group::Function;
    }
    if has("entity.name.type")
        || has("entity.name.class")
        || has("entity.name.struct")
        || has("support.type")
    {
        return Group::Type;
    }
    if has("constant.language") || has("constant.other") {
        return Group::Constant;
    }
    if has("variable") {
        return Group::Variable;
    }
    if has("punctuation") {
        return Group::Delimiter;
    }
    if is_ident(token) {
        return if starts_upper(token) {
            Group::Type
        } else {
            Group::Variable
        };
    }
    if is_punctuation(token) {
        return Group::Delimiter;
    }
    Group::Normal
}

fn has_scope(stack: &[Scope], prefix: &'static str) -> bool {
    // Spelling a scope out takes a lock and a string, and this is asked of every scope
    // of every token, so each prefix is made into a scope once.
    thread_local! {
        static MADE: RefCell<HashMap<&'static str, Option<Scope>>> = RefCell::default();
    }
    let made = MADE.with_borrow_mut(|made| {
        *made
            .entry(prefix)
            .or_insert_with(|| Scope::new(prefix).ok())
    });
    made.is_some_and(|made| stack.iter().any(|scope| made.is_prefix_of(*scope)))
}

fn is_ident(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_alphabetic() || first == '_' || first == '$')
        && chars.all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

fn starts_upper(text: &str) -> bool {
    text.chars().next().is_some_and(char::is_uppercase)
}

/// Characters that are punctuation or an operator when a grammar gives them no
/// leaf scope of their own.
fn is_punctuation(text: &str) -> bool {
    text.chars()
        .all(|c| c.is_ascii_punctuation() && c != '_' && c != '$')
}

fn previous_word(line: &str, start: usize) -> &str {
    let before = line[..start].trim_end();
    let end = before.len();
    let mut begin = end;
    for (index, ch) in before.char_indices().rev() {
        if ch.is_alphanumeric() || ch == '_' || ch == '$' {
            begin = index;
        } else {
            break;
        }
    }
    &before[begin..end]
}

fn preceded_by_new(line: &str, start: usize) -> bool {
    previous_word(line, start) == "new"
}

fn followed_by_call(line: &str, end: usize) -> bool {
    line[end..].trim_start().starts_with('(')
}

fn is_rust_keyword(word: &str) -> bool {
    matches!(
        word,
        "as" | "async"
            | "await"
            | "break"
            | "const"
            | "continue"
            | "crate"
            | "dyn"
            | "else"
            | "enum"
            | "extern"
            | "fn"
            | "for"
            | "if"
            | "impl"
            | "in"
            | "let"
            | "loop"
            | "match"
            | "mod"
            | "move"
            | "mut"
            | "pub"
            | "ref"
            | "return"
            | "static"
            | "struct"
            | "super"
            | "trait"
            | "try"
            | "type"
            | "unsafe"
            | "use"
            | "where"
            | "while"
            | "yield"
    )
}

#[cfg(test)]
mod tests;
