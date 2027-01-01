//! `/auto-merge` with a GitHub that is a folder and a `gh` that is a script: a failed check is
//! fixed and pushed by the model, and merged after a yes, and a pull request is opened for work without one.

use std::os::unix::fs::PermissionsExt as _;

use servo_agent_e2e::common::agents::{runs, says};

use super::*;

/// Answers as `gh` does for the pull requests in `pulls`, each a line with its number and its
/// branch. A branch's check passes once it has the file `fixed.txt`. With a file `lint` there is a
/// second one, which runs while that is empty and has it as its conclusion after. Each request is a line of
/// `asked`.
const GH: &str = r#"#!/bin/sh
here=$(dirname "$0")
sent=; case "$*" in *--input*) sent=$(cat | tr '\n' ' ') ;; esac
echo "$* $sent" | tr '\n' ' ' >> "$here/asked"; echo >> "$here/asked"
hub() { git --git-dir="$here/hub.git" "$@" 2>/dev/null; }
pull() {
  head=$(hub rev-parse "refs/heads/$2")
  result=FAILURE; hub cat-file -e "$head:fixed.txt" && result=SUCCESS
  lint=
  if [ -e "$here/lint" ]; then
    how=$(cat "$here/lint"); status=COMPLETED; [ -n "$how" ] || status=IN_PROGRESS
    lint=',{"__typename":"CheckRun","name":"lint","status":"'$status'","conclusion":"'$how'","databaseId":102,"detailsUrl":"https://ci.example/2","title":null,"summary":"","checkSuite":{"app":{"slug":"github-actions"}}}'
  fi
  state=OPEN merged=null
  [ -e "$here/merged" ] && state=MERGED merged='{"oid":"77d01bf0000"}'
  printf '%s' '{"id":"PR_'$1'","number":'$1',"title":"Retry an upload","state":"'$state'","isDraft":false,"isCrossRepository":false,"headRefName":"'$2'","headRefOid":"'$head'","baseRefName":"main","author":{"login":"you","__typename":"User"},"mergeable":"MERGEABLE","mergeStateStatus":"CLEAN","reviewDecision":null,"autoMergeRequest":null,"isInMergeQueue":false,"mergeCommit":'"$merged"',"reviewRequests":{"totalCount":0},"reviewThreads":{"nodes":[]},"commits":{"nodes":[{"commit":{"statusCheckRollup":{"contexts":{"nodes":[{"__typename":"CheckRun","name":"tests","status":"COMPLETED","conclusion":"'$result'","databaseId":101,"detailsUrl":"https://ci.example/1","title":null,"summary":"It failed","checkSuite":{"app":{"slug":"github-actions"}}}'"$lint"']}}}}]}}'
}
case "$*" in
  *branchProtectionRule*) echo '{"data":{"repository":{"ref":{"branchProtectionRule":null}}}}' ;;
  *graphql*number=*)
    commits=
    for commit in $(hub rev-list main..retry); do
      commits="$commits${commits:+,}"'{"commit":{"oid":"'$commit'","author":{"user":{"login":"you"}}}}'
    done
    echo '{"data":{"repository":{"pullRequest":{"reviewThreads":{"nodes":[]},"latestReviews":{"nodes":[]},"comments":{"nodes":[]},"commits":{"nodes":['"$commits"']},"stack":null}}}}' ;;
  *headRefName:*|*'pullRequest(number: '*)
    printf '%s' '{"data":{"viewer":{"login":"you"},"repository":{"defaultBranchRef":{"name":"main"},"viewerDefaultMergeMethod":"SQUASH","mergeCommitAllowed":true,"squashMergeAllowed":true,"rebaseMergeAllowed":false'
    at=0
    for branch in $(printf '%s' "$*" | grep -o 'headRefName: "[^"]*"' | cut -d'"' -f2); do
      printf ',"b%s":{"nodes":[' $at; at=$((at + 1))
      [ -e "$here/merged" ] || while read -r number of; do
        [ "$of" = "$branch" ] && pull "$number" "$of"
      done < "$here/pulls"
      printf ']}'
    done
    for number in $(printf '%s' "$*" | grep -o 'pullRequest(number: [0-9]*' | tr -dc '0-9\n'); do
      printf ',"n%s":' "$number"
      while read -r known of; do
        [ "$known" = "$number" ] && pull "$number" "$of"
      done < "$here/pulls"
    done
    echo '}}}' ;;
  *merge-async*) touch "$here/merged"; echo '{"status":"merged","details":{"sha":"77d01bf0000"}}' ;;
  */logs*) echo 'assertion failed: LOG-OF-THE-JOB' ;;
  *'POST repos/acme/shop/pulls'*) echo '312 retry' >> "$here/pulls"; echo '{"number":312}' ;;
  *) echo '{}' ;;
