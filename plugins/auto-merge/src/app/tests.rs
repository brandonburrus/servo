use super::*;
use crate::testing::{Shape, World};
use crate::track::Opening;
use servo_agent_sdk::TurnId;

struct There {
    world: World,
    app: App,
}

impl There {
    /// A session whose branch `retry` is pull request 312.
    async fn new() -> Self {
        Self::shaped(Shape::default()).await
    }

    async fn shaped(shape: Shape) -> Self {
        let world = World::shaped(shape);
        world.opened(312, "retry");
        let track = world.track().await;
        world.rest(&track);
        let app = App {
            hub: Arc::clone(&world.hub),
            around: world.around.clone(),
        };
        Self { world, app }
    }

    async fn start(&self, asked: StartAutoMerge) -> Said<AutoMergeStarted> {
        self.app.start(self.world.handle(), asked).await
    }

    async fn look(&self) -> AutoMergeStatus {
        let status = self.app.look(self.world.handle()).await;
        status.expect("the session is one of a person")
    }

    fn known(&self) -> AutoMergeStatus {
        self.app.known(&self.world.handle())
    }

    fn on(&self) -> Option<AutoMergeOn> {
        self.known().pulls.first().and_then(|pull| pull.on.clone())
    }
}

fn code<T: std::fmt::Debug>(said: Said<T>) -> ErrorCode {
    let error = said.expect_err("it is refused");
    error.data.expect("it says what kind").code
}

fn auto() -> AutoMergeSettings {
    AutoMergeSettings::new(WhoMerges::Auto).with_ci(true)
}

#[tokio::test]
async fn it_is_turned_on_changed_and_turned_off() {
    let there = There::new().await;
    let status = there.look().await;
    assert_eq!(status.defaults, Some(Settings::default().into()));
    let [pull] = &status.pulls[..] else {
        panic!("one pull request: {status:?}");
    };
    assert_eq!((pull.number, &*pull.branch), (312, "retry"));
    assert_eq!(pull.head, there.world.head("retry"));
    assert!(
        pull.url
            .as_ref()
            .is_some_and(|url| url.ends_with("/pull/312"))
    );
    assert_eq!(pull.on, None);
    assert!(!pull.says.contains("Auto-Merge"), "{}", pull.says);

    let started = there.start(StartAutoMerge::new(Some(312))).await;
    assert_eq!(started, Ok(AutoMergeStarted::default()));
    let on = there.on().expect("it is on");
    assert_eq!(on.settings, Settings::default().into());
    assert_eq!((on.pushes, on.pushes_most), (0, 5));
    assert_eq!((on.cost_micros, on.cost_micros_most), (0, 10_000_000));

    let session = there.world.handle();
    let set = SetAutoMerge::new(312, auto());
    there.app.set(session, set).await.expect("it is set");
    assert_eq!(there.on().expect("it is on").settings, auto());

    let track = there.world.track().await;
    track.pause(312, "enough");
    let paused = there.on().expect("it is on").paused;
    assert_eq!(paused.as_deref(), Some("enough"));
    let session = there.world.handle();
    let go_on = there.app.go_on(session, ContinueAutoMerge::new(312)).await;
    go_on.expect("it goes on");
    assert_eq!(there.on().expect("it is on").paused, None);

    let session = there.world.handle();
    let stop = there.app.stop(session, StopAutoMerge::new(None)).await;
    stop.expect("it is off");
    assert_eq!(there.on(), None);
}

#[tokio::test]
async fn what_the_owner_has_to_agree_to_is_asked_first() {
    let there = There::new().await;
    there
        .world
        .on_github(312, |pull| pull.by = "kim".to_owned());
    let asked = StartAutoMerge::new(Some(312)).with_settings(Some(auto()));
    let asks = there.start(asked.clone()).await.expect("it asks").asks;
    assert!(asks.contains(&"@kim opened it".to_owned()), "{asks:?}");
    assert_eq!(there.on(), None);
    // A yes to something else is none.
    let other = asked.clone().with_agreed(vec!["@sam opened it".to_owned()]);
    assert_eq!(there.start(other).await.expect("it asks").asks, asks);
    assert_eq!(there.on(), None);
    let started = there.start(asked.with_agreed(asks)).await;
    assert_eq!(started, Ok(AutoMergeStarted::default()));
    assert_eq!(there.on().expect("it is on").settings, auto());
}

