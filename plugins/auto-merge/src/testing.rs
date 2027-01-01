//! A project with its repository on a GitHub that is a folder, a session that only writes down
//! what is asked of it, and a `gh` that does the same.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use serde_json::{Value, json};
use servo_agent_plugin_sdk::host::SessionState;
use servo_agent_plugin_sdk::{
    ChildSpec, CommandDoc, ConfigAdmin, ConfigApply, ConfigChange, ConfigEntry, Error, EventStream,
    ExecutorInfo, FrontendServices, GitHubMethod, GitHubNeed, GitHubProblem, GitHubReader,
    GitHubRefusal, GitHubRepository, GitHubWriter, Input, ModelInfo, NoticeKind, OpenPage, OwnTurn,
    OwnerNews, Page, PageAct, PageAnswer, PageQuestion, PickItem, ProcessExecutor, QuestionReply,
    QuestionRequest, Result, SecretValue, ServiceHandle, SessionCtx, SessionDriver, SessionHandle,
    SessionId, SessionOps, SessionRef, SessionSnapshot, Sessions, Spawned, SpendLimit, Spending,
    StayOpen, SwitchTo, Switched, TurnId, TurnOutcome,
};

use crate::git::{ObjectFormat, Store, format_of};
use crate::settings::{Config, Settings};
use crate::track::{Around, Hub, Track};

pub(crate) fn git(cwd: &Path, args: &[&str]) -> String {
    let mut git = Command::new("git");
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            git.env_remove(name);
        }
    }
    let said = git
        .current_dir(cwd)
        .args(["-c", "user.name=You", "-c", "user.email=you@example.com"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git runs");
    assert!(
        said.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&said.stderr)
    );
    String::from_utf8_lossy(&said.stdout).trim().to_owned()
}

/// The ID of what was said, who said it, and the words.
type Said = (String, String, String);

/// A pull request as the test has it. Its commit and whether it is behind come from the folder.
#[derive(Clone, Debug)]
pub(crate) struct Fake {
    pub(crate) number: u64,
    pub(crate) branch: String,
    pub(crate) state: &'static str,
    pub(crate) draft: bool,
    pub(crate) forked: bool,
    pub(crate) by: String,
    pub(crate) created: jiff::Timestamp,
    pub(crate) mergeable: &'static str,
    pub(crate) status: &'static str,
    /// Each with its conclusion, or nothing while it runs.
    pub(crate) checks: Vec<(String, &'static str)>,
    /// Each with its ID, its file and line, and who said what under which ID.
    pub(crate) threads: Vec<(String, String, u64, Vec<Said>)>,
    pub(crate) comments: Vec<Said>,
    pub(crate) reviews: Vec<(String, String, String)>,
    pub(crate) set_to_merge: bool,
    pub(crate) queued: bool,
    pub(crate) below: Vec<u64>,
    /// Who made the commits that are not the owner's, by their messages.
    pub(crate) others: Vec<(String, String)>,
    pub(crate) decision: Option<&'static str>,
}

impl Fake {
    pub(crate) fn new(number: u64, branch: &str) -> Self {
        Self {
            number,
            branch: branch.to_owned(),
            state: "OPEN",
            draft: false,
            forked: false,
            by: "you".to_owned(),
            created: jiff::Timestamp::now(),
            mergeable: "MERGEABLE",
            status: "CLEAN",
            checks: vec![("tests".to_owned(), "SUCCESS")],
            threads: Vec::new(),
            comments: Vec::new(),
            reviews: Vec::new(),
            set_to_merge: false,
            queued: false,
            below: Vec::new(),
            others: Vec::new(),
            decision: None,
        }
    }

    pub(crate) fn thread(&mut self, id: &str, by: &str, text: &str) {
        let note = (format!("{id}-1"), by.to_owned(), text.to_owned());
        let place = "src/upload.rs".to_owned();
        self.threads.push((id.to_owned(), place, 88, vec![note]));
    }
}

/// A name that ends with `[bot]` is an app's.
fn who(name: &str) -> Value {
    match name.strip_suffix("[bot]") {
        Some(app) => json!({ "__typename": "Bot", "login": app }),
        None => json!({ "__typename": "User", "login": name }),
    }
}

fn note((id, by, text): &(String, String, String)) -> Value {
    json!({ "id": id, "body": text, "createdAt": "2026-12-28T00:00:00Z", "author": who(by) })
}

pub(crate) struct Hall {
    pub(crate) bare: PathBuf,
    pub(crate) pulls: Mutex<Vec<Fake>>,
    pub(crate) down: Mutex<Option<GitHubProblem>>,
    pub(crate) writers: Mutex<Vec<String>>,
    pub(crate) asked: AtomicUsize,
    pub(crate) protected: Mutex<bool>,
    /// Servo's own sign-in, when the owner has one.
    pub(crate) signed_in: Option<Arc<SignedIn>>,
    /// The program that stands for the owner's `gh`.
    gh: Option<PathBuf>,
    /// The branches that the session left work on, wherever they are checked out.
    pub(crate) worked: Mutex<Vec<String>>,
    /// How many of a list are in one answer.
    pub(crate) page: AtomicUsize,
    /// What the owner has to do first, and the account that they sign in to, if they do.
    pub(crate) needs: Mutex<Option<(GitHubNeed, Option<String>)>>,
}

/// A sign-in that merges what it is asked to.
#[derive(Default)]
pub(crate) struct SignedIn {
    /// What was asked for, and how often git got the password.
    pub(crate) sent: Mutex<Vec<String>>,
    pub(crate) pushed_with: AtomicUsize,
}

#[async_trait]
impl GitHubWriter for SignedIn {
    async fn send(
        &self,
        method: GitHubMethod,
        path: &str,
        _: Value,
    ) -> std::result::Result<Value, GitHubRefusal> {
        self.sent.lock().unwrap().push(format!("{method:?} {path}"));
        Ok(json!({ "status": "merged", "details": { "sha": "77d01bf0000" } }))
    }