esac
"#;

/// Serves the folder for whatever address `git` asks for.
const SSH: &str = r#"#!/bin/sh
for last; do :; done
cd "$(dirname "$0")" || exit 1
case "$last" in *upload-pack*) what=upload-pack ;; *) what=receive-pack ;; esac
exec env -i PATH="$PATH" HOME=/ GIT_PROTOCOL="$GIT_PROTOCOL" GIT_CONFIG_GLOBAL=/dev/null git "$what" hub.git
"#;

const COMMIT: &str = "echo yes > fixed.txt && git add . && \
                      git -c user.name=You -c user.email=you@example.invalid commit -qm 'Fix the retry'";

struct Desk {
    workspace: Workspace,
    mock: Mock,
    /// Where `gh`, `ssh`, and the repository that stands for GitHub's are.
    hub: tempfile::TempDir,
}

impl Desk {
    /// A trusted project on the branch `retry`. With a `number` GitHub has the branch too, and a
    /// pull request for it.
    fn new(number: Option<u32>, replies: Vec<Reply>) -> Self {
        Self::of(Workspace::repo(), number, replies)
    }

    /// The same for `workspace`, a repository with a commit.
    fn of(workspace: Workspace, number: Option<u32>, replies: Vec<Reply>) -> Self {
        let hub = tempfile::TempDir::new().expect("a folder");
        for (name, text) in [("gh", GH), ("ssh", SSH)] {
            let program = hub.path().join(name);
            std::fs::write(&program, text).expect("a script");
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(&program, mode).expect("a mode");
        }
        workspace.git(&["branch", "-M", "main"]);
        let folder = hub.path().join("hub.git");
        let folder = folder.to_str().expect("a path");
        workspace.git(&["clone", "-q", "--bare", ".", folder]);
        workspace.git(&["remote", "add", "origin", "git@github.com:acme/shop.git"]);
        workspace.git(&["checkout", "-q", "-b", "retry"]);
        if number.is_some() {
            std::fs::write(workspace.project.join("retry.txt"), "again\n").expect("a file");
            workspace.git(&["add", "."]);
            workspace.git(&["commit", "-qm", "Retry an upload"]);
            workspace.git(&["push", "-q", folder, "retry"]);
        }
        let pulls = number.map(|number| format!("{number} retry\n"));
        std::fs::write(hub.path().join("pulls"), pulls.unwrap_or_default()).expect("a list");
        let desk = Self {
            workspace,
            mock: Mock::start(replies),
            hub,
        };
        desk.workspace.succeeds(&desk.mock, &["trust", "grant"]);
        desk
    }

    fn open(&self, args: &[&str]) -> Surface {
        let (project, home) = (&self.workspace.project, &self.workspace.home);
        let mut surface = Surface::start_env("servo", project, home, args, &self.mock, |command| {
            command.env("SERVO_HOME", home);
            command.env("GIT_CONFIG_GLOBAL", "/dev/null");
            command.env("GIT_CONFIG_NOSYSTEM", "1");
            command.env("GIT_SSH_COMMAND", self.hub.path().join("ssh"));
            let path = command.get_env("PATH").unwrap_or_default().to_owned();
            let path =
                std::iter::once(self.hub.path().to_owned()).chain(std::env::split_paths(&path));
            command.env("PATH", std::env::join_paths(path).expect("a path"));
        });
        surface.wait_until_ready();
        surface
    }

    /// What `gh` was asked to change, one request to a line.
    fn changed(&self) -> Vec<String> {
        let asked = std::fs::read_to_string(self.hub.path().join("asked")).unwrap_or_default();
        let changes = asked
            .lines()
            .filter(|line| line.contains("--method") && !line.contains("--method GET"));
        changes.map(str::to_owned).collect()
    }

