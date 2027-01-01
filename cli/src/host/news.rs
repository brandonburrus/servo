//! What the hosts of other sessions have for this terminal's owner to hear.

use std::collections::BTreeMap;

use servo_agent_core::host::HostRecord;
use servo_agent_plugin_sdk::SessionId;

/// What the owner has been told here, or could have seen before this terminal looked.
#[derive(Default)]
pub(super) struct Told {
    /// When the last news of each session was from. There is none before the first look.
    at: Option<BTreeMap<SessionId, String>>,
}

impl Told {
    /// What is new in `hosts` since the last look, a line for each session that no surface
    /// shows and that a person started. The first look finds nothing new, and `looked_at` is on screen in this terminal,
    /// although it is not open here.
    pub(super) fn look(
        &mut self,
        hosts: Vec<HostRecord>,
        looked_at: Option<&SessionId>,
    ) -> Vec<String> {
        let first = self.at.is_none();
        let told = self.at.get_or_insert_default();
        let mut lines = Vec::new();
        for host in hosts {
            let Some(news) = host.news.filter(|_| !host.automation) else {
                continue;
            };
            if told.get(&host.session) == Some(&news.at) {
                continue;
            }
            told.insert(host.session.clone(), news.at);
            // A surface that has it open has told the owner, also when it is closed later.
            if !first && host.surfaces == 0 && looked_at != Some(&host.session) {
                let id = host.session;
                let title = host.title.unwrap_or_else(|| id.to_string());
                // `Billing export needs you: permission`. Any other line stands on its own.
                let says = match news.line.strip_prefix("Needs you") {
                    Some(what) => format!("{title} needs you{what}"),
                    None => format!("{title}: {}", news.line),
                };
                lines.push(format!("{says}. Open it with servo session resume {id}"));
            }
        }
        lines
    }
}

#[cfg(test)]
mod tests;
