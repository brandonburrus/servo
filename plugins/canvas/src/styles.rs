//! The styles that make a page look like the app. Each canvas has its own copy, so a later
//! version of them changes no page that is there already.

use std::sync::LazyLock;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

const CSS: &str = include_str!("../style/servo.css");

/// The fonts, cut down to the letters of western languages. They are in the styles, because a
/// page reaches no file.
const FONTS: [(&str, &[u8]); 2] = [
    ("geist.woff2", include_bytes!("../style/geist.woff2")),
    ("mono.woff2", include_bytes!("../style/mono.woff2")),
];

static STYLES: LazyLock<String> = LazyLock::new(|| {
    FONTS.into_iter().fold(CSS.to_owned(), |css, (file, font)| {
        let held = format!("url(data:font/woff2;base64,{})", STANDARD.encode(font));
        css.replace(&format!("url({file})"), &held)
    })
});

/// The styles as they are now.
pub(crate) fn styles() -> &'static str {
    &STYLES
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_reach_for_nothing() {
        let mut rest = styles();
        let mut fonts = 0;
        while let Some(at) = rest.find("url(") {
            rest = rest[at + 4..].trim_start_matches('"');
            assert!(rest.starts_with("data:"), "{}", &rest[..40]);
            fonts += usize::from(rest.starts_with("data:font/woff2"));
        }
        assert_eq!(fonts, 2);
        assert!(!styles().contains("</"), "it would end its tag");
    }
}