    async fn mutate(&self, _: &str, _: Value) -> std::result::Result<Value, GitHubRefusal> {
        Ok(Value::Null)
    }

    async fn password(&self) -> std::result::Result<SecretValue, GitHubProblem> {
        self.pushed_with.fetch_add(1, Ordering::SeqCst);
        Ok(SecretValue::new("ghu_test"))
    }
}

/// The owner's `gh`, which is a script of a test.
struct FakeGh(PathBuf);

impl FakeGh {
    fn ask(&self, args: &[&str], body: &Value) -> std::result::Result<Value, GitHubRefusal> {
        use std::io::Write as _;
        let mut child = Command::new(&self.0)
            .args(["api", "--hostname", "github.com"])
            .args(args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("gh");
        let sent = if body.is_null() {
            String::new()
        } else {
            body.to_string()
        };
        let mut input = child.stdin.take().expect("piped");
        let _ = input.write_all(sent.as_bytes());
        drop(input);
        let ended = child.wait_with_output().expect("it ends");
        let answer = serde_json::from_slice(&ended.stdout).ok();
        if ended.status.success() {
            return Ok(answer.unwrap_or(Value::Null));
        }
        let said = String::from_utf8_lossy(&ended.stderr);
        let status = said
            .split("HTTP ")
            .nth(1)
            .and_then(|said| said.get(..3)?.parse().ok());
        let problem = status.map_or(GitHubProblem::Unreachable, GitHubProblem::Status);
        Err(GitHubRefusal::new(problem, status, answer))
    }
}

#[async_trait]
impl GitHubWriter for FakeGh {
    async fn send(
        &self,
        method: GitHubMethod,
        path: &str,
        body: Value,
    ) -> std::result::Result<Value, GitHubRefusal> {
        let method = format!("{method:?}").to_uppercase();
        self.ask(
            &["--method", &method, &format!("repos/you/shop/{path}")],
            &body,
        )
    }

    async fn mutate(
        &self,
        mutation: &str,
        variables: Value,
    ) -> std::result::Result<Value, GitHubRefusal> {
        let body = json!({ "query": mutation, "variables": variables });
        self.ask(&["graphql"], &body)
    }

    async fn password(&self) -> std::result::Result<SecretValue, GitHubProblem> {
        Err(GitHubProblem::NoSuch)
    }
}

impl Hall {
    fn head(&self, branch: &str) -> String {
        git(&self.bare, &["rev-parse", &format!("refs/heads/{branch}")])
    }

    fn pull(&self, fake: &Fake) -> Value {
        let checks: Vec<Value> = fake
            .checks
            .iter()
            .enumerate()
            .map(|(at, (name, how))| {
                let status = if how.is_empty() {
                    "IN_PROGRESS"
                } else {
                    "COMPLETED"
                };
                json!({
                    "__typename": "CheckRun", "name": name, "status": status, "conclusion": how,
                    "databaseId": 100 + at, "detailsUrl": format!("https://ci.example/{at}"),
                    "title": null, "summary": "It went wrong",
                    "checkSuite": { "app": { "slug": "github-actions" } },
                })
            })
            .collect();
        let merged = (fake.state == "MERGED").then(|| json!({ "oid": "77d01bf0000" }));
        let set = fake.set_to_merge.then(|| json!({ "enabledAt": "now" }));
        json!({
            "id": format!("PR_{}", fake.number), "number": fake.number,
            "title": format!("Change {}", fake.branch), "state": fake.state,
            "isDraft": fake.draft, "isCrossRepository": fake.forked,
            "headRefName": fake.branch, "headRefOid": self.head(&fake.branch),
            "baseRefName": "main", "createdAt": fake.created, "author": who(&fake.by), "mergeable": fake.mergeable,
            "mergeStateStatus": fake.status, "reviewDecision": fake.decision,
            "autoMergeRequest": set, "isInMergeQueue": fake.queued, "mergeCommit": merged,
            "reviewRequests": { "totalCount": 0 },
            "reviewThreads": {
                "nodes": fake.threads.iter().map(|_| json!({ "isResolved": false }))
                    .collect::<Vec<_>>(),
            },
            "commits": { "nodes": [{ "commit": { "statusCheckRollup": {
                "id": format!("SC_{}", fake.number), "contexts": { "nodes": checks },
            } } }] },
        })
    }

