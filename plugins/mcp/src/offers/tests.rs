use super::*;
use crate::connection::{Connections, Server};
use crate::testing::{Fake, entry, eventually, resolved};
use servo_agent_sdk::{ConfigScope, SecretsHandle};

fn connections(fake: Fake, cache: Option<&Path>) -> Connections {
    let mut resolved = resolved(&["docs"]);
    resolved.cache_dir = cache.map(Path::to_path_buf);
    Connections::new(resolved, &SecretsHandle::new(), Arc::new(fake))
}

fn docs(connections: &Connections) -> Arc<Server> {
    connections.get("docs").expect("the server")
}

fn cwd() -> &'static Path {
    Path::new("/work")
}

#[tokio::test]
async fn what_a_server_offers_is_listed_when_it_connects() {
    let connections = connections(Fake::offering(), None);
    let docs = docs(&connections);
    assert_eq!(*docs.offers(), Offers::default());
    docs.tools(cwd()).await.expect("connects");
    eventually("the offers are listed", || async {
        docs.offers().prompts.len() == 2
    })
    .await;
    let offers = docs.offers();
    assert_eq!(offers.prompts[0].arguments[0].name, "number");
    assert!(offers.prompts[0].arguments[0].required);
    assert!(!offers.prompts[0].arguments[1].required);
    let addresses: Vec<_> = offers.resources.iter().map(|r| r.uri.as_str()).collect();
    assert_eq!(addresses, ["guide://money", "guide://logo", "api://{name}"]);
    assert_eq!(offers.resources[0].label(), "Money and rounding");
    assert_eq!(offers.resources[1].label(), "logo");
    assert!(offers.resources[2].template);
    assert_eq!(offers.resources[2].uri, "api://{name}");
}

#[tokio::test]
async fn a_change_the_server_tells_of_is_listed_without_being_asked_for() {
    let connections = connections(Fake::offering(), None);
    let docs = docs(&connections);
    docs.current_offers(cwd()).await.expect("listed");
    docs.call(cwd(), "grow", serde_json::Map::new())
        .await
        .expect("it grows");
    eventually("the new prompt is listed", || async {
        docs.offers().prompts.iter().any(|p| p.name == "grown")
    })
    .await;
}

#[tokio::test]
async fn a_list_that_did_not_change_stays_the_same_one() {
    let connections = connections(Fake::offering(), None);
    let docs = docs(&connections);
    let first = docs.current_offers(cwd()).await.expect("listed");
    let second = docs.current_offers(cwd()).await.expect("listed");
    assert!(Arc::ptr_eq(&first, &second));
}

#[tokio::test]
async fn a_later_session_knows_what_is_offered_before_the_server_starts() {
    use std::os::unix::fs::PermissionsExt as _;
    let cache = tempfile::tempdir().expect("a directory");
    let dir = cache.path().join("mcp");
    let first = connections(Fake::offering(), Some(&dir));
    assert!(docs(&first).unknown());
    docs(&first).current_offers(cwd()).await.expect("listed");

    let fake = Fake::offering();
    let later = connections(fake, Some(&dir));
    assert!(!docs(&later).unknown());
    assert_eq!(docs(&later).offers(), docs(&first).offers());

    let files: Vec<_> = std::fs::read_dir(&dir).expect("kept").collect();
    let [Ok(file)] = files.as_slice() else {
        panic!("one file is kept: {files:?}");
    };
    let mode = file.metadata().expect("its mode").permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let text = std::fs::read_to_string(file.path()).expect("the file");
    assert!(
        !text.contains("Round once"),
        "what a resource holds is not kept"
    );
}

#[test]
fn a_changed_definition_has_a_shelf_of_its_own() {
    let dir = Path::new("/cache");
    let mut def = entry("docs", ConfigScope::User, "/config.json").def;
    let before = Shelf::new(Some(dir), &def).file;
    def.timeout_s = Some(5);
    assert_ne!(before, Shelf::new(Some(dir), &def).file);
}

#[test]
fn a_file_that_makes_no_sense_is_as_good_as_none() {
    let dir = tempfile::tempdir().expect("a directory");
    let def = entry("docs", ConfigScope::User, "/config.json").def;
    let shelf = Shelf::new(Some(dir.path()), &def);
    std::fs::write(shelf.file.as_ref().expect("a file"), "{ not json").expect("written");
    assert_eq!(*shelf.offers(), Offers::default());
}

#[test]
fn a_long_description_is_cut() {
    let long = "é".repeat(LONGEST + 5);
    let cut = clipped(Some(long));
    assert_eq!(cut.chars().count(), LONGEST + 1);
    assert!(cut.ends_with('…'));
}

#[tokio::test]
async fn a_later_session_knows_which_tools_only_read_before_the_server_starts() {
    let dir = tempfile::tempdir().expect("a directory");
    let first = connections(Fake::offering(), Some(dir.path()));
    assert!(docs(&first).kept_tools().is_empty());
    let listed = docs(&first).tools(cwd()).await.expect("connects");
    let kept = docs(&first).kept_tools();
    let names: Vec<&str> = kept.iter().map(|tool| tool.name.as_str()).collect();
    let all: Vec<&str> = listed.iter().map(|tool| &*tool.name).collect();
    assert_eq!(names, all);

    let later = connections(Fake::offering(), Some(dir.path()));
    assert_eq!(docs(&later).kept_tools(), kept);
}

#[test]
fn only_a_tool_that_says_so_only_reads() {
    let tool = |tags: serde_json::Value| -> ToolInfo {
        let tool = serde_json::json!({
            "name": "get", "inputSchema": { "type": "object" }, "annotations": tags,
        });
        (&serde_json::from_value::<Tool>(tool).expect("a tool")).into()
    };
    let told = [
        serde_json::json!({}),
        serde_json::json!({ "readOnlyHint": true }),
        serde_json::json!({ "readOnlyHint": true, "destructiveHint": true }),
        serde_json::json!({ "readOnlyHint": false }),
    ];
    let read_only = told.map(|tags| tool(tags).read_only);
    assert_eq!(read_only, [false, true, false, false]);
}
