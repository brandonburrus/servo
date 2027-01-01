//! The MCP servers that a client gives a session, which no config has.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::protocol::connection::{GivenServer, ServerOutcome};
use serde::{Deserialize, Serialize};

/// The servers that were given to the sessions of this process, shared by whatever builds
/// their plugins. Clones are the same servers.
///
/// It is serialized as the servers themselves, for the process that starts a host.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(from = "Vec<GivenServer>", into = "Vec<GivenServer>")]
pub struct GivenServers(Arc<Mutex<Given>>);

#[derive(Default)]
struct Given {
    servers: Vec<GivenServer>,
    /// The client that gave them, while it is there.
    by: Option<u64>,
    /// How many times they were others than before.
    version: u64,
    /// What came of them, by the folder of the session that was built.
    outcomes: HashMap<PathBuf, Vec<ServerOutcome>>,
}

impl GivenServers {
    /// Replace the servers with those of the client `by`, and say whether they are others.
    pub fn give(&self, by: u64, servers: Vec<GivenServer>) -> bool {
        let mut given = self.lock();
        given.by = Some(by);
        given.replace(servers)
    }

    /// The client `by` is gone, and those of its servers go with it that `end_with_it` says so
    /// of. Says whether there were any.
    pub fn leave(&self, by: u64, end_with_it: impl Fn(&GivenServer) -> bool) -> bool {
        let mut given = self.lock();
        if given.by != Some(by) {
            return false;
        }
        given.by = None;
        let kept = given.servers.iter().filter(|server| !end_with_it(server));
        let kept = kept.cloned().collect();
        given.replace(kept)
    }

    #[must_use]
    pub fn servers(&self) -> Vec<GivenServer> {
        self.lock().servers.clone()
    }

    /// Whether `server` is still one of them.
    #[must_use]
    pub fn has(&self, server: &GivenServer) -> bool {
        self.lock().servers.contains(server)
    }

    /// Grows whenever the servers are replaced by others.
    #[must_use]
    pub fn version(&self) -> u64 {
        self.lock().version
    }

    /// Say what came of the servers in the session that works in `cwd`.
    pub fn came_to(&self, cwd: &Path, outcomes: Vec<ServerOutcome>) {
        self.lock().outcomes.insert(cwd.to_path_buf(), outcomes);
    }

    /// What came of the servers in the session that works in `cwd`, once it was built with
    /// them.
    #[must_use]
    pub fn outcomes(&self, cwd: &Path) -> Option<Vec<ServerOutcome>> {
        self.lock().outcomes.get(cwd).cloned()
    }

    fn lock(&self) -> MutexGuard<'_, Given> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Given {
    fn replace(&mut self, servers: Vec<GivenServer>) -> bool {
        if self.servers == servers {
            return false;
        }
        self.servers = servers;
        self.version += 1;
        self.outcomes.clear();
        true
    }
}

impl From<Vec<GivenServer>> for GivenServers {
    fn from(servers: Vec<GivenServer>) -> Self {
        let given = Self::default();
        given.lock().servers = servers;
        given
    }
}

impl From<GivenServers> for Vec<GivenServer> {
    fn from(given: GivenServers) -> Self {
        given.servers()
    }
}

impl PartialEq for GivenServers {
    fn eq(&self, other: &Self) -> bool {
        self.servers() == other.servers()
    }
}

impl Eq for GivenServers {}

impl fmt::Debug for GivenServers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("GivenServers")
            .field(&self.servers())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::protocol::connection::ServerReached;

    fn http(name: &str, url: &str) -> GivenServer {
        let reached = ServerReached::Http {
            url: url.to_owned(),
            headers: BTreeMap::from([("Authorization".to_owned(), "hunter2-hunter2".to_owned())]),
        };
        GivenServer::new(name, reached)
    }

    #[test]
    fn a_client_that_leaves_takes_some_servers_along() {
        let given = GivenServers::default();
        let (far, near) = (
            http("far", "https://a.example/"),
            http("near", "http://[::1]/"),
        );
        let is_near = |server: &GivenServer| server.name == "near";
        assert!(given.give(1, vec![far.clone(), near.clone()]));
        assert!(
            !given.give(2, vec![far.clone(), near.clone()]),
            "the same again"
        );
        assert!(!given.leave(1, is_near), "they are of another by now");
        assert!(given.has(&near));
        assert!(given.leave(2, is_near));
        assert_eq!(given.servers(), [far]);
        assert_eq!(given.version(), 2);
    }

    #[test]
    fn what_came_of_them_is_of_one_folder_and_one_giving() {
        let given = GivenServers::from(vec![http("far", "https://example.com/")]);
        let (here, there) = (Path::new("/a"), Path::new("/b"));
        given.came_to(
            here,
            vec![ServerOutcome::used("far", "mcp-far", "example.com")],
        );
        assert_eq!(given.outcomes(here).expect("it is known").len(), 1);
        assert_eq!(given.outcomes(there), None);
        given.give(1, Vec::new());
        assert_eq!(given.outcomes(here), None);
    }

    #[test]
    fn they_are_told_to_another_process_and_never_printed() {
        let given = GivenServers::from(vec![http("far", "https://example.com/")]);
        let told = serde_json::to_string(&given).expect("it serializes");
        let heard: GivenServers = serde_json::from_str(&told).expect("it reads");
        assert_eq!(heard, given);
        assert!(!format!("{given:?}").contains("hunter2"), "{given:?}");
    }
}
