//! One file of a page and what it names beside it: pictures, styles, and scripts are put into
//! the page, because a page reaches nothing once it is shown.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use servo_agent_plugin_sdk::{Error, Result};

/// The most that a page is with everything in it.
pub(crate) const PAGE_MOST: usize = 10 * 1024 * 1024;

/// A tag of the page that names a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Named {
    /// Where the tag is, in bytes. For a script it goes to the end of `</script>`.
    start: usize,
    end: usize,
    kind: Kind,
    /// The file, as the page names it, without what comes after `?` or `#`.
    pub(crate) file: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    Script,
    Module,
    /// One that runs when the page is there, which only a script in a file can say.
    LaterScript,
    Style,
    /// Only the address is replaced.
    Picture,
}

/// A tag, and its attributes with where each value is.
struct Tag<'a> {
    name: String,
    attributes: Vec<(String, &'a str, usize)>,
    end: usize,
}

impl<'a> Tag<'a> {
    /// The tag that begins at `start`, where a `<` is.
    fn at(html: &'a str, start: usize) -> Option<Self> {
        let bytes = html.as_bytes();
        let mut at = start + 1;
        let from = at;
        while bytes.get(at).is_some_and(u8::is_ascii_alphanumeric) {
            at += 1;
        }
        if at == from {
            return None;
        }
        let name = html[from..at].to_ascii_lowercase();
        let mut attributes = Vec::new();
        loop {
            while bytes
                .get(at)
                .is_some_and(|it| it.is_ascii_whitespace() || *it == b'/')
            {
                at += 1;
            }
            match bytes.get(at)? {
                b'>' => {
                    let end = at + 1;
                    return Some(Self {
                        name,
                        attributes,
                        end,
                    });
                }
                _ => {
                    let from = at;
                    // A name can begin with what ends one.
                    at += 1;
                    while bytes
                        .get(at)
                        .is_some_and(|it| !it.is_ascii_whitespace() && !b"/>=".contains(it))
                    {
                        at += 1;
                    }
                    let attribute = html.get(from..at)?.to_ascii_lowercase();
                    let mut after = at;
                    while bytes.get(after).is_some_and(u8::is_ascii_whitespace) {
                        after += 1;
                    }
                    if bytes.get(after) != Some(&b'=') {
                        attributes.push((attribute, "", at));
                        continue;
                    }
                    at = after + 1;
                    while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
                        at += 1;
                    }
                    let quote = *bytes.get(at)?;
                    let (from, to, next) = if quote == b'"' || quote == b'\'' {
                        let length = bytes[at + 1..].iter().position(|it| *it == quote)?;
                        (at + 1, at + 1 + length, at + length + 2)
                    } else {
                        let rest = &bytes[at..];
                        let is_end = |it: &u8| it.is_ascii_whitespace() || *it == b'>';
                        let length = rest.iter().position(is_end)?;
                        (at, at + length, at + length)
                    };
                    attributes.push((attribute, html.get(from..to)?, from));
                    at = next;
                }
            }
        }
    }

    fn value(&self, name: &str) -> Option<(&'a str, usize)> {
        let found = self.attributes.iter().find(|(it, ..)| it == name);
        found.map(|(_, value, at)| (*value, *at))
    }
}

/// Where the next `</name` is from `at` on.
fn ending(html: &str, name: &str, at: usize) -> Option<usize> {
    let mut from = at;
    loop {
        let start = from + html.get(from..)?.find("</")?;
        let called = html.as_bytes().get(start + 2..start + 2 + name.len())?;
        if called.eq_ignore_ascii_case(name.as_bytes()) {
            return Some(start);
        }
        from = start + 2;
    }
}

/// The end of the tag `</name>` that is next from `at` on.
fn closing(html: &str, name: &str, at: usize) -> Option<usize> {
    let start = ending(html, name, at)?;
    Some(start + html[start..].find('>')? + 1)
}

/// The file that `address` names beside the page, or `None` for one that is somewhere else.
fn beside(address: &str) -> Option<String> {
    let address = address.trim();
    let address = &address[..address.find(['?', '#']).unwrap_or(address.len())];
    let has_scheme = address
        .split_once(':')
        .is_some_and(|(scheme, _)| !scheme.contains('/'));
    (!address.is_empty() && !has_scheme && !address.starts_with('/')).then(|| decoded(address))
}

