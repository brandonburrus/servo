//! What the plugins of the session on screen contribute to the surface.
//!
//! It can change at any time: somebody else can have the session load its plugins again,
//! and what one draws around the prompt comes and goes. So the surface looks at it again
//! with the clock, and puts up only what is not up already.

use std::sync::Arc;

use servo_agent_plugin_sdk::{
    Dictation, FrontendServices, PromptAdornment, SessionHandle, SessionSurfaces,
    SlashCommandEntry, StatusContribution,
};

/// What was put up last.
#[derive(Default)]
pub(super) struct Contributed {
    commands: Vec<Arc<SlashCommandEntry>>,
    adornments: Vec<Arc<dyn PromptAdornment>>,
    statuses: Vec<Arc<dyn StatusContribution>>,
    dictations: Vec<Arc<dyn Dictation>>,
}

impl Contributed {
    /// Put up what `session`'s plugins contribute now, leaving in place whatever the host
    /// cannot say. Says whether anything was put up.
    pub(super) fn put_up(
        &mut self,
        services: &dyn FrontendServices,
        surfaces: &dyn SessionSurfaces,
        session: &Arc<dyn SessionHandle>,
    ) -> bool {
        let commands = taken(&mut self.commands, surfaces.slash_commands(session));
        if commands {
            services.replace_slash_commands(self.commands.clone());
        }
        let adornments = taken(&mut self.adornments, surfaces.prompt_adornments(session));
        if adornments {
            services.replace_prompt_adornments(self.adornments.clone());
        }
        let statuses = taken(&mut self.statuses, surfaces.statuses(session));
        if statuses {
            services.replace_statuses(self.statuses.clone());
        }
        let dictations = taken(&mut self.dictations, surfaces.dictations(session));
        if dictations {
            services.replace_dictations(self.dictations.clone());
        }
        commands || adornments || statuses || dictations
    }
}

/// Take over `now`, and say whether it is anything else than what is `up`.
fn taken<T: ?Sized>(up: &mut Vec<Arc<T>>, now: Option<Vec<Arc<T>>>) -> bool {
    let Some(now) = now else {
        return false;
    };
    let same = up.len() == now.len() && up.iter().zip(&now).all(|(up, now)| Arc::ptr_eq(up, now));
    if !same {
        *up = now;
    }
    !same
}
