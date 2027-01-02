//! What is kept of a session's canvases, in the folder that this plugin has there. Commands
//! cannot write to it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::protocol::connection::{CanvasFacts, CanvasKind};
use servo_agent_plugin_sdk::{Error, Result};

use crate::sites::SITES_MOST;

/// How many versions of a page are kept.
const VERSIONS_MOST: usize = 10;

/// How much all pages of a session are together. The oldest versions go first.
const PAGES_MOST: u64 = 100 * 1024 * 1024;

/// The most that one page keeps for itself.
const SAVED_MOST: usize = 1024 * 1024;

/// The most that one diagram is, with its text.
const DRAWING_MOST: usize = 1024 * 1024;

/// How many diagrams are kept for a canvas, and how much they are together. The oldest go first.
const DRAWINGS_MOST: usize = 100;
const DRAWN_MOST: usize = 4 * 1024 * 1024;

/// What the styles of a canvas are at most.
const STYLES_MOST: u64 = 1024 * 1024;

/// What the list is at most, with what the pages keep.
const LIST_MOST: u64 = 64 * 1024 * 1024;

/// One canvas that was shown.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Kept {
    pub(crate) name: String,
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) kind: CanvasKind,
    pub(crate) version: u64,
    /// The versions of a page that are still here with their sizes, oldest first.
    #[serde(default)]
    pub(crate) versions: Vec<(u64, u64)>,
    /// Those of them that have the styles that are kept for it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    styled: Vec<u64>,
    #[serde(default)]
    pub(crate) is_open: bool,
    /// The icon that the model gave it, or its plugin when it was opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) icon: Option<String>,
    /// The one that the owner chose, which stays whatever the others say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) own_icon: Option<String>,
    /// What its page keeps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) saved: Option<Value>,
    /// What the plugin of a canvas gave it to show last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) data: Option<Value>,
    /// What the canvas of a plugin was opened with last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) input: Option<Value>,
    /// The sites that the owner lets its page load from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) sites: Vec<String>,
    /// Whether its page comes from a server of its plugin, which is another one each time.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) is_live: bool,
}

impl Kept {
    /// Take its oldest version away, and answer which that was and how large.
    fn oldest_goes(&mut self) -> (u64, u64) {
        let gone = self.versions.remove(0);
        self.styled.retain(|it| *it != gone.0);
        gone
    }

    pub(crate) fn facts(&self) -> CanvasFacts {
        let mut facts = CanvasFacts::default();
        facts.name.clone_from(&self.name);
        facts.title.clone_from(&self.title);
        facts.kind = self.kind;
        facts.has_own_icon = self.own_icon.is_some();
        facts.icon = self.own_icon.clone().or_else(|| self.icon.clone());
        facts.version = self.version;
        facts.versions = self.versions.iter().map(|(version, _)| *version).collect();
        facts.is_open = self.is_open;
        facts.sites.clone_from(&self.sites);
        facts
    }
}

/// The canvases of one session, in the order they were first shown.
#[derive(Debug)]
pub(crate) struct Store {
    folder: PathBuf,
    all: Vec<Kept>,
}

fn cannot(what: &str) -> impl Fn(io::Error) -> Error {
    move |error| Error::Other(format!("{what}: {error}"))
}

impl Store {
    pub(crate) fn open(folder: PathBuf) -> Result<Self> {
        let all = files::read_json(&folder.join("canvases.json"), LIST_MOST)
            .map_err(cannot("the canvases of this session cannot be read"))?;
        let all = all.unwrap_or_default();
        Ok(Self { folder, all })
    }

    pub(crate) fn all(&self) -> &[Kept] {
        &self.all
    }

    pub(crate) fn get(&self, name: &str) -> Option<&Kept> {
        self.all.iter().find(|it| it.name == name)
    }

    fn page(&self, name: &str, version: u64) -> PathBuf {
        self.folder.join(name).join(format!("{version}.html"))
    }

