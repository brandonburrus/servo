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

use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxSet};

use servo_agent_sdk::palette::Code as Group;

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
            "Plain Text" => Lang::Plain,
            _ => Lang::Other,
        }
    }

    fn is_script(self) -> bool {
        matches!(self, Lang::TypeScript | Lang::Tsx | Lang::JavaScript)
    }
}

/// Highlights every line of a block. `None` marks a line the parser refused,
/// which the caller draws plain rather than guessing at.
pub(crate) fn lines(
    syntaxes: &SyntaxSet,
    language: &str,
    source: &[String],
) -> Vec<Option<Vec<Styled>>> {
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
    let lang = Lang::of(&syntax.name);
    let mut state = ParseState::new(syntax);
    let mut stack = ScopeStack::new();
    let mut out = Vec::with_capacity(source.len());
    for line in source {
        let ops = match state.parse_line(line, syntaxes) {
            Ok(ops) => ops,
            Err(_) => {
                out.push(None);
                continue;
            }
        };
        let mut styled = Vec::new();
        let mut at = 0;
        for (offset, op) in ops {
            let end = offset.min(line.len());
            if end > at {
                push_chunk(&mut styled, &stack, line, at, end, lang);
                at = end;
            }
            let _ = stack.apply(&op);
        }
        if at < line.len() {
            push_chunk(&mut styled, &stack, line, at, line.len(), lang);
        }
        out.push(Some(styled));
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
    let has = |prefix: &str| has_scope(stack, prefix);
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
        Lang::Plain | Lang::Other => classify_other(token, stack),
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
    let has = |prefix: &str| has_scope(stack, prefix);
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
    let has = |prefix: &str| has_scope(stack, prefix);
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
    let has = |prefix: &str| has_scope(stack, prefix);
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
    let has = |prefix: &str| has_scope(stack, prefix);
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
    let has = |prefix: &str| has_scope(stack, prefix);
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
    let has = |prefix: &str| has_scope(stack, prefix);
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
    let has = |prefix: &str| has_scope(stack, prefix);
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

fn has_scope(stack: &[Scope], prefix: &str) -> bool {
    stack
        .iter()
        .any(|scope| scope.build_string().starts_with(prefix))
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
mod tests {
    use super::*;

    static SYNTAXES: std::sync::OnceLock<SyntaxSet> = std::sync::OnceLock::new();

    fn syntaxes() -> &'static SyntaxSet {
        SYNTAXES.get_or_init(two_face::syntax::extra_no_newlines)
    }

    fn tokens(language: &str, code: &str) -> Vec<Styled> {
        let source: Vec<String> = code.lines().map(str::to_owned).collect();
        lines(syntaxes(), language, &source)
            .into_iter()
            .flat_map(|line| line.expect("the grammar parses every test line"))
            .collect()
    }

    fn occurrences<'a>(tokens: &'a [Styled], text: &str) -> Vec<&'a Styled> {
        tokens
            .iter()
            .filter(|token| {
                if text.starts_with(' ') || text.ends_with(' ') {
                    token.text == text
                } else {
                    token.text.trim() == text
                }
            })
            .collect()
    }

    fn assert_group(language: &str, code: &str, text: &str, expected: Group) {
        let tokens = tokens(language, code);
        let found = occurrences(&tokens, text);
        assert!(
            !found.is_empty(),
            "no token {text:?} in {language} line {code:?}: {tokens:?}"
        );
        assert_eq!(found[0].group, expected, "{text:?} in {code:?}");
    }

    fn assert_group_nth(language: &str, code: &str, text: &str, nth: usize, expected: Group) {
        let tokens = tokens(language, code);
        let found = occurrences(&tokens, text);
        assert!(
            found.len() > nth,
            "fewer than {} {text:?} tokens in {language} line {code:?}: {tokens:?}",
            nth + 1
        );
        assert_eq!(found[nth].group, expected, "{text:?} #{nth} in {code:?}");
    }

    fn assert_every_group(language: &str, code: &str, text: &str, expected: Group) {
        let tokens = tokens(language, code);
        let found = occurrences(&tokens, text);
        assert!(
            !found.is_empty(),
            "no token {text:?} in {language} line {code:?}: {tokens:?}"
        );
        for token in found {
            assert_eq!(token.group, expected, "{text:?} in {code:?}");
        }
    }

    #[test]
    fn typescript_matches_the_editor_captures() {
        let import = "import { readFile } from \"node:fs/promises\";";
        assert_group("ts", import, "import", Group::Keyword);
        assert_group("ts", import, "readFile", Group::Variable);
        assert_group("ts", import, "from", Group::Keyword);
        assert_group("ts", import, "node:fs/promises", Group::String);

        let interface = "interface User { id: number; name?: string; }";
        assert_group("ts", interface, "interface", Group::Keyword);
        assert_group("ts", interface, "User", Group::Type);
        assert_group("ts", interface, "id", Group::Variable);
        assert_group("ts", interface, "?", Group::Special);
        assert_group("ts", interface, "string", Group::Type);

        let union = "type Result<T> = { ok: true; value: T } | { ok: false; error: Error };";
        assert_group("ts", union, "type", Group::Keyword);
        assert_group("ts", union, "Result", Group::Type);
        assert_group("ts", union, "true", Group::Keyword);
        assert_group("ts", union, "false", Group::Keyword);
        assert_group("ts", union, "Error", Group::Type);
        assert_every_group("ts", union, "ok", Group::Variable);

        let service = "class Service { private users: Map<string, User> = new Map();";
        assert_group("ts", service, "class", Group::Keyword);
        assert_group("ts", service, "Service", Group::Type);
        assert_group("ts", service, "private", Group::Keyword);
        assert_group("ts", service, "users", Group::Variable);
        assert_group_nth("ts", service, "Map", 0, Group::Type);
        assert_group_nth("ts", service, "Map", 1, Group::Keyword);
        assert_group("ts", service, "new", Group::Keyword);
        assert_group("ts", service, "string", Group::Type);

        let method = "class S {\n  async load(id: number): Promise<User | null> {\n}";
        assert_group("ts", method, "async", Group::Keyword);
        assert_group("ts", method, "load", Group::Function);
        assert_group("ts", method, "id", Group::Variable);
        assert_group("ts", method, "number", Group::Type);
        assert_group("ts", method, "Promise", Group::Type);
        assert_group("ts", method, "null", Group::Keyword);

        let body = "class S {\n  run() {\n    const cached = this.users.get(String(id));\n  }\n}";
        assert_group("ts", body, "const", Group::Keyword);
        assert_group("ts", body, "cached", Group::Variable);
        assert_group("ts", body, "this", Group::Keyword);
        assert_group("ts", body, "get", Group::Function);
        assert_group("ts", body, "String", Group::Function);

        let template = "const url = `/users/${id}`;";
        assert_group("ts", template, "/users/", Group::String);
        assert_group("ts", template, "${", Group::Special);
        assert_group("ts", template, "id", Group::Variable);
        assert_group("ts", template, "}", Group::Special);
        assert_group("ts", template, "`", Group::String);

        let ternary = "const value = condition ? 1 : 2;";
        assert_group("ts", ternary, "condition", Group::Variable);
        assert_group("ts", ternary, "?", Group::Delimiter);
        assert_group("ts", ternary, "1", Group::Constant);
        assert_group("ts", ternary, ":", Group::Delimiter);
        assert_group("ts", ternary, "2", Group::Constant);

        let nullish = "const result = fallback ?? null;";
        assert_group("ts", nullish, "??", Group::Delimiter);
        assert_group("ts", nullish, "null", Group::Keyword);

        let regex = "const re = /^[a-z]+$/gi;";
        assert_group("ts", regex, "^", Group::Regex);
        assert_group("ts", regex, "gi", Group::Keyword);
        assert_every_group("ts", regex, "/", Group::Delimiter);

        let console = "console.log(42, true, undefined);";
        assert_group("ts", console, "console", Group::Keyword);
        assert_group("ts", console, "log", Group::Function);
        assert_group("ts", console, "42", Group::Constant);
        assert_group("ts", console, "true", Group::Keyword);
        assert_group("ts", console, "undefined", Group::Keyword);

        let operators = "for (const x of xs) {}\nif (x instanceof Foo) { return typeof x in xs; }";
        assert_group("ts", operators, "of", Group::Keyword);
        assert_group("ts", operators, "instanceof", Group::Keyword);
        assert_group("ts", operators, "typeof", Group::Keyword);
        assert_group("ts", operators, "in", Group::Keyword);
    }

    #[test]
    fn tsx_matches_the_editor_captures() {
        let props = "interface Props { title: string; active?: boolean }";
        assert_group("tsx", props, "Props", Group::Type);
        assert_group("tsx", props, "title", Group::Variable);
        assert_group("tsx", props, "string", Group::Type);
        assert_group("tsx", props, "?", Group::Special);
        assert_group("tsx", props, "boolean", Group::Type);

        let card = "export function Card({ title, active }: Props) {";
        assert_group("tsx", card, "export", Group::Keyword);
        assert_group("tsx", card, "function", Group::Keyword);
        assert_group("tsx", card, "Card", Group::Function);
        assert_every_group("tsx", card, "title", Group::Variable);
        assert_every_group("tsx", card, "active", Group::Variable);
        assert_group("tsx", card, "Props", Group::Type);

        let element =
            "  return <div className=\"card\" data-id={title}><span>{active ? 1 : 0}</span></div>;";
        assert_group("tsx", element, "return", Group::Keyword);
        assert_group("tsx", element, "<", Group::Normal);
        assert_group_nth("tsx", element, "div", 0, Group::Function);
        assert_group("tsx", element, "className", Group::Variable);
        assert_group("tsx", element, "card", Group::String);
        assert_group("tsx", element, "data-id", Group::Variable);
        assert_group("tsx", element, "title", Group::Variable);
        assert_group("tsx", element, "span", Group::Function);
        assert_group("tsx", element, "active", Group::Variable);
        assert_group("tsx", element, "?", Group::Keyword);
        assert_group("tsx", element, "1", Group::Constant);
        assert_group("tsx", element, ":", Group::Keyword);
        assert_group("tsx", element, "</", Group::Normal);

        let embedded = "console.log(true, null, undefined, this);";
        assert_group("tsx", embedded, "true", Group::Constant);
        assert_group("tsx", embedded, "null", Group::Type);
        assert_group("tsx", embedded, "undefined", Group::Type);
        assert_group("tsx", embedded, "this", Group::Type);

        let regex = "const re = /^[a-z]+$/gi;";
        assert_group("tsx", regex, "^", Group::Regex);
        assert_group("tsx", regex, "gi", Group::Type);

        let template = "const t = `user ${id}`;";
        assert_group("tsx", template, "user ", Group::String);
        assert_group("tsx", template, "${", Group::Special);
        assert_group("tsx", template, "id", Group::Variable);
        assert_group("tsx", template, "}", Group::Special);
    }

    #[test]
    fn javascript_matches_the_editor_captures() {
        let arrow = "const greet = (name) => `hi ${name}`;";
        assert_group("javascript", arrow, "const", Group::Keyword);
        assert_group("javascript", arrow, "greet", Group::Function);
        assert_every_group("javascript", arrow, "name", Group::Variable);
        assert_group("javascript", arrow, "${", Group::Type);
        assert_group("javascript", arrow, "}", Group::Type);
        assert_group("javascript", arrow, "hi ", Group::String);

        let body = "function bar() { console.log(greet(\"x\"), true, null, undefined, this); }";
        assert_group("javascript", body, "function", Group::Keyword);
        assert_group("javascript", body, "bar", Group::Function);
        assert_group("javascript", body, "console", Group::Type);
        assert_group("javascript", body, "log", Group::Function);
        assert_group("javascript", body, "greet", Group::Function);
        assert_group("javascript", body, "x", Group::String);
        assert_group("javascript", body, "true", Group::Constant);
        assert_group("javascript", body, "null", Group::Type);
        assert_group("javascript", body, "undefined", Group::Type);
        assert_group("javascript", body, "this", Group::Type);

        let class_line = "class Foo {} const x = new Foo();";
        assert_group_nth("javascript", class_line, "Foo", 0, Group::Type);
        assert_group("javascript", class_line, "new", Group::Keyword);
        assert_group_nth("javascript", class_line, "Foo", 1, Group::Type);
        assert_group("javascript", class_line, "(", Group::Delimiter);

        let regex = "const re = /^[a-z]+$/gi;";
        assert_group("javascript", regex, "^", Group::Regex);
        assert_group("javascript", regex, "g", Group::Type);
        assert_group("javascript", regex, "i", Group::Type);
    }

    #[test]
    fn python_matches_the_editor_captures() {
        let from_dataclasses = "from dataclasses import dataclass, field";
        assert_group("python", from_dataclasses, "from", Group::Keyword);
        assert_group("python", from_dataclasses, "dataclasses", Group::Type);
        assert_group("python", from_dataclasses, "import", Group::Keyword);
        assert_group("python", from_dataclasses, "dataclass", Group::Variable);
        assert_group("python", from_dataclasses, "field", Group::Variable);

        let from_pathlib = "from pathlib import Path";
        assert_group("python", from_pathlib, "pathlib", Group::Type);
        assert_group("python", from_pathlib, "Path", Group::Type);

        let import = "import httpx as hx";
        assert_group("python", import, "import", Group::Keyword);
        assert_group("python", import, "httpx", Group::Type);
        assert_group("python", import, "as", Group::Keyword);
        assert_group("python", import, "hx", Group::Variable);

        let indented_import = "    import httpx as hx\n    from pkg import Thing";
        assert_group("python", indented_import, "httpx", Group::Type);
        assert_group("python", indented_import, "hx", Group::Variable);
        assert_group("python", indented_import, "pkg", Group::Type);
        assert_group("python", indented_import, "Thing", Group::Type);

        let decorator = "@dataclass";
        assert_group("python", decorator, "@", Group::PreProc);
        assert_group("python", decorator, "dataclass", Group::PreProc);

        let class_line = "class User:";
        assert_group("python", class_line, "class", Group::Keyword);
        assert_group("python", class_line, "User", Group::Type);

        let field_line = "    roles: list[str] = field(default_factory=list)";
        assert_group("python", field_line, "roles", Group::Variable);
        assert_group_nth("python", field_line, "list", 0, Group::Type);
        assert_group("python", field_line, "str", Group::Type);
        assert_group("python", field_line, "field", Group::Function);
        assert_group("python", field_line, "default_factory", Group::Variable);
        assert_group_nth("python", field_line, "list", 1, Group::Type);

        let method = "    def has_role(self, role: str) -> bool:";
        assert_group("python", method, "def", Group::Keyword);
        assert_group("python", method, "has_role", Group::Function);
        assert_group("python", method, "self", Group::Type);
        assert_group("python", method, "role", Group::Variable);
        assert_group("python", method, "str", Group::Type);
        assert_group("python", method, "bool", Group::Type);

        let return_line = "        return role in self.roles";
        assert_group("python", return_line, "return", Group::Keyword);
        assert_group("python", return_line, "role", Group::Variable);
        assert_group("python", return_line, "in", Group::Keyword);
        assert_group("python", return_line, "self", Group::Type);
        assert_group("python", return_line, "roles", Group::Variable);

        let with_line = "    with path.open() as f:";
        assert_group("python", with_line, "with", Group::Keyword);
        assert_group("python", with_line, "path", Group::Variable);
        assert_group("python", with_line, "open", Group::Function);
        assert_group("python", with_line, "as", Group::Keyword);
        assert_group("python", with_line, "f", Group::Variable);

        let fetch = "    async with httpx.AsyncClient(timeout=10.0) as client:";
        assert_group("python", fetch, "async", Group::Keyword);
        assert_group("python", fetch, "with", Group::Keyword);
        assert_group("python", fetch, "httpx", Group::Variable);
        assert_group("python", fetch, "AsyncClient", Group::Type);
        assert_group("python", fetch, "timeout", Group::Variable);
        assert_group("python", fetch, "10", Group::Constant);
        assert_group_nth("python", fetch, ".", 1, Group::Constant);
        assert_group("python", fetch, "0", Group::Constant);
        assert_group("python", fetch, "as", Group::Keyword);
        assert_group("python", fetch, "client", Group::Variable);

        let fstring = "    print(f\"Admins: {', '.join(u.name for u in users)}\")";
        assert_group("python", fstring, "print", Group::Type);
        assert_group("python", fstring, "f", Group::String);
        assert_group("python", fstring, "Admins: ", Group::String);
        assert_group_nth("python", fstring, "{", 0, Group::Type);
        assert_every_group("python", fstring, "\"", Group::String);
        assert_group("python", fstring, ", ", Group::String);
        assert_group("python", fstring, "join", Group::Function);
        assert_every_group("python", fstring, "u", Group::Variable);
        assert_group("python", fstring, "name", Group::Variable);
        assert_group("python", fstring, "for", Group::Keyword);
        assert_group("python", fstring, "in", Group::Keyword);
        assert_group("python", fstring, "users", Group::Variable);
        assert_group("python", fstring, "}", Group::Type);

        let constants = "ok = True\nnope = False\nval = None";
        assert_group("python", constants, "ok", Group::Variable);
        assert_group("python", constants, "True", Group::Constant);
        assert_group("python", constants, "False", Group::Constant);
        assert_group("python", constants, "None", Group::Type);

        let docstring = "    \"\"\"Yield users.\"\"\"";
        assert_group("python", docstring, "Yield users.", Group::String);

        let comment = "    # skip header";
        assert_group("python", comment, "#", Group::Comment);
        assert_group("python", comment, "skip header", Group::Comment);

        let main = "if __name__ == \"__main__\":";
        assert_group("python", main, "if", Group::Keyword);
        assert_group("python", main, "__name__", Group::Type);
        assert_group("python", main, "__main__", Group::String);

        let numbers = "count = 42\nratio = 3.14\nlarge = 1e5\nhex = 0xff";
        assert_group("python", numbers, "42", Group::Constant);
        assert_group("python", numbers, "3", Group::Constant);
        assert_group("python", numbers, ".", Group::Constant);
        assert_group("python", numbers, "14", Group::Constant);
        assert_group("python", numbers, "1e5", Group::Constant);
        assert_group("python", numbers, "0x", Group::Constant);
        assert_group("python", numbers, "ff", Group::Constant);
    }

    #[test]
    fn rust_matches_the_editor_captures() {
        let use_line = "use std::collections::HashMap;";
        assert_group("rust", use_line, "use", Group::Keyword);
        assert_group("rust", use_line, "std", Group::Type);
        assert_group("rust", use_line, "collections", Group::Type);
        assert_group("rust", use_line, "HashMap", Group::Type);

        let struct_line = "pub struct User { id: u64, name: String }";
        assert_group("rust", struct_line, "pub", Group::Keyword);
        assert_group("rust", struct_line, "struct", Group::Keyword);
        assert_group("rust", struct_line, "User", Group::Type);
        assert_group("rust", struct_line, "id", Group::Variable);
        assert_group("rust", struct_line, "u64", Group::Type);
        assert_group("rust", struct_line, "name", Group::Variable);
        assert_group("rust", struct_line, "String", Group::Type);

        let constructor = "    fn new(id: u64) -> Self { Self { id, name: String::new() } }";
        assert_group("rust", constructor, "fn", Group::Keyword);
        assert_group_nth("rust", constructor, "new", 0, Group::Function);
        assert_group("rust", constructor, "id", Group::Variable);
        assert_group_nth("rust", constructor, "Self", 0, Group::Type);
        assert_group("rust", constructor, "name", Group::Variable);
        assert_group("rust", constructor, "String", Group::Type);
        assert_group_nth("rust", constructor, "new", 1, Group::Function);

        let main = "    let mut m = HashMap::new();";
        assert_group("rust", main, "let", Group::Keyword);
        assert_group("rust", main, "mut", Group::Keyword);
        assert_group("rust", main, "m", Group::Variable);
        assert_group("rust", main, "HashMap", Group::Type);
        assert_group("rust", main, "new", Group::Function);

        let call = "    m.insert(1, 2);";
        assert_group("rust", call, "m", Group::Variable);
        assert_group("rust", call, "insert", Group::Function);
        assert_group("rust", call, "1", Group::Constant);
        assert_group("rust", call, "2", Group::Constant);

        let macro_line = "    println!(\"{}\", 42);";
        assert_group("rust", macro_line, "println!", Group::Function);
        assert_group("rust", macro_line, "{}", Group::String);
        assert_group("rust", macro_line, "42", Group::Constant);

        let comment = "    // comment";
        assert_group("rust", comment, "//", Group::Comment);
        assert_group("rust", comment, "comment", Group::Comment);

        let types = "pub struct Priority { name: String, level: u8 }\nfn compare(p: Priority) -> Result<String, Error> { let v: Vec<Priority> = vec![]; }";
        assert_every_group("rust", types, "Priority", Group::Type);
        assert_every_group("rust", types, "String", Group::Type);
        assert_group("rust", types, "Error", Group::Type);
        assert_group("rust", types, "Vec", Group::Type);
        assert_group("rust", types, "u8", Group::Type);
    }

    #[test]
    fn csharp_matches_the_editor_captures() {
        let sample = "using System;\npublic sealed class Priority : IComparable<Priority> {\n    public string Name { get; init; } = \"ready\";\n    public async Task<Priority> RunAsync(int count) {\n        var value = count + 1;\n        return value;\n    }\n}";
        for language in ["cs", "c#", "csharp"] {
            assert_group(language, sample, "using", Group::Keyword);
            assert_group(language, sample, "System", Group::Type);
            assert_group(language, sample, "public", Group::Keyword);
            assert_group(language, sample, "sealed", Group::Keyword);
            assert_group(language, sample, "class", Group::Keyword);
            assert_group(language, sample, "Priority", Group::Type);
            assert_group(language, sample, "IComparable", Group::Type);
            assert_group(language, sample, "string", Group::Type);
            assert_group(language, sample, "Name", Group::Variable);
            assert_group(language, sample, "async", Group::Keyword);
            assert_group(language, sample, "Task", Group::Type);
            assert_group(language, sample, "RunAsync", Group::Function);
            assert_group(language, sample, "int", Group::Type);
            assert_group(language, sample, "count", Group::Variable);
            assert_group(language, sample, "var", Group::Type);
            assert_group(language, sample, "value", Group::Variable);
            assert_group(language, sample, "return", Group::Keyword);
            assert_group(language, sample, "1", Group::Constant);
            assert_group(language, sample, "ready", Group::String);
        }

        let comment = "// comment";
        assert_group("csharp", comment, "//", Group::Comment);
        assert_group("csharp", comment, "comment", Group::Comment);
    }

    #[test]
    fn json_matches_the_editor_captures() {
        let sample = "{\"name\": \"sample\", \"version\": 1, \"ok\": true, \"nothing\": null}";
        assert_group("json", sample, "name", Group::Variable);
        assert_group("json", sample, "sample", Group::String);
        assert_group("json", sample, "version", Group::Variable);
        assert_group("json", sample, "1", Group::Constant);
        assert_group("json", sample, "ok", Group::Variable);
        assert_group("json", sample, "true", Group::Constant);
        assert_group("json", sample, "nothing", Group::Variable);
        assert_group("json", sample, "null", Group::Type);
        assert_group("json", sample, "{", Group::Delimiter);
    }

    #[test]
    fn toml_matches_the_editor_captures() {
        let sample =
            "[package]\nname = \"servo\"\nversion = 1\npublish = false\ntags = [\"cli\", \"tui\"]";
        assert_group("toml", sample, "[", Group::Delimiter);
        assert_group("toml", sample, "package", Group::Variable);
        assert_group("toml", sample, "name", Group::Variable);
        assert_group("toml", sample, "servo", Group::String);
        assert_group("toml", sample, "version", Group::Variable);
        assert_group("toml", sample, "1", Group::Constant);
        assert_group("toml", sample, "publish", Group::Variable);
        assert_group("toml", sample, "false", Group::Constant);
        assert_group("toml", sample, "tags", Group::Variable);
        assert_group("toml", sample, "cli", Group::String);
        assert_group("toml", sample, "tui", Group::String);
    }

    #[test]
    fn plain_text_keeps_the_prose_tone() {
        for language in ["", "notalang"] {
            let tokens = tokens(language, "echo plain");
            assert!(!tokens.is_empty());
            assert!(
                tokens.iter().all(|token| token.group == Group::Normal),
                "{language:?}: {tokens:?}"
            );
        }
    }
}