/// `%20` and its like, as an address writes a space.
fn decoded(address: &str) -> String {
    let bytes = address.as_bytes();
    let mut text = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while let Some(byte) = bytes.get(at) {
        let code = (*byte == b'%')
            .then(|| address.get(at + 1..at + 3))
            .flatten()
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        text.push(code.unwrap_or(*byte));
        at += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8(text).unwrap_or_else(|_| address.to_owned())
}

/// What `html` names beside it, in its order.
pub(crate) fn named(html: &str) -> Vec<Named> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(next) = html[at..].find('<') {
        let start = at + next;
        if html[start..].starts_with("<!--") {
            at = html[start..]
                .find("-->")
                .map_or(html.len(), |end| start + end + 3);
            continue;
        }
        let Some(tag) = Tag::at(html, start) else {
            at = start + 1;
            continue;
        };
        at = tag.end;
        match tag.name.as_str() {
            "script" => {
                let Some(end) = closing(html, "script", tag.end) else {
                    return found;
                };
                at = end;
                if let Some(file) = tag.value("src").and_then(|(it, _)| beside(it)) {
                    let is_module = tag
                        .value("type")
                        .is_some_and(|(it, _)| it.eq_ignore_ascii_case("module"));
                    let is_later = tag.value("defer").or(tag.value("async")).is_some();
                    let kind = match (is_module, is_later) {
                        (true, _) => Kind::Module,
                        (false, true) => Kind::LaterScript,
                        (false, false) => Kind::Script,
                    };
                    found.push(Named {
                        start,
                        end,
                        kind,
                        file,
                    });
                }
            }
            "style" | "textarea" | "title" => {
                at = closing(html, &tag.name, tag.end).unwrap_or(html.len());
            }
            "link" => {
                let is_style = tag.value("rel").is_some_and(|(rel, _)| {
                    rel.split_ascii_whitespace()
                        .any(|it| it.eq_ignore_ascii_case("stylesheet"))
                });
                let file = tag.value("href").and_then(|(it, _)| beside(it));
                if let Some(file) = file.filter(|_| is_style) {
                    found.push(Named {
                        start,
                        end: tag.end,
                        kind: Kind::Style,
                        file,
                    });
                }
            }
            "img" | "source" | "audio" | "video" => {
                if let Some((address, from)) = tag.value("src")
                    && let Some(file) = beside(address)
                {
                    found.push(Named {
                        start: from,
                        end: from + address.len(),
                        kind: Kind::Picture,
                        file,
                    });
                }
            }
            _ => {}
        }
    }
    found
}

fn type_of(file: &str) -> Option<&'static str> {
    let ending = file.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ending.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => return None,
    })
}

/// Text of `file`, which a page can only hold as such.
fn text(file: &str, bytes: Vec<u8>) -> Result<String> {
    String::from_utf8(bytes).map_err(|_| Error::Invalid(format!("{file} is not text in UTF-8")))
}

/// `script` without what would end it in a page. To JavaScript it is the same.
fn unended(script: &str) -> String {
    let mut whole = String::with_capacity(script.len());
    let mut at = 0;
    while let Some(start) = ending(script, "script", at) {
        whole.push_str(&script[at..start]);
        whole.push_str("<\\/");
        at = start + 2;
    }
    whole.push_str(&script[at..]);
    whole
}

/// `html` with each of `files` in it, which are what [`named`] found and what they hold.
pub(crate) fn bundle(html: &str, files: Vec<(Named, Vec<u8>)>) -> Result<String> {
    let mut page = String::with_capacity(html.len());
    let mut later = String::new();
    let mut at = 0;
    for (named, bytes) in files {
        page.push_str(&html[at..named.start]);
        at = named.end;
        match named.kind {
            Kind::Script | Kind::Module | Kind::LaterScript => {
                let script = unended(&text(&named.file, bytes)?);
                let (to, tag) = match named.kind {
                    Kind::Module => (&mut page, "<script type=\"module\">"),
                    Kind::LaterScript => (&mut later, "<script>"),
                    _ => (&mut page, "<script>"),
                };
                for part in [tag, &script, "</script>"] {
                    to.push_str(part);
                }
            }
            Kind::Style => {
                let style = text(&named.file, bytes)?;
                if style.to_ascii_lowercase().contains("</style") {
                    return Err(Error::Invalid(format!("{} is no stylesheet", named.file)));
                }
                page.push_str("<style>");
                page.push_str(&style);
                page.push_str("</style>");
            }
            Kind::Picture => {
                let kind = type_of(&named.file).ok_or_else(|| {
                    Error::Invalid(format!("{} is no picture, sound, or film", named.file))
                })?;
                page.push_str(&format!("data:{kind};base64,{}", STANDARD.encode(bytes)));
            }
        }
        if page.len() + later.len() > PAGE_MOST {
            return Err(too_large());
        }
    }
    page.push_str(&html[at..]);
    page.push_str(&later);
    if page.len() > PAGE_MOST {
        return Err(too_large());
    }
    Ok(page)
}