    fn write(&self, all: &[Kept]) -> Result<()> {
        let not_kept = "the canvases of this session cannot be kept";
        files::private_dir(&self.folder).map_err(cannot(not_kept))?;
        let text = serde_json::to_vec(all).map_err(|error| Error::Other(error.to_string()))?;
        files::replace(&self.folder.join("canvases.json"), &text).map_err(cannot(not_kept))
    }

    /// Change the one called `name`, which is added when it is new.
    pub(crate) fn change(&mut self, name: &str, change: impl FnOnce(&mut Kept)) -> Result<()> {
        let mut all = self.all.clone();
        let at = all.iter().position(|it| it.name == name);
        let at = at.unwrap_or_else(|| {
            all.push(Kept {
                name: name.to_owned(),
                ..Kept::default()
            });
            all.len() - 1
        });
        change(&mut all[at]);
        self.write(&all)?;
        self.all = all;
        Ok(())
    }

    /// Keep `html` as the next version of the page `name`, and answer which that is. It has the
    /// styles of the versions before it, or else `styles`, or none when those are not given.
    pub(crate) fn add(
        &mut self,
        name: &str,
        title: &str,
        html: &str,
        styles: Option<&str>,
    ) -> Result<u64> {
        let version = self.get(name).map_or(0, |it| it.version) + 1;
        let file = self.page(name, version);
        let not_kept = "the page cannot be kept";
        for folder in [Some(self.folder.as_path()), file.parent()] {
            files::private_dir(folder.expect("it is in a folder")).map_err(cannot(not_kept))?;
        }
        files::replace(&file, html.as_bytes()).map_err(cannot(not_kept))?;
        if let Some(styles) = styles
            && self.styles(name)?.is_none()
        {
            files::replace(&self.beside(name, "servo.css"), styles.as_bytes())
                .map_err(cannot(not_kept))?;
        }
        let before: u64 = self
            .all
            .iter()
            .flat_map(|it| &it.versions)
            .map(|it| it.1)
            .sum();
        let mut over = (before + html.len() as u64).saturating_sub(PAGES_MOST);
        let mut gone = Vec::new();
        self.change(name, |it| {
            title.clone_into(&mut it.title);
            it.kind = CanvasKind::Page;
            it.version = version;
            it.is_open = true;
            it.versions.push((version, html.len() as u64));
            it.styled.extend(styles.map(|_| version));
            while it.versions.len() > VERSIONS_MOST {
                let (version, size) = it.oldest_goes();
                over = over.saturating_sub(size);
                gone.push((name.to_owned(), version));
            }
        })?;
        // The newest version of each page stays, whatever its size.
        for at in 0..self.all.len() {
            while over > 0 && self.all[at].versions.len() > 1 {
                let name = self.all[at].name.clone();
                self.change(&name, |it| {
                    let (version, size) = it.oldest_goes();
                    over = over.saturating_sub(size);
                    gone.push((name.clone(), version));
                })?;
            }
        }
        for (name, version) in gone {
            let _ = fs::remove_file(self.page(&name, version));
        }
        Ok(version)
    }

    /// The page `name` as it is, or as it was in `version`.
    pub(crate) fn html(&self, name: &str, version: u64) -> Result<String> {
        let most = crate::bundle::PAGE_MOST as u64;
        let html = files::read_text(&self.page(name, version), most)
            .map_err(cannot("the page cannot be read"))?;
        html.ok_or_else(|| Error::Invalid(format!("{name} has no version {version} any more")))
    }

    fn beside(&self, name: &str, file: &str) -> PathBuf {
        self.folder.join(name).join(file)
    }

    /// The styles that are kept for the canvas `name`.
    pub(crate) fn styles(&self, name: &str) -> Result<Option<String>> {
        files::read_text(&self.beside(name, "servo.css"), STYLES_MOST)
            .map_err(cannot("the styles of the canvas cannot be read"))
    }

    /// Those that the page `name` has in `version`.
    pub(crate) fn styles_of(&self, name: &str, version: u64) -> Result<Option<String>> {
        match self
            .get(name)
            .is_some_and(|it| it.styled.contains(&version))
        {
            true => self.styles(name),
            false => Ok(None),
        }
    }

