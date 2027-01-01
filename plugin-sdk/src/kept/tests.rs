use super::*;

fn home_with(text: &str) -> tempfile::TempDir {
    let home = tempfile::tempdir().expect("a home");
    std::fs::create_dir(home.path().join(USAGE_DIR)).expect("a folder");
    std::fs::write(path(home.path()), text).expect("a file");
    home
}

fn line(session: Option<&str>, model: &str) -> String {
    let requests = vec![KeptRequest::new("2026-12-26", "anthropic", model)];
    let kept = KeptUsage::new("2026-12-27", requests).with_session(session.map(SessionId::from));
    format!("{}\n", serde_json::to_string(&kept).expect("a line"))
}

fn models(kept: &Kept) -> Vec<&str> {
    let requests = kept.usage.iter().flat_map(|usage| &usage.requests);
    requests.map(|request| request.model.as_str()).collect()
}

#[test]
fn a_line_is_what_the_spec_shows() {
    let requests = vec![
        KeptRequest::new("2026-12-26", "anthropic", "claude-opus-5-6")
            .with_turn(Some(1))
            .with_round(Some(1))
            .with_usage(Some(Usage::new(8120, 410, None, None))),
        KeptRequest::new("2026-12-26", "anthropic", "claude-haiku-5-5")
            .with_purpose(Some("title".to_owned()))
            .with_usage(Some(Usage::new(212, 9, None, None))),
    ];
    let kept = KeptUsage::new("2026-12-27", requests)
        .with_session(Some(SessionId::from("01KCQ")))
        .with_folder(Some("/code/shop-login".to_owned()))
        .with_root(Some("/code/shop".to_owned()));
    let text = concat!(
        r#"{"v":1,"session":"01KCQ","deleted":"2026-12-27","folder":"/code/shop-login","root":"/code/shop","requests":["#,
        r#"{"day":"2026-12-26","turn":1,"round":1,"provider":"anthropic","model":"claude-opus-5-6","usage":{"input_tokens":8120,"output_tokens":410}},"#,
        r#"{"day":"2026-12-26","provider":"anthropic","model":"claude-haiku-5-5","purpose":"title","usage":{"input_tokens":212,"output_tokens":9}}]}"#,
    );
    assert_eq!(serde_json::to_string(&kept).expect("a line"), text);
    let home = home_with(&format!("{text}\n"));
    assert_eq!(read(home.path()).expect("read").usage, [kept]);
}

#[test]
fn nothing_kept_is_no_error() {
    let home = tempfile::tempdir().expect("a home");
    assert_eq!(read(home.path()).expect("read"), Kept::default());
}

#[test]
fn the_last_line_of_a_session_counts_and_every_one_without_a_session_does() {
    let text = [
        line(Some("a"), "first"),
        line(None, "probe"),
        line(Some("b"), "other"),
        line(Some("a"), "last"),
        line(None, "probe"),
    ];
    let home = home_with(&text.concat());
    let kept = read(home.path()).expect("read");
    assert_eq!(models(&kept), ["last", "probe", "other", "probe"]);
    assert!(kept.unread.is_empty());
}

#[test]
fn a_line_that_is_broken_or_newer_is_skipped_and_named_and_a_torn_one_is_not_there() {
    let newer = line(Some("b"), "newer").replace(r#""v":1"#, r#""v":2"#);
    let text = format!(
        "{}nonsense\n{newer}{}{{\"v\":1,",
        line(Some("a"), "one"),
        line(Some("c"), "two")
    );
    let home = home_with(&text);
    let kept = read(home.path()).expect("read");
    assert_eq!(models(&kept), ["one", "two"]);
    assert_eq!(kept.unread, [2, 3]);
}

#[cfg(unix)]
#[test]
fn a_link_in_its_place_is_not_followed() {
    let home = home_with("");
    let elsewhere = home.path().join("elsewhere");
    std::fs::rename(path(home.path()), &elsewhere).expect("moved");
    std::os::unix::fs::symlink(&elsewhere, path(home.path())).expect("a link");
    assert!(read(home.path()).is_err());
}
