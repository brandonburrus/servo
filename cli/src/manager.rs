//! The sessions a frontend opens, assembled from the store on demand.
//!
//! This is the composition root the plugin API describes: a frontend asks for a
//! session and gets a handle, without assembling a config, a prompt, a command
//! table and a log of its own. What it does not get is a say in the order those
//! are settled in — that is [`crate::assemble`], which the headless `run` uses
//! too, so the two surfaces cannot drift.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use async_trait::async_trait;
use servo_core::{Closer, DiscardEvents, NewSession, OpenSession, SessionStore, Started};
use servo_plugin_api::{
    CreateOpts, EndReason, Error, ListFilter, Listing, Opened, Reaped, Result, ResumeOpts,
    ResumeTarget, SessionHandle, SessionManager,
};
use servo_protocol::SessionId;

use crate::app;
use crate::args::{Fail, Resume};
use crate::assemble::{self, Built, Opening, Request};
use crate::sessions;

const SERVO_VERSION: &str = env!("CARGO_PKG_VERSION");

/// How many stored sessions a listing returns without a limit of its own.
const LIST_LIMIT: usize = 50;

/// What a resume says when the target names no session it could open.
///
/// Spelled once because a frontend has to tell it apart from every other reason a
/// resume failed: a lock another process holds and a config that would not load
/// are answers the caller needs, and "no session to resume" is not one of them.
pub(crate) const NO_SESSION: &str = "no session to resume";

/// The process's one manager.
///
/// Two sessions open at once are two sessions, not two harnesses, so a frontend
/// shares this rather than building one per surface.
pub(crate) struct Sessions {
    /// What closing each session this manager opened and has not closed takes.
    ///
    /// A `SessionHandle` cannot be ended from the outside — that is the point of
    /// the handle being read-and-send-only — so the closer that came back with
    /// it is kept here, keyed by the id its handle reports.
    open: Mutex<BTreeMap<SessionId, Registered>>,
    /// What config names as switchable, read once because `models` cannot await.
    catalogue: Vec<String>,
}

/// One session this manager opened, and the handle it was opened for.
///
/// The id alone is not an identity: a resume reuses the id of the session it
/// continues, so a handle kept from the session that ended and a handle on the
/// one that replaced it report the same name. Closing by name would end the
/// session a caller never opened.
struct Registered {
    /// Weak, because the manager is not a way to keep a closed session alive.
    session: Weak<dyn SessionHandle>,
    closer: Closer,
}

impl Registered {
    /// Whether `session` is the instance this entry was opened for.
    fn holds(&self, session: &Arc<dyn SessionHandle>) -> bool {
        holds(&self.session, session)
    }
}

/// Whether the instance `opened` names is the one `session` drives.
///
/// A weak reference compared as an allocation rather than as an id: two handles
/// that outlive each other under the same name are still two sessions.
fn holds(opened: &Weak<dyn SessionHandle>, session: &Arc<dyn SessionHandle>) -> bool {
    opened
        .upgrade()
        .is_some_and(|open| Arc::ptr_eq(&open, session))
}

/// What a listing hands a frontend.
///
/// Ordered by the log's own activity before the limit is applied, which is the
/// order `resume(Latest)` chooses in: a limit of one names the session a resume
/// would continue, not the one the cache happens to sort first. A session that
/// could not be read is named in the warnings rather than dropped, because the
/// frontends show those and the manager writes to no terminal of its own.
fn listing(store: &SessionStore, listed: servo_core::Listed, limit: usize) -> Listing {
    let mut entries = store.ordered_by_activity(listed.entries);
    entries.truncate(limit);
    let warnings = listed.skipped.iter().map(sessions::skipped_line).collect();
    Listing { entries, warnings }
}

/// What an opener settled before the session itself is built.
struct Settled {
    store: SessionStore,
    left_behind: Vec<Reaped>,
    rewrite: bool,
    unsettled: bool,
    /// What the frontend is already owed, before the build adds its own.
    warnings: Vec<String>,
}

impl Sessions {
    /// The manager, with the model catalogue read from this directory's config.
    ///
    /// A config that will not load leaves the catalogue empty rather than failing
    /// here: the failure belongs to whoever asks for a session, and reporting it
    /// as "no models" from a listing nobody asked to run would hide the reason.
    pub(crate) fn new() -> Self {
        let catalogue = app::prepare(None, None, None)
            .map(|prepared| vec![prepared.config.model_selector()])
            .unwrap_or_default();
        Self {
            open: Mutex::new(BTreeMap::new()),
            catalogue,
        }
    }

