//! What Servo reads for a widget: files, tokens, and the pull request.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::{ChangeStatus, ChangeView, GitHubReader, SessionHandle};

use crate::hub::apart;
use crate::project::branch;

/// The most files and checks that a widget is told of.
const FILES_MOST: usize = 500;

/// The files that the last turn changed. `None` when nobody can say.
pub(crate) async fn files(session: &Arc<dyn SessionHandle>) -> Option<Value> {
    let changes = session.changes(&ChangeView::Turn).await.ok()?;
    let files = changes.files.iter().take(FILES_MOST).map(|file| {
        let status = match file.status {
            ChangeStatus::Added => "added",
            ChangeStatus::Deleted => "deleted",
            ChangeStatus::Renamed => "renamed",
            _ => "modified",
        };
        let counts = file.counts.unwrap_or_default();
        json!({
            "path": file.path, "status": status,
            "added": counts.added, "removed": counts.removed,
        })
    });
    Some(json!({"files": files.collect::<Vec<_>>()}))
}

/// What the session and its agents used.
pub(crate) async fn usage(session: &Arc<dyn SessionHandle>) -> Value {
    let report = session.spending_report().await.ok().flatten();
    let report = report.unwrap_or_default();
    let sum = |of: fn(&servo_agent_plugin_sdk::Usage) -> u64| -> u64 {
        report.entries.iter().map(|entry| of(&entry.usage)).sum()
    };
    json!({
        "model": session.model(),
        "input_tokens": sum(|usage| usage.input_tokens),
        "output_tokens": sum(|usage| usage.output_tokens),
        // From trillionths of a dollar.
        "cost_usd": report.totals().cost.map(|cost| cost as f64 / 1e12),
    })
}

const PULL: &str = "nodes { number title url state isDraft commits(last: 1) { nodes { commit { \
statusCheckRollup { contexts(first: 100) { nodes { __typename \
... on CheckRun { name status conclusion databaseId \
checkSuite { workflowRun { workflow { name } } } } \
... on StatusContext { context state } } } } } } } }";

/// The open pull request of the branch in `cwd`, as Servo's own sign-in reads it. `None` when
/// that could not be asked now, so that what a widget knows stays.
pub(crate) async fn pull_request(
    reader: Option<Arc<dyn GitHubReader>>,
    cwd: Option<PathBuf>,
) -> Option<Value> {
    let none = Some(json!({"pull_request": null}));
    let (Some(reader), Some(cwd)) = (reader, cwd) else {
        return none;
    };
    let branch = apart(move || Ok(branch(&cwd))).await.ok()?;
    let Some(branch) = branch else { return none };
    if reader.repository().await.is_none() {
        return none;
    }
    let branch = Value::from(branch);
    let query = format!(
        "query($owner: String!, $name: String!) {{ repository(owner: $owner, name: $name) {{ \
         pullRequests(headRefName: {branch}, states: OPEN, first: 1, \
         orderBy: {{field: CREATED_AT, direction: DESC}}) {{ {PULL} }} }} }}"
    );
    let answer = reader.query(&query, None).await.ok()?;
    let nodes = answer.pointer("/data/repository/pullRequests/nodes")?;
    let Some(pull) = nodes.get(0) else {
        return none;
    };
    let is_draft = pull.get("isDraft").and_then(Value::as_bool) == Some(true);
    let contexts = "/commits/nodes/0/commit/statusCheckRollup/contexts/nodes";
    let contexts = pull.pointer(contexts).and_then(Value::as_array);
    Some(json!({"pull_request": {
        "number": pull.get("number"),
        "title": pull.get("title"),
        "url": pull.get("url"),
        "state": if is_draft { "draft" } else { "open" },
        "checks": checks(contexts.map_or(&[][..], Vec::as_slice)),
    }}))
}

/// The checks among `contexts`. One that was run again is there twice, and only the last
/// time counts.
fn checks(contexts: &[Value]) -> Vec<Value> {
    let mut checks: Vec<(&str, Option<&str>, u64, &str)> = Vec::new();
    for context in contexts {
        let text = |key: &str| context.get(key).and_then(Value::as_str);
        let Some(name) = text("name").or(text("context")) else {
            continue;
        };
        let state = text("state").or(match text("status") {
            Some("COMPLETED") => text("conclusion"),
            _ => Some("PENDING"),
        });
        let state = match state {
            Some("SUCCESS" | "NEUTRAL") => "passed",
            Some("SKIPPED") => "skipped",
            Some("PENDING" | "EXPECTED") => "running",
            _ => "failed",
        };
        // Two workflows can have a check of the same name.
        let workflow = context.pointer("/checkSuite/workflowRun/workflow/name");
        let workflow = workflow.and_then(Value::as_str);
        let id = context.get("databaseId").and_then(Value::as_u64);
        let id = id.unwrap_or_default();
        let is_same =
            |check: &&mut (&str, Option<&str>, u64, &str)| (check.0, check.1) == (name, workflow);
        match checks.iter_mut().find(is_same) {
            Some(check) if id > check.2 => (check.2, check.3) = (id, state),
            Some(_) => {}
            None => checks.push((name, workflow, id, state)),
        }
    }
    let checks = checks.into_iter();
    checks
        .map(|(name, _, _, state)| json!({"name": name, "state": state}))
        .collect()
}

pub(crate) fn runs_checks(pull: &Value) -> bool {
    let checks = pull
        .pointer("/pull_request/checks")
        .and_then(Value::as_array);
    checks.is_some_and(|checks| checks.iter().any(|check| check["state"] == "running"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_that_ran_again_counts_once_as_it_ended_last() {
        let contexts = [
            json!({"name": "test", "status": "COMPLETED", "conclusion": "FAILURE", "databaseId": 1}),
            json!({"name": "test", "status": "COMPLETED", "conclusion": "SUCCESS", "databaseId": 2}),
            json!({"name": "docs", "status": "COMPLETED", "conclusion": "SKIPPED", "databaseId": 3}),
            json!({"name": "mac", "status": "IN_PROGRESS", "databaseId": 4}),
            json!({"context": "deploy", "state": "ERROR"}),
        ];
        let read = checks(&contexts);
        assert_eq!(
            read,
            [
                json!({"name": "test", "state": "passed"}),
                json!({"name": "docs", "state": "skipped"}),
                json!({"name": "mac", "state": "running"}),
                json!({"name": "deploy", "state": "failed"}),
            ]
        );
        assert!(runs_checks(&json!({"pull_request": {"checks": read}})));
        assert!(!runs_checks(&json!({"pull_request": null})));
    }
}
