//! What a person calls the models a command speaks of.

use servo_agent_plugin_sdk::{FrontendServices, ModelNames, SessionHandle};

/// The names that the config of `session`'s folder and the public catalog give.
///
/// A surface that knows none answers with an empty set, which shows every ID as it is.
pub(crate) async fn of(services: &dyn FrontendServices, session: &dyn SessionHandle) -> ModelNames {
    let Some(surfaces) = services.surfaces() else {
        return ModelNames::default();
    };
    let Some(folder) = session.cwd().or_else(|| std::env::current_dir().ok()) else {
        return ModelNames::default();
    };
    // It reads files.
    let read = tokio::task::spawn_blocking(move || surfaces.model_names(&folder));
    read.await.unwrap_or_default()
}
