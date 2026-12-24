//! What a word comes to, and everything that runs to make it.

use brush_parser::word::{
    BraceExpressionMember, BraceExpressionOrText, DoubleQuotedTextKind, Parameter, ParameterExpr,
    ParameterTransformOp, SpecialParameter, TildeExpr, WordPiece, WordPieceWithSource, parse,
    parse_brace_expansions, parse_double_quoted_text,
};
use brush_parser::{SourceSpan, Token, ast, uncached_tokenize_str};

use super::line::{Text, Word};
use super::old_bash;
use super::walk::{Scope, Walker, is_name, parser_options};

/// The most words one brace expression is spelled out into.
const MOST_WORDS: usize = 1_000;

/// Variables bash keeps a number in by itself.
const NUMBERS: [&str; 8] = [
    "RANDOM",
    "SECONDS",
    "LINENO",
    "UID",
    "EUID",
    "PPID",
    "BASHPID",
    "EPOCHSECONDS",
];

/// Some of the line's text, and where it starts in the line when it is there as
/// written.
#[derive(Clone, Copy)]
struct Raw<'a> {
    text: &'a str,
    at: Option<usize>,
}

/// A word as its pieces are put together.
#[derive(Default)]
struct Field {
    text: String,
    /// The same with what was quoted escaped, to tell a pattern from its text.
    pattern: String,
    /// The text before the first part nobody knows, once there is one.
    lead: Option<String>,
    many: bool,
    numbers: usize,
    pieces: usize,
    /// Something in it was quoted, so it is a word even when it is empty.
    quoted: bool,
}

impl Field {
    fn literal(&mut self, text: &str) {
        self.quoted = true;
        self.pieces += 1;
        self.text.push_str(text);
        for character in text.chars() {
            if matches!(character, '*' | '?' | '[' | ']' | '\\') {
                self.pattern.push('\\');
            }
            self.pattern.push(character);
        }
    }

    fn plain(&mut self, text: &str) {
        self.pieces += 1;
        self.text.push_str(text);
        self.pattern.push_str(text);
    }

    fn unknown(&mut self) {
        self.pieces += 1;
        if self.lead.is_none() {
            self.lead = Some(self.text.clone());
        }
    }

    fn number(&mut self) {
        self.numbers += 1;
        self.unknown();
    }

    /// What it comes to. `None` when nothing is left of it.
    fn finish(self) -> Option<Text> {
        if self.many {
            return Some(Text::Many);
        }
        let pattern = is_pattern(&self.pattern);
        Some(match self.lead {
            Some(_) if self.numbers == 1 && self.pieces == 1 => Text::Number,
            Some(_) if pattern => Text::Many,
            Some(lead) => Text::One(lead),
            None if pattern => Text::Pattern(self.pattern),
            None if self.text.is_empty() && !self.quoted => return None,
            None => Text::Known(self.text),
        })
    }
}

/// Whether bash matches `pattern` against files. A `[` with no end is only text.
fn is_pattern(pattern: &str) -> bool {
    let mut characters = pattern.chars();
    let mut open = false;
    while let Some(character) = characters.next() {
        match character {
            '\\' => {
                characters.next();
            }
            '*' | '?' => return true,
            '[' => open = true,
            ']' if open => return true,
            _ => {}
        }
    }
    false
}

impl<'a> Walker<'a> {
    /// The words `word` comes to.
    pub(super) fn words(&mut self, word: &ast::Word, scope: &Scope) -> Vec<Word> {
        let raw = self.raw(&word.value, word.loc.as_ref(), scope);
        let texts = match self.spelled_out(raw, scope) {
            Some(texts) => texts,
            None => self.field(raw, scope).into_iter().collect(),
        };
        let span = scope.span(word.loc.as_ref());
        texts
            .into_iter()
            .map(|text| Word::new(text, span))
            .collect()
    }

    /// What `word` comes to where bash does not split it.
    pub(super) fn unsplit(&mut self, word: &ast::Word, scope: &Scope) -> Text {
        let raw = self.raw(&word.value, word.loc.as_ref(), scope);
        self.unsplit_text(raw, scope)
    }

