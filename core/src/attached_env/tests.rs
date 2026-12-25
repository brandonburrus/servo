use super::*;

fn screen(name: &str) -> SurfaceEnv {
    let name = name.to_owned();
    SurfaceEnv::of(move |var| (var == "DISPLAY").then(|| name.clone()))
}

fn var(name: &str, value: &str) -> (String, String) {
    (name.to_owned(), value.to_owned())
}

/// What a command that may have everything gets, over an environment with a display and an
/// SSH agent.
fn given(attached: &AttachedEnv) -> Vec<(String, String)> {
    let mut lent = Lent::of(|_| true);
    lent.lent_by(attached.clone());
    lent.over(vec![
        var("DISPLAY", "own"),
        var("PATH", "/bin"),
        var("SSH_AUTH_SOCK", "own"),
    ])
}

#[test]
fn a_command_has_what_the_last_surface_that_is_there_has() {
    let attached = AttachedEnv::default();
    let own = [
        var("DISPLAY", "own"),
        var("PATH", "/bin"),
        var("SSH_AUTH_SOCK", "own"),
    ];
    assert_eq!(given(&attached), own);
    let one = attached.attach(screen("one"));
    // It has no SSH agent, so neither does a command of a session that it looks at.
    assert_eq!(
        given(&attached),
        [var("PATH", "/bin"), var("DISPLAY", "one")]
    );
    let two = attached.attach(screen("two"));
    assert_eq!(
        given(&attached),
        [var("PATH", "/bin"), var("DISPLAY", "two")]
    );
    drop(two);
    assert_eq!(
        given(&attached),
        [var("PATH", "/bin"), var("DISPLAY", "one")]
    );
    drop(one);
    assert_eq!(given(&attached), own);
}

/// One that goes before the last does not take the last one's along.
#[test]
fn a_surface_that_was_not_the_last_changes_nothing_when_it_goes() {
    let attached = AttachedEnv::default();
    let one = attached.attach(screen("one"));
    let _two = attached.attach(screen("two"));
    drop(one);
    assert_eq!(
        given(&attached),
        [var("PATH", "/bin"), var("DISPLAY", "two")]
    );
}

#[test]
fn a_command_gets_no_variable_that_it_may_not_have() {
    let attached = AttachedEnv::default();
    let both = |_: &str| Some("theirs".to_owned());
    let _surface = attached.attach(SurfaceEnv::of(both));
    let mut lent = Lent::of(|name| name != "SSH_AUTH_SOCK" && name != "PATH");
    lent.lent_by(attached);
    lent.withhold(&["DISPLAY".to_owned()]);
    let env = lent.over(vec![var("PATH", "/bin")]);
    assert_eq!(
        env,
        [
            var("PATH", "/bin"),
            var("SSH_CONNECTION", "theirs"),
            var("WAYLAND_DISPLAY", "theirs"),
            var("XAUTHORITY", "theirs"),
        ]
    );
}

#[test]
fn no_value_shows_in_a_debug_output() {
    let attached = AttachedEnv::default();
    let surface = attached.attach(screen("secret"));
    let shown = format!("{attached:?} {surface:?}");
    assert!(
        shown.contains("1 surfaces") && !shown.contains("secret"),
        "{shown}"
    );
}
