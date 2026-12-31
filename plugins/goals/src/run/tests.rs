use super::*;
use crate::testing::World;

#[tokio::test]
async fn a_command_runs_in_the_folder_and_its_end_is_kept_without_secrets() {
    let world = World::new();
    std::fs::write(world.project().join("a.txt"), "here").expect("written");
    let line = "cat a.txt; echo; seq 1 20000; echo sk-secret >&2; exit 3";
    let ended = check(&world.ctx(), line).await.expect("it runs");
    assert_eq!(ended.how.code, Some(3));
    assert!(ended.output.ends_with("20000\n[redacted]"));
    assert!(ended.output.len() < OUTPUT + 20);
}

#[tokio::test]
async fn one_that_takes_too_long_is_stopped() {
    let world = World::new();
    let ended = run(
        &world.ctx(),
        "sleep 60",
        Duration::from_millis(50),
        Keep::All,
    )
    .await;
    let why = ended.err().expect("stopped");
    assert!(why.contains("still running"), "{why}");
}

/// Git writes a trace to standard error when it is asked for one.
#[tokio::test]
async fn what_git_writes_to_standard_error_is_no_part_of_its_answer() {
    let world = World::new();
    let ctx = world.ctx();
    let make = "git init -q && git config user.name a && git config user.email a@a \
                && echo 1 > a.txt && git add . && git commit -qm First && echo 2 > a.txt";
    assert!(check(&ctx, make).await.expect("runs").how.success());
    world.traces_git();
    assert!(head(&ctx).await.is_some());
    let said = changed(&ctx, None).await.expect("git answers");
    assert!(said.contains("a.txt") && !said.contains("trace:"), "{said}");
    let ended = check(&ctx, "git status --short").await.expect("runs");
    assert!(ended.output.contains("trace:"), "{}", ended.output);
}

#[tokio::test]
async fn git_says_what_changed_since_the_goal_was_set() {
    let world = World::new();
    let ctx = world.ctx();
    assert_eq!(head(&ctx).await, None);
    assert_eq!(changed(&ctx, None).await, None);
    let make = "git init -q && git config user.name a && git config user.email a@a \
                && echo 1 > a.txt && git add . && git commit -qm First";
    assert!(check(&ctx, make).await.expect("runs").how.success());
    let since = head(&ctx).await.expect("a commit");
    let more = "echo 2 > a.txt && git commit -qam Second && echo 3 > new.txt";
    assert!(check(&ctx, more).await.expect("runs").how.success());
    let said = changed(&ctx, Some(&since)).await.expect("git answers");
    assert!(
        said.contains("a.txt") && said.contains("?? new.txt"),
        "{said}"
    );
    let said = changed(&ctx, None).await.expect("git answers");
    assert!(!said.contains("a.txt"), "{said}");
}
