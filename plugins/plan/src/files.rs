//! Names of files in the words of a task, which are shown as code.

/// What the name of a file ends with. One that isn't here needs a folder before it.
const ENDINGS: [&str; 62] = [
    "bash", "c", "cc", "cfg", "cjs", "conf", "cpp", "cs", "css", "csv", "env", "fish", "gif", "go",
    "gradle", "graphql", "h", "hpp", "html", "ini", "ipynb", "java", "jpeg", "jpg", "js", "json",
    "jsonc", "jsonl", "jsx", "kt", "lock", "log", "lua", "md", "mdx", "mjs", "pdf", "php", "png",
    "proto", "ps1", "py", "rb", "rs", "scss", "sh", "snap", "sql", "sqlite", "svelte", "svg",
    "swift", "tf", "toml", "ts", "tsx", "txt", "vue", "wasm", "xml", "yaml", "yml",
];

/// Files that have no ending.
const WHOLE: [&str; 4] = ["Dockerfile", "Justfile", "Makefile", "Procfile"];

/// `words` with each name of a file in backticks, unless it is in some already. Whoever draws
/// them gives it the look of inline code.
pub(crate) fn with_files(words: &str) -> String {
    let mut out = String::with_capacity(words.len());
    let mut in_code = false;
    for piece in words.split_inclusive(' ') {
        let ticks = piece.matches('`').count();
        let name = match in_code || ticks > 0 {
            true => None,
            false => name_in(piece),
        };
        in_code ^= ticks % 2 == 1;
        match name.and_then(|name| piece.split_once(name).map(|around| (name, around))) {
            Some((name, (before, after))) => {
                out.extend([before, "`", name, "`", after]);
            }
            None => out.push_str(piece),
        }
    }
    out
}

/// The name of a file that `piece` is, apart from the punctuation around it.
fn name_in(piece: &str) -> Option<&str> {
    let name = piece
        .trim_start_matches(['(', '"', '\''])
        .trim_end_matches([' ', ')', '"', '\'', ',', '.', ':', ';', '!', '?']);
    // Emphasis around it stays outside.
    let name = match name.strip_prefix("**") {
        Some(inner) => inner.strip_suffix("**")?,
        None => name,
    };
    let is_plain = |letter: char| letter.is_alphanumeric() || "._-/~*@+:".contains(letter);
    if name.ends_with('*') || name.contains("//") || !name.chars().all(is_plain) {
        return None;
    }
    // A line in it can follow, as in `src/main.rs:12`.
    let (path, place) = name.split_once(':').unwrap_or((name, ""));
    let counts = |letter: char| letter.is_ascii_digit() || matches!(letter, ':' | '-');
    (place.chars().all(counts) && is_file(path)).then_some(name)
}

fn is_file(path: &str) -> bool {
    let (folder, file) = match path.rsplit_once('/') {
        Some((folder, file)) => (Some(folder), file),
        None => (None, path),
    };
    if file.is_empty() {
        return folder.is_some_and(|folder| folder.contains(char::is_alphanumeric));
    }
    if WHOLE.contains(&file) {
        return true;
    }
    let Some((stem, ending)) = file.rsplit_once('.') else {
        return ["./", "../", "~/"]
            .iter()
            .any(|start| path.starts_with(start));
    };
    if stem.is_empty() {
        // `.env` and `.gitignore`, but not `.NET`.
        return ending.len() > 1
            && ending
                .chars()
                .all(|letter| matches!(letter, 'a'..='z' | '-'));
    }
    // `Node.js` is no file.
    let is_product = ending == "js" && stem.starts_with(char::is_uppercase);
    match folder {
        Some(_) => {
            ending.starts_with(|letter: char| letter.is_ascii_alphabetic())
                && ending.len() <= 10
                && ending.chars().all(|letter| letter.is_ascii_alphanumeric())
        }
        None => ENDINGS.contains(&ending) && !is_product,
    }
}

#[cfg(test)]
mod tests;
