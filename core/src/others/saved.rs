//! What a copy of a session is made of when no process can be asked for one: its log.

use std::path::PathBuf;
use std::sync::Arc;

use servo_agent_plugin_sdk::{
    BlobRef, Error, Event, EventPayload, OwnChoice, PromptLayout, Result, SessionId,
};

use super::unread;
use crate::aside::Seed;
use crate::config::DEFAULT_SANDBOX_MODE;
use crate::metering::Meter;
use crate::session::{BlobStore, Providers, SessionSettings};
use crate::store::{SessionStore, read_blob_in};

/// A session as its log has it.
pub(super) struct Saved {
    pub(super) seed: Seed,
    pub(super) events: Vec<Event>,
    /// The seed holds it weakly.
    _blobs: Arc<dyn BlobStore>,
}

/// Read the session `id` of `store`. The prompt, the model, and the conversation are its own,
/// what serves the model is `providers`', which goes by the owner's config alone, and the rest
/// is that of the session that asks, whose seed is `own`. `meter` is what counts it.
pub(super) fn read(
    store: &SessionStore,
    id: &SessionId,
    own: Seed,
    providers: &dyn Providers,
    meter: Meter,
) -> Result<Saved> {
    let events = store.committed(id).map_err(unread)?;
    let used = store.model_in_use(id).map_err(unread)?;
    let named = format!("{}/{}", used.provider, used.model);
    let served = providers
        .own_model(&OwnChoice::Named(named.clone()))
        .map_err(|error| {
            Error::Invalid(format!(
                "its model {named} can't be asked with the user's own settings: {error}"
            ))
        })?;
    let (provider, choice, reasoning) = served.served;
    let blobs: Arc<dyn BlobStore> = Arc::new(SavedBlobs(store.dir(id).map_err(unread)?));
    let (prompt, layout) = prompt_of(&events)
        .ok_or_else(|| Error::Other("its log doesn't say what its model was told".to_owned()))?;
    let prompt = String::from_utf8(blobs.read(prompt)?)
        .map_err(|_| Error::Other("its system prompt could not be read".to_owned()))?;
    let cwd = crate::store::folder_of(&events).unwrap_or_default();
    let settings = SessionSettings {
        session_id: id.clone(),
        parent_id: None,
        depth: 0,
        automation: None,
        purpose: None,
        handed_off_from: None,
        source: None,
        cwd,
        model: choice.model,
        provider: choice.provider,
        api: choice.api,
        params: reasoning.request.clone(),
        reasoning,
        reasoning_effort: used.effort,
        session_dir: None,
        ..own.settings
    };
    let seed = Seed {
        settings,
        blobs: Some(Arc::downgrade(&blobs)),
        prompt: own.prompt.copied(prompt, layout),
        provider,
        providers: None,
        meter,
        ..own
    };
    Ok(Saved {
        seed,
        events,
        _blobs: blobs,
    })
}

/// Whether a sandbox confined the session of `events` for as long as it ran. A log from before
/// a resume said so goes by what stands before it.
pub(super) fn was_confined(events: &[Event]) -> bool {
    let mut executors = events.iter().filter_map(|event| match &event.payload {
        EventPayload::SessionCreated { executor, .. } => Some(executor),
        EventPayload::SessionResumed { executor, .. }
        | EventPayload::SessionReloaded { executor, .. } => executor.as_ref(),
        _ => None,
    });
    !executors.any(|executor| executor == DEFAULT_SANDBOX_MODE)
}

/// The system prompt that the session of `events` was last on.
fn prompt_of(events: &[Event]) -> Option<(&BlobRef, Option<&PromptLayout>)> {
    let mut last = None;
    let mut layouts: Vec<(&BlobRef, &PromptLayout)> = Vec::new();
    for event in events {
        let (blob, layout) = match &event.payload {
            EventPayload::SessionCreated {
                system_prompt_blob,
                system_prompt_layout,
                ..
            }
            | EventPayload::SessionResumed {
                system_prompt_blob,
                system_prompt_layout,
                ..
            }
            | EventPayload::SessionReloaded {
                system_prompt_blob,
                system_prompt_layout,
                ..
            } => (system_prompt_blob, system_prompt_layout.as_ref()),
            EventPayload::PromptRenewed {
                system_prompt_blob,
                system_prompt_layout,
                ..
            } => (system_prompt_blob, Some(system_prompt_layout)),
            _ => continue,
        };
        layouts.extend(layout.map(|layout| (blob, layout)));
        last = Some(blob);
    }
    let blob = last?;
    // An earlier record of the same prompt can be the one that has it.
    let layout = layouts.iter().rev().find(|(of, _)| *of == blob);
    Some((blob, layout.map(|(_, layout)| *layout)))
}

/// The blobs of a stored session, which nothing is added to.
#[derive(Debug)]
struct SavedBlobs(PathBuf);

impl BlobStore for SavedBlobs {
    fn write(&self, _bytes: &[u8]) -> Result<BlobRef> {
        Err(Error::Other("a saved session is only read".to_owned()))
    }

    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        read_blob_in(&self.0, blob).map_err(unread)
    }
}
