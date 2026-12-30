//! The commands a run went without, because they needed permission and nobody was
//! there to give it.

use servo_agent_sdk::{
    ApprovalBy, EventPayload, GrantDecision, GrantId, GrantRequest, PermissionAccess,
    PermissionCause, PermissionDecision, PermissionId, PermissionItem, display_safe,
};

/// Collects them from the session's events, for a run to list at its end.
#[derive(Debug, Default)]
pub(crate) struct Refused {
    open: Vec<(PermissionId, Vec<String>)>,
    grants: Vec<(GrantId, String)>,
    lines: Vec<String>,
}

impl Refused {
    pub(crate) fn note(&mut self, payload: &EventPayload) {
        match payload {
            EventPayload::PermissionRequested {
                permission_id,
                line,
                items,
                unreadable,
                ..
            } => {
                let lines = match unreadable {
                    Some(why) => vec![format!("{line} (it could not be read: {why})")],
                    None => items.iter().map(described).collect(),
                };
                self.open.push((permission_id.clone(), lines));
            }
            EventPayload::PermissionResolved {
                permission_id,
                answer,
                by,
                ..
            } => {
                let Some(at) = self.open.iter().position(|(id, _)| id == permission_id) else {
                    return;
                };
                let (_, lines) = self.open.remove(at);
                if *answer == PermissionDecision::Deny && *by == ApprovalBy::Policy {
                    for line in lines {
                        self.list(&line);
                    }
                }
            }
            EventPayload::GrantRequested {
                grant_id, request, ..
            } => self.grants.push((grant_id.clone(), wanted(request))),
            EventPayload::GrantResolved {
                grant_id,
                decision,
                by,
            } => {
                let Some(at) = self.grants.iter().position(|(id, _)| id == grant_id) else {
                    return;
                };
                let (_, line) = self.grants.remove(at);
                if *decision == GrantDecision::Deny && *by == ApprovalBy::Policy {
                    self.list(&line);
                }
            }
            _ => {}
        }
    }

    fn list(&mut self, line: &str) {
        let line = display_safe(line).into_owned();
        if !self.lines.contains(&line) {
            self.lines.push(line);
        }
    }

    /// One line for each, with what asked for permission. A command tried twice
    /// is listed once.
    pub(crate) fn lines(&self) -> &[String] {
        &self.lines
    }
}

fn wanted(request: &GrantRequest) -> String {
    let ports: Vec<String> = request.ports().iter().map(u16::to_string).collect();
    let noun = if ports.len() == 1 { "port" } else { "ports" };
    let what = format!("listening on {noun} {}", ports.join(", "));
    match request.detail() {
        Some(command) => format!("{what}: {command}"),
        None => what,
    }
}

fn described(item: &PermissionItem) -> String {
    let what = match (&item.path, item.access) {
        (Some(path), Some(PermissionAccess::Read)) => format!("reading {path}"),
        (Some(path), _) => format!("writing {path}"),
        _ => item
            .words
            .iter()
            .map(|word| word.as_deref().unwrap_or("..."))
            .collect::<Vec<_>>()
            .join(" "),
    };
    let why = match &item.cause {
        PermissionCause::Entry { entry, source, .. } => match source {
            Some(source) => format!("\"{entry}\" in {source}"),
            None => format!("\"{entry}\""),
        },
        PermissionCause::Mode { mode, .. } => format!("permission mode {}", mode.as_str()),
        PermissionCause::Reviewer { failed: true, .. } => "not reviewed".to_owned(),
        PermissionCause::Reviewer { reason, .. } => format!("flagged: {reason}"),
        _ => return what,
    };
    format!("{what} ({why})")
}

#[cfg(test)]
mod tests {
    use super::*;
    use servo_agent_sdk::{PermissionMode, PermissionVerdict};

    fn command(words: &[Option<&str>], cause: PermissionCause) -> PermissionItem {
        PermissionItem::command(
            words.iter().map(|word| word.map(str::to_owned)).collect(),
            PermissionVerdict::Ask,
            cause,
        )
    }

    fn asked(id: &str, items: Vec<PermissionItem>, unreadable: Option<&str>) -> EventPayload {
        EventPayload::PermissionRequested {
            permission_id: PermissionId::from(id),
            call_id: None,
            line: "eval $X".to_owned(),
            items,
            unreadable: unreadable.map(str::to_owned),
            rerun: false,
            agent: None,
            shell: None,
        }
    }

