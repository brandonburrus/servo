use std::path::PathBuf;

use servo_agent_core::PermissionsConfig;

use super::*;

async fn found(line: &str) -> Explanation {
    let place = PermissionPlace {
        dir: PathBuf::from("/work/app"),
        home: None,
        writable: Vec::new(),
        path: Some("/usr/bin:/bin".into()),
        confined: false,
        hosted: BTreeMap::new(),
    };
    explain_permissions(line, &PermissionsConfig::default(), None, place).await
}

#[tokio::test]
async fn in_auto_a_check_says_what_the_reviewer_would_be_asked() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir(dir.path().join(".git")).expect("mkdir");
    let explained = async |line: &str| {
        let place = PermissionPlace {
            dir: dir.path().to_owned(),
            home: None,
            writable: Vec::new(),
            path: Some("/usr/bin:/bin".into()),
            confined: true,
            hosted: BTreeMap::new(),
        };
        let auto = Some(PermissionMode::Auto);
        explain_permissions(line, &PermissionsConfig::default(), auto, place).await
    };
    let push = explained("ls && git push").await;
    let text = as_text(&push);
    assert!(text.starts_with("review\n\nVERDICT"), "{text}");
    let json = as_json("ls && git push", &push);
    assert_eq!(json["verdict"], "review");
    let items: Vec<_> = json["items"].as_array().expect("items").iter().collect();
    assert_eq!(items[0]["verdict"], "allow");
    assert_eq!(items[1]["verdict"], "review");

    let edit = as_text(&explained("touch a.rs").await);
    assert!(edit.starts_with("review\nIt only edits files"), "{edit}");
    assert!(as_text(&explained("ls").await).starts_with("allow\n"));
}

#[tokio::test]
async fn a_check_says_the_verdict_then_each_part_and_what_decided_it() {
    let found = found("ls -l > out").await;

    let text = as_text(&found);
    assert!(text.starts_with("allow\n\nVERDICT"), "{text}");
    assert!(text.contains("ls -l"), "{text}");
    assert!(text.contains("write /work/app/out"), "{text}");
    assert!(text.contains("mode all"), "{text}");

    let json = as_json("ls -l > out", &found);
    assert_eq!(json["command"], "ls -l > out");
    assert_eq!(json["verdict"], "allow");
    assert_eq!(json["mode"], "all");
    assert_eq!(
        json["items"][0],
        serde_json::json!({
            "command": "ls -l", "access": null, "verdict": "allow",
            "entry": null, "source": null
        })
    );
    assert_eq!(json["items"][1]["path"], "/work/app/out");
    assert_eq!(json["items"][1]["access"], "write");
}

#[tokio::test]
async fn a_line_that_cannot_be_read_is_a_verdict_of_its_own_where_it_would_be_asked() {
    let mut read = found("ls").await;
    read.unreadable = Some("it has an unclosed quote".to_owned());

    let text = as_text(&read);
    assert!(text.starts_with("unreadable\n"), "{text}");
    assert!(text.contains("unclosed quote"), "{text}");
    // A denial is still a denial.
    read.verdict = PermissionVerdict::Deny;
    assert_eq!(verdict(&read), "deny");
}
