use super::*;

#[test]
fn names_of_files_are_shown_as_code() {
    for (words, shown) in [
        ("Write schema.sql", "Write `schema.sql`"),
        (
            "Move it (src/store/mod.rs:12-20), then Cargo.toml.",
            "Move it (`src/store/mod.rs:12-20`), then `Cargo.toml`.",
        ),
        ("Add .env to .gitignore", "Add `.env` to `.gitignore`"),
        (
            "Empty target/ and every *.snap",
            "Empty `target/` and every `*.snap`",
        ),
        ("Keep **__init__.py**", "Keep **`__init__.py`**"),
        (
            "Change ~/.zshrc, ../lib, a/b.odd, Makefile",
            "Change `~/.zshrc`, `../lib`, `a/b.odd`, `Makefile`",
        ),
        ("Übersetze größe.md", "Übersetze `größe.md`"),
    ] {
        assert_eq!(with_files(words), shown);
    }
}

#[test]
fn other_words_stay_as_they_are() {
    for words in [
        "",
        " ",
        ". / ./ ../ ** * : .. ...",
        "Support Node.js 22.1 and .NET, e.g. and/or 1/2, i.e. TCP/IP",
        "Run /plan, read https://example.com/a.md and example.com/docs",
        "Write `schema.sql` and `cat a.md b.md`",
        "Link [notes.md](notes.md) and \\a.md *a.md*",
        "Fix a\\_b.rs at 10:30",
    ] {
        assert_eq!(with_files(words), words);
    }
}