    /// Build the session `open` and `settled` describe, then drive it in a task.
    fn build(
        &self,
        settled: Settled,
        prepared: app::Prepared,
        open: Arc<OpenSession>,
        workspace: String,
        resuming: bool,
    ) -> Result<Opened> {
        let Settled {
            store,
            left_behind,
            rewrite,
            unsettled,
            mut warnings,
        } = settled;
        warnings.extend(prepared.plugins.warnings().iter().cloned());
        let built = assemble::build(Request {
            store,
            open,
            prepared,
            workspace,
            resuming,
            left_behind,
            rewrite,
            unsettled,
            // A surface renders what it subscribes to; the log is written either
            // way, so nothing is forwarded anywhere else.
            params: serde_json::Map::new(),
            forward: Arc::new(DiscardEvents),
        })
        .map_err(failed)?;
        self.drive(built, warnings)
    }

    /// Drive a built session, and record the way to end it.
    fn drive(&self, built: Built, mut warnings: Vec<String>) -> Result<Opened> {
        let Built {
            session,
            fanout,
            children,
            hosted,
            warnings: reported,
            shadowed,
            ..
        } = built;
        warnings.extend(reported);
        warnings.extend(shadowed);
        let Started { session, closer } = servo_core::start(session, hosted, children, fanout);
        self.registry()?.insert(
            session.id(),
            Registered {
                session: Arc::downgrade(&session),
                closer,
            },
        );
        Ok(Opened { session, warnings })
    }

    /// The sessions this manager is driving, or the reason it stopped.
    fn registry(&self) -> Result<MutexGuard<'_, BTreeMap<SessionId, Registered>>> {
        self.open
            .lock()
            .map_err(|_| Error::Other("the session registry was poisoned".to_owned()))
    }
}

/// The workspace a frontend named, as the absolute string the store records.
///
/// A session is recorded under one spelling of its directory and looked up by it
/// again, so what a caller typed is not what the store keeps: a `.` recorded
/// verbatim is a session no other directory can find, and a path whose bytes are
/// not UTF-8 has no spelling to record at all. `None` stays `None`, which is what
/// tells a listing every workspace and a create the process's own.
///
/// Nothing but a directory is a workspace: `canonicalize` succeeds for a regular
/// file, and a session recorded under one is a session no turn can ever run in.
fn named(path: Option<&Path>) -> Result<Option<String>> {
    path.map(workspace).transpose()
}

/// Settle the commands a killed servo left running, for a resume that may never
/// get as far as opening the session it names.
///
/// [`Sessions::resume`] runs the same pass, and it is there the verdicts are
/// committed. This one is for the failure in between: a config or a plugin set
/// that will not load ends the command, and the processes a killed run left behind
/// must not still be writing to the workspace when it does. Nothing is said about
/// a failure of its own — a resume that cannot reach its session reports that
/// itself, with more to say about it.
///
/// What it hands back is the workspace the session was stored in, because the
/// surface that starts next reads its settings from the directory the session
/// runs in: resuming project A from project B must load A's config, and by the
/// time the resume itself has loaded it the plugin set is already built. `None`
/// when the store cannot say — nothing stored yet, or a target that does not
/// resolve — which leaves the settings the ones where the command was typed.
pub(crate) fn settle_leftovers(target: &ResumeTarget) -> Option<String> {
    let cwd = std::env::current_dir().ok()?;
    let here = workspace(&cwd).ok()?;
    let request = match target {
        ResumeTarget::Latest => Resume::Latest,
        ResumeTarget::Id(id) => Resume::Id(id.clone()),
    };
    // The opening settles what is in the directory's `run/` and hands the lock
    // back; it is dropped here, and the resume that follows takes it again. The
    // index it reads the workspace from is the one the store keeps beside the log,
    // so this is a read of the meta and not a second pass over the history.
    let opening = assemble::opening(Some(&request), Some(&here)).ok()?;
    let opened = opening.locked?.into_session().ok()?;
    Some(opened.meta().cwd)
}

fn workspace(path: &Path) -> Result<String> {
    let absolute = path.canonicalize().map_err(|error| {
        Error::Invalid(format!(
            "{} is not a directory this process can use: {error}",
            path.display()
        ))
    })?;
    if !absolute.is_dir() {
        return Err(Error::Invalid(format!(
            "{} is not a directory this process can use",
            path.display()
        )));
    }
    absolute.to_str().map(ToOwned::to_owned).ok_or_else(|| {
        Error::Invalid(format!(
            "{} is not a path this build can record",
            path.display()
        ))
    })
}