    /// The diagrams that were drawn for `name`, each with its text, the oldest first.
    pub(crate) fn drawings(&self, name: &str) -> Result<Vec<(String, String)>> {
        let all = files::read_json(&self.beside(name, "drawings.json"), LIST_MOST)
            .map_err(cannot("the diagrams of the canvas cannot be read"))?;
        Ok(all.unwrap_or_default())
    }

    /// Keep `svg` as what `text` is drawn as for `name`.
    pub(crate) fn keep_drawing(&self, name: &str, text: String, svg: String) -> Result<()> {
        if text.len() + svg.len() > DRAWING_MOST {
            return Err(Error::Invalid("a diagram is at most 1 MB".to_owned()));
        }
        let mut all = self.drawings(name)?;
        all.retain(|(it, _)| *it != text);
        all.push((text, svg));
        let size = |all: &[(String, String)]| -> usize {
            all.iter().map(|(text, svg)| text.len() + svg.len()).sum()
        };
        while all.len() > DRAWINGS_MOST || size(&all) > DRAWN_MOST {
            all.remove(0);
        }
        let not_kept = "the diagram cannot be kept";
        for folder in [self.folder.clone(), self.folder.join(name)] {
            files::private_dir(&folder).map_err(cannot(not_kept))?;
        }
        let all = serde_json::to_vec(&all).map_err(|error| Error::Other(error.to_string()))?;
        files::replace(&self.beside(name, "drawings.json"), &all).map_err(cannot(not_kept))
    }

    /// Let the page `name` load from `sites` as well.
    pub(crate) fn allow(&mut self, name: &str, sites: &[String]) -> Result<()> {
        let mut all = self.get(name).map(|it| it.sites.clone());
        let all = all.get_or_insert_default();
        for site in sites {
            if !all.contains(site) {
                all.push(site.clone());
            }
        }
        if all.len() > SITES_MOST {
            let why = format!("a page loads from at most {SITES_MOST} sites");
            return Err(Error::Invalid(why));
        }
        self.change(name, |it| it.sites.clone_from(all))
    }

    pub(crate) fn keep(&mut self, name: &str, saved: Option<Value>) -> Result<()> {
        let size = saved.as_ref().map_or(0, |it| it.to_string().len());
        if size > SAVED_MOST {
            return Err(Error::Invalid("a page keeps at most 1 MB".to_owned()));
        }
        self.change(name, |it| it.saved = saved)
    }
}

/// What a page is called that came from `file`, when nobody said.
pub(crate) fn name_of(file: &Path) -> String {
    let stem = file.file_stem().map(|it| it.to_string_lossy());
    let mut name = String::new();
    for letter in stem.unwrap_or_default().to_lowercase().chars() {
        match letter {
            'a'..='z' | '0'..='9' => name.push(letter),
            _ if !name.is_empty() && !name.ends_with('-') => name.push('-'),
            _ => {}
        }
        if name.len() >= NAME_MOST {
            break;
        }
    }
    let name = name.trim_end_matches('-');
    match name {
        "" => "page".to_owned(),
        name => name.to_owned(),
    }
}

const NAME_MOST: usize = 40;