    /// The commit at the end of the branch, in the project and on GitHub.
    fn heads(&self) -> [String; 2] {
        let folder = self.hub.path().join("hub.git");
        let folder = format!("--git-dir={}", folder.display());
        [
            self.workspace.git(&["rev-parse", "retry"]),
            self.workspace.git(&[&folder, "rev-parse", "retry"]),
        ]
        .map(|head| head.trim().to_owned())
    }

    fn leave(&self, mut surface: Surface) {
        surface.wait_until_idle();
        surface.type_at("/quit\r");
        assert_eq!(surface.wait_for_exit(), 0);
        let failures = self.mock.failures();
        assert!(failures.is_empty(), "{failures:?}");
    }
}

/// Say yes to what is up. It ignores one until it has been there long enough to be read.
fn confirm(surface: &mut Surface) {
    surface.settle(Duration::from_millis(700));
    surface.type_at("\r");
}

/// The first `/auto-merge` asks for the settings and keeps them. From there on Servo wakes the
/// model for the failed check, the model fixes and pushes, and Servo merges.
#[test]
fn a_failed_check_is_fixed_and_merged_after_a_yes() {
    let fix = format!("{COMMIT} && auto-merge push");
    let desk = Desk::new(Some(312), vec![runs(&fix), says("It passes now.")]);
    let mut surface = desk.open(&[]);
    surface.wait_for("PRs: #312 ✕");
    surface.type_at("/auto-merge ci merge=ask\r");
    surface.wait_for("✓ Wake it for failed checks");
    surface.wait_for("○ Wake it for merge conflicts");
    confirm(&mut surface);
    surface.wait_for("Auto-Merge is on for #312");
    surface.wait_for("Servo continued after a failed check on #312: tests");
    surface.wait_for("Merge #312 into main?");
    let [ours, theirs] = desk.heads();
    assert_eq!(ours, theirs, "the fix was pushed");
    surface.mark("\x1b[B", "Merge");
    confirm(&mut surface);
    surface.wait_for("Merged #312 into main at 77d01bf. You said yes");
    surface.wait_for("PRs: #312");

    let changed = desk.changed();
    let [merge] = changed.as_slice() else {
        panic!("it only merges: {changed:#?}");
    };
    assert!(
        merge.contains("pulls/312/merge-async") && merge.contains(&ours),
        "{merge}"
    );
    let requests = desk.mock.requests();
    let (_, told) = last_message(&requests[0]);
    assert!(told.contains("LOG-OF-THE-JOB"), "{told}");
    let config = std::fs::read_to_string(desk.workspace.home.join("config.json"));
    let config = config.expect("the settings were kept");
    assert!(
        config.contains("auto_merge") && config.contains("\"ask\""),
        "{config}"
    );
    desk.leave(surface);
}

/// A check that failed is fixed while another runs. A push waits for that one, and then the model
/// is woken for it.
#[test]
fn a_push_waits_for_the_other_checks() {
    let replies = vec![
        runs(&format!("{COMMIT} && auto-merge push")),
        says("It waits for the checks."),
        says("Hello."),
        runs("auto-merge push"),
        says("It is pushed."),
    ];
    let desk = Desk::new(Some(312), replies);
    let lint = desk.hub.path().join("lint");
    std::fs::write(&lint, "").expect("a check that runs");
    let mut surface = desk.open(&[]);
    surface.wait_for("1/2");
    surface.type_at("/auto-merge ci\r");
    surface.wait_for("✓ Wake it for failed checks");
    confirm(&mut surface);
    surface.wait_for("Servo continued after a failed check on #312: tests");
    surface.wait_for("It waits for the checks.");
    let [ours, theirs] = desk.heads();
    assert_ne!(ours, theirs, "nothing is pushed yet");
    surface.wait_until_idle();
    std::fs::write(&lint, "SUCCESS").expect("a check that is done");
    // Servo looks at GitHub after each turn.
    surface.type_at("say hello\r");
    surface.wait_for("Servo continued after finished checks on #312");
    surface.wait_for("Pushed ");
    surface.wait_for("It is pushed.");
    let [ours, theirs] = desk.heads();
    assert_eq!(ours, theirs);
    let requests = desk.mock.requests();
    let (_, told) = last_message(&requests[0]);
    assert!(told.contains("1 check still runs"), "{told}");
    let (_, told) = last_message(&requests[1]);
    assert!(told.contains("so nothing was pushed"), "{told}");
    surface.wait_for("PRs: #312 ✓");
    surface.type_at("/auto-merge stop\r");
    surface.wait_for("Auto-Merge is off for #312");
    desk.leave(surface);
}