#[async_trait]
impl SessionManager for Sessions {
    async fn create(&self, opts: CreateOpts) -> Result<Opened> {
        // A frontend's session is the top of its tree: nothing spawned above it
        // to inherit a model from, and no stored log to resume.
        let here = named(opts.cwd.as_deref())?;
        let Opening {
            store,
            cwd,
            left_behind,
            rewrite,
            unsettled,
            ..
        } = assemble::opening(None, here.as_deref())?;
        let prepared = assemble::prepare(opts.model.as_deref(), here.as_deref()).map_err(failed)?;
        let workspace = assemble::workspace(None, &prepared, &cwd);
        let open = store
            .create(NewSession {
                cwd: workspace.clone(),
                model: prepared.config.model.id.clone(),
                provider: prepared.config.model.provider.clone(),
                api: prepared.config.endpoint.api.clone(),
                servo_version: SERVO_VERSION.to_owned(),
            })
            .map_err(|error| failed(sessions::fail(error)))?;
        let settled = Settled {
            store,
            left_behind,
            rewrite,
            unsettled,
            warnings: Vec::new(),
        };
        self.build(settled, prepared, Arc::new(open), workspace, false)
    }

    async fn resume(&self, opts: ResumeOpts) -> Result<Opened> {
        let ResumeOpts { target, cwd, model } = opts;
        let request = match target {
            ResumeTarget::Latest => Resume::Latest,
            ResumeTarget::Id(id) => Resume::Id(id),
        };
        let here = workspace(&cwd)?;
        let Opening {
            store,
            cwd: started_in,
            locked,
            left_behind,
            rewrite,
            unsettled,
            recovery,
            skipped,
        } = assemble::opening_without_blocking(Some(request), Some(here)).await?;
        let Some(locked) = locked else {
            return Err(Error::Invalid(NO_SESSION.to_owned()));
        };
        // The index is read and the log repaired on the same lock, which is where
        // an unreadable log or an unidentified directory fails the resume.
        let (stored, torn) = assemble::scan(locked)?;
        let mut warnings = skipped;
        // A command the reconciliation could not settle may still be writing to
        // the workspace, so the frontend is told before it draws anything.
        warnings.extend(recovery);
        // A torn record is dropped rather than guessed at, but the frontend is
        // told: a conversation that quietly lost its last command is worse. The
        // message is kept bare, because every frontend adds its own `warning:`.
        warnings.extend(torn);
        // The stored provider is what the session resumes on, and a provider that
        // has since been removed or lost its key would fail here: the override is
        // read into the spec so the replacement is chosen before setup.
        let spec = assemble::spec(model.as_deref(), Some(&stored));
        let stored_cwd = stored.meta().cwd;
        let prepared = assemble::prepare(spec.as_deref(), Some(&stored_cwd)).map_err(failed)?;
        let workspace = assemble::workspace(Some(stored_cwd), &prepared, &started_in);
        let settled = Settled {
            store,
            left_behind,
            rewrite,
            unsettled,
            warnings,
        };
        self.build(settled, prepared, Arc::new(stored), workspace, true)
    }

    async fn list(&self, filter: ListFilter) -> Result<Listing> {
        let (store, _) = sessions::store().map_err(failed)?;
        let cwd = named(filter.cwd.as_deref())?;
        let listed = store
            .list(cwd.as_deref())
            .map_err(|error| failed(sessions::fail(error)))?;
        Ok(listing(&store, listed, filter.limit.unwrap_or(LIST_LIMIT)))
    }

    fn models(&self) -> Vec<String> {
        self.catalogue.clone()
    }

    async fn close(&self, session: Arc<dyn SessionHandle>, reason: EndReason) -> Result<()> {
        let id = session.id();
        // Removed only for the instance this handle names. The lock is released
        // before the close is awaited: teardown reads the store, and holding the
        // registry across it would stop every other session being opened.
        let mine = {
            let mut open = self.registry()?;
            match open.get(&id) {
                Some(registered) if registered.holds(&session) => open.remove(&id),
                _ => None,
            }
        };
        match mine {
            Some(registered) => registered.closer.close(reason).await,
            None => Err(Error::Invalid(format!(
                "session {id} is not one this manager opened"
            ))),
        }
    }
}

