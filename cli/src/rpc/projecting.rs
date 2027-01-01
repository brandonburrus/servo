//! Making a chat a project: `sessions.make_project`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use servo_agent_core::{ProjectConfigPolicy, SessionStore, copy_files, is_chat};
use servo_agent_plugin_sdk::protocol::rpc::MakeProject;
use servo_agent_plugin_sdk::{
    EmptyResult, Error, ErrorCode, RpcError, SessionDriver as _, SessionId, SessionRef as _,
};

use super::workspaces::{NewProject, Places, Result, beside};
use super::{App, failure, refusal};
use crate::host::Asked;
use crate::sessions::{self, moving, stopping};

pub(super) async fn make(app: Arc<App>, asked: MakeProject) -> Result<EmptyResult> {
    let id = asked.id;
    app.stored(&id).await?;
    let cwd = app.library.cwd_of(&id).await.map_err(refusal)?;
    let cwd = cwd.ok_or_else(|| {
        let problem = "the session has no log yet: send a message, then make it a project";
        refusal(Error::Invalid(problem.to_owned()))
    })?;
    let chat = Some(cwd).filter(|cwd| cwd.to_str().is_some_and(|cwd| is_chat(cwd, &id)));
    let chat = chat.ok_or_else(|| {
        let problem = format!("session {id} is no chat");
        refusal(Error::Invalid(problem))
    })?;
    let places = Arc::clone(&app.places);
    let project = beside(move || places.plan(&asked.path, asked.name, asked.git)).await?;
    refuse_busy(&app, &id).await?;

    let links = app.hold(&id);
    let made = match stopping::stop(&id).await {
        Ok(()) => {
            let (places, session, from) = (Arc::clone(&app.places), id.clone(), chat.clone());
            beside(move || carry_over(&places, &session, &from, project)).await
        }
        Err(fail) => Err(failure(&fail)),
    };
    let dir = match &made {
        Ok((project, trusted)) => {
            // It goes on as it did. Whoever opens it next is asked.
            let policy = match trusted {
                true => ProjectConfigPolicy::RequireTrust,
                false => ProjectConfigPolicy::IgnoreUntrusted,
            };
            app.projects.treat(&project.path, policy);
            &project.path
        }
        Err(_) => &chat,
    };
    let stored = Asked::Stored {
        id: id.clone(),
        model: None,
    };
    let start = app.library.start_in(stored, Some(dir));
    app.go_on(links, id, start).await;
    made.map(|_| EmptyResult::new())
}

/// Fail when something still works in the session `id`.
pub(super) async fn refuse_busy(app: &App, id: &SessionId) -> Result<()> {
    match is_at_work(app, id).await? {
        false => Ok(()),
        true => Err(RpcError::of(
            ErrorCode::Busy,
            format!("session {id} is still at work"),
            "wait until its turn and its jobs are done",
        )),
    }
}

/// How long a session has to settle after a turn whose end was told.
const SETTLES: Duration = Duration::from_secs(1);

/// Whether something works in the session `id`, by its own word: what its host writes down
/// about it comes a moment later.
pub(super) async fn is_at_work(app: &App, id: &SessionId) -> Result<bool> {
    let hosts = app.hosts.for_preview();
    let Some(session) = hosts.running(id).await.map_err(refusal)? else {
        return Ok(false);
    };
    if !session.standing().empty {
        // The end of a turn is told before the session stops counting it, so a client that
        // acts on that end can ask in between. It does not matter how the turn went.
        let _ = tokio::time::timeout(SETTLES, session.wait_idle()).await;
    }
    let is_empty = session.standing().empty;
    let _ = session.leave().await;
    Ok(!is_empty)
}

/// Make `project` with a copy of the files in `chat`, and move the session there. Until it is
/// moved a failure leaves nothing behind. Answers whether the project is trusted.
fn carry_over(
    places: &Places,
    id: &SessionId,
    chat: &Path,
    project: NewProject,
) -> Result<(NewProject, bool)> {
    let store = SessionStore::new(places.home());
    let tree = moving::held(&store, id).map_err(|fail| failure(&fail))?;
    project.make(|path| copy_files(chat, path).map_err(|error| failure(&sessions::fail(error))))?;
    if let Err(fail) = moving::move_held(&store, tree, &project.said) {
        // The log of the session itself is written last.
        let moved = store.cwd_of(id).is_some_and(|cwd| cwd == project.path);
        if !moved {
            project.unmake();
            return Err(failure(&fail));
        }
    }
    // From here on it is a project. What fails now takes nothing from it.
    let trusted = places.trust(&project).unwrap_or(false);
    let _ = places.mark(&project);
    let _ = store.remove_chat_folder(id);
    Ok((project, trusted))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use servo_agent_plugin_sdk::PROJECT_MCP_FILE;

    use super::*;
    use crate::app::Given;
    use crate::projects::Projects;

    /// A command in the chat can leave a `.git` that leads to another repository.
    #[test]
    fn what_a_chat_left_neither_leads_git_away_nor_gets_trust() {
        let root = tempfile::tempdir().expect("a folder");
        let root = root.path().canonicalize().expect("a folder");
        let [home, elsewhere] = ["home", "elsewhere"].map(|name| {
            let path = root.join(name);
            std::fs::create_dir(&path).expect("a folder");
            path
        });
        let places = Places::new(
            home,
            Arc::default(),
            Projects::new(ProjectConfigPolicy::RequireTrust, Given::default()),
        );
        let project = places.plan(&root.join("notes"), None, true).expect("free");
        let link = |path: &Path| {
            symlink(&elsewhere, path.join(".git")).expect("a link");
            Ok(())
        };
        project.make(link).expect("made");
        assert!(project.path.join(".git").is_symlink());
        let there = std::fs::read_dir(&elsewhere).expect("a folder").count();
        assert_eq!(there, 0, "nothing was written there");
        std::fs::remove_file(project.path.join(".git")).expect("removed");
        std::fs::write(project.path.join(PROJECT_MCP_FILE), "{}").expect("a file");
        assert!(!places.trust(&project).expect("read"), "it is asked about");
        std::fs::remove_file(project.path.join(PROJECT_MCP_FILE)).expect("removed");
        assert!(places.trust(&project).expect("read"));
    }
}
