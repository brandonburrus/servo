//! What waits is read in the order the owner sees, and a crash at any moment leaves it in
//! that order.

use proptest::prelude::*;
use servo_agent_plugin_sdk::{
    ConfiguredHook, HookOutcome, HookPayload, HookPoint, QueueId, WatchFrom,
};

use super::*;
use crate::StoredLog;
use crate::events::DiscardEvents;
use crate::queue::Left;
use crate::session::ResumeFindings;

/// Something that happens to a session. A number picks one of the messages that wait.
#[derive(Clone, Debug)]
enum Step {
    Send,
    Steer,
    ToFront,
    Take(usize),
    Drop(usize),
    SendUnsent(usize),
    Interrupt,
    /// The model says something, which ends the turn unless there is more to read.
    Reply,
    /// The hooks at the end of the turn are done.
    HooksDone,
    /// The process dies, and the next one opens the session.
    Restart,
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        2 => Just(Step::Send),
        6 => Just(Step::Steer),
        3 => Just(Step::ToFront),
        3 => any::<usize>().prop_map(Step::Take),
        3 => any::<usize>().prop_map(Step::Drop),
        2 => any::<usize>().prop_map(Step::SendUnsent),
        4 => Just(Step::Interrupt),
        1 => Just(Step::Reply),
        2 => Just(Step::HooksDone),
        1 => Just(Step::Restart),
    ]
}

/// A model that says a word each time it is let, and a `turn_end` hook that is done when it
/// is let.
#[derive(Default)]
struct Paced {
    reply: Arc<Notify>,
    done: Notify,
}

#[async_trait]
impl Provider for Paced {
    fn id(&self) -> &str {
        "test"
    }

    fn encode(&self, _: &ModelRequest) -> servo_agent_plugin_sdk::Result<WireRequest> {
        Ok(WireRequest::new(Vec::new()))
    }

    fn encoder_version(&self) -> u32 {
        0
    }

    async fn send(
        &self,
        _: WireRequest,
        _: CancellationToken,
    ) -> servo_agent_plugin_sdk::Result<
        BoxStream<'static, servo_agent_plugin_sdk::Result<ModelDelta>>,
    > {
        let reply = Arc::clone(&self.reply);
        let words = async move {
            reply.notified().await;
            futures::stream::iter([
                Ok(ModelDelta::Text(TextDelta::new("ok"))),
                Ok(ModelDelta::Finish {
                    finish_reason: FinishReason::new(FinishReason::STOP),
                    usage: Usage::default(),
                }),
            ])
        };
        Ok(futures::stream::once(words).flatten().boxed())
    }
}

#[async_trait]
impl ConfiguredHook for Paced {
    fn point(&self) -> HookPoint {
        HookPoint::TurnEnd
    }

    fn handler_id(&self) -> String {
        "command#0".to_owned()
    }

    fn timeout(&self) -> Duration {
        crate::DEFAULT_HOOK_TIMEOUT
    }

    async fn call(
        &self,
        _: HookPayload,
        _: &servo_agent_plugin_sdk::HandlerCtx,
    ) -> servo_agent_plugin_sdk::Result<HookOutcome> {
        self.done.notified().await;
        Ok(HookOutcome::Continue)
    }
}

struct Process {
    session: Arc<dyn SessionHandle>,
    fanout: Arc<Fanout>,
    paced: Arc<Paced>,
}

