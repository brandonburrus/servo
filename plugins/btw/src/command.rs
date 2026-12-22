//! `/btw`: ask the model one question about the conversation so far.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{FrontendServices, Result, SessionHandle, SlashCommand};

/// What the fork is told ahead of the question. A constant, so the request is the
/// same every time and what the fork shares with the session stays the cached
/// prefix; the question comes last for the same reason.
const FRAME: &str = "This is a side question, asked while the conversation goes on. Answer it \
from the conversation so far, in one reply. No command can be run for it.\n\nQuestion: ";

/// The `/btw` slash command.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SideQuestion;

#[async_trait]
impl SlashCommand for SideQuestion {
    fn name(&self) -> &str {
        "btw"
    }

    fn summary(&self) -> &str {
        "Ask a side question without adding to the conversation"
    }

    fn usage(&self) -> &str {
        "<question>"
    }

    /// The box leaves the screen as it was, which a line echoed into the
    /// conversation would not.
    fn echoed(&self) -> bool {
        false
    }

    fn details(&self) -> &str {
        "Asks the model one question from the conversation so far, from a copy of it: no command \
         is run to answer, and the answer shows in a box that closes with a key. The \
         question and the answer are not added to the conversation or to the session log. It works \
         while a turn is running, answering from what has been committed so far."
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let question = args.trim();
        if question.is_empty() {
            services.print("`/btw` needs a question: `/btw <question>`");
            return Ok(());
        }
        let fork = session.ephemeral_fork().await?;
        let title = format!("/btw {}", question.lines().next().unwrap_or_default());
        let framed = format!("{FRAME}{question}");
        // The fork moves into the reply so that closing the box, which drops the
        // reply, drops the last handle on it and stops its work.
        services
            .aside(&title, Box::pin(async move { fork.ask(&framed).await }))
            .await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use futures::future::BoxFuture;
    use servo_agent_sdk::{
        ChildSpec, CommandDoc, Error, EventStream, ModelInfo, PickItem, SessionId, SessionManager,
        SessionSnapshot, Spawned, TurnId, TurnOutcome,
    };

    use super::*;

    /// What happened to one fake handle, kept outside it so a test can still read it
    /// after the command has taken the handle away.
    #[derive(Default)]
    struct Log {
        asked: Mutex<Vec<String>>,
        forks_requested: AtomicUsize,
        dropped: AtomicBool,
    }

    /// A session that hands out one prepared fork. As the fork it records what it
    /// was asked and answers with a canned reply, or a canned failure.
    struct Fake {
        log: Arc<Log>,
        answer: std::result::Result<String, String>,
        fork: Mutex<Option<Arc<Fake>>>,
    }

    impl Fake {
        fn answering(reply: &str) -> Self {
            Self {
                log: Arc::default(),
                answer: Ok(reply.to_owned()),
                fork: Mutex::new(None),
            }
        }

        fn failing(message: &str) -> Self {
            Self {
                log: Arc::default(),
                answer: Err(message.to_owned()),
                fork: Mutex::new(None),
            }
        }

        /// A session that can fork, and the fork's log. A session with no fork
        /// refuses, which is what one with nothing committed does.
        fn offering(fork: Option<Fake>) -> (Arc<Self>, Option<Arc<Log>>) {
            let fork_log = fork.as_ref().map(|fork| Arc::clone(&fork.log));
            let session = Self::answering("");
            *session.fork.lock().unwrap() = fork.map(Arc::new);
            (Arc::new(session), fork_log)
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.log.dropped.store(true, Ordering::SeqCst);
        }
    }

    #[async_trait]
    impl SessionHandle for Fake {
        fn id(&self) -> SessionId {
            SessionId::new("test")
        }

        fn depth(&self) -> u8 {
            0
        }

        async fn spawn(&self, _: ChildSpec) -> Result<Spawned> {
            Err(Error::Other("no children".to_owned()))
        }

        async fn ask(&self, task: &str) -> Result<String> {
            self.log.asked.lock().unwrap().push(task.to_owned());
            self.answer.clone().map_err(Error::Other)
        }

        async fn send(&self, _: &str) -> Result<TurnId> {
            Err(Error::Other("no sending".to_owned()))
        }

        async fn subscribe(&self, _: Option<u64>) -> Result<EventStream> {
            Err(Error::Other("no events".to_owned()))
        }

        async fn snapshot(&self) -> Result<SessionSnapshot> {
            Err(Error::Other("no snapshot".to_owned()))
        }

        async fn interrupt(&self) -> Result<()> {
            Ok(())
        }

        async fn wait_idle(&self) -> Result<TurnOutcome> {
            Err(Error::Other("no turn".to_owned()))
        }

        async fn set_model(&self, _: &str) -> Result<ModelInfo> {
            Err(Error::Other("no model".to_owned()))
        }

        async fn ephemeral_fork(&self) -> Result<Arc<dyn SessionHandle>> {
            self.log.forks_requested.fetch_add(1, Ordering::SeqCst);
            match self.fork.lock().unwrap().take() {
                Some(fork) => Ok(fork),
                None => Err(Error::Invalid("nothing committed to fork".to_owned())),
            }
        }
    }

    /// A surface that floats an aside: it keeps the future and returns at once, as
    /// the terminal one does, so a test can wait on the answer or close the box.
    #[derive(Default)]
    struct Surface {
        printed: Mutex<Vec<String>>,
        asides: Mutex<Vec<(String, BoxFuture<'static, Result<String>>)>>,
    }

    impl Surface {
        fn only_aside(&self) -> (String, BoxFuture<'static, Result<String>>) {
            let mut asides = self.asides.lock().unwrap();
            assert_eq!(asides.len(), 1, "one aside is opened");
            asides.remove(0)
        }
    }

    #[async_trait]
    impl FrontendServices for Surface {
        fn print(&self, markdown: &str) {
            self.printed.lock().unwrap().push(markdown.to_owned());
        }

        async fn aside(
            &self,
            title: &str,
            reply: BoxFuture<'static, Result<String>>,
        ) -> Result<()> {
            self.asides.lock().unwrap().push((title.to_owned(), reply));
            Ok(())
        }

        async fn ask(&self, _: &str) -> Result<String> {
            Ok(String::new())
        }

        async fn pick(&self, _: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
            Ok(None)
        }

        fn manager(&self) -> Arc<dyn SessionManager> {
            unreachable!("the command never asks for the manager")
        }

        async fn switch_to(&self, _: Arc<dyn SessionHandle>) -> Result<()> {
            Ok(())
        }

        fn slash_docs(&self) -> Vec<CommandDoc> {
            Vec::new()
        }

        fn quit(&self) {}
    }

    #[tokio::test]
    async fn the_question_is_put_to_a_fork_and_its_answer_fills_the_aside() {
        let (session, fork_log) = Fake::offering(Some(Fake::answering("because of Rayleigh")));
        let fork_log = fork_log.expect("a fork is on offer");
        let surface = Surface::default();

        SideQuestion
            .run("why is the sky blue?", &surface, session)
            .await
            .expect("runs");

        let (title, reply) = surface.only_aside();
        assert_eq!(title, "/btw why is the sky blue?");
        assert_eq!(reply.await.expect("answers"), "because of Rayleigh");
        let asked = fork_log.asked.lock().unwrap();
        assert_eq!(asked.len(), 1, "one question, one reply");
        assert!(asked[0].ends_with("why is the sky blue?"), "{}", asked[0]);
    }

    /// The aside returns at once on a surface that floats it, so there is nothing
    /// for Esc to cancel; the box is what closes, and closing it stops the fork.
    #[test]
    fn the_command_is_btw_with_a_question_to_give_it_and_nothing_to_cancel() {
        assert_eq!(SideQuestion.name(), "btw");
        assert_eq!(SideQuestion.usage(), "<question>");
        assert!(SideQuestion.aliases().is_empty());
        assert!(!SideQuestion.cancellable());
        assert!(!SideQuestion.summary().is_empty());
        assert!(!SideQuestion.summary().contains('\n'));
        let details = SideQuestion.details();
        assert!(
            details.contains("no command") && details.contains("not added"),
            "{details}"
        );
    }

    /// The box leaves nothing behind, and a line echoed into the conversation
    /// would be what it left.
    #[test]
    fn the_line_that_asks_is_not_echoed() {
        assert!(!SideQuestion.echoed());
    }

    /// With nothing to ask there is nothing to fork: a fork is a copy of the whole
    /// conversation, and no one should pay for one to be asked nothing.
    #[tokio::test]
    async fn no_question_prints_the_usage_and_forks_nothing() {
        for blank in ["", "   \n\t "] {
            let (session, _) = Fake::offering(Some(Fake::answering("unused")));
            let surface = Surface::default();

            SideQuestion
                .run(blank, &surface, session.clone())
                .await
                .expect("a blank question is not an error");

            assert_eq!(session.log.forks_requested.load(Ordering::SeqCst), 0);
            assert!(surface.asides.lock().unwrap().is_empty());
            let printed = surface.printed.lock().unwrap();
            assert_eq!(printed.len(), 1, "{printed:?}");
            assert!(printed[0].contains("/btw <question>"), "{}", printed[0]);
        }
    }

    /// A session with nothing committed has nothing to fork. That is the command's
    /// error to show, and no empty box is opened for it.
    #[tokio::test]
    async fn a_session_that_cannot_fork_is_the_commands_error_and_opens_no_aside() {
        let (session, _) = Fake::offering(None);
        let surface = Surface::default();

        let error = SideQuestion
            .run("anything?", &surface, session)
            .await
            .expect_err("the refusal is the command's error");

        assert!(
            error.to_string().contains("nothing committed to fork"),
            "{error}"
        );
        assert!(surface.asides.lock().unwrap().is_empty());
        assert!(surface.printed.lock().unwrap().is_empty());
    }

    /// The box is where a failed answer is shown, so the failure travels in the
    /// reply instead of ending the command.
    #[tokio::test]
    async fn a_fork_that_fails_to_answer_fails_the_reply_not_the_command() {
        let (session, _) = Fake::offering(Some(Fake::failing("the model is down")));
        let surface = Surface::default();

        SideQuestion
            .run("anything?", &surface, session)
            .await
            .expect("the box opens");

        let (_, reply) = surface.only_aside();
        let error = reply.await.expect_err("the reply carries the failure");
        assert!(error.to_string().contains("the model is down"), "{error}");
    }

    /// Closing the box drops the reply. The fork must go with it, which is how its
    /// work is cancelled, and a reply nobody waited for must not have cost a request.
    #[tokio::test]
    async fn closing_the_box_before_the_answer_lands_drops_the_fork_unasked() {
        let (session, fork_log) = Fake::offering(Some(Fake::answering("never read")));
        let fork_log = fork_log.expect("a fork is on offer");
        let surface = Surface::default();
        SideQuestion
            .run("anything?", &surface, session)
            .await
            .expect("runs");
        assert!(
            !fork_log.dropped.load(Ordering::SeqCst),
            "the open box keeps the fork alive"
        );

        let (_, reply) = surface.only_aside();
        drop(reply);

        assert!(fork_log.dropped.load(Ordering::SeqCst));
        assert!(fork_log.asked.lock().unwrap().is_empty());
    }

    /// The title is one line for the box to truncate; the model still gets every
    /// line, because a pasted stack trace is a question that spans several.
    #[tokio::test]
    async fn a_question_over_several_lines_is_titled_by_its_first_and_asked_whole() {
        let (session, fork_log) = Fake::offering(Some(Fake::answering("ok")));
        let fork_log = fork_log.expect("a fork is on offer");
        let surface = Surface::default();

        SideQuestion
            .run("what is X?\nand also Y", &surface, session)
            .await
            .expect("runs");

        let (title, reply) = surface.only_aside();
        assert_eq!(title, "/btw what is X?");
        reply.await.expect("answers");
        let asked = fork_log.asked.lock().unwrap();
        assert!(asked[0].ends_with("what is X?\nand also Y"), "{}", asked[0]);
    }

    /// What was typed around the question is not part of it.
    #[tokio::test]
    async fn the_space_around_the_question_is_not_asked() {
        let (session, fork_log) = Fake::offering(Some(Fake::answering("ok")));
        let fork_log = fork_log.expect("a fork is on offer");
        let surface = Surface::default();

        SideQuestion
            .run("  why?  \n", &surface, session)
            .await
            .expect("runs");

        let (title, reply) = surface.only_aside();
        assert_eq!(title, "/btw why?");
        reply.await.expect("answers");
        assert!(fork_log.asked.lock().unwrap()[0].ends_with(": why?"));
    }

    /// The fork reads the question as one more message in the conversation, so it
    /// has to be told it is a side question, to answer once, and that nothing runs.
    #[tokio::test]
    async fn the_fork_is_told_it_is_a_side_question_to_answer_once_with_no_command() {
        let (session, fork_log) = Fake::offering(Some(Fake::answering("ok")));
        let fork_log = fork_log.expect("a fork is on offer");
        let surface = Surface::default();
        SideQuestion
            .run("why?", &surface, session)
            .await
            .expect("runs");
        surface.only_aside().1.await.expect("answers");

        let asked = fork_log.asked.lock().unwrap();
        assert!(asked[0].contains("side question"), "{}", asked[0]);
        assert!(asked[0].contains("conversation so far"), "{}", asked[0]);
        assert!(asked[0].contains("one reply"), "{}", asked[0]);
        assert!(asked[0].contains("No command can be run"), "{}", asked[0]);
        assert!(asked[0].ends_with("why?"), "{}", asked[0]);
    }
}
