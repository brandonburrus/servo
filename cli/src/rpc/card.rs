//! What the card about a session needs beyond its row. A session that runs is asked for what
//! only its host knows, and none is started for it.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use servo_agent_core::connection::RemoteSession;
use servo_agent_core::{ProjectConfigPolicy, SessionStore};
use servo_agent_plugin_sdk::protocol::rpc::{
    CardChanges, CardFrom, CardText, ReadCard, ReadSession, SessionCard,
};
use servo_agent_plugin_sdk::view::{BlockKind, BlocksFrom, ReadBlocks};
use servo_agent_plugin_sdk::{
    ChangeView, ChangedFile, SessionDriver as _, SessionId, SessionRef as _,
};

use super::workspaces::{Result, beside};
use super::{App, failure, refusal};
use crate::app;
use crate::sessions;
use crate::usage;
use crate::verbs::Load;

/// How many characters of a message a card has.
const TEXT_CHARS: usize = 400;

/// How many of the newest blocks are looked through for a message.
const LOOKED_AT: usize = 1_000;

/// How long the host of a session has to say how its files differ. The card is up only while
/// the pointer rests on a row.
const HOST_ANSWERS: Duration = Duration::from_secs(2);

pub(super) async fn read(app: Arc<App>, asked: ReadCard) -> Result<SessionCard> {
    let id = asked.id;
    app.stored(&id).await?;
    let (reading, of) = (Arc::clone(&app), id.clone());
    let (card, text, running) = tokio::join!(
        beside(move || reading.logged(&of)),
        app.newest_message(&id),
        app.host_says(&id),
    );
    let (changes, jobs) = running.unwrap_or_default();
    Ok(card?.with_text(text?).with_changes(changes).with_jobs(jobs))
}

/// Whether a command of the session is known to have changed the file. While one runs, nobody
/// can tell yet what it changed, so that counts once it ends.
fn is_own(file: &ChangedFile) -> bool {
    let causes = file.causes.as_ref();
    causes.is_some_and(|all| all.iter().any(|one| one.call.is_some()))
}

impl App {
    /// What the log says of the model and the cost.
    fn logged(&self, id: &SessionId) -> Result<SessionCard> {
        let store = SessionStore::new(&self.home);
        let unread = |error| failure(&sessions::fail(error));
        let now = store.model_in_use(id).map_err(unread)?;
        let selector = format!("{}/{}", now.provider, now.model);
        // A folder that is gone or a config that is broken leaves out what they would tell.
        let folder = store.cwd_of(id).filter(|folder| folder.is_dir());
        let policy = ProjectConfigPolicy::IgnoreUntrusted;
        let loaded = app::load_at(
            folder.as_deref().map(Path::new),
            policy,
            Load::Listing,
            self.projects.given(),
        );
        let (window, cost) = match loaded {
            Ok((sources, setup, _)) => (
                servo_agent_core::load(&sources, Some(&selector))
                    .ok()
                    .and_then(|config| config.reasoning_profile(&config.model).context_window),
                usage::cost_of(&store, id, &setup.pricing),
            ),
            Err(_) => (None, None),
        };
        let context = now.used.zip(window.filter(|window| *window > 0));
        let context = context.map(|(used, window)| {
            let percent = used.saturating_mul(100) / window;
            u8::try_from(percent.min(100)).unwrap_or(100)
        });
        Ok(SessionCard::new(selector)
            .with_effort(now.effort)
            .with_context(context)
            .with_cost(cost))
    }

    /// The start of the last thing that the agent or the owner said.
    async fn newest_message(&self, id: &SessionId) -> Result<Option<CardText>> {
        let newest = ReadBlocks::new(BlocksFrom::Newest).with_limit(Some(LOOKED_AT));
        let page = self.reading.page(ReadSession::new(id.clone(), newest));
        let blocks = page.await.map_err(refusal)?.blocks;
        Ok(blocks.into_iter().rev().find_map(|block| {
            let (from, text) = match block.kind {
                BlockKind::Reply(reply) => (CardFrom::Assistant, reply.markdown),
                BlockKind::User(user) => (CardFrom::User, user.message),
                _ => return None,
            };
            let text = text.trim();
            (!text.is_empty())
                .then(|| CardText::new(from, text.chars().take(TEXT_CHARS).collect::<String>()))
        }))
    }

    /// What the files of the session `id` differ by and how many of its jobs run, when it runs.
    async fn host_says(&self, id: &SessionId) -> Option<(Option<CardChanges>, u32)> {
        self.hosts.host_of(id).await.ok()??;
        let asked = async {
            let session = self
                .previews
                .join_as_is::<Arc<RemoteSession>>(id)
                .await
                .ok()?;
            let jobs = session
                .background()
                .map_or(0, |jobs| jobs.active_ids().len());
            let changes = tokio::time::timeout(HOST_ANSWERS, session.changes(&ChangeView::Session));
            let changes = changes.await.ok().and_then(std::result::Result::ok);
            let _ = session.leave().await;
            let changes = changes.map(|set| {
                // The owner and other programs work in the same folder, and that is not the session's.
                let own: Vec<_> = set.files.iter().filter(|file| is_own(file)).collect();
                let counts = own.iter().filter_map(|file| file.counts);
                let (added, removed) = counts.fold((0, 0), |(added, removed), counts| {
                    (added + counts.added, removed + counts.removed)
                });
                CardChanges::new(own.len(), added, removed)
            });
            Some((changes, u32::try_from(jobs).unwrap_or(u32::MAX)))
        };
        tokio::time::timeout(HOST_ANSWERS * 2, asked).await.ok()?
    }
}