/// Work without a pull request gets one: the model commits and names it, Servo pushes and opens
/// it, and then follows it.
#[test]
fn a_pull_request_is_opened_for_work_without_one() {
    let open = format!(
        "{COMMIT} && text=$(mktemp) && echo 'It tries again. @sam' > \"$text\" && \
         auto-merge open --title 'Retry an upload' --body-file \"$text\""
    );
    let desk = Desk::new(None, vec![runs(&open), says("It is open.")]);
    std::fs::write(desk.workspace.project.join("retry.txt"), "again\n").expect("a file");
    let mut surface = desk.open(&[]);
    surface.type_at("/auto-merge ci\r");
    surface.wait_for("✓ Wake it for failed checks");
    confirm(&mut surface);
    surface.wait_for("Servo continued because you asked for a pull request");
    surface.wait_for("PRs: #312 ✓");
    let [ours, theirs] = desk.heads();
    assert_eq!(ours, theirs, "the work was pushed");
    let changed = desk.changed();
    let [opened] = changed.as_slice() else {
        panic!("it only opens: {changed:#?}");
    };
    assert!(
        opened.contains("Retry an upload") && opened.contains("retry"),
        "{opened}"
    );
    assert!(!opened.contains("@sam"), "it calls nobody: {opened}");
    surface.type_at("/auto-merge stop\r");
    surface.wait_for("Auto-Merge is off for #312");
    desk.leave(surface);
}

/// Servo's own repository names its objects by SHA-256. What failed in the turn of `/auto-merge`
/// works in the one of the owner's next message.
#[test]
fn one_that_failed_in_a_sha256_project_is_opened_when_the_owner_says_so() {
    let workspace = Workspace::new();
    workspace.git(&["init", "--quiet", "--object-format=sha256"]);
    workspace.git(&["commit", "--quiet", "--allow-empty", "-m", "first"]);
    let open = "auto-merge open --title 'Retry an upload' --body-file";
    let fails = format!("{COMMIT} && {open} none");
    let works = format!("text=$(mktemp) && echo 'It tries again.' > \"$text\" && {open} \"$text\"");
    let replies = vec![
        runs(&fails),
        says("It could not be opened."),
        runs(&works),
        says("It is open."),
    ];
    let desk = Desk::of(workspace, None, replies);
    std::fs::write(desk.workspace.project.join("retry.txt"), "again\n").expect("a file");
    let mut surface = desk.open(&[]);
    surface.type_at("/auto-merge ci\r");
    surface.wait_for("✓ Wake it for failed checks");
    confirm(&mut surface);
    surface.wait_for("No pull request is open yet");
    surface.wait_until_idle();
    surface.type_at("try it again\r");
    surface.wait_for("PRs: #312 ✓");
    let [ours, theirs] = desk.heads();
    assert_eq!((ours.len(), &ours), (64, &theirs), "the work was pushed");
    surface.type_at("/auto-merge stop\r");
    surface.wait_for("Auto-Merge is off for #312");
    desk.leave(surface);
}

/// Turned off, it leaves nothing behind: no command, no line, and no question to GitHub.
#[test]
fn a_session_with_the_plugin_disabled_knows_no_pull_requests() {
    let desk = Desk::new(Some(312), vec![says("hello")]);
    let mut surface = desk.open(&["-c", "auto_merge.disabled=true"]);
    surface.type_at("say hello\r");
    surface.wait_for("hello");
    surface.wait_until_idle();
    surface.type_at("/auto-merge\r");
    surface.wait_for("there is no /auto-merge");
    assert!(!surface.screen.text().contains("PRs:"));
    let asked = std::fs::read_to_string(desk.hub.path().join("asked"));
    assert!(asked.is_err(), "{asked:?}");
    desk.leave(surface);
}
