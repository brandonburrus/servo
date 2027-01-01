use std::sync::Arc;

use servo_agent_plugin_sdk::{
    ConfigApplied, ConfigApply, Error, FrontendServices, Result, SessionHandle,
};

use crate::reload::{install_surfaces, say_warnings};
use crate::text::plain;

/// When a change that was written reaches this session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reached {
    Now,
    /// When the turn that runs has ended.
    AfterTurn,
    Later(ConfigApply),
}

impl Reached {
    /// What follows the change on the line that says it, if anything does.
    pub(crate) fn tail(self) -> &'static str {
        match self {
            Self::Now => "",
            Self::AfterTurn => ", for when this turn ends",
            Self::Later(ConfigApply::Restart) => ", for when you start Servo again",
            Self::Later(_) => ", for your next session",
        }
    }
}

/// Bring a change that was written to this session, unless it is one for later.
pub(crate) async fn apply(
    services: &dyn FrontendServices,
    session: &Arc<dyn SessionHandle>,
    when: ConfigApply,
) -> Result<Reached> {
    if when != ConfigApply::Reload {
        return Ok(Reached::Later(when));
    }
    let ConfigApplied::Now(report) = session.apply_config().await? else {
        return Ok(Reached::AfterTurn);
    };
    if let Some(surfaces) = services.surfaces() {
        install_surfaces(services, surfaces.as_ref(), session);
    }
    say_warnings(services, &report.attention);
    Ok(Reached::Now)
}

/// `error` on one line, for a page to say.
pub(crate) fn why(error: &Error) -> String {
    plain(&error.to_string())
}

/// What the page says when a change was written and this session could not take it.
pub(crate) fn kept(what: &str, error: &Error) -> String {
    format!(
        "{what}, but this session goes on without it: {}",
        why(error)
    )
}