    /// The value of an assignment that is not a list.
    pub(super) fn assigned_value(&mut self, assignment: &ast::Assignment, scope: &Scope) -> Text {
        let ast::AssignmentValue::Scalar(value) = &assignment.value else {
            return Text::One(String::new());
        };
        // The parser says where the assignment is, and not where its value is.
        let lead = match &assignment.name {
            ast::AssignmentName::VariableName(name) => name.len(),
            ast::AssignmentName::ArrayElementName(name, index) => name.len() + index.len() + 2,
        } + if assignment.append { 2 } else { 1 };
        let written = written(Some(&assignment.loc), scope, |copy| {
            copy.get(lead..) == Some(&value.value)
        });
        let raw = match written.and_then(|raw| Some((raw.at, raw.text.get(lead..)?))) {
            Some((at, text)) => Raw {
                text,
                at: at.map(|at| at + lead),
            },
            None => self.raw(&value.value, None, scope),
        };
        self.unsplit_text(raw, scope)
    }

    fn unsplit_text(&mut self, raw: Raw<'_>, scope: &Scope) -> Text {
        match self.field(raw, scope) {
            None => Text::Known(String::new()),
            Some(Text::Many | Text::Pattern(_)) => Text::One(String::new()),
            Some(text) => text,
        }
    }

    /// The text of a here-document whose expansions bash makes.
    pub(super) fn here_document(&mut self, document: &ast::IoHereDocument, scope: &Scope) -> Text {
        let text = document.doc.value.as_str();
        // The parser says where the tag is. The text starts on a line after that.
        let after = document
            .here_end
            .loc
            .as_ref()
            .map(|loc| loc.end.byte_offset);
        let at = after.zip(scope.base).and_then(|(after, base)| {
            let start = scope.text.get(after..)?.find(&format!("\n{text}"))?;
            Some(base + after + start + 1)
        });
        let mut field = Field::default();
        self.quoted_text(
            Raw { text, at },
            DoubleQuotedTextKind::HereDoc,
            &mut field,
            scope,
        );
        field.quoted = true;
        match field.finish() {
            Some(Text::Known(text)) => Text::Known(text),
            _ => Text::One(String::new()),
        }
    }

    /// The text of a word the parser found at `loc`.
    ///
    /// That is read from where it was written, because the parser's own copy
    /// leaves out comments. The copy will do when it only joined lines.
    fn raw<'b>(&mut self, copy: &'b str, loc: Option<&SourceSpan>, scope: &'b Scope) -> Raw<'b> {
        written(loc, scope, |found| found == copy).unwrap_or_else(|| {
            if copy.contains("$(") && !old_bash::agrees_without_source(&scope.text) {
                self.fail("bash 3.2 may end a substitution of it somewhere else");
            }
            Raw {
                text: copy,
                at: None,
            }
        })
    }

    /// The words a brace expression lists. `None` when there is none.
    fn spelled_out(&mut self, raw: Raw<'_>, scope: &Scope) -> Option<Vec<Text>> {
        if !raw.text.contains('{') || !(raw.text.contains(',') || raw.text.contains("..")) {
            return None;
        }
        let parts = parse_brace_expansions(raw.text, &parser_options(false)).ok()??;
        let lists = parts
            .iter()
            .any(|part| matches!(part, BraceExpressionOrText::Expr(_)));
        // Bash looks for braces only outside quotes and expansions.
        let bare: String = match parse(raw.text, &parser_options(false)) {
            Ok(pieces) => pieces
                .iter()
                .map(|piece| match &piece.piece {
                    WordPiece::Text(text) => text.as_str(),
                    _ => "_",
                })
                .collect(),
            Err(_) => raw.text.to_owned(),
        };
        let certain = only_lists(&bare);
        if !lists && (certain || !bare.contains('{')) {
            return None;
        }
        let spelled = spell_out(&parts)
            .filter(|spelled| certain && self.spend(spelled.iter().map(String::len).sum()));
        let Some(spelled) = spelled else {
            // What is inside still runs.
            self.field(raw, scope);
            return Some(vec![Text::Many]);
        };
        Some(
            spelled
                .iter()
                .filter_map(|text| self.field(Raw { text, at: None }, scope))
                .collect(),
        )
    }

    fn field(&mut self, raw: Raw<'_>, scope: &Scope) -> Option<Text> {
        self.spend(1);
        // Most words are plain, and reading those as pieces takes most of the time.
        if !raw.text.contains(['\'', '"', '\\', '$', '`', '~']) {
            let mut field = Field::default();
            field.plain(raw.text);
            return field.finish();
        }
        let mut field = Field::default();
        let Ok(pieces) = parse(raw.text, &parser_options(false)) else {
            self.fail("a word of it cannot be read");
            return Some(Text::Many);
        };
        for piece in &pieces {
            self.piece(piece, raw, false, &mut field, scope);
        }
        field.finish()
    }

