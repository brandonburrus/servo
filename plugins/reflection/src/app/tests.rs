use std::fs;
use std::sync::Mutex;

use servo_agent_plugin_sdk::ServiceHandle;
use servo_agent_plugin_sdk::protocol::rpc::SuggestionDecision::{Accept, Decline, Edit, TakeBack};

use super::*;
use crate::branch::tests::{git, repository};
use crate::config::OfSession;
use crate::kept::Outcome;
use crate::pull::tests::Hub as GitHub;
use crate::slash::tests::offered;
use crate::suggest::tests::world;
use crate::testing::{HOUR, Screen, TIDIER, World, jira};

struct Here {
    world: World,
    desk: Desk,
    sessions: Vec<PastSession>,
    /// The tasks of the sessions that were started.
    started: Mutex<Vec<String>>,
}

/// A project in git with two suggestions, for a line and for a rule, and GitHub.
fn here() -> Here {
    let world = world("- Be kind\n");
    let root = world.reflection.root.clone().unwrap();
    repository(&root);
    git(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    offered(&world);
    let github: Arc<dyn servo_agent_plugin_sdk::GitHubReader> = Arc::new(GitHub::of(&root));
    let screen = Screen::doing([]);
    *screen.set.root.lock().unwrap() = Some(root);
    let desk = Desk {
        reflection: Arc::new(world.with_github(ServiceHandle::of(github))),
        cwd: PathBuf::from("/asked"),
        config: Arc::new(OfSession {
            config: screen.set.clone(),
            session: world.handle(),
        }),
        redact: Arc::new(|text: &str| text.replace("hunter2", "[hidden]")),
    };
    let sessions = world.session.past.list.lock().unwrap().clone();
    Here {
        world,
        desk,
        sessions,
        started: Mutex::default(),
    }
}

impl Here {
    async fn listed(&self) -> ReflectionReport {
        self.desk.report(&self.sessions).await
    }

    async fn detail(&self, id: &str) -> SuggestionDetail {
        self.desk.read(id, &self.sessions).await.unwrap()
    }

    async fn decide(
        &self,
        id: &str,
        seen: Option<String>,
        decision: SuggestionDecision,
    ) -> Said<SuggestionDecided> {
        let asked = DecideSuggestion::new("/asked", id, decision).with_seen(seen);
        let start = async |_, task: String| {
            self.started.lock().unwrap().push(task);
            Ok(SessionId::from("new"))
        };
        self.desk.decide(&asked, start).await
    }

    /// Decide on what is there now.
    async fn now(&self, id: &str, decision: SuggestionDecision) -> Said<SuggestionDecided> {
        let seen = self.detail(id).await.seen;
        self.decide(id, Some(seen), decision).await
    }

    async fn suggests(&self, does: Does, from: Shown) -> String {
        let one = suggest::new("one", 7, does, &from);
        let (id, says) = (one.id.clone(), one.says());
        let own = &self.desk.reflection;
        let put = |there: &mut Vec<Suggestion>| there.insert(0, one);
        own.kept
            .change_suggestions(&own.project, put)
            .await
            .unwrap();
        let session = &self.sessions[0].id;
        let mut about = own.kept.about(session).unwrap();
        let offered = suggest::Offered {
            id: id.clone(),
            says,
            from,
        };
        about.passes[0].offered.push(offered);
        own.kept.keep(session, &mut about).unwrap();
        id
    }
}

const NEW: SuggestionDecision = Accept {
    to: SuggestionPlace::NewBranch,
};

#[tokio::test]
async fn an_app_lists_what_reflection_made_of_a_project() {
    let here = here();
    let report = here.listed().await;
    let titles: Vec<&str> = report.suggestions.iter().map(|one| &*one.title).collect();
    assert_eq!(titles, ["Use pnpm", "Ask before git push"]);
    let first = &report.suggestions[0];
    assert_eq!(first.cwd, Path::new("/asked"));
    assert_eq!(first.kind, SuggestionKind::Instructions);
    assert_eq!(first.said.as_deref(), Some("use pnpm, [hidden]"));
    assert_eq!(first.session.as_ref().unwrap().as_str(), "one");
    assert_eq!((report.read.len(), report.read[0].suggestions), (1, 2));

    // What the project says already is not suggested.
    let root = here.world.reflection.root.clone().unwrap();
    fs::write(root.join("AGENTS.md"), "- Use pnpm\n").unwrap();
    let report = here.listed().await;
    assert_eq!(report.suggestions.len(), 1);
    let detail = here.detail(&first.id).await;
    assert_eq!(detail.cannot.as_deref(), Some(THERE));
}

#[tokio::test]
async fn a_suggestion_is_accepted_as_it_was_read() {
    let here = here();
    let id = here.listed().await.suggestions[0].id.clone();
    let detail = here.detail(&id).await;
    assert_eq!(detail.edits[0].path, "AGENTS.md");
    assert_eq!(detail.text.as_deref(), Some("Use pnpm"));
    assert_eq!(detail.evidence[0].quotes, ["use pnpm, [hidden]"]);
    let places = detail.places.clone().unwrap();
    assert_eq!(places.branch, "reflect/use-pnpm");
    assert!(places.can_pull && places.last.is_none());

    let refused = here.decide(&id, None, NEW).await.unwrap_err();
    assert_eq!(refused, CHANGED);
    let made = here.decide(&id, Some(detail.seen.clone()), NEW).await;
    let made = made.unwrap().made.unwrap();
    assert_eq!(made.branch.as_deref(), Some("reflect/use-pnpm"));
    assert!(made.can_undo);
    let accepted = here.listed().await.suggestions.pop().unwrap();
    assert_eq!(accepted.state, SuggestionState::Accepted);
    assert_eq!(accepted.made, Some(made));
    let again = here.decide(&id, Some(detail.seen), NEW).await.unwrap_err();
    assert_eq!(again, CHANGED);

    let pull = here.desk.pull("reflect/use-pnpm").await.unwrap();
    assert_eq!(pull.number, 431);
    let accepted = here.listed().await.suggestions.pop().unwrap();
    assert_eq!(accepted.made.unwrap().pull, Some(pull));
    here.now(&id, TakeBack).await.unwrap_err();
}

#[tokio::test]
async fn a_decision_can_be_taken_back() {
    let here = here();
    let id = here.listed().await.suggestions[0].id.clone();
    here.now(&id, NEW).await.unwrap();
    here.now(&id, TakeBack).await.unwrap();
    here.now(&id, Decline).await.unwrap();
    assert_eq!(here.listed().await.suggestions.len(), 1);
    here.now(&id, TakeBack).await.unwrap();
    assert_eq!(here.listed().await.suggestions.len(), 2);
    let gone = here.decide("none", None, Decline).await.unwrap_err();
    assert_eq!(gone, GONE);
}

#[tokio::test]
async fn the_owner_changes_the_words() {
    let here = here();
    let id = here.listed().await.suggestions[0].id.clone();
    let text = |text: &str| Edit {
        text: text.to_owned(),
    };
    here.now(&id, text("  ")).await.unwrap_err();
    here.now(&id, text("Use pnpm")).await.unwrap();
    let old = here.detail(&id).await.seen;
    here.now(&id, text("Use pnpm 9")).await.unwrap();
    let detail = here.detail(&id).await;
    assert_eq!(detail.suggestion.title, "Use pnpm 9");
    assert_eq!(here.decide(&id, Some(old), NEW).await.unwrap_err(), CHANGED);
    // A secret is not written back as what hides it.
    here.now(&id, text("Use hunter2")).await.unwrap();
    assert_eq!(here.detail(&id).await.text, None);
}

#[tokio::test]
async fn a_whole_file_is_changed_as_one() {
    let here = here();
    let job = Shown::Directed {
        what: "Look at it and tidy up".to_owned(),
        days: vec![1_735_000_000, 1_735_600_000],
        said: vec!["look at it".to_owned()],
        agents: 1,
    };
    let flow = "---\nname: look\ndescription: Look\nlimits: 9 requests\n---\n\n# Look\n";
    let flow = by_hand::checked(&crate::testing::Flows, flow, None).unwrap();
    let id = here.suggests(Does::Workflow(flow), job.clone()).await;
    let detail = here.detail(&id).await;
    assert!(detail.suggestion.by_hand && !detail.suggestion.changes);
    assert_eq!(detail.evidence[0].title, "What you did by hand");
    let text = detail.text.unwrap();
    let edit = |text: String| Edit { text };
    let broken = here.now(&id, edit("nothing".to_owned())).await.unwrap_err();
    assert!(broken.contains("no steps"), "{broken}");
    let named = text.replace("name: look", "name: peek");
    here.now(&id, edit(named)).await.unwrap();
    let detail = here.detail(&id).await;
    assert_eq!(detail.suggestion.title, "peek");
    assert_eq!(detail.edits[0].path, ".servo/workflows/peek/WORKFLOW.md");

    let root = here.world.reflection.root.clone().unwrap();
    let agents = here.desk.reflection.agents.get().unwrap();
    let file = root.join(".servo/agents/tidier.md");
    let agent = helpers::checked(&*agents, &root, &file, TIDIER, None).unwrap();
    let id = here.suggests(Does::Agent(agent), job).await;
    let named = TIDIER.replace("name: tidier", "name: cleaner");
    here.now(&id, edit(named)).await.unwrap();
    let detail = here.detail(&id).await;
    assert_eq!(detail.edits[0].path, ".servo/agents/cleaner.md");
}

#[tokio::test]
async fn a_ticket_is_corrected_by_a_session() {
    let here = here();
    let tools = [("update_issue", false)];
    here.world.servers.0.lock().unwrap().push(jira(&tools));
    let fix = suggest::Fix {
        item: "API-42".to_owned(),
        command: "mcp-jira".to_owned(),
        wrong: "Ten a second".to_owned(),
        right: "One hundred a second".to_owned(),
    };
    let said = Shown::Said(vec!["it is one hundred".to_owned()]);
    let id = here.suggests(Does::Correct(fix), said).await;
    let detail = here.detail(&id).await;
    assert_eq!(detail.suggestion.place.as_deref(), Some("jira"));
    assert_eq!((detail.places, detail.cannot), (None, None));
    let made = here.now(&id, NEW).await.unwrap().made;
    assert_eq!(made, None);
    let started = here.started.lock().unwrap().join("");
    assert!(started.contains("API-42"), "{started}");
}

#[tokio::test]
async fn an_app_hears_of_changed_memories_that_stand() {
    let here = here();
    let own = &here.desk.reflection;
    let outcome = |name: &str| -> Outcome {
        let whole = serde_json::json!({
            "name": name, "about": "Use tabs, hunter2", "did": "made", "from": {"said": ["tabs"]},
        });
        serde_json::from_value(whole).unwrap()
    };
    let session = &here.sessions[0].id;
    let mut about = own.kept.about(session).unwrap();
    about.passes[0].outcomes = vec![outcome("tabs"), outcome("undone")];
    own.kept.keep(session, &mut about).unwrap();
    let by = servo_agent_plugin_sdk::MemoryBy::Reflection;
    here.world.note("tabs", "Use tabs, hunter2", by);
    let report = here.listed().await;
    let [one] = &*report.memories else {
        panic!("{:?}", report.memories);
    };
    assert_eq!((&*one.name, &*one.about), ("tabs", "Use tabs, [hidden]"));
    assert_eq!(one.did, LearnedChange::Added);
}

#[tokio::test]
async fn a_session_is_told_which_suggestion_it_reviews() {
    let here = here();
    let id = here.listed().await.suggestions[0].id.clone();
    let past = here.world.had("talk", HOUR, Vec::new());
    here.desk.review(&id, &past.id).unwrap();
    let about = here.desk.reflection.kept.review(&past.id).unwrap();
    assert_eq!((about.suggestion, about.told), (id, false));
    here.desk.review("none", &past.id).unwrap_err();
}
