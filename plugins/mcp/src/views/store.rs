//! What is kept of a session's views, in the folder that this plugin has there. Commands cannot
//! write to it.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::protocol::SessionId;
use servo_agent_plugin_sdk::protocol::connection::{McpViewFacts, McpViewSites, McpViews};
use servo_agent_plugin_sdk::{Error, Result};
use sha2::{Digest as _, Sha256};

use super::apps::{PAGE_MOST, Page};

/// How much the views of a session are together. The oldest go first.
const ALL_MOST: u64 = 100 * 1024 * 1024;

/// The most bytes of what one view was given to show.
const GIVEN_MOST: u64 = 20 * 1024 * 1024;

const LIST_MOST: u64 = 16 * 1024 * 1024;

/// One view that came with a call.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Kept {
    pub(super) facts: McpViewFacts,
    /// The address of its page at the server.
    pub(super) uri: String,
    /// The digest of its page, which many calls share. None when the server did not send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) page: Option<String>,
    #[serde(default)]
    page_size: u64,
    /// The bytes of what it was given.
    given_size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) prefers_border: Option<bool>,
    #[serde(default)]
    pub(super) sites: McpViewSites,
}

/// What a view is given to show.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Given {
    pub(super) arguments: Map<String, Value>,
    pub(super) result: Value,
    pub(super) tool: Value,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Listed {
    last: u64,
    views: Vec<Kept>,
    /// The server and the tool of each pinned view, in the order they were pinned.
    #[serde(default)]
    pinned: Vec<(String, String)>,
    /// The sites that the owner refused, for the views of a server.
    #[serde(default)]
    refused: BTreeMap<String, Vec<String>>,
}

/// The views of one session, oldest first.
#[derive(Debug)]
pub(super) struct Store {
    /// The session it is of. A fork has the log of another one, whose views it does not have, so
    /// the names of its own are others.
    session: SessionId,
    folder: PathBuf,
    all: Listed,
}

fn cannot(what: &str) -> impl Fn(io::Error) -> Error {
    move |error| Error::Other(format!("{what}: {error}"))
}

const NOT_KEPT: &str = "the view cannot be kept";

impl Store {
    pub(super) fn open(session: &SessionId, folder: PathBuf) -> Result<Self> {
        let all = files::read_json(&folder.join("views.json"), LIST_MOST)
            .map_err(cannot("the views of this session cannot be read"))?;
        let all = all.unwrap_or_default();
        let session = session.clone();
        Ok(Self {
            session,
            folder,
            all,
        })
    }

    pub(super) fn get(&self, id: &str) -> Result<&Kept> {
        let found = self.all.views.iter().find(|it| it.facts.id == id);
        found.ok_or_else(|| Error::Invalid("this view is not kept any more".to_owned()))
    }

    fn page_file(&self, digest: &str) -> PathBuf {
        self.folder.join(format!("{digest}.html"))
    }

    fn given_file(&self, id: &str) -> PathBuf {
        self.folder.join(format!("{id}.json"))
    }

    /// Have the list be `all`, on the disk first.
    fn go_by(&mut self, all: Listed) -> Result<()> {
        files::private_dir(&self.folder).map_err(cannot(NOT_KEPT))?;
        let text = serde_json::to_vec(&all).map_err(|error| Error::Other(error.to_string()))?;
        files::replace(&self.folder.join("views.json"), &text).map_err(cannot(NOT_KEPT))?;
        self.all = all;
        Ok(())
    }

    /// Keep a view, and say what it is from now on. `facts` has no id yet.
    pub(super) fn add(
        &mut self,
        mut facts: McpViewFacts,
        uri: &str,
        given: &Given,
    ) -> Result<McpViewFacts> {
        let text = serde_json::to_vec(given).map_err(|error| Error::Other(error.to_string()))?;
        if text.len() as u64 > GIVEN_MOST {
            return Err(Error::Invalid("it has more than 20 MB to show".to_owned()));
        }
        let mut all = self.all.clone();
        all.last += 1;
        facts.id = format!("{}-v{}", self.session, all.last);
        files::private_dir(&self.folder).map_err(cannot(NOT_KEPT))?;
        files::replace(&self.given_file(&facts.id), &text).map_err(cannot(NOT_KEPT))?;
        all.views.push(Kept {
            facts: facts.clone(),
            uri: uri.to_owned(),
            given_size: text.len() as u64,
            ..Kept::default()
        });
        self.go_by(all)?;
        self.make_room()?;
        Ok(facts)
    }