    /// Read text whose quotes are somewhere else.
    fn quoted_text(
        &mut self,
        raw: Raw<'_>,
        kind: DoubleQuotedTextKind,
        field: &mut Field,
        scope: &Scope,
    ) {
        let Ok(pieces) = parse_double_quoted_text(raw.text, kind, &parser_options(false)) else {
            self.fail("a word of it cannot be read");
            return;
        };
        for piece in &pieces {
            self.piece(piece, raw, true, field, scope);
        }
    }

    fn piece(
        &mut self,
        piece: &WordPieceWithSource,
        raw: Raw<'_>,
        quoted: bool,
        field: &mut Field,
        scope: &Scope,
    ) {
        match &piece.piece {
            WordPiece::Text(text) => {
                // The parser takes an expansion it does not know for text, and bash
                // 5.3 runs `${ cmd; }`.
                let follows = raw.text.get(piece.end_index..).unwrap_or_default();
                if text == "$" && follows.starts_with(['{', '(', '[']) {
                    self.fail("it has an expansion that is not known");
                }
                if quoted {
                    field.literal(text);
                } else {
                    field.plain(text);
                }
            }
            WordPiece::SingleQuotedText(text) => field.literal(text),
            WordPiece::EscapeSequence(text) => {
                field.literal(text.strip_prefix('\\').unwrap_or(text));
            }
            WordPiece::AnsiCQuotedText(text) => {
                // To a smaller shell it is a `$` and then a string that a backslash
                // does not keep open.
                if scope.sh {
                    self.fail("it has quotes that shells read differently");
                }
                match unescaped(text) {
                    Some(text) => field.literal(&text),
                    None => field.unknown(),
                }
            }
            WordPiece::DoubleQuotedSequence(pieces) => {
                field.quoted = true;
                for piece in pieces {
                    self.piece(piece, raw, true, field, scope);
                }
            }
            // A message catalog may hold something else for it.
            WordPiece::GettextDoubleQuotedSequence(pieces) => {
                let mut hidden = Field::default();
                for piece in pieces {
                    self.piece(piece, raw, true, &mut hidden, scope);
                }
                field.many |= hidden.many;
                field.unknown();
            }
            WordPiece::TildeExpansion(TildeExpr::Home) => match self.home() {
                // The parser takes `~}` and `~:` for it too, and bash does not.
                Some(home)
                    if matches!(raw.text.as_bytes().get(piece.end_index), None | Some(b'/')) =>
                {
                    field.literal(home);
                }
                _ => field.unknown(),
            },
            WordPiece::TildeExpansion(_) => field.unknown(),
            WordPiece::CommandSubstitution(body) => {
                let start = piece.start_index + "$(".len();
                let rest = raw.text.get(start..).unwrap_or_default();
                if !old_bash::agrees(rest, body, quoted) {
                    self.fail("bash 3.2 ends a substitution of it somewhere else");
                }
                self.substitution(body, raw, start, scope);
                captured(quoted, field);
            }
            WordPiece::BackquotedCommandSubstitution(body) => {
                // Between double quotes some shells also remove the backslash here.
                if quoted
                    && (body.contains("\\\"")
                        || cfg!(target_os = "macos") && old_bash::splits(body))
                {
                    self.fail("it has quotes that shells read differently");
                }
                self.substitution(body, raw, piece.start_index + "`".len(), scope);
                captured(quoted, field);
            }
            WordPiece::ArithmeticExpression(expr) => {
                self.arithmetic(&expr.value, scope);
                field.number();
            }
            WordPiece::ParameterExpansion(expr) => {
                let source = raw
                    .text
                    .get(piece.start_index..piece.end_index)
                    .unwrap_or_default();
                self.parameter(expr, source, quoted, field, scope);
            }
        }
    }

    /// Read what a substitution runs. `start` is where it starts in `raw`.
    fn substitution(&mut self, body: &str, raw: Raw<'_>, start: usize, scope: &Scope) {
        // A backquoted command can be written with more backslashes than it has.
        let written = raw
            .text
            .get(start..)
            .is_some_and(|rest| rest.starts_with(body));
        let base = raw.at.filter(|_| written).map(|at| at + start);
        self.text(
            body,
            &Scope {
                base,
                ..scope.captured()
            },
        );
    }

