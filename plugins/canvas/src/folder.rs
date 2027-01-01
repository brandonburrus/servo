//! The page that a plugin brings in its own folder.

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use servo_agent_plugin_sdk::{Error, Result};

use crate::bundle::{PAGE_MOST, bundle, named, too_large};

/// The page at `page`, which is an HTML file in `folder` or a folder with an `index.html`, with
/// the files in it that it names. Everything has to be in `folder`, also what a link leads to.
///
/// # Errors
///
/// A file is missing, outside of `folder`, or too large, or the page is not text.
pub fn page_in(folder: &Path, page: &str) -> Result<String> {
    let folder = fs::canonicalize(folder)
        .map_err(|error| Error::Invalid(format!("{}: {error}", folder.display())))?;
    let inside = |path: PathBuf, called: &str| {
        let path = fs::canonicalize(path)
            .map_err(|error| Error::Invalid(format!("the page {called}: {error}")))?;
        if !path.starts_with(&folder) {
            let why = format!("the page {called} is outside of the folder of the plugin");
            return Err(Error::Invalid(why));
        }
        Ok(path)
    };
    let mut file = inside(folder.join(page), page)?;
    if file.is_dir() {
        file = inside(file.join("index.html"), &format!("{page}/index.html"))?;
    }
    let mut left = PAGE_MOST;
    let mut read = |path: &Path, called: &str| {
        let mut bytes = Vec::new();
        fs::File::open(path)
            .and_then(|held| held.take(left as u64 + 1).read_to_end(&mut bytes))
            .map_err(|error| Error::Invalid(format!("the page {called}: {error}")))?;
        left = left.checked_sub(bytes.len()).ok_or_else(too_large)?;
        Ok::<_, Error>(bytes)
    };
    let html = String::from_utf8(read(&file, page)?)
        .map_err(|_| Error::Invalid(format!("the page {page} is not text in UTF-8")))?;
    let beside = file.parent().unwrap_or(&folder);
    let mut files = Vec::new();
    for it in named(&html) {
        let path = inside(beside.join(&it.file), &it.file)?;
        let bytes = read(&path, &it.file)?;
        files.push((it, bytes));
    }
    bundle(&html, files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_has_what_it_names_and_nothing_from_outside() {
        let temp = tempfile::tempdir().unwrap();
        let plugin = temp.path().join("plugin");
        fs::create_dir_all(plugin.join("board")).unwrap();
        fs::write(plugin.join("board/a.js"), "const a = 1;").unwrap();
        let html = "<script src=\"a.js\"></script>";
        fs::write(plugin.join("board/index.html"), html).unwrap();
        let page = page_in(&plugin, "./board").unwrap();
        assert!(page.contains("const a = 1;"), "{page}");
        assert_eq!(page_in(&plugin, "board/index.html").unwrap(), page);

        fs::write(temp.path().join("out.js"), "secret").unwrap();
        std::os::unix::fs::symlink(temp.path().join("out.js"), plugin.join("b.js")).unwrap();
        for file in ["../out.js", "b.js"] {
            let html = format!("<script src=\"{file}\"></script>");
            fs::write(plugin.join("page.html"), html).unwrap();
            let refused = page_in(&plugin, "page.html").unwrap_err();
            assert!(refused.message().contains("outside"), "{refused:?}");
        }
        assert!(page_in(&plugin, "..").is_err());
        assert!(page_in(&plugin, "none.html").is_err());
        fs::write(plugin.join("page.html"), [0xff, 0xfe]).unwrap();
        assert!(page_in(&plugin, "page.html").is_err());
        let large = fs::File::create(plugin.join("page.html")).unwrap();
        large.set_len(PAGE_MOST as u64 + 1).unwrap();
        assert!(page_in(&plugin, "page.html").is_err());
    }
}