    fn answered(id: &str, answer: PermissionDecision, by: ApprovalBy) -> EventPayload {
        EventPayload::PermissionResolved {
            keyed: Vec::new(),
            permission_id: PermissionId::from(id),
            answer,
            by,
            reason: None,
        }
    }

    #[test]
    fn a_reviewed_command_says_what_the_reviewer_made_of_it() {
        let push = |failed| {
            let cause = PermissionCause::reviewer("it publishes", 2, failed);
            command(&[Some("npm"), Some("publish")], cause)
        };
        for (failed, said) in [
            (false, "npm publish (flagged: it publishes)"),
            (true, "npm publish (not reviewed)"),
        ] {
            let mut refused = Refused::default();
            refused.note(&asked("perm_1", vec![push(failed)], None));
            refused.note(&answered(
                "perm_1",
                PermissionDecision::Deny,
                ApprovalBy::Policy,
            ));
            assert_eq!(refused.lines(), [said]);
        }
    }

    #[test]
    fn a_command_nobody_could_answer_for_is_listed_once_with_its_entry() {
        let push = || {
            command(
                &[Some("git"), Some("push"), None],
                PermissionCause::entry("git push", Some("config.json".to_owned())),
            )
        };
        let mut refused = Refused::default();
        for id in ["perm_1", "perm_2"] {
            refused.note(&asked(id, vec![push()], None));
            refused.note(&answered(id, PermissionDecision::Deny, ApprovalBy::Policy));
        }
        assert_eq!(
            refused.lines(),
            ["git push ... (\"git push\" in config.json)"]
        );
    }

    #[test]
    fn an_unreadable_line_a_file_and_a_mode_each_say_what_asked() {
        let mut refused = Refused::default();
        refused.note(&asked("perm_1", Vec::new(), Some("its name is not known")));
        refused.note(&answered(
            "perm_1",
            PermissionDecision::Deny,
            ApprovalBy::Policy,
        ));
        refused.note(&asked(
            "perm_2",
            vec![
                PermissionItem::file(
                    "/work/a\u{1b}[31m",
                    PermissionAccess::Write,
                    PermissionVerdict::Ask,
                    PermissionCause::entry("a*", None),
                ),
                command(
                    &[Some("npm")],
                    PermissionCause::mode(PermissionMode::Manual, None),
                ),
            ],
            None,
        ));
        refused.note(&answered(
            "perm_2",
            PermissionDecision::Deny,
            ApprovalBy::Policy,
        ));

        assert_eq!(
            refused.lines()[0],
            "eval $X (it could not be read: its name is not known)"
        );
        assert!(refused.lines()[1].starts_with("writing /work/a"));
        assert!(!refused.lines()[1].contains('\u{1b}'));
        assert_eq!(refused.lines()[2], "npm (permission mode manual)");
    }

    #[test]
    fn what_a_hook_refused_or_someone_allowed_is_not_on_the_list() {
        let mut refused = Refused::default();
        let item = || command(&[Some("rm")], PermissionCause::entry("rm", None));
        refused.note(&asked("perm_1", vec![item()], None));
        refused.note(&answered(
            "perm_1",
            PermissionDecision::Deny,
            ApprovalBy::Hook,
        ));
        refused.note(&asked("perm_2", vec![item()], None));
        refused.note(&answered(
            "perm_2",
            PermissionDecision::Once,
            ApprovalBy::Hook,
        ));
        refused.note(&answered(
            "perm_9",
            PermissionDecision::Deny,
            ApprovalBy::Policy,
        ));
        assert!(refused.lines().is_empty());
    }

    #[test]
    fn a_port_nobody_could_allow_is_on_the_list() {
        let mut refused = Refused::default();
        let mut ask = |id: &str, ports: Vec<u16>, by| {
            refused.note(&EventPayload::GrantRequested {
                grant_id: GrantId::from(id),
                call_id: None,
                request: GrantRequest::listen(ports, "npm run dev"),
                agent: None,
            });
            refused.note(&EventPayload::GrantResolved {
                grant_id: GrantId::from(id),
                decision: GrantDecision::Deny,
                by,
            });
        };
        ask("grant_1", vec![5173], ApprovalBy::Policy);
        ask("grant_2", vec![5173, 5174], ApprovalBy::Policy);
        ask("grant_3", vec![8080], ApprovalBy::User);
        assert_eq!(
            refused.lines(),
            [
                "listening on port 5173: npm run dev",
                "listening on ports 5173, 5174: npm run dev"
            ]
        );
    }
}