    fn talk(&self, fake: &Fake) -> Value {
        let threads: Vec<Value> = fake
            .threads
            .iter()
            .map(|(id, path, line, notes)| {
                json!({
                    "id": id, "isResolved": false, "path": path, "line": line, "startLine": null,
                    "comments": { "nodes": notes.iter().map(note).collect::<Vec<_>>() },
                })
            })
            .collect();
        let reviews: Vec<Value> = fake
            .reviews
            .iter()
            .map(|review| {
                let mut review = note(review);
                review["state"] = json!("CHANGES_REQUESTED");
                review
            })
            .collect();
        let log = format!("refs/heads/main..refs/heads/{}", fake.branch);
        let log = git(&self.bare, &["log", "--reverse", "--format=%H %s", &log]);
        let commits: Vec<Value> = log
            .lines()
            .filter_map(|line| line.split_once(' '))
            .map(|(id, says)| {
                let other = fake.others.iter().find(|(message, _)| message == says);
                let by = other.map_or("you", |(_, by)| by.as_str());
                json!({ "commit": { "oid": id, "author": { "user": { "login": by } } } })
            })
            .collect();
        let mut stack: Vec<Value> = fake
            .below
            .iter()
            .chain([&fake.number])
            .enumerate()
            .map(|(at, number)| {
                json!({ "position": at, "pullRequest": { "number": number, "state": "OPEN" } })
            })
            .collect();
        stack.reverse();
        json!({
            "id": format!("PR_{}", fake.number),
            "reviewThreads": { "nodes": threads }, "latestReviews": { "nodes": reviews },
            "comments": { "nodes": fake.comments.iter().map(note).collect::<Vec<_>>() },
            "commits": { "nodes": commits }, "stack": { "entries": { "nodes": stack } },
        })
    }
}

impl Hall {
    /// `list` from `from` on, or up to it when it is read `back`, as much as one answer has.
    fn page(&self, list: &Value, from: Option<&str>, back: bool) -> Value {
        let all = list["nodes"].as_array().expect("a list");
        let most = self.page.load(Ordering::SeqCst);
        let from = from.map(|from| from.parse::<usize>().expect("a cursor of ours"));
        let (first, end) = if back {
            let end = from.unwrap_or(all.len());
            (end.saturating_sub(most), end)
        } else {
            let first = from.unwrap_or_default();
            (first, all.len().min(first + most))
        };
        json!({
            "nodes": all[first..end],
            "pageInfo": {
                "hasNextPage": end < all.len(), "endCursor": end.to_string(),
                "hasPreviousPage": first > 0, "startCursor": first.to_string(),
            },
        })
    }

    /// Cut every list in `held` that has a name in `lists` to what one answer has.
    fn cut(&self, held: &mut Value, lists: &[&str]) {
        for name in lists {
            if let Some(list) = held.get_mut(name) {
                *list = self.page(list, None, *name == "commits");
            }
        }
    }

    fn cut_pull(&self, mut pull: Value) -> Value {
        self.cut(&mut pull, &["reviewThreads"]);
        let rollup = pull.pointer_mut("/commits/nodes/0/commit/statusCheckRollup");
        self.cut(rollup.expect("one"), &["contexts"]);
        pull
    }

    fn cut_talk(&self, mut talk: Value) -> Value {
        for thread in talk["reviewThreads"]["nodes"].as_array_mut().expect("some") {
            self.cut(thread, &["comments"]);
        }
        self.cut(&mut talk, &["reviewThreads", "latestReviews", "commits"]);
        talk
    }

    /// The next page of a list of something with an ID.
    fn next_page(&self, pulls: &[Fake], query: &str) -> Value {
        let (_, asked) = query.split_once("node(id: \"").expect("an ID");
        let (id, asked) = asked.split_once('"').expect("its end");
        let (_, asked) = asked.split_once("{ ... on ").expect("a kind");
        let (_, asked) = asked.split_once(" { ").expect("a list");
        let (name, asked) = asked.split_once('(').expect("its place");
        let from = asked.split('"').nth(1);
        let list = pulls
            .iter()
            .find_map(|fake| {
                let number = format!("_{}", fake.number);
                match id.strip_suffix(&number) {
                    Some("SC") => {
                        let at = "/commits/nodes/0/commit/statusCheckRollup/contexts";
                        return self.pull(fake).pointer(at).cloned();
                    }
                    Some("PR") => return self.talk(fake).get(name).cloned(),
                    _ => {}
                }
                let talk = self.talk(fake);
                let threads = talk["reviewThreads"]["nodes"].as_array()?;
                let thread = threads.iter().find(|thread| thread["id"] == id)?;
                thread.get(name).cloned()
            })
            .expect("a list");
        let mut page = json!({});
        page[name] = self.page(&list, from, asked.starts_with("last"));
        json!({ "data": { "repository": { "id": "R_1" }, "node": page } })
    }
}

#[async_trait]
impl GitHubReader for Hall {
    async fn repository(&self) -> Option<GitHubRepository> {
        GitHubRepository::new("github.com", "you", "shop")
    }

    async fn get(&self, path: &str) -> std::result::Result<Value, GitHubProblem> {
        let name = path
            .strip_prefix("collaborators/")
            .and_then(|rest| rest.strip_suffix("/permission"))
            .expect("only that is asked");
        let writes = self
            .writers
            .lock()
            .unwrap()
            .iter()
            .any(|writer| writer == name);
        Ok(json!({ "permission": if writes { "write" } else { "read" } }))
    }

