use super::*;

#[test]
fn every_field_round_trips_through_json() {
    let env = PromptEnv::new("linux", "x86_64", "/repo", "2026-12-09");
    let json = serde_json::to_value(&env).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "os": "linux",
            "arch": "x86_64",
            "workspace_root": "/repo",
            "date": "2026-12-09"
        })
    );
    assert_eq!(serde_json::from_value::<PromptEnv>(json).unwrap(), env);
}