    fn parameter(
        &mut self,
        expr: &ParameterExpr,
        source: &str,
        quoted: bool,
        field: &mut Field,
        scope: &Scope,
    ) {
        let mut number = false;
        let mut words: Vec<&str> = Vec::new();
        let (parameter, indirect) = match expr {
            ParameterExpr::Parameter {
                parameter,
                indirect,
            } => {
                number = self.is_numeric(parameter);
                (parameter, *indirect)
            }
            ParameterExpr::ParameterLength {
                parameter,
                indirect,
            } => {
                number = true;
                (parameter, *indirect)
            }
            ParameterExpr::UseDefaultValues {
                parameter,
                indirect,
                default_value: word,
                ..
            }
            | ParameterExpr::IndicateErrorIfNullOrUnset {
                parameter,
                indirect,
                error_message: word,
                ..
            }
            | ParameterExpr::UseAlternativeValue {
                parameter,
                indirect,
                alternative_value: word,
                ..
            }
            | ParameterExpr::RemoveSmallestSuffixPattern {
                parameter,
                indirect,
                pattern: word,
            }
            | ParameterExpr::RemoveLargestSuffixPattern {
                parameter,
                indirect,
                pattern: word,
            }
            | ParameterExpr::RemoveSmallestPrefixPattern {
                parameter,
                indirect,
                pattern: word,
            }
            | ParameterExpr::RemoveLargestPrefixPattern {
                parameter,
                indirect,
                pattern: word,
            }
            | ParameterExpr::UppercaseFirstChar {
                parameter,
                indirect,
                pattern: word,
            }
            | ParameterExpr::UppercasePattern {
                parameter,
                indirect,
                pattern: word,
            }
            | ParameterExpr::LowercaseFirstChar {
                parameter,
                indirect,
                pattern: word,
            }
            | ParameterExpr::LowercasePattern {
                parameter,
                indirect,
                pattern: word,
            } => {
                words.extend(word.as_deref());
                (parameter, *indirect)
            }
            ParameterExpr::AssignDefaultValues {
                parameter,
                indirect,
                default_value: word,
                ..
            } => {
                words.extend(word.as_deref());
                if let Parameter::Named(name) | Parameter::NamedWithIndex { name, .. } = parameter {
                    self.set(name, false);
                }
                (parameter, *indirect)
            }
            ParameterExpr::ReplaceSubstring {
                parameter,
                indirect,
                pattern,
                replacement,
                ..
            } => {
                words.push(pattern);
                words.extend(replacement.as_deref());
                (parameter, *indirect)
            }
            ParameterExpr::Substring {
                parameter,
                indirect,
                offset,
                length,
            } => {
                self.arithmetic(&offset.value, scope);
                if let Some(length) = length {
                    self.arithmetic(&length.value, scope);
                }
                (parameter, *indirect)
            }
            ParameterExpr::Transform {
                parameter,
                indirect,
                op,
            } => {
                if matches!(op, ParameterTransformOp::PromptExpand) {
                    self.fail("it expands a variable as a prompt, which bash runs as code");
                }
                (parameter, *indirect)
            }
            ParameterExpr::VariableNames { concatenate, .. }
            | ParameterExpr::MemberKeys { concatenate, .. } => {
                field.many |= !quoted || !concatenate;
                field.unknown();
                return;
            }
        };
        if indirect {
            // The name it holds may have a subscript, which bash evaluates.
            self.fail("it reads a variable named by another");
        }
        if let (ParameterExpr::Parameter { .. }, Parameter::Named(name)) = (expr, parameter)
            && name == "HOME"
            && let Some(home) = self.home().filter(|home| quoted || is_plain_path(home))
        {
            field.literal(home);
            return;
        }
        if let Parameter::NamedWithIndex { index, .. } = parameter {
            self.arithmetic(index, scope);
        }
        // Whether a single quote in there quotes anything depends on the shell.
        if quoted && !words.is_empty() && source.contains('\'') {
            self.fail("it has quotes that shells read differently");
        }
        let several = matches!(
            parameter,
            Parameter::Special(SpecialParameter::AllPositionalParameters { concatenate: false })
                | Parameter::NamedWithAllIndices {
                    concatenate: false,
                    ..
                }
        );
        let mut nested = Field::default();
        for word in words {
            // Bash substitutes a process here too, where the parser sees text.
            if word.contains("<(") || word.contains(">(") {
                self.fail("it substitutes a process inside an expansion");
            }
            let raw = Raw {
                text: word,
                at: None,
            };
            if quoted {
                let kind = DoubleQuotedTextKind::WordInDoubleQuotes;
                self.quoted_text(raw, kind, &mut nested, scope);
            } else {
                self.field(raw, scope);
            }
        }
        if number {
            field.number();
        } else {
            field.many |= several && !number || !quoted || nested.many;
            field.unknown();
        }
    }