/// What the page calls itself.
pub(crate) fn title_of(html: &str) -> Option<String> {
    // Only the letters of ASCII change, so each place is the same in both.
    let start = html.to_ascii_lowercase().find("<title")?;
    let from = Tag::at(html, start).filter(|tag| tag.name == "title")?.end;
    let title = &html[from..ending(html, "title", from)?];
    let plain = title
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"");
    Some(plain.replace("&amp;", "&").trim().to_owned()).filter(|it| !it.is_empty())
}

pub(crate) fn too_large() -> Error {
    Error::Invalid("the page is over 10 MB with everything in it".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(html: &str) -> Vec<String> {
        named(html).into_iter().map(|it| it.file).collect()
    }

    fn bundled(html: &str, holds: &str) -> String {
        let files = named(html).into_iter();
        let files = files.map(|it| (it, holds.as_bytes().to_vec())).collect();
        bundle(html, files).expect("a page")
    }

    #[test]
    fn what_a_page_names_beside_it_is_found() {
        let html = r#"<!-- <img src="no.png"> --><LINK rel="x stylesheet" href=a.css>
            <link rel=icon href=b.ico><img alt="a > b" src='my%20pic.png?v=2'>
            <script>"<img src=no2.png>"</script><script src="lib/a.js"></script >
            <style>p::before{content:"<img src=no3.png>"}</style>
            <img src="data:image/png;base64,AA"><img src="https://x.example/a.png"><img src="/etc/a.png">
            <a href="c.html">a < b</a><img src=""><video src=v.mp4></video>"#;
        assert_eq!(files(html), ["a.css", "my pic.png", "lib/a.js", "v.mp4"]);
    }

    #[test]
    fn a_page_that_ends_in_the_middle_is_no_problem() {
        for html in [
            "<",
            "<img",
            "<img src=",
            "<img src=\"a",
            "<script src=a.js>",
            "<!--",
            "<é src=a>",
            "<img é=\"ü\" src=a.png",
        ] {
            assert_eq!(files(html), Vec::<String>::new(), "{html}");
        }
    }

    #[test]
    fn files_are_put_where_they_were_named() {
        assert_eq!(
            bundled("a<script src=x.js></script>b", "1</script>2"),
            "a<script>1<\\/script>2</script>b"
        );
        assert_eq!(
            bundled("<script type=module src=x.js></script>", "1"),
            "<script type=\"module\">1</script>"
        );
        assert_eq!(
            bundled("<script defer src=x.js></script><p>a</p>", "1"),
            "<p>a</p><script>1</script>"
        );
        assert_eq!(
            bundled("<link href=x.css rel=stylesheet>é", "p{}"),
            "<style>p{}</style>é"
        );
        assert_eq!(
            bundled("<img src='x.png' alt=a>", "hi"),
            "<img src='data:image/png;base64,aGk=' alt=a>"
        );
    }

    #[test]
    fn a_page_says_what_it_is_called() {
        let of = |html: &str| title_of(html);
        assert_eq!(
            of("<p>é<TITLE> A &amp; B </Title>").as_deref(),
            Some("A & B")
        );
        for html in [
            "",
            "<title></title>",
            "<title>a",
            "<title",
            "<titles>a</titles>",
        ] {
            assert_eq!(of(html), None, "{html}");
        }
    }

    #[test]
    fn what_cannot_be_in_a_page_is_refused() {
        let refused = |html: &str, holds: &[u8]| {
            let files = named(html).into_iter().map(|it| (it, holds.to_vec()));
            let error = bundle(html, files.collect()).expect_err("it is refused");
            error.message().to_owned()
        };
        assert_eq!(
            refused("<script src=x.js></script>", b"\xff"),
            "x.js is not text in UTF-8"
        );
        assert_eq!(
            refused("<link rel=stylesheet href=x.css>", b"</STYLE>"),
            "x.css is no stylesheet"
        );
        assert!(refused("<img src=x.exe>", b"").contains("is no picture"));
        let large = vec![b'a'; PAGE_MOST];
        assert!(refused("<img src=x.png>", &large).contains("over 10 MB"));
    }
}