impl Process {
    /// Open the session `log` holds, or a new one when it holds none.
    fn open(log: Vec<Event>) -> Self {
        let paced = Arc::new(Paced::default());
        let hook = Arc::clone(&paced) as Arc<dyn ConfiguredHook>;
        let hooks = vec![servo_agent_plugin_sdk::RegisteredHook::configured(
            "slow", hook,
        )];
        let cwd = std::env::temp_dir();
        let settings = settings(&cwd, &Arc::default(), Default::default(), hooks);
        let prompt = futures::FutureExt::now_or_never(crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        ))
        .expect("a prompt with nothing to wait for renders at once");
        let sink = Arc::new(DiscardEvents);
        let fanout = Fanout::new(sink.clone(), sink, 1024, log.clone());
        let emitter = Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>);
        let shell = Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd));
        let provider = Arc::clone(&paced) as Arc<dyn Provider>;
        let session = if log.is_empty() {
            Session::start(settings, prompt, provider, shell, emitter)
        } else {
            let stored = StoredLog::from_slice(&log);
            let found = ResumeFindings::default();
            Session::resume(settings, prompt, provider, shell, emitter, &stored, found)
        };
        let reasoning = crate::child::ReasoningSelector::new(Default::default());
        let hosted = Arc::new(Unused("sess_1".to_owned(), reasoning));
        let started = start(session, hosted, Children::new(), Arc::clone(&fanout));
        Self {
            session: started.session,
            fanout,
            paced,
        }
    }

    /// The names of what is queued and of what is unsent, in the order the owner sees.
    async fn seen(&self) -> (Vec<QueueId>, Vec<QueueId>) {
        let watched = self.session.watch(WatchFrom::Newest(0)).await;
        let moment = watched.expect("it is open").moment;
        let queue = moment.queue.into_iter().map(|waits| waits.id);
        let unsent = moment.unsent.into_iter().map(|left| left.id);
        (queue.collect(), unsent.collect())
    }

    async fn take(&mut self, step: Step, text: &str) {
        let session = &self.session;
        let pick = |from: &[QueueId], at: usize| from.get(at % from.len().max(1)).cloned();
        let (queue, unsent) = self.seen().await;
        let waiting = [queue, unsent.clone()].concat();
        match step {
            Step::Send => drop(session.send(text.into()).await.expect("it is taken")),
            Step::Steer => drop(session.steer(text.into()).await.expect("it is taken")),
            Step::ToFront => {
                let input = Input::new(text).with_front(true);
                session.send(input).await.expect("it is taken");
            }
            Step::Take(at) => {
                if let Some(id) = pick(&waiting, at) {
                    session.take_queued(&id).await.expect("it is listed");
                }
            }
            Step::Drop(at) => {
                if let Some(id) = pick(&waiting, at) {
                    session.drop_queued(&id).await.expect("it is listed");
                }
            }
            Step::SendUnsent(at) => {
                if let Some(id) = pick(&unsent, at) {
                    session.send_unsent(&id).await.expect("it is listed");
                }
            }
            Step::Interrupt => session.interrupt().await.expect("it is open"),
            Step::Reply => self.paced.reply.notify_waiters(),
            Step::HooksDone => self.paced.done.notify_waiters(),
            Step::Restart => *self = Self::open(self.fanout.committed()),
        }
        settle().await;
    }

    /// Let every turn end that there is, and name what they read.
    async fn finish(&self) -> Vec<QueueId> {
        let before = self.fanout.committed().len();
        while self.session.activity().busy {
            self.paced.reply.notify_waiters();
            self.paced.done.notify_waiters();
            settle().await;
        }
        let log = self.fanout.committed().into_iter().skip(before);
        let read = |event: Event| match event.payload {
            EventPayload::UserMessage { queue_id, .. } => queue_id,
            _ => None,
        };
        log.filter_map(read).collect()
    }
}

/// Long enough for the session to have done all it can.
async fn settle() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn a_crash_at_any_moment_leaves_the_order_the_owner_saw(
        steps in prop::collection::vec(step(), 1..30),
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build();
        runtime.expect("a runtime").block_on(async {
            let mut process = Process::open(Vec::new());
            for (at, step) in steps.into_iter().enumerate() {
                let now = format!("{at}: {step:?}");
                process.take(step, &at.to_string()).await;
                let (queue, unsent) = process.seen().await;
                let left = Left::by(&process.fanout.committed()).messages;
                let left: Vec<_> = left.into_iter().map(|message| message.id).collect();
                let of = |list: &[QueueId]| {
                    let left = left.iter().filter(|id| list.contains(id));
                    left.cloned().collect::<Vec<_>>()
                };
                prop_assert_eq!(of(&queue), &queue[..], "queued after {}", now);
                prop_assert_eq!(of(&unsent), &unsent[..], "unsent after {}", now);
                prop_assert_eq!(left.len(), queue.len() + unsent.len(), "after {}", now);
            }
            let (queue, _) = process.seen().await;
            prop_assert_eq!(process.finish().await, queue, "read in the end");
            Ok(())
        })?;
    }
}