/// Whether `name` can be the name of a canvas. It is also the name of a folder.
pub(crate) fn is_name(name: &str) -> bool {
    let is_fine = |it: u8| it.is_ascii_lowercase() || it.is_ascii_digit() || it == b'-';
    !name.is_empty()
        && name.len() <= NAME_MOST
        && name.bytes().all(is_fine)
        && !name.starts_with('-')
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn versions_are_kept_and_the_oldest_go() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = Store::open(temp.path().join("canvas")).unwrap();
        for number in 1..=12 {
            let version = store
                .add("costs", "Costs", &format!("page {number}"), None)
                .unwrap();
            assert_eq!(version, number);
        }
        store.keep("costs", Some(json!({"sort": "cost"}))).unwrap();
        let again = Store::open(temp.path().join("canvas")).unwrap();
        let kept = again.get("costs").unwrap();
        assert_eq!(kept.facts().versions, (3..=12).collect::<Vec<_>>());
        assert_eq!(kept.saved, Some(json!({"sort": "cost"})));
        assert_eq!(again.html("costs", 12).unwrap(), "page 12");
        let gone = again.html("costs", 2).unwrap_err();
        assert!(gone.message().contains("no version 2"), "{gone}");
        assert!(!temp.path().join("canvas/costs/2.html").exists());
    }

    #[test]
    fn the_pages_of_a_session_have_a_limit() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = Store::open(temp.path().to_owned()).unwrap();
        let large = "a".repeat(9 * 1024 * 1024);
        for name in ["a", "b"] {
            for _ in 0..7 {
                store.add(name, name, &large, None).unwrap();
            }
        }
        assert_eq!(store.get("a").unwrap().versions.len(), 4);
        assert_eq!(store.get("b").unwrap().versions.len(), 7);
    }

    #[test]
    fn what_a_page_keeps_has_a_limit() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = Store::open(temp.path().to_owned()).unwrap();
        store.add("a", "A", "", None).unwrap();
        let refused = store.keep("a", Some(json!("a".repeat(SAVED_MOST))));
        assert!(refused.unwrap_err().message().contains("at most 1 MB"));
    }

    #[test]
    fn a_canvas_keeps_the_styles_that_it_began_with() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = Store::open(temp.path().to_owned()).unwrap();
        store.add("a", "A", "before", None).unwrap();
        assert_eq!(store.styles("a").unwrap(), None);
        store.add("a", "A", "one", Some("old")).unwrap();
        store.add("a", "A", "plain", None).unwrap();
        store.add("a", "A", "two", Some("new")).unwrap();
        let store = Store::open(temp.path().to_owned()).unwrap();
        let styles = |version| store.styles_of("a", version).unwrap();
        let old = Some("old".to_owned());
        assert_eq!([1, 2, 3, 4].map(styles), [None, old.clone(), None, old]);
        assert_eq!(store.html("a", 4).unwrap(), "two");
    }

    #[test]
    fn diagrams_are_kept_and_the_oldest_go() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(temp.path().join("canvas")).unwrap();
        let keep = |text: &str, svg: &str| store.keep_drawing("a", text.into(), svg.into());
        for number in 0..=DRAWINGS_MOST {
            keep(&number.to_string(), "<svg/>").unwrap();
        }
        keep("1", "<svg>new</svg>").unwrap();
        let all = store.drawings("a").unwrap();
        assert_eq!(all.len(), DRAWINGS_MOST);
        assert_eq!(all[0].0, "2");
        assert_eq!(all.last().unwrap().1, "<svg>new</svg>");
        for number in 0..5 {
            keep(&format!("large {number}"), &"a".repeat(DRAWING_MOST - 10)).unwrap();
        }
        let all = store.drawings("a").unwrap();
        assert_eq!(all.len(), 4, "the small ones went, and the first large one");
        let refused = keep("b", &"a".repeat(DRAWING_MOST)).unwrap_err();
        assert!(refused.message().contains("at most 1 MB"), "{refused}");
    }

    #[test]
    fn a_list_that_cannot_be_read_is_not_taken_for_none() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("canvases.json"), "[{").unwrap();
        assert!(Store::open(temp.path().to_owned()).is_err());
    }

    #[test]
    fn a_page_is_called_by_its_file() {
        for (file, name) in [
            ("out/Costs of 2026.html", "costs-of-2026"),
            ("../..", "page"),
            ("é.html", "page"),
            ("a--b_.html", "a-b"),
        ] {
            assert_eq!(name_of(Path::new(file)), name, "{file}");
            assert!(is_name(&name_of(Path::new(file))));
        }
        for name in ["", "..", "a/b", "A", "-a", &"a".repeat(41)] {
            assert!(!is_name(name), "{name}");
        }
    }
}