    async fn query(
        &self,
        query: &str,
        number: Option<u64>,
    ) -> std::result::Result<Value, GitHubProblem> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        if let Some(problem) = self.down.lock().unwrap().clone() {
            return Err(problem);
        }
        let pulls = self.pulls.lock().unwrap().clone();
        if query.contains("branchProtectionRule") {
            let rule = self.protected.lock().unwrap().then(|| json!({ "id": 1 }));
            let held = json!({ "ref": { "branchProtectionRule": rule } });
            return Ok(json!({ "data": { "repository": held } }));
        }
        if query.contains(" node(id: ") {
            return Ok(self.next_page(&pulls, query));
        }
        if let Some(number) = number {
            let fake = pulls.iter().find(|fake| fake.number == number);
            let talk = fake.map(|fake| self.cut_talk(self.talk(fake)));
            return Ok(json!({ "data": { "repository": { "pullRequest": talk } } }));
        }
        let mut held = json!({
            "defaultBranchRef": { "name": "main" }, "viewerDefaultMergeMethod": "SQUASH",
            "mergeCommitAllowed": true, "squashMergeAllowed": true, "rebaseMergeAllowed": false,
        });
        for (at, part) in query
            .split("pullRequests(headRefName: ")
            .skip(1)
            .enumerate()
        {
            let branch: String = serde_json::Deserializer::from_str(part)
                .into_iter()
                .next()
                .and_then(std::result::Result::ok)
                .expect("a name");
            let of = |fake: &&Fake| fake.branch == branch && fake.state == "OPEN";
            let nodes: Vec<Value> = pulls
                .iter()
                .filter(of)
                .map(|fake| self.cut_pull(self.pull(fake)))
                .collect();
            let nodes = json!({ "nodes": nodes });
            if let Some((_, from)) = part.split_once("after: \"") {
                let list = self.page(&nodes, from.split('"').next(), false);
                return Ok(json!({ "data": { "repository": { "pullRequests": list } } }));
            }
            held[format!("b{at}")] = self.page(&nodes, None, false);
        }
        for part in query.split("pullRequest(number: ").skip(1) {
            let number = part.split(')').next().unwrap_or_default();
            let of = |fake: &&Fake| fake.number.to_string() == number;
            // GitHub then answers nothing of the rest either.
            let fake = pulls.iter().find(of).ok_or(GitHubProblem::NoSuch)?;
            held[format!("n{number}")] = self.cut_pull(self.pull(fake));
        }
        Ok(json!({ "data": { "viewer": { "login": "you" }, "repository": held } }))
    }

    fn worked_on(&self, _: &dyn SessionRef) -> Vec<String> {
        self.worked.lock().unwrap().clone()
    }

    async fn job_log(&self, job: u64, _most: usize) -> std::result::Result<String, GitHubProblem> {
        Ok(format!("the log of job {job}"))
    }

    async fn need(&self) -> Option<GitHubNeed> {
        self.needs.lock().unwrap().as_ref().map(|(need, _)| *need)
    }

    async fn sign_in(&self, _: &dyn OpenPage) -> Option<String> {
        let login = self
            .needs
            .lock()
            .unwrap()
            .take_if(|(_, login)| login.is_some());
        self.down.lock().unwrap().take_if(|_| login.is_some());
        login?.1
    }

    async fn writer(&self) -> std::result::Result<Option<Arc<dyn GitHubWriter>>, GitHubProblem> {
        let login = self.signed_in.clone();
        Ok(login.map(|login| login as Arc<dyn GitHubWriter>))
    }

    async fn owners_writer(&self) -> std::result::Result<Arc<dyn GitHubWriter>, GitHubProblem> {
        if let Some(servo) = self.writer().await? {
            return Ok(servo);
        }
        let gh = self.gh.clone().ok_or(GitHubProblem::NotInstalled)?;
        Ok(Arc::new(FakeGh(gh)))
    }
}

/// What the session was asked for.
#[derive(Default)]
pub(crate) struct Asked {
    pub(crate) turns: Mutex<Vec<OwnTurn>>,
    pub(crate) questions: Mutex<Vec<QuestionRequest>>,
    /// What the owner chooses, one question after the other. Without one they think.
    pub(crate) answers: Mutex<VecDeque<Option<&'static str>>>,
    pub(crate) news: Mutex<Vec<OwnerNews>>,
    pub(crate) interrupted: AtomicUsize,
    held: Arc<AtomicUsize>,
}

pub(crate) struct Session {
    pub(crate) asked: Asked,
    /// What the command itself wrote into the log.
    pub(crate) log: Mutex<Vec<(String, Value)>>,
    ctx: OnceLock<SessionCtx>,
    dir: PathBuf,
    cwd: PathBuf,
    depth: u8,
    sandboxed: bool,
}

impl SessionRef for Session {
    fn id(&self) -> SessionId {
        SessionId::from("ses_1")
    }

    fn depth(&self) -> u8 {
        self.depth
    }

    fn dir(&self) -> Option<PathBuf> {
        Some(self.dir.clone())
    }

    fn cwd(&self) -> Option<PathBuf> {
        Some(self.cwd.clone())
    }

    fn redact_text(&self, text: &str) -> String {
        redact(text)
    }

    fn sandbox(&self) -> Option<servo_agent_plugin_sdk::SandboxPosture> {
        use servo_agent_plugin_sdk::Executor as _;
        let info = ExecutorInfo::new(self.sandboxed, "test");
        Some(ProcessExecutor::new("test", info).posture())
    }
}

#[async_trait]
impl SessionOps for Session {
    async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
        Err(Error::Invalid("not here".to_owned()))
    }

    fn log_event(&self, _plugin: &str, kind: &str, data: Value) -> Result<()> {
        self.log.lock().unwrap().push((kind.to_owned(), data));
        Ok(())
    }

    fn plugin_ctx(&self, _plugin: &str) -> Option<SessionCtx> {
        self.ctx.get().cloned()
    }

    async fn start_turn(&self, turn: OwnTurn) -> Result<TurnId> {
        let mut turns = self.asked.turns.lock().unwrap();
        turns.push(turn);
        Ok(TurnId::from(format!("own_{}", turns.len())))
    }