/// A failure as the plugin API spells it: the readers of this boundary are
/// frontends of their own, and none of them has a command line to print a hint on.
fn failed(fail: Fail) -> Error {
    Error::Other(fail.message().to_owned())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn tempdir() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "servo-manager-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&path).expect("a temporary directory");
        path
    }

    /// A handle that names a session, and nothing else: the identity a close is
    /// decided on is the allocation, so the rest of the trait is not reached.
    struct Named(SessionId);

    use servo_plugin_api::{ChildSpec, EventStream, ModelInfo, Spawned, TurnOutcome};
    use servo_protocol::{SessionSnapshot, TurnId};

    #[async_trait]
    impl SessionHandle for Named {
        fn id(&self) -> SessionId {
            self.0.clone()
        }

        fn depth(&self) -> u8 {
            0
        }

        async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
            Err(Error::Invalid(
                "a named session starts no children".to_owned(),
            ))
        }

        async fn ask(&self, _task: &str) -> Result<String> {
            Err(Error::Invalid("a named session answers nothing".to_owned()))
        }

        async fn send(&self, _input: &str) -> Result<TurnId> {
            Err(Error::Invalid("a named session takes no turns".to_owned()))
        }

        async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
            Err(Error::Invalid("a named session has no events".to_owned()))
        }

        async fn snapshot(&self) -> Result<SessionSnapshot> {
            Err(Error::Invalid("a named session has no log".to_owned()))
        }

        async fn interrupt(&self) -> Result<()> {
            Err(Error::Invalid("a named session runs nothing".to_owned()))
        }

        async fn wait_idle(&self) -> Result<TurnOutcome> {
            Err(Error::Invalid("a named session ends no turn".to_owned()))
        }

        async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
            Err(Error::Invalid("a named session has no model".to_owned()))
        }
    }

    /// A resume reuses the id of the session it continues, so the handle a
    /// caller kept from the session that ended reports the same name as the one
    /// that replaced it. Closing by name would end a session nobody opened.
    #[test]
    fn a_handle_from_an_ended_session_does_not_close_its_replacement() {
        let id = SessionId::from("01JR0000000000000000000TEST".to_owned());
        let before: Arc<dyn SessionHandle> = Arc::new(Named(id.clone()));
        let after: Arc<dyn SessionHandle> = Arc::new(Named(id));
        let opened = Arc::downgrade(&after);
        assert!(
            holds(&opened, &after),
            "the handle the entry was opened for is the one it closes"
        );
        assert!(
            !holds(&opened, &before),
            "a handle from the session that ended names the one that replaced it only by id"
        );
    }

    /// The store records the directory it was handed, so a listing filtered by a
    /// relative path would match nothing it ever wrote.
    #[test]
    fn a_relative_directory_is_recorded_absolute() {
        let recorded = workspace(Path::new(".")).expect("a usable directory");
        assert!(
            Path::new(&recorded).is_absolute(),
            "the recorded directory is absolute: {recorded}"
        );
        assert_eq!(
            Path::new(&recorded)
                .canonicalize()
                .expect("a usable directory"),
            std::env::current_dir()
                .expect("a working directory")
                .canonicalize()
                .expect("a usable directory"),
            "it names the directory it was asked about"
        );
    }

    /// One session that cannot be read is one diagnostic the frontend can show,
    /// not a session that quietly left the history while the listing succeeded.
    #[test]
    fn a_listing_names_the_session_it_could_not_read() {
        let store = SessionStore::new(tempdir());
        let id = SessionId::from("01JR000000000000000000SKIP".to_owned());
        let listed = servo_core::Listed {
            entries: Vec::new(),
            skipped: vec![servo_core::Skipped {
                id: id.clone(),
                error: servo_core::StoreError::NotInitialized(id.clone()),
            }],
        };
        let listing = listing(&store, listed, LIST_LIMIT);
        assert!(
            listing.entries.is_empty(),
            "a skipped session is not an entry"
        );
        assert_eq!(listing.warnings.len(), 1, "one line per skipped session");
        assert!(
            listing.warnings[0].contains(id.as_str()),
            "the diagnostic names it: {}",
            listing.warnings[0]
        );
    }

    /// Folding an unreadable path into `None` would silently drop the filter and
    /// list every workspace instead of the one asked for.
    #[test]
    fn a_directory_that_is_not_there_is_refused_rather_than_dropped() {
        let missing = tempdir().join("gone");
        assert!(
            matches!(named(Some(&missing)), Err(Error::Invalid(_))),
            "a directory that is not there cannot be listed"
        );
        assert!(named(None).expect("no directory filters nothing").is_none());
    }
}
