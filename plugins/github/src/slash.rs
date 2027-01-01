//! `/github`: who is signed in, and signing in and out.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandActivity, CommandDoc, Completion, Error, FrontendServices, NoticeKind, OpenPage, Page,
    Result, SessionHandle, SlashCommand,
};

use crate::account::Account;
use crate::reader::Reader;
use crate::repository::Repository;
use crate::signing::{self, Standing, Wants};
use crate::writer::Reach;

/// Where the owner takes back what they allowed Servo, which only GitHub can do.
const AUTHORIZED: &str = "https://github.com/settings/apps/authorizations";

const SUBCOMMANDS: [(&str, &str); 2] = [
    ("sign-in", "Sign in with a code that you enter on GitHub"),
    ("sign-out", "Forget the sign-in on this computer"),
];

pub(crate) struct GitHubSlash {
    pub(crate) account: Account,
    pub(crate) folder: PathBuf,
    /// The project's repository, in a project that the owner trusts.
    pub(crate) reader: Option<Arc<Reader>>,
}

#[async_trait]
impl SlashCommand for GitHubSlash {
    fn name(&self) -> &str {
        "github"
    }

    fn summary(&self) -> &str {
        "Show who is signed in to GitHub, sign in, or sign out."
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Checking your GitHub sign-in")
            .with_form("sign-in", "Signing in to GitHub")
            .with_form("sign-out", "Signing out of GitHub")
    }

    fn opens(&self) -> bool {
        true
    }

    fn usage(&self) -> &str {
        "[sign-in|sign-out]"
    }

    fn details(&self) -> &str {
        "Servo needs a login to GitHub for two things. One is mentioning an issue or a pull \
         request by its number in a message, such as `fix the crash in #123`, which gives the \
         model its title and text. The other is `/auto-merge`, which takes a pull request to a \
         merge.\n\nServo uses its own sign-in where it reaches the repository, and the one of \
         the GitHub CLI, `gh`, elsewhere. The page says which it is for this project, and what \
         Servo may do there."
    }

    fn subcommands(&self) -> Vec<CommandDoc> {
        SUBCOMMANDS
            .map(|(name, summary)| CommandDoc::new(name, summary))
            .to_vec()
    }

    async fn completions(
        &self,
        args: &str,
        _services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Vec<Completion> {
        let offered = SUBCOMMANDS.iter();
        let offered = offered.filter(|(name, _)| name.starts_with(args.trim_start()));
        offered
            .map(|(name, summary)| Completion::new(*name, *summary))
            .collect()
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        match args.trim() {
            "" => self.page(services).await,
            "sign-in" => {
                let page = services.open_page(Page::to_ask_on("GitHub")).await?;
                self.sign_in(services, &*page).await
            }
            "sign-out" => self.sign_out(services).await,
            other => Err(Error::Invalid(format!(
                "/github takes sign-in or sign-out, not `{other}`"
            ))),
        }
    }
}

impl GitHubSlash {
    async fn project(&self) -> Option<(&Repository, &Reach)> {
        self.reader.as_ref()?.project().await
    }

    async fn page(&self, services: &dyn FrontendServices) -> Result<()> {
        let page = services.open_page(Page::to_ask_on("GitHub")).await?;
        let project = self.project().await;
        loop {
            let standing = Standing::of(&self.account, &self.folder, project).await;
            match signing::overview(&standing, &self.account, project, &*page).await {
                Wants::Again => {}
                Wants::Nothing => return Ok(()),
                Wants::SignOut => {
                    if signing::signs_out(&*page).await {
                        return self.sign_out(services).await;
                    }
                }
                Wants::SignIn => return self.sign_in(services, &*page).await,
            }
        }
    }

    async fn sign_in(&self, services: &dyn FrontendServices, page: &dyn OpenPage) -> Result<()> {
        let Some(login) = signing::enter(&self.account, page).await else {
            return Ok(());
        };
        if let Some((repository, reach)) = self.project().await
            && repository.is_on_github()
        {
            signing::choose(&self.account, &login, reach, repository, page).await;
        }
        services.notice(
            NoticeKind::Feedback,
            &format!("Signed in to GitHub as @{login}"),
        );
        services.done();
        Ok(())
    }

    async fn sign_out(&self, services: &dyn FrontendServices) -> Result<()> {
        if self.account.login().await.is_none() {
            services.notice(
                NoticeKind::Feedback,
                "Servo has no sign-in to GitHub on this computer",
            );
            return Ok(());
        }
        let out = self.account.sign_out().await;
        out.map_err(|problem| Error::Invalid(problem.to_string()))?;
        services.notice(
            NoticeKind::Feedback,
            &format!(
                "Signed out of GitHub\nTo take the permission back on GitHub too: {AUTHORIZED}"
            ),
        );
        services.done();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