    async fn ask_owner(&self, question: QuestionRequest) -> Result<Option<QuestionReply>> {
        let question = question.validate()?;
        self.asked.questions.lock().unwrap().push(question);
        let answer = self.asked.answers.lock().unwrap().pop_front();
        match answer {
            None => std::future::pending().await,
            Some(None) => Ok(Some(QuestionReply::Declined)),
            Some(Some("nobody")) => Ok(None),
            Some(Some(choice)) => Ok(Some(QuestionReply::AnsweredChoices {
                choices: vec![choice.to_owned()],
                context: None,
            })),
        }
    }

    fn tell_owner(&self, news: OwnerNews) {
        self.asked.news.lock().unwrap().push(news);
    }

    fn stay_open(&self) -> Option<StayOpen> {
        Some(StayOpen::counted(&self.asked.held))
    }
}

#[async_trait]
impl SessionDriver for Session {
    async fn ask(&self, _task: &str) -> Result<String> {
        Err(Error::Invalid("not here".to_owned()))
    }

    async fn send(&self, _input: Input) -> Result<TurnId> {
        Err(Error::Invalid("not here".to_owned()))
    }

    async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
        Err(Error::Invalid("not here".to_owned()))
    }

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        Ok(SessionSnapshot::default())
    }

    async fn interrupt(&self) -> Result<()> {
        self.asked.interrupted.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        Err(Error::Invalid("no turn".to_owned()))
    }

    async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
        Err(Error::Invalid("not here".to_owned()))
    }
}

fn redact(text: &str) -> String {
    text.replace("sk-secret", "[redacted]")
}

#[derive(Debug, Default)]
pub(crate) struct Purse(pub(crate) AtomicU64);

#[async_trait]
impl Spending for Purse {
    fn limits(&self) -> Vec<SpendLimit> {
        Vec::new()
    }

    async fn restore(&self) -> Result<()> {
        Ok(())
    }

    fn reached(&self) -> Option<servo_agent_plugin_sdk::LimitReached> {
        None
    }

    fn reserve(
        &self,
        _: Option<servo_agent_plugin_sdk::Spend>,
    ) -> Option<servo_agent_plugin_sdk::LimitReached> {
        None
    }

    fn cost_micros(&self) -> Option<u64> {
        Some(self.0.load(Ordering::SeqCst))
    }
}

/// What the plugin did where the owner sees it.
#[derive(Clone, Default)]
pub(crate) struct Heard {
    pub(crate) said: Arc<Mutex<Vec<String>>>,
    pub(crate) records: Arc<Mutex<Vec<(String, Value)>>>,
}

impl Heard {
    pub(crate) fn all(&self) -> String {
        self.said.lock().unwrap().join("\n")
    }

    /// Everything since it was last asked.
    pub(crate) fn take(&self) -> String {
        std::mem::take(&mut *self.said.lock().unwrap()).join("\n")
    }

    pub(crate) fn record(&self, kind: &str) -> Value {
        let records = self.records.lock().unwrap();
        let found = records.iter().rev().find(|(known, _)| known == kind);
        found.unwrap_or_else(|| panic!("no {kind}")).1.clone()
    }
}

pub(crate) struct World {
    _temp: tempfile::TempDir,
    pub(crate) root: PathBuf,
    pub(crate) project: PathBuf,
    pub(crate) hall: Arc<Hall>,
    pub(crate) session: Arc<Session>,
    _state: SessionState,
    pub(crate) heard: Heard,
    pub(crate) hub: Arc<Hub>,
    pub(crate) around: Around,
    pub(crate) purse: Arc<Purse>,
}

/// How a world differs from the usual one.
pub(crate) struct Shape {
    pub(crate) trusted: bool,
    /// How the project and GitHub name their objects.
    pub(crate) format: ObjectFormat,
    pub(crate) github: bool,
    pub(crate) gh: bool,
    /// Whether Servo's own sign-in reaches the repository.
    pub(crate) signed_in: bool,
    pub(crate) sandboxed: bool,
    pub(crate) depth: u8,
    pub(crate) config: Config,
}

impl Default for Shape {
    fn default() -> Self {
        Self {
            trusted: true,
            format: ObjectFormat::Sha1,
            github: true,
            gh: true,
            signed_in: false,
            sandboxed: true,
            depth: 0,
            config: Config {
                defaults: Some(Settings::default()),
                ..Config::default()
            },
        }
    }
}

impl World {
    pub(crate) fn new() -> Self {
        Self::shaped(Shape::default())
    }