    /// Keep the page of the view `id`. The first one stays, since the owner may have been asked
    /// about the sites of it already.
    pub(super) fn paged(&mut self, id: &str, page: Page) -> Result<()> {
        if self.get(id)?.page.is_some() {
            return Ok(());
        }
        let digest = Sha256::digest(&page.html);
        let digest: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        let file = self.page_file(&digest);
        if !file.exists() {
            files::replace(&file, page.html.as_bytes()).map_err(cannot(NOT_KEPT))?;
        }
        let mut all = self.all.clone();
        for view in all.views.iter_mut().filter(|it| it.facts.id == id) {
            view.page = Some(digest.clone());
            view.page_size = page.html.len() as u64;
            view.prefers_border = page.prefers_border;
            view.sites = page.sites.clone();
        }
        self.go_by(all)?;
        self.make_room()
    }

    /// Let the oldest go until all of them fit. The newest stays, whatever its size.
    fn make_room(&mut self) -> Result<()> {
        let size = |views: &[Kept]| {
            let pages: BTreeMap<_, _> = views.iter().map(|it| (&it.page, it.page_size)).collect();
            let given: u64 = views.iter().map(|it| it.given_size).sum();
            given + pages.values().sum::<u64>()
        };
        let views = &self.all.views;
        let kept = (0..views.len()).find(|from| size(&views[*from..]) <= ALL_MOST);
        let from = kept.unwrap_or(views.len().saturating_sub(1));
        if from == 0 {
            return Ok(());
        }
        let mut all = self.all.clone();
        let gone: Vec<Kept> = all.views.drain(..from).collect();
        self.go_by(all)?;
        for view in gone {
            let _ = fs::remove_file(self.given_file(&view.facts.id));
            let is_used = self.all.views.iter().any(|it| it.page == view.page);
            if let Some(page) = view.page.filter(|_| !is_used) {
                let _ = fs::remove_file(self.page_file(&page));
            }
        }
        Ok(())
    }

    pub(super) fn html(&self, page: &str) -> Result<String> {
        let html = files::read_text(&self.page_file(page), PAGE_MOST as u64);
        let html = html.map_err(cannot("the view cannot be read"))?;
        html.ok_or_else(|| Error::Invalid("the page of this view is gone".to_owned()))
    }

    pub(super) fn given(&self, id: &str) -> Result<Given> {
        let given = files::read_json(&self.given_file(id), GIVEN_MOST);
        let given = given.map_err(cannot("the view cannot be read"))?;
        given.ok_or_else(|| Error::Invalid("what this view shows is gone".to_owned()))
    }

    pub(super) fn is_pinned(&self, server: &str, tool: &str) -> bool {
        let pinned = &self.all.pinned;
        pinned.iter().any(|it| it.0 == server && it.1 == tool)
    }

    /// Pin what comes from the tool of the view `id`, or take that back. Whether it was not so
    /// before.
    pub(super) fn pin(&mut self, id: &str, is_pinned: bool) -> Result<Option<McpViewFacts>> {
        let facts = self.get(id)?.facts.clone();
        if self.is_pinned(&facts.server, &facts.tool) == is_pinned {
            return Ok(None);
        }
        let mut all = self.all.clone();
        let it = (facts.server.clone(), facts.tool.clone());
        if is_pinned {
            all.pinned.push(it);
        } else {
            all.pinned.retain(|other| *other != it);
        }
        self.go_by(all)?;
        Ok(Some(facts))
    }

    /// The newest view of each tool that is pinned.
    pub(super) fn pinned(&self) -> McpViews {
        let newest = self.all.pinned.iter().filter_map(|(server, tool)| {
            let mut views = self.all.views.iter().rev().map(|it| &it.facts);
            views.find(|it| it.server == *server && it.tool == *tool)
        });
        McpViews::new(newest.cloned().collect())
    }