    /// The home folder, unless the line names another.
    fn home(&self) -> Option<&'a str> {
        self.setting
            .home
            .as_deref()
            .filter(|_| !self.names.contains_key("HOME"))
    }

    /// Whether a parameter certainly holds a number.
    fn is_numeric(&self, parameter: &Parameter) -> bool {
        match parameter {
            Parameter::Special(special) => matches!(
                special,
                SpecialParameter::PositionalParameterCount
                    | SpecialParameter::LastExitStatus
                    | SpecialParameter::ProcessId
                    | SpecialParameter::LastBackgroundProcessId
            ),
            Parameter::Named(name) => self.is_numeric_name(name),
            _ => false,
        }
    }

    fn is_numeric_name(&self, name: &str) -> bool {
        if self.names.contains_key(name) {
            self.numbers.contains(name)
        } else {
            NUMBERS.contains(&name)
        }
    }

    /// Read arithmetic. Bash evaluates a variable's value there as an expression
    /// of its own, and a subscript in it runs what it substitutes, so only
    /// variables that hold a number may be in it.
    pub(super) fn arithmetic(&mut self, expr: &str, scope: &Scope) {
        const WHY: &str = "it does arithmetic on something that may not be a number";
        // The parts bash expands first, each put back as a digit when it is one.
        let mut plain = String::with_capacity(expr.len());
        if expr.contains(['$', '`', '"', '\'', '\\']) {
            let kind = DoubleQuotedTextKind::WordInDoubleQuotes;
            let Ok(pieces) = parse_double_quoted_text(expr, kind, &parser_options(false)) else {
                self.fail(WHY);
                return;
            };
            let raw = Raw {
                text: expr,
                at: None,
            };
            for piece in &pieces {
                if let WordPiece::Text(text) = &piece.piece {
                    plain.push_str(text);
                    continue;
                }
                let mut field = Field::default();
                self.piece(piece, raw, true, &mut field, scope);
                match field.finish() {
                    Some(Text::Number) => plain.push('1'),
                    _ => self.fail(WHY),
                }
            }
        } else {
            plain.push_str(expr);
        }
        let mut rest = plain.as_str();
        while let Some(first) = rest.chars().next() {
            let word = |letter: char| letter == '_' || letter.is_ascii_alphanumeric();
            if first.is_ascii_digit() {
                // `16#ff` is a number too.
                rest = rest.trim_start_matches(|letter| word(letter) || letter == '#');
            } else if word(first) {
                let end = rest.find(|letter| !word(letter)).unwrap_or(rest.len());
                let (name, after) = rest.split_at(end);
                let next = after.trim_start();
                let set = next.starts_with('=') && !next.starts_with("==");
                if !set && !self.is_numeric_name(name) {
                    self.fail(WHY);
                }
                if set || changes(next) || plain_ends_with_step(&plain, rest) {
                    self.set(name, true);
                }
                rest = after;
            } else if " \t\n+-*/%<>=!&|^~?:,()".contains(first) {
                rest = &rest[first.len_utf8()..];
            } else {
                self.fail(WHY);
                return;
            }
        }
    }

    /// Hold words bash evaluates as arithmetic after expanding them.
    pub(super) fn evaluated(&mut self, words: &[Word], scope: &Scope) {
        for word in words {
            match &word.text {
                Text::Known(text) => self.arithmetic(text, scope),
                Text::Number => {}
                _ => self.fail("it does arithmetic on something that may not be a number"),
            }
        }
    }

    /// Hold words that name variables. A subscript in one is evaluated, so only a
    /// plain name will do.
    pub(super) fn expect_names(&mut self, words: &[Word]) {
        if !words.iter().all(|word| word.known().is_some_and(is_name)) {
            self.fail("it names a variable that is not plain");
        }
    }
}