    /// A project on `main`, whose GitHub has the same.
    pub(crate) fn shaped(shape: Shape) -> Self {
        let temp = tempfile::tempdir().expect("a folder");
        let root = temp.path().canonicalize().expect("a path");
        let (bare, project) = (root.join("github.git"), root.join("project"));
        std::fs::create_dir(&project).expect("a folder");
        let format = format!("--object-format={}", shape.format.name());
        git(&project, &["init", "--quiet", &format]);
        std::fs::write(project.join("a.txt"), "one\n").expect("written");
        git(&project, &["add", "."]);
        git(&project, &["commit", "--quiet", "-m", "First"]);
        let from = project.to_string_lossy().into_owned();
        git(&root, &["clone", "--quiet", "--bare", &from, "github.git"]);
        git(&bare, &["config", "uploadpack.allowFilter", "true"]);
        git(&bare, &["config", "uploadpack.allowAnySHA1InWant", "true"]);
        let to = bare.to_string_lossy().into_owned();
        git(&project, &["remote", "add", "origin", &to]);
        git(&project, &["fetch", "--quiet", "origin"]);
        let heard = Heard::default();
        let state = SessionState::new();
        let dir = root.join("session");
        state.set_session_dir(Some(dir.clone()));
        let env =
            ["PATH", "HOME"].map(|name| (name.to_owned(), std::env::var(name).unwrap_or_default()));
        let info = ExecutorInfo::new(shape.sandboxed, "test");
        let mut env = env.to_vec();
        env.push(("GIT_CONFIG_GLOBAL".to_owned(), "/dev/null".to_owned()));
        // Git can have something to say beside its answer, as it does in many projects.
        env.push(("GIT_TRACE".to_owned(), "1".to_owned()));
        state.set_confinement(Arc::new(ProcessExecutor::new("test", info)), env);
        state.set_redactor(Some(Arc::new(redact)));
        let said = Arc::clone(&heard.said);
        state.set_noticer(Arc::new(move |_, text| {
            said.lock().unwrap().push(text.to_owned())
        }));
        let said = Arc::clone(&heard.said);
        state.set_warner(Arc::new(move |_, warning| {
            let text = format!("! {} ({})", warning.message, warning.hint);
            said.lock().unwrap().push(text);
        }));
        let records = Arc::clone(&heard.records);
        state.set_recorder(Arc::new(move |_, kind, data| {
            records.lock().unwrap().push((kind.to_owned(), data));
        }));
        let purse = Arc::new(Purse::default());
        state.set_spending(purse.clone());
        let session = Arc::new(Session {
            asked: Asked::default(),
            log: Mutex::default(),
            ctx: OnceLock::new(),
            dir,
            cwd: project.clone(),
            depth: shape.depth,
            sandboxed: shape.sandboxed,
        });
        state.set_session_handle(Some(session.clone()));
        let ctx = state.ctx(&SessionId::from("ses_1"), &project, crate::ID);
        let _ = session.ctx.set(ctx);
        let hall = Arc::new(Hall {
            bare,
            pulls: Mutex::default(),
            down: Mutex::default(),
            writers: Mutex::new(vec!["sam".to_owned()]),
            asked: AtomicUsize::new(0),
            protected: Mutex::default(),
            signed_in: shape.signed_in.then(Arc::default),
            gh: shape.gh.then(|| root.join("gh")),
            needs: Mutex::default(),
            worked: Mutex::default(),
            page: AtomicUsize::new(100),
        });
        let gh = root.join("gh");
        write_program(
            &gh,
            &format!(
                "cd '{0}'\nread -r -d '' body || true\nfor word; do printf '%s ' \"$word\"; done >> asked\n\
                 printf '%s\\n' \"$body\" >> asked\n\
                 if [ -f answers/next ]; then sh answers/next \"$@\"; exit $?; fi\necho '{{}}'",
                root.display()
            ),
        );
        std::fs::create_dir(root.join("answers")).expect("a folder");
        let hub = Arc::new(Hub::default());
        let reader = shape.github.then(|| hall.clone() as Arc<dyn GitHubReader>);
        let handle = reader.map(ServiceHandle::of).unwrap_or_default();
        hub.set_up(shape.config, handle);
        Self {
            _temp: temp,
            around: Around {
                trusted: shape.trusted,
                claims: Some(root.join("claims")),
            },
            root,
            project,
            hall,
            session,
            _state: state,
            heard,
            hub,
            purse,
        }
    }

    pub(crate) fn ctx(&self) -> SessionCtx {
        self.session.plugin_ctx(crate::ID).expect("a context")
    }

    pub(crate) fn handle(&self) -> Arc<dyn SessionHandle> {
        self.session.clone()
    }

    /// The session's own knowledge, whose pushes go to the folder.
    pub(crate) async fn track(&self) -> Arc<Track> {
        let track = self.hub.track(&self.ctx(), &self.around);
        if track.state().store.is_none() {
            let home = track.home().expect("a folder");
            let url = self.hall.bare.to_string_lossy().into_owned();
            let format = format_of(&self.ctx(), &home).await.expect("a format");
            let store = Store::at(&home, format, url, "file").await;
            let login = self.hall.writer().await.expect("known");
            track.state().store = Some(store.expect("a store").with_login(login));
        }
        track
    }

    /// Commit `text` as `file` on `branch`, which is made when it is not there.
    pub(crate) fn commit(&self, branch: &str, file: &str, text: &str, says: &str) -> String {
        commit(&self.project, branch, file, text, says)
    }

    /// Have GitHub know `branch` as the project has it.
    pub(crate) fn publish(&self, branch: &str) {
        git(&self.project, &["push", "--quiet", "origin", branch]);
    }

    /// Somebody commits on GitHub's `branch` from elsewhere.
    pub(crate) fn elsewhere(&self, branch: &str, file: &str, text: &str, says: &str) -> String {
        let away = self.root.join("elsewhere");
        if !away.exists() {
            let from = self.hall.bare.to_string_lossy().into_owned();
            git(&self.root, &["clone", "--quiet", &from, "elsewhere"]);
        }
        git(&away, &["fetch", "--quiet", "origin"]);
        git(
            &away,
            &[
                "checkout",
                "--quiet",
                "-B",
                branch,
                &format!("origin/{branch}"),
            ],
        );
        let id = commit(&away, branch, file, text, says);
        git(&away, &["push", "--quiet", "origin", branch]);
        id
    }

