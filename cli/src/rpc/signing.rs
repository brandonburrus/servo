//! Signing in to GitHub from an app. The `github` plugin does it, and knows what is kept where.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use servo_agent_core::ProjectConfigPolicy;
use servo_agent_plugin_github::{Account, SignInProblem, Via};
use servo_agent_sdk::protocol::rpc::{
    CancelGitHubSignIn, GitHubCode, GitHubSignInProblem, GitHubSignedIn, GitHubStanding, GitHubVia,
    ReadGitHub, SignInToGitHub, SignOutOfGitHub,
};
use servo_agent_sdk::{EmptyResult, ErrorCode, RpcError, SecretsSlot};
use tokio::task::AbortHandle;

use super::pulling::PLUGIN;
use super::workspaces::{Result, beside};
use super::{App, failure};
use crate::app;
use crate::verbs::Load;

/// The sign-in that waits for its code, of which there is one.
#[derive(Default)]
pub(super) struct Signing(Mutex<Waiting>);

#[derive(Default)]
struct Waiting {
    /// How many there were, so that one which ends knows whether it is still the one.
    given: u64,
    task: Option<AbortHandle>,
}

impl Signing {
    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The number of the sign-in that the app asks for now, which ends the one before.
    pub(super) fn next(&self) -> u64 {
        let mut waiting = self.waiting();
        waiting.given += 1;
        if let Some(task) = waiting.task.take() {
            task.abort();
        }
        waiting.given
    }

    /// End the one that waits, or that is still on its way to.
    pub(super) fn end(&self) {
        self.next();
    }
}

impl App {
    /// The owner's account at GitHub, with the settings as they are now.
    fn account(&self) -> Result<Account> {
        let (sources, _, plugins) = app::load_at(
            Some(&self.home),
            ProjectConfigPolicy::UserOnly,
            Load::Listing,
            self.projects.given(),
        )
        .map_err(|fail| failure(&fail))?;
        if !plugins.enabled().any(|manifest| manifest.id == PLUGIN) {
            return Err(RpcError::of(
                ErrorCode::NotAvailable,
                "the github plugin is turned off",
                "run servo plugin enable github, or set github.disabled to false",
            ));
        }
        let slot = SecretsSlot::new();
        slot.provide(plugins.secret_store());
        let host = app::host_context(&sources);
        Ok(Account::new(slot.handle(), host.servo_home()))
    }

    /// Tell the app how `entered` ends, unless another sign-in or a cancel comes first. One that
    /// came since the number `mine` was given ends it here.
    pub(super) fn sign_in_with(
        self: &Arc<Self>,
        mine: u64,
        entered: impl Future<Output = std::result::Result<String, SignInProblem>> + Send + 'static,
    ) -> Result<()> {
        let mut waiting = self.signing.waiting();
        if waiting.given != mine {
            return Err(cancelled());
        }
        let app = Arc::clone(self);
        let task = tokio::spawn(async move {
            let said = match entered.await {
                Ok(login) => GitHubSignedIn::new(login),
                Err(problem) => GitHubSignedIn::failed(kind_of(&problem), problem.to_string()),
            };
            let mut waiting = app.signing.waiting();
            if waiting.given != mine {
                return;
            }
            waiting.task = None;
            app.pulling.forget();
            app.tell(&said);
        });
        waiting.task = Some(task.abort_handle());
        Ok(())
    }
}

/// The answer to a sign-in that the app gave up before it could begin.
pub(super) fn cancelled() -> RpcError {
    RpcError::of(
        ErrorCode::Other,
        "the sign-in was cancelled",
        "start another one",
    )
}

fn kind_of(problem: &SignInProblem) -> GitHubSignInProblem {
    match problem {
        SignInProblem::Expired => GitHubSignInProblem::Expired,
        SignInProblem::Denied => GitHubSignInProblem::Denied,
        SignInProblem::NoStore(_) => GitHubSignInProblem::NotKept,
        _ => GitHubSignInProblem::Unreachable,
    }
}

fn refused(problem: &SignInProblem) -> RpcError {
    let (code, hint) = match problem {
        SignInProblem::NoStore(_) => (
            ErrorCode::NotAvailable,
            "check the system keychain, or sign in with gh auth login",
        ),
        _ => (ErrorCode::Connect, "check the network and try again"),
    };
    RpcError::of(code, problem.to_string(), hint)
}

async fn account_of(app: &Arc<App>) -> Result<Account> {
    let app = Arc::clone(app);
    beside(move || app.account()).await
}

pub(super) async fn status(app: Arc<App>, _: ReadGitHub) -> Result<GitHubStanding> {
    let account = account_of(&app).await?;
    let (via, login) = match account.via(&app.home).await {
        Via::Servo(login) => (GitHubVia::Servo, Some(login)),
        Via::Gh(login) => (GitHubVia::Gh, login),
        _ => (GitHubVia::None, None),
    };
    Ok(GitHubStanding::new(via, account.choose_url()).with_login(login))
}

pub(super) fn sign_in(
    app: Arc<App>,
    _: SignInToGitHub,
) -> impl Future<Output = Result<GitHubCode>> + Send {
    // Taken before the next message is read, so that a cancel after it is of this one.
    let mine = app.signing.next();
    begin(app, mine)
}

async fn begin(app: Arc<App>, mine: u64) -> Result<GitHubCode> {
    let account = account_of(&app).await?;
    let entering = account.begin().await.map_err(|why| refused(&why))?;
    let code = GitHubCode::new(&entering.code, entering.url, entering.lasts.as_secs());
    app.sign_in_with(mine, async move { account.finish(entering).await })?;
    Ok(code)
}

pub(super) fn cancel(
    app: Arc<App>,
    _: CancelGitHubSignIn,
) -> impl Future<Output = Result<EmptyResult>> + Send {
    // As above: one that is asked for after this is not the one that is cancelled.
    app.signing.end();
    std::future::ready(Ok(EmptyResult::new()))
}

pub(super) fn sign_out(
    app: Arc<App>,
    _: SignOutOfGitHub,
) -> impl Future<Output = Result<EmptyResult>> + Send {
    app.signing.end();
    signed_out(app)
}

async fn signed_out(app: Arc<App>) -> Result<EmptyResult> {
    let account = account_of(&app).await?;
    account.sign_out().await.map_err(|why| refused(&why))?;
    app.pulling.forget();
    Ok(EmptyResult::new())
}