/// What is written at `loc`, when that is one word whose copy is the one
/// expected. `None` as well when it has joined lines, which a word cannot be read
/// with.
fn written<'a>(
    loc: Option<&SourceSpan>,
    scope: &'a Scope,
    expected: impl Fn(&str) -> bool,
) -> Option<Raw<'a>> {
    let loc = loc?;
    let start = loc.start.byte_offset;
    let text = scope.text.get(start..loc.end.byte_offset)?;
    if text.contains("\\\n") {
        return None;
    }
    let same = expected(text) || {
        // Comments are left out of the copy, so make one of this too.
        let tokens = uncached_tokenize_str(text, &parser_options(false).tokenizer_options());
        matches!(tokens.as_deref(), Ok([Token::Word(copy, _)]) if expected(copy))
    };
    same.then_some(Raw {
        text,
        at: scope.base.map(|base| base + start),
    })
}

/// Whether bash leaves a path as it is when a variable that holds it is not in
/// quotes.
fn is_plain_path(path: &str) -> bool {
    path.bytes()
        .all(|letter| letter.is_ascii_alphanumeric() || b"/._-".contains(&letter))
}

/// Note what a substitution puts in a word.
fn captured(quoted: bool, field: &mut Field) {
    field.many |= !quoted;
    field.unknown();
}

/// Whether an operator that starts here changes the variable before it.
fn changes(operator: &str) -> bool {
    operator.starts_with("++")
        || operator.starts_with("--")
        || operator.split_once('=').is_some_and(|(before, _)| {
            matches!(
                before,
                "+" | "-" | "*" | "/" | "%" | "<<" | ">>" | "&" | "|" | "^"
            )
        })
}

/// Whether the variable `rest` starts with has `++` or `--` in front of it.
fn plain_ends_with_step(plain: &str, rest: &str) -> bool {
    let before = plain[..plain.len() - rest.len()].trim_end();
    before.ends_with("++") || before.ends_with("--")
}

/// Whether every brace of a word has its partner, with a list between them. The
/// parser and bash pair the braces of any other in ways of their own, and a
/// sequence depends on which bash it is.
fn only_lists(text: &str) -> bool {
    let mut open: Vec<bool> = Vec::new();
    for byte in text.bytes() {
        match byte {
            b'{' => open.push(false),
            b',' => {
                if let Some(list) = open.last_mut() {
                    *list = true;
                }
            }
            b'}' if open.pop() != Some(true) => return false,
            _ => {}
        }
    }
    open.is_empty()
}

/// The words brace expressions come to, before anything else is read in them.
/// `None` when one is no list, or they are too many.
fn spell_out(parts: &[BraceExpressionOrText]) -> Option<Vec<String>> {
    let mut words = vec![String::new()];
    for part in parts {
        let endings = match part {
            BraceExpressionOrText::Text(text) => vec![text.clone()],
            BraceExpressionOrText::Expr(members) => {
                let mut endings = Vec::new();
                for member in members {
                    let BraceExpressionMember::Child(parts) = member else {
                        return None;
                    };
                    endings.extend(spell_out(parts)?);
                    if endings.len() > MOST_WORDS {
                        return None;
                    }
                }
                endings
            }
        };
        if words.len() * endings.len() > MOST_WORDS {
            return None;
        }
        words = words
            .iter()
            .flat_map(|word| endings.iter().map(move |ending| format!("{word}{ending}")))
            .collect();
    }
    Some(words)
}

/// What `$'...'` holds. `None` when shells differ on it, or when it holds a byte
/// that ends the word.
fn unescaped(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        if character != '\\' {
            out.push(character);
            continue;
        }
        let digits = |characters: &mut std::iter::Peekable<std::str::Chars<'_>>, radix, most| {
            let mut value = 0;
            let mut count = 0;
            while count < most
                && let Some(digit) = characters.peek().and_then(|digit| digit.to_digit(radix))
            {
                characters.next();
                value = value * radix + digit;
                count += 1;
            }
            // Anything else is a byte of its own, and maybe no character.
            u8::try_from(value)
                .ok()
                .filter(|byte| (1..0x80).contains(byte))
                .map(char::from)
        };
        out.push(match characters.peek()? {
            '0'..='7' => digits(&mut characters, 8, 3)?,
            'x' => {
                characters.next();
                digits(&mut characters, 16, 2)?
            }
            _ => match characters.next()? {
                'a' => '\u{7}',
                'b' => '\u{8}',
                'e' | 'E' => '\u{1b}',
                'f' => '\u{c}',
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                'v' => '\u{b}',
                quoted @ ('\\' | '\'' | '"') => quoted,
                _ => return None,
            },
        });
    }
    Some(out)
}