    /// GitHub has `number` for `branch`, with one commit.
    pub(crate) fn opened(&self, number: u64, branch: &str) {
        self.commit(
            branch,
            &format!("{branch}.txt"),
            "new\n",
            &format!("Add {branch}"),
        );
        self.publish(branch);
        self.hall
            .pulls
            .lock()
            .unwrap()
            .push(Fake::new(number, branch));
    }

    /// Change what GitHub has of `number`.
    pub(crate) fn on_github<T>(&self, number: u64, change: impl FnOnce(&mut Fake) -> T) -> T {
        let mut pulls = self.hall.pulls.lock().unwrap();
        change(
            pulls
                .iter_mut()
                .find(|fake| fake.number == number)
                .expect("it is there"),
        )
    }

    pub(crate) fn head(&self, branch: &str) -> String {
        self.hall.head(branch)
    }

    /// Have the next requests of `gh` answered by this script, or by nothing in particular.
    pub(crate) fn gh_says(&self, script: &str) {
        std::fs::write(self.root.join("answers/next"), script).expect("written");
    }

    /// What `gh` was asked for since the last time.
    pub(crate) fn written(&self) -> String {
        let file = self.root.join("asked");
        let asked = std::fs::read_to_string(&file).unwrap_or_default();
        let _ = std::fs::remove_file(file);
        asked
    }

    pub(crate) fn answer(&self, answer: Option<&'static str>) {
        self.session.asked.answers.lock().unwrap().push_back(answer);
    }

    pub(crate) fn questions(&self) -> Vec<QuestionRequest> {
        self.session.asked.questions.lock().unwrap().clone()
    }

    pub(crate) fn news(&self) -> Vec<OwnerNews> {
        self.session.asked.news.lock().unwrap().clone()
    }

    pub(crate) fn turns(&self) -> Vec<OwnTurn> {
        self.session.asked.turns.lock().unwrap().clone()
    }

    pub(crate) fn is_held(&self) -> bool {
        self.session.asked.held.load(Ordering::SeqCst) > 0
    }

    /// Look at GitHub, and do what is due.
    pub(crate) async fn step(&self) -> std::time::Duration {
        let track = self.track().await;
        // What an answer to a question does comes after it.
        settle().await;
        track.state().due = true;
        let wait = track.step().await;
        settle().await;
        wait
    }

    /// The same until nothing that was asked waits to be done.
    pub(crate) async fn steps(&self, times: usize) {
        for _ in 0..times {
            self.step().await;
        }
    }

    /// Follow `number` with `settings`, without a task that looks after it.
    pub(crate) async fn follow(&self, number: u64, settings: Settings) -> Arc<Track> {
        let track = self.track().await;
        track.on_branch(&self.project);
        track.look().await.expect("GitHub answers");
        track
            .follow(number, settings)
            .await
            .expect("it is followed");
        self.rest(&track);
        track
    }

    /// Have nothing happen but what the test does.
    pub(crate) fn rest(&self, track: &Arc<Track>) {
        let idle = tokio::spawn(std::future::pending::<()>()).abort_handle();
        if let Some(task) = track.state().worker.replace(idle) {
            task.abort();
        }
    }
}

/// Let the tasks go on that wait for nothing.
async fn settle() {
    for _ in 0..5 {
        tokio::task::yield_now().await;
    }
}

fn commit(cwd: &Path, branch: &str, file: &str, text: &str, says: &str) -> String {
    let at = git(cwd, &["branch", "--show-current"]);
    if at != branch {
        let there = git(cwd, &["branch", "--list", branch]);
        let make: &[&str] = if there.is_empty() { &["-b"] } else { &[] };
        let args: Vec<&str> = ["checkout", "--quiet"]
            .iter()
            .chain(make)
            .copied()
            .chain([branch])
            .collect();
        git(cwd, &args);
    }
    let path = cwd.join(file);
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("made");
    std::fs::write(path, text).expect("written");
    git(cwd, &["add", "."]);
    git(cwd, &["commit", "--quiet", "-m", says]);
    git(cwd, &["rev-parse", "HEAD"])
}

/// Write `script` as a program.
pub(crate) fn write_program(path: &Path, script: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    // In another process, so that no other test holds it open for writing while it is run.
    let made = Command::new("sh")
        .args(["-c", "cat > \"$1\"", "sh"])
        .arg(path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            use std::io::Write as _;
            let mut input = child.stdin.take().expect("piped");
            input.write_all(format!("#!/bin/bash\n{script}\n").as_bytes())?;
            drop(input);
            child.wait()
        });
    assert!(made.expect("written").success());
    let mode = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(path, mode).expect("a program");
}

/// The owner in front of a screen: what they do on pages, in order.
pub(crate) enum Does {
    Act(&'static str, &'static str),
    Answer(Option<PageAnswer>),
}

#[derive(Default)]
pub(crate) struct Screen {
    pub(crate) said: Mutex<Vec<String>>,
    pub(crate) pages: Arc<Mutex<Vec<Page>>>,
    pub(crate) questions: Arc<Mutex<Vec<PageQuestion>>>,
    pub(crate) told: Arc<Mutex<Vec<String>>>,
    pub(crate) does: Arc<Mutex<VecDeque<Does>>>,
    pub(crate) picks: Mutex<Vec<String>>,
    pub(crate) agrees: bool,
    /// Whether it can show no page.
    pub(crate) plain: bool,
    pub(crate) config: Option<Arc<Settle>>,
}

