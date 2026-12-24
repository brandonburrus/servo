//! Which prompt cache a session's requests name.

use super::*;
use crate::recover::StoredLog;
use servo_agent_sdk::EventPayload;

/// Answers every request, and keeps the key each one named.
#[derive(Default)]
struct Keyed(Mutex<Vec<Option<String>>>);

#[async_trait]
impl Provider for Keyed {
    fn id(&self) -> &str {
        "keyed"
    }

    fn encoder_version(&self) -> u32 {
        1
    }

    fn encode(&self, req: &ModelRequest) -> super::super::Result<WireRequest> {
        self.0.lock().unwrap().push(req.cache_key.clone());
        Ok(WireRequest::new(b"{}".to_vec()))
    }

    async fn send(
        &self,
        _wire: WireRequest,
        _cancel: CancellationToken,
    ) -> super::super::Result<BoxStream<'static, super::super::Result<ModelDelta>>> {
        Ok(Box::pin(futures::stream::iter([
            Ok(ModelDelta::Text(TextDelta::new("ok"))),
            Ok(ModelDelta::Finish {
                finish_reason: FinishReason::new(FinishReason::STOP),
                usage: Usage::default(),
            }),
        ])))
    }
}

/// A session `id` on `api` over `log`, and what it goes on to record.
fn opened(id: &str, api: &str, log: Vec<Event>, provider: &Arc<Keyed>) -> (Session, Keeps) {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let session = Session::resume(
        SessionSettings {
            session_id: id.into(),
            api: api.to_owned(),
            ..settings(&cwd)
        },
        futures::FutureExt::now_or_never(crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
            &servo_agent_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        ))
        .expect("a prompt with nothing to wait for renders at once"),
        Arc::clone(provider) as Arc<dyn Provider>,
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(keeps.clone())),
        &StoredLog::new(log),
        ResumeFindings::default(),
    );
    (session, keeps)
}

async fn say(session: &mut Session) {
    session
        .send("hi", &CancellationToken::new())
        .await
        .expect("the turn runs");
}

fn recorded(keeps: &Keeps) -> Vec<Option<String>> {
    keeps
        .events()
        .into_iter()
        .filter_map(|event| match event.payload {
            EventPayload::ModelRequest { cache_key, .. } => Some(cache_key),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_session_names_its_own_cache_and_a_fork_goes_on_in_its_sources() {
    let provider = Arc::new(Keyed::default());
    let (mut source, log) = opened("ses_source", "responses", Vec::new(), &provider);
    say(&mut source).await;
    say(&mut source).await;
    // A fork is a copy of the log under an ID of its own.
    let (mut fork, forked) = opened("ses_fork", "responses", log.events(), &provider);
    say(&mut fork).await;

    let key = Some("ses_source".to_owned());
    assert_eq!(*provider.0.lock().unwrap(), vec![key.clone(); 3]);
    assert_eq!(recorded(&log), vec![key.clone(); 2]);
    assert_eq!(recorded(&forked), [key]);
}

#[tokio::test]
async fn an_api_without_the_key_is_sent_none_and_records_none() {
    for api in [
        "chat_completions",
        "messages",
        "generate_content",
        "interactions",
    ] {
        let provider = Arc::new(Keyed::default());
        let (mut session, log) = opened("ses_1", api, Vec::new(), &provider);
        say(&mut session).await;
        assert_eq!(*provider.0.lock().unwrap(), [None], "{api}");
        assert_eq!(recorded(&log), [None], "{api}");
    }
}

/// A command's handle is given the session's identity after the session is built,
/// and a child reads the key from that handle.
#[tokio::test]
async fn a_forks_key_reaches_the_handle_its_children_start_from() {
    let provider = Arc::new(Keyed::default());
    let (mut source, log) = opened("ses_source", "responses", Vec::new(), &provider);
    say(&mut source).await;
    let (mut fork, _) = opened("ses_fork", "responses", log.events(), &provider);
    let handle = crate::Identity::pending();
    fork.share_identity(&handle);
    assert_eq!(handle.cache_key().as_deref(), Some("ses_source"));
    say(&mut fork).await;
    assert_eq!(
        provider.0.lock().unwrap().last(),
        Some(&Some("ses_source".to_owned()))
    );
}
