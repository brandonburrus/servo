use std::time::{Duration, UNIX_EPOCH};

use serde_json::Map;

use super::*;

fn endpoint(base_url: &str, key: KeySource) -> Endpoint {
    Endpoint {
        api: "messages".to_owned(),
        base_url: base_url.to_owned(),
        key,
        extra_body: Map::new(),
        headers: BTreeMap::new(),
    }
}

fn env_key(name: &str) -> KeySource {
    KeySource::Env(name.to_owned())
}

fn at(secs: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(secs)
}

fn home(dir: &Path) -> ModelListings {
    ModelListings::under_home(&BTreeMap::from([(
        "SERVO_HOME".to_owned(),
        dir.display().to_string(),
    )]))
}

fn listing(id: &str, secs: u64) -> ModelListing {
    ModelListing::new(Some(vec![ListedModel::new(id)]), at(secs))
}

#[test]
fn each_endpoint_and_key_source_has_a_list_of_its_own() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let lists = home(dir.path());
    let work = endpoint("https://h.test/v1", env_key("WORK_KEY"));
    assert_eq!(lists.read(&work), None, "nothing was listed yet");
    lists.save(&work, &listing("one", 1)).expect("saves");
    for other in [
        endpoint("https://h.test/v1", env_key("HOME_KEY")),
        endpoint(
            "https://h.test/v1",
            KeySource::Secret("WORK_KEY".to_owned()),
        ),
        endpoint("https://h.test/v2", env_key("WORK_KEY")),
        Endpoint {
            api: "responses".to_owned(),
            ..work.clone()
        },
    ] {
        assert_eq!(lists.read(&other), None);
    }
    // The same place, written another way.
    let same = endpoint("https://h.test/v1/", env_key("WORK_KEY"));
    assert_eq!(*lists.read(&same).expect("listed"), listing("one", 1));

    lists.save(&work, &listing("two", 2)).expect("saves");
    assert!(lists.read(&work).expect("listed").model("two").is_some());
    let files: Vec<_> = std::fs::read_dir(dir.path().join("cache/models"))
        .expect("the directory is there")
        .collect();
    assert_eq!(files.len(), 1, "a list replaces the one before it");
}

#[test]
fn a_credential_in_the_url_changes_nothing_about_the_file() {
    let name_of = |url| name(&endpoint(url, env_key("K")));
    assert_eq!(
        name_of("https://user:one@h.test/v1?token=first-secret"),
        name_of("https://user:two@h.test/v1?token=other-secret"),
        "a digest of a short password could be guessed"
    );
}

#[test]
fn a_list_is_stale_after_a_day_and_so_is_one_from_the_future() {
    let day = 24 * 60 * 60;
    let listing = listing("one", 1_000);
    assert!(!listing.is_stale(at(1_000)));
    assert!(!listing.is_stale(at(1_000 + day - 1)));
    assert!(listing.is_stale(at(1_000 + day)));
    assert!(listing.is_stale(at(999)));
}

#[test]
fn an_endpoint_with_no_list_is_remembered_as_one() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let lists = home(dir.path());
    let endpoint = endpoint("https://h.test/v1", env_key("K"));
    lists
        .save(&endpoint, &ModelListing::new(None, at(5)))
        .expect("saves");
    let held = lists.read(&endpoint).expect("it was asked");
    assert_eq!(held.models(), None);
    assert_eq!(held.model("one"), None);
}

#[test]
fn a_file_that_is_not_a_list_is_no_list() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let lists = home(dir.path());
    let endpoint = endpoint("https://h.test/v1", env_key("K"));
    let path = lists.path(&endpoint).expect("a home");
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("makes it");
    for text in ["", "[]", r#"{"listed_at": "soon"}"#] {
        std::fs::write(&path, text).expect("writes");
        assert_eq!(lists.read(&endpoint), None, "{text}");
    }
    // A newer build may state more about a model than this one reads.
    std::fs::write(
        &path,
        r#"{"listed_at": 5, "new": 1, "facts_version": 1, "models": [{"id": "one", "speed": 9}]}"#,
    )
    .expect("writes");
    assert_eq!(*lists.read(&endpoint).expect("a list"), listing("one", 5));
    // An older one stated less, so its list is used until there is another.
    std::fs::write(&path, r#"{"listed_at": 5, "models": [{"id": "older"}]}"#).expect("writes");
    let older = lists.read(&endpoint).expect("a list");
    assert!(older.model("older").is_some());
    assert!(older.is_stale(at(5)));
}

#[test]
fn what_a_probe_found_outlives_a_new_list_and_leaves_other_models_alone() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let lists = home(dir.path());
    let endpoint = endpoint("https://h.test/v1", env_key("K"));
    let rejected = |param: &str| Rejections {
        efforts: Vec::new(),
        params: vec![param.to_owned()],
    };
    for (model, param) in [("one", "seed"), ("two", "seed"), ("two", "tool_choice")] {
        lists
            .save_rejections(&endpoint, model, rejected(param))
            .expect("saves");
    }
    lists.save(&endpoint, &listing("one", 1)).expect("saves");
    assert_eq!(lists.rejections(&endpoint, "one"), rejected("seed"));
    assert_eq!(lists.rejections(&endpoint, "two"), rejected("tool_choice"));
    assert_eq!(lists.rejections(&endpoint, "three"), Rejections::default());
}