impl Screen {
    pub(crate) fn doing(does: impl IntoIterator<Item = Does>) -> Self {
        Self {
            does: Arc::new(Mutex::new(does.into_iter().collect())),
            agrees: true,
            config: Some(Arc::default()),
            ..Self::default()
        }
    }

    pub(crate) fn all(&self) -> String {
        self.said.lock().unwrap().join("\n")
    }
}

/// A page as text: its title, each row with its cells, and the keys.
pub(crate) fn drawn(page: &Page) -> String {
    let servo_agent_plugin_sdk::PageContent::Browser { browser, .. } = &page.content else {
        panic!("only rows are shown");
    };
    let mut text = page.title.clone();
    for row in &browser.rows {
        let cells: Vec<&str> = row.cells.iter().map(|cell| cell.text.as_str()).collect();
        let line = format!("{} {}  {}", row.mark.text, row.text, cells.join(" "));
        text.push_str(&format!("\n{}", line.trim()));
    }
    let keys: Vec<&str> = browser
        .actions
        .iter()
        .map(|action| action.label.as_str())
        .collect();
    text.push_str(&format!("\n[{}]", keys.join(", ")));
    text
}

struct Up {
    pages: Arc<Mutex<Vec<Page>>>,
    questions: Arc<Mutex<Vec<PageQuestion>>>,
    told: Arc<Mutex<Vec<String>>>,
    does: Arc<Mutex<VecDeque<Does>>>,
}

#[async_trait]
impl OpenPage for Up {
    async fn next(&self) -> Option<PageAct> {
        let does = self.does.lock().unwrap().pop_front()?;
        match does {
            Does::Act("close", _) => None,
            Does::Act(action, row) => Some(PageAct::new(action, vec![row.to_owned()])),
            Does::Answer(_) => panic!("nothing was asked"),
        }
    }

    async fn ask(&self, question: PageQuestion) -> Option<PageAnswer> {
        self.questions.lock().unwrap().push(question);
        match self.does.lock().unwrap().pop_front() {
            Some(Does::Answer(answer)) => answer,
            _ => panic!("it was asked"),
        }
    }

    fn show(&self, page: Page) {
        self.pages.lock().unwrap().push(page);
    }

    fn say(&self, text: &str) {
        self.told.lock().unwrap().push(text.to_owned());
    }
}

#[async_trait]
impl FrontendServices for Screen {
    fn print(&self, markdown: &str) {
        self.said.lock().unwrap().push(markdown.to_owned());
    }

    fn notice(&self, _kind: NoticeKind, message: &str) {
        self.print(message);
    }

    async fn ask(&self, _: &str) -> Result<String> {
        Ok(String::new())
    }

    async fn pick(&self, title: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
        self.picks.lock().unwrap().push(title.to_owned());
        Ok(self.agrees.then_some(1))
    }

    async fn open_page(&self, page: Page) -> Result<Box<dyn OpenPage>> {
        if self.plain {
            return Err(Error::Invalid("no pages".to_owned()));
        }
        self.pages.lock().unwrap().push(page);
        Ok(Box::new(Up {
            pages: Arc::clone(&self.pages),
            questions: Arc::clone(&self.questions),
            told: Arc::clone(&self.told),
            does: Arc::clone(&self.does),
        }))
    }

    fn config(&self) -> Option<Arc<dyn ConfigAdmin>> {
        self.config
            .clone()
            .map(|config| config as Arc<dyn ConfigAdmin>)
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        unreachable!("nothing asks for the sessions")
    }

    async fn switch_to(&self, _: SwitchTo) -> Result<Switched> {
        Err(Error::Invalid("this surface opens no session".to_owned()))
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        Vec::new()
    }

    fn quit(&self) {}
}

#[async_trait]
impl servo_agent_plugin_sdk::ThemeAdmin for Settle {
    async fn themes(&self) -> Result<servo_agent_plugin_sdk::ThemeList> {
        Err(Error::Invalid("not here".to_owned()))
    }

    async fn theme(&self, _name: &str) -> Result<servo_agent_plugin_sdk::Theme> {
        Err(Error::Invalid("not here".to_owned()))
    }
}

/// The owner's config, as the settings that were written to it.
#[derive(Default)]
pub(crate) struct Settle(pub(crate) Mutex<BTreeMap<String, String>>);

#[async_trait]
impl ConfigAdmin for Settle {
    async fn config_list(&self) -> Result<Vec<ConfigEntry>> {
        Ok(Vec::new())
    }

    async fn config_get(&self, _key: &str) -> Result<Option<Value>> {
        Ok(None)
    }

    async fn config_set(&self, key: &str, value: &str) -> Result<ConfigChange> {
        self.0
            .lock()
            .unwrap()
            .insert(key.to_owned(), value.to_owned());
        Ok(ConfigChange::new(key, ConfigApply::Reload))
    }

    async fn config_unset(&self, _key: &str) -> Result<ConfigChange> {
        Err(Error::Invalid("not here".to_owned()))
    }

    async fn config_set_for_session(
        &self,
        _session: &Arc<dyn SessionHandle>,
        key: &str,
        value: &str,
    ) -> Result<ConfigChange> {
        self.config_set(key, value).await
    }

    async fn config_unset_for_session(
        &self,
        _session: &Arc<dyn SessionHandle>,
        key: &str,
    ) -> Result<ConfigChange> {
        self.config_unset(key).await
    }
}
