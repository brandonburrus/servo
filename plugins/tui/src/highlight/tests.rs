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

/// A resumed highlighter matches reading the whole source in one go, including
/// a state cloned to preview a line that is still being written.
#[test]
fn a_highlighter_can_resume_after_a_checkpoint() {
    let source: Vec<String> = [
        "fn main() {",
        "    let text = \"still open",
        "    let more = 1;",
        "}\", value);",
        "}",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let set = syntaxes();
    let whole = lines(set, "rust", &source);
    let mut first = Highlighter::new(set, "rust");
    let mut second = Highlighter::new(set, "rust");
    let mut resumed = Vec::new();
    for (index, line) in source.iter().enumerate() {
        if index == 2 {
            let mut preview = first.clone();
            let _ = preview.line(line, set);
            first = second.clone();
        }
        let styled = first.line(line, set);
        if index < 2 {
            let _ = second.line(line, set);
        }
        resumed.push(styled);
    }
    assert_eq!(resumed, whole);

    // Every checkpoint in the block has to land on the same answer.
    for split in 0..source.len() {
        let mut prefix = Highlighter::new(set, "rust");
        for line in &source[..split] {
            let _ = prefix.line(line, set);
        }
        let mut tail = Vec::new();
        for line in &source[split..] {
            tail.push(prefix.line(line, set));
        }
        assert_eq!(tail, whole[split..], "checkpoint at {split}");
    }
}

/// A diff is coloured by the line: no word on it is read as code.
#[test]
fn a_diff_colours_whole_lines_as_added_or_removed() {
    let diff = "\
diff --git a/x.rs b/x.rs
index 1111111..2222222 100644
--- a/x.rs
+++ b/x.rs
@@ -1,2 +1,2 @@
 fn keep() {}
-let old_name = 1;
--- an SQL comment that was removed
+let new_name = 2;
+++counter;";
    for language in ["diff", "patch"] {
        let got: Vec<(String, Group)> = tokens(language, diff)
            .into_iter()
            .map(|token| (token.text, token.group))
            .collect();
        let want = [
            ("diff --git a/x.rs b/x.rs", Group::PreProc),
            ("index 1111111..2222222 100644", Group::PreProc),
            ("--- a/x.rs", Group::PreProc),
            ("+++ b/x.rs", Group::PreProc),
            ("@@ -1,2 +1,2 @@", Group::Type),
            (" fn keep() {}", Group::Normal),
            ("-let old_name = 1;", Group::Error),
            ("--- an SQL comment that was removed", Group::Error),
            ("+let new_name = 2;", Group::Variable),
            ("+++counter;", Group::Variable),
        ]
        .map(|(text, group)| (text.to_owned(), group));
        assert_eq!(got, want, "{language}");
    }
}

/// A fence with no header and no hunk line, as a model often writes one, still
/// colours what was added and removed.
#[test]
fn a_bare_diff_colours_its_lines() {
    assert_group("diff", "-before", "-before", Group::Error);
    assert_group("diff", "+after", "+after", Group::Variable);
    assert_group("diff", "unchanged words", "unchanged words", Group::Normal);
    assert!(tokens("diff", "\n").is_empty());
}

/// The samples that the Mac app's own highlighter is held to, in
/// `app/page/test/code-colors/`: under each line of code, one letter for the
/// group of each character. With `UPDATE_CODE_COLORS=1` they are written anew.
#[test]
fn the_samples_of_the_app_have_these_colours() {
    let folder =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../app/page/test/code-colors/");
    let samples: Vec<_> = std::fs::read_dir(&folder)
        .expect("the samples are there")
        .map(|entry| entry.expect("a sample").path())
        .collect();
    assert!(samples.len() > 20, "{samples:?}");
    let update = std::env::var_os("UPDATE_CODE_COLORS").is_some();
    // Each grammar is made ready on first use, which takes most of the time.
    std::thread::scope(|scope| {
        for path in &samples {
            scope.spawn(move || {
                let kept = std::fs::read_to_string(path).expect("a sample is text");
                let language = path.file_stem().and_then(|stem| stem.to_str());
                let source: Vec<String> = kept.lines().step_by(2).map(str::to_owned).collect();
                let marked = lines(syntaxes(), language.expect("a name"), &source);
                let mut seen = String::new();
                for (line, runs) in source.iter().zip(marked) {
                    let letters = runs.expect("the grammar parses every line");
                    let letters: String = letters.iter().flat_map(letters_of).collect();
                    seen.push_str(&format!("{line}\n{}\n", letters.trim_end()));
                }
                if update {
                    std::fs::write(path, seen).expect("the sample is written");
                } else {
                    assert_eq!(kept, seen, "{}", path.display());
                }
            });
        }
    });
}

fn letters_of(run: &Styled) -> impl Iterator<Item = char> + '_ {
    let letter = match run.group {
        Group::Keyword => 'k',
        Group::String => 's',
        Group::Function => 'f',
        Group::Variable => 'v',
        Group::Comment => 'c',
        Group::Delimiter => '.',
        // Both have the same tone.
        Group::Type | Group::Regex => 't',
        Group::Constant => 'n',
        Group::Special => 'x',
        Group::PreProc => 'q',
        Group::Error => 'e',
        Group::Title => 'h',
        Group::Normal => '-',
    };
    run.text
        .chars()
        .map(move |ch| if ch.is_whitespace() { ch } else { letter })
}
