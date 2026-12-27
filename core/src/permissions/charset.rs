//! The character set that `bash` reads text by.
//!
//! In some of them the second byte of a letter is that of a backslash or a quote, so `bash`
//! can see a quote end where this crate, which reads UTF-8, sees it go on.

/// Whether setting `name` to `value`, as far as that is known, can have `bash` read text by
/// another character set than UTF-8 or one that has no letters of several bytes.
pub(crate) fn changes(name: &str, value: Option<&str>) -> bool {
    match name {
        // It says where the character sets are, and one there can have any name.
        "LOCPATH" => true,
        "LC_ALL" | "LC_CTYPE" | "LANG" => !value.is_some_and(is_plain),
        _ => false,
    }
}

fn is_plain(locale: &str) -> bool {
    let locale = locale.split('@').next().unwrap_or_default();
    let charset = locale.split_once('.').map(|(_, charset)| charset);
    matches!(locale, "" | "C" | "POSIX")
        || charset.is_some_and(|charset| {
            charset.eq_ignore_ascii_case("UTF-8") || charset.eq_ignore_ascii_case("utf8")
        })
}