#[tokio::test]
async fn it_merges_only_the_commit_that_the_owner_saw() {
    let there = There::new().await;
    there.look().await;
    let merge = |head: &str| {
        let asked = MergePull::new(312, head);
        there.app.merge(there.world.handle(), asked)
    };
    let head = there.world.head("retry");
    assert_eq!(code(merge(&head).await), ErrorCode::NotFound);
    let none = AutoMergeSettings::new(WhoMerges::None);
    let asked = StartAutoMerge::new(Some(312)).with_settings(Some(none));
    there.start(asked).await.expect("it is on");
    assert_eq!(
        code(merge("0".repeat(40).as_str()).await),
        ErrorCode::Changed
    );

    let track = there.world.track().await;
    let yes = || {
        let state = track.state();
        state.kept.followed[&312]
            .yes
            .as_ref()
            .map(|yes| yes.head.clone())
    };
    track.update(|state| {
        let pull = state.pulls.get_mut(&312).expect("it is known");
        pull.threads = 1;
    });
    assert_eq!(code(merge(&head).await), ErrorCode::Invalid);
    assert_eq!(yes(), None);
    track.update(|state| {
        let pull = state.pulls.get_mut(&312).expect("it is known");
        pull.threads = 0;
    });
    assert!(there.known().pulls[0].ready, "{:?}", there.known());
    merge(&head).await.expect("it is merged");
    assert_eq!(yes(), Some(head));
}

#[tokio::test]
async fn what_can_not_be_done_says_why() {
    let there = There::shaped(Shape {
        config: crate::settings::Config::default(),
        ..Shape::default()
    })
    .await;
    // Nobody has chosen what it does yet.
    let said = there.start(StartAutoMerge::new(Some(312))).await;
    assert_eq!(code(said), ErrorCode::Invalid);
    let with = |number| StartAutoMerge::new(number).with_settings(Some(auto()));
    assert_eq!(code(there.start(with(Some(9))).await), ErrorCode::NotFound);
    let track = there.world.track().await;
    track.update(|state| state.kept.branches = vec!["retry".to_owned()]);
    let session = || there.world.handle();
    let stop = there.app.stop(session(), StopAutoMerge::new(Some(312)));
    assert_eq!(code(stop.await), ErrorCode::NotFound);
    let set = there.app.set(session(), SetAutoMerge::new(312, auto()));
    assert_eq!(code(set.await), ErrorCode::NotFound);

    let mut other = there.app.around.clone();
    other.trusted = false;
    let there = App {
        hub: Arc::new(Hub::new(crate::write::Programs::known(None, None))),
        around: other,
    };
    let status = there.look(session()).await.expect("it is answered");
    let problem = status.problem.expect("it says why");
    assert!(problem.contains("trust"), "{problem}");
    let start = there.start(session(), with(Some(312))).await;
    assert_eq!(code(start), ErrorCode::Untrusted);
}

#[tokio::test]
async fn one_that_the_model_opens_is_shown_as_such() {
    let there = There::new().await;
    let track = there.world.track().await;
    track.update(|state| {
        state.opening = Some(Opening {
            turn: TurnId::new("turn-1"),
            settings: Some(Settings::default()),
            draft: false,
        });
    });
    assert!(there.known().opening);
    let session = there.world.handle();
    let stop = there.app.stop(session, StopAutoMerge::new(None)).await;
    stop.expect("it is off");
    assert!(!there.known().opening);
}

#[tokio::test]
async fn a_pull_request_can_be_opened_without_auto_merge() {
    let there = There::new().await;
    let track = there.world.track().await;
    track.update(|state| state.kept.branches = vec!["retry".to_owned()]);
    let open = |asked| there.app.open(there.world.handle(), asked);
    let asked = OpenOwnPull::new(true, None);
    assert_eq!(code(open(asked).await), ErrorCode::Exists);

    let world = World::new();
    let track = world.track().await;
    world.rest(&track);
    let app = App {
        hub: Arc::clone(&world.hub),
        around: world.around.clone(),
    };
    let said = app.open(world.handle(), asked).await;
    assert_eq!(code(said), ErrorCode::Invalid, "there is no work yet");
    world.commit("wait", "b.txt", "b\n", "B");
    app.open(world.handle(), asked).await.expect("it is asked");
    let opening = track
        .state()
        .opening
        .clone()
        .expect("the model prepares it");
    assert_eq!((opening.settings, opening.draft), (None, true));
}