    /// Whether the owner said no to all of `sites` that a view of `server` needs and has not.
    pub(super) fn is_refused(&self, server: &str, sites: &[String]) -> bool {
        let refused = self.all.refused.get(server);
        refused.is_some_and(|refused| sites.iter().all(|site| refused.contains(site)))
    }

    /// Remember for the session what the owner said of `sites`.
    pub(super) fn refuse(
        &mut self,
        server: &str,
        sites: &[String],
        is_refused: bool,
    ) -> Result<()> {
        let mut all = self.all.clone();
        let refused = all.refused.entry(server.to_owned()).or_default();
        refused.retain(|it| !sites.contains(it));
        if is_refused {
            refused.extend_from_slice(sites);
        }
        self.go_by(all)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn opened(folder: PathBuf) -> Result<Store> {
        Store::open(&SessionId::from("s"), folder)
    }

    fn facts(server: &str, tool: &str) -> McpViewFacts {
        McpViewFacts::new("", server, tool, "Errors")
    }

    fn page(html: &str) -> Page {
        Page {
            html: html.to_owned(),
            ..Page::default()
        }
    }

    fn given(text: &str) -> Given {
        Given {
            result: json!(text),
            ..Given::default()
        }
    }

    #[test]
    fn views_stay_and_calls_share_a_page() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = opened(temp.path().join("views")).unwrap();
        for text in ["a", "b"] {
            let view = store
                .add(facts("errors", "list"), "ui://e", &given(text))
                .unwrap();
            store.paged(&view.id, page("<p>")).unwrap();
        }
        let again = opened(temp.path().join("views")).unwrap();
        let kept = again.get("s-v2").unwrap();
        assert_eq!(again.html(kept.page.as_ref().unwrap()).unwrap(), "<p>");
        assert_eq!(again.given("s-v1").unwrap(), given("a"));
        assert_eq!(fs::read_dir(temp.path().join("views")).unwrap().count(), 4);
        assert!(
            again
                .get("s-v3")
                .unwrap_err()
                .message()
                .contains("any more")
        );
    }

    #[test]
    fn the_oldest_views_go_with_what_only_they_had() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = opened(temp.path().to_owned()).unwrap();
        let large = "a".repeat(15 * 1024 * 1024);
        for number in 0..8 {
            let view = store
                .add(facts("e", "list"), "ui://e", &given(&large))
                .unwrap();
            store.paged(&view.id, page(&number.to_string())).unwrap();
        }
        assert!(store.get("s-v2").is_err());
        assert!(store.get("s-v3").is_ok());
        // The list, and a page and what it was given for each of six.
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 13);
        let much = given(&"a".repeat(GIVEN_MOST as usize));
        assert!(store.add(facts("e", "list"), "ui://e", &much).is_err());
    }

    #[test]
    fn a_pin_counts_for_the_tool() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = opened(temp.path().to_owned()).unwrap();
        for (server, tool) in [("e", "list"), ("e", "one"), ("e", "list")] {
            store
                .add(facts(server, tool), "ui://e", &given(""))
                .unwrap();
        }
        assert!(store.pin("s-v1", true).unwrap().is_some());
        assert!(store.pin("s-v3", true).unwrap().is_none());
        store.pin("s-v2", true).unwrap();
        let ids = |store: &Store| -> Vec<String> {
            let pinned = store.pinned().pinned;
            pinned.into_iter().map(|it| it.id).collect()
        };
        assert_eq!(ids(&store), ["s-v3", "s-v2"]);
        assert!(store.pin("s-v3", false).unwrap().is_some());
        assert_eq!(ids(&opened(temp.path().to_owned()).unwrap()), ["s-v2"]);
    }

    #[test]
    fn a_no_holds_until_another_site_is_wanted() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = opened(temp.path().to_owned()).unwrap();
        let [a, b] = ["https://a.example", "https://b.example"].map(str::to_owned);
        assert!(!store.is_refused("e", std::slice::from_ref(&a)));
        store.refuse("e", std::slice::from_ref(&a), true).unwrap();
        assert!(store.is_refused("e", std::slice::from_ref(&a)));
        assert!(!store.is_refused("e", &[a.clone(), b]));
        assert!(!store.is_refused("other", std::slice::from_ref(&a)));
        store.refuse("e", std::slice::from_ref(&a), false).unwrap();
        assert!(!store.is_refused("e", &[a]));
    }
}
