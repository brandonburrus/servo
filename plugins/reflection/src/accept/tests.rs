use servo_agent_plugin_sdk::ServiceHandle;

use super::*;
use crate::branch::tests::{git, repository};
use crate::pull::tests::Hub;
use crate::slash::tests::offered;
use crate::suggest::tests::{maker, world};
use crate::testing::{Screen, World};

struct Here {
    world: World,
    own: Arc<Reflection>,
    hub: Hub,
    maker: Maker,
}

/// A project in git with two suggestions, for a line and for a rule, and GitHub.
fn here() -> Here {
    let world = world("- Be kind\n");
    let root = world.reflection.root.clone().unwrap();
    repository(&root);
    git(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    offered(&world);
    let hub = Hub::of(&root);
    let github: Arc<dyn servo_agent_plugin_sdk::GitHubReader> = Arc::new(hub.clone());
    let own = Arc::new(world.with_github(ServiceHandle::of(github)));
    let screen = Screen::doing([]);
    *screen.set.root.lock().unwrap() = Some(root.clone());
    let maker = maker(&world, &screen);
    Here {
        world,
        own,
        hub,
        maker,
    }
}

impl Here {
    async fn accept(&self, at: usize, to: SuggestionPlace) -> Said<Made> {
        let one = self.one(at);
        let draft = self.maker.draft(&one.does).await;
        self.own.accept(&self.maker, &one, &draft, to).await
    }

    fn one(&self, at: usize) -> Suggestion {
        self.own.suggestions().remove(at)
    }

    fn open_file(&self) -> String {
        let root = self.world.reflection.root.clone().unwrap();
        std::fs::read_to_string(root.join("AGENTS.md")).unwrap()
    }
}

#[tokio::test]
async fn two_suggestions_share_a_branch_and_a_pull_request() {
    let here = here();
    let none = here
        .accept(0, SuggestionPlace::LastBranch)
        .await
        .unwrap_err();
    assert_eq!(none, "Your last branch takes no more. Use a new one");
    here.accept(0, SuggestionPlace::NewBranch).await.unwrap();
    assert_eq!(here.own.last_branch().as_deref(), Some("reflect/use-pnpm"));
    here.accept(1, SuggestionPlace::LastBranch).await.unwrap();
    assert_eq!(here.open_file(), "- Be kind\n");

    let plain = |text: &str| text.to_owned();
    let none = here.own.pull("reflect/other", &plain).await.unwrap_err();
    assert_eq!(none, "Nothing that you accepted is on reflect/other");
    let pull = here.own.pull("reflect/use-pnpm", &plain).await.unwrap();
    assert_eq!(pull.number, 431);
    let sent = here.hub.sent.lock().unwrap().last().unwrap().1.clone();
    assert_eq!(
        sent["title"],
        "Add a line to the instructions, and 1 more change"
    );
    assert_eq!(
        sent["body"],
        "- Add a line to the instructions: Use pnpm\n- Ask before git push"
    );
    for at in [0, 1] {
        assert_eq!(here.one(at).branch().unwrap().1, Some(&pull));
    }
    // Asked again, it is the same one, and the branch takes nothing more.
    let again = here.own.pull("reflect/use-pnpm", &plain).await.unwrap();
    assert_eq!(again, pull);
    assert_eq!(here.own.last_branch(), None);
    let why = here
        .own
        .take_back(&here.maker, &here.one(0))
        .await
        .unwrap_err();
    assert!(why.starts_with("It is in a pull request already"), "{why}");
}

#[tokio::test]
async fn an_accepted_one_is_taken_back() {
    let here = here();
    for to in [SuggestionPlace::NewBranch, SuggestionPlace::OpenFiles] {
        here.accept(0, to).await.unwrap();
        let one = here.one(0);
        assert!(one.can_undo());
        here.own.take_back(&here.maker, &one).await.unwrap();
        let back = here.one(0);
        assert_eq!(
            (back.state, back.made, back.decided),
            (State::Waits, None, None)
        );
        assert_eq!(here.open_file(), "- Be kind\n");
    }
    let root = here.world.reflection.root.clone().unwrap();
    assert_eq!(git(&root, &["branch", "--format=%(refname:short)"]), "main");

    here.accept(0, SuggestionPlace::OpenFiles).await.unwrap();
    std::fs::write(root.join("AGENTS.md"), "mine\n").unwrap();
    let why = here
        .own
        .take_back(&here.maker, &here.one(0))
        .await
        .unwrap_err();
    assert_eq!(why, "The file was changed since, so it stays as it is");
    // Only the last one keeps what was there.
    here.accept(1, SuggestionPlace::NewBranch).await.unwrap();
    assert!(!here.one(0).can_undo());
    let why = here
        .own
        .take_back(&here.maker, &here.one(0))
        .await
        .unwrap_err();
    assert_eq!(why, "Servo does not know any more what was there before");
}

#[tokio::test]
async fn nothing_is_written_when_the_change_is_another() {
    let here = here();
    let one = here.one(0);
    let draft = here.maker.draft(&one.does).await;
    let root = here.world.reflection.root.clone().unwrap();
    std::fs::write(root.join("AGENTS.md"), "- Be quick\n").unwrap();
    for to in [SuggestionPlace::NewBranch, SuggestionPlace::OpenFiles] {
        let why = here.own.accept(&here.maker, &one, &draft, to).await;
        assert_eq!(why.unwrap_err(), CHANGED);
    }
    assert_eq!(here.one(0).state, State::Waits);
}

#[tokio::test]
async fn of_two_decisions_at_once_the_first_one_counts() {
    let here = here();
    let one = here.one(0);
    let draft = here.maker.draft(&one.does).await;
    here.own.note(&one, State::Declined, None).await.unwrap();
    for to in [SuggestionPlace::NewBranch, SuggestionPlace::OpenFiles] {
        let why = here.own.accept(&here.maker, &one, &draft, to).await;
        assert_eq!(why.unwrap_err(), CHANGED);
    }
    assert_eq!(here.one(0).state, State::Declined);
    assert_eq!(here.open_file(), "- Be kind\n");
    let root = here.world.reflection.root.clone().unwrap();
    assert_eq!(git(&root, &["branch", "--format=%(refname:short)"]), "main");
}
