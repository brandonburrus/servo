use servo_agent_plugin_sdk::{Notifications, TransientPayload};

use super::*;

fn notice() -> OwnerNotice {
    let payload = TransientPayload::Attention {
        kind: servo_agent_plugin_sdk::AttentionKind::NeedsYou,
        line: "Needs you: permission".to_owned(),
        work_ms: None,
        agents: None,
    };
    let notice = Notifications::default().notice(&payload);
    notice.expect("it is worth one")
}

fn says(known: Known, title: &str) -> String {
    let said = known.says(NotifyMethod::Auto, Some(title), &notice(), "servo-1-1");
    said.expect("it is not off")
}

#[test]
fn a_terminal_is_known_by_its_own_name_first() {
    for (program, term, known) in [
        ("", "xterm-kitty", Known::Kitty),
        ("ghostty", "xterm-ghostty", Known::Ghostty),
        ("", "xterm-ghostty", Known::Ghostty),
        ("ghostty", "xterm-256color", Known::Ghostty),
        ("WezTerm", "xterm-256color", Known::WezTerm),
        ("", "wezterm", Known::WezTerm),
        ("iTerm.app", "xterm-256color", Known::ITerm),
        // Started from the other.
        ("ghostty", "xterm-kitty", Known::Kitty),
        ("tmux", "tmux-256color", Known::Other),
        ("tmux", "xterm-256color", Known::Other),
        // An older tmux leaves the name of what it runs in.
        ("iTerm.app", "screen-256color", Known::Other),
        ("ghostty", "tmux", Known::Other),
        ("WezTerm", "screen.xterm-256color", Known::Other),
        ("Apple_Terminal", "xterm-256color", Known::Other),
        ("vscode", "xterm-256color", Known::Other),
        ("", "", Known::Other),
    ] {
        assert_eq!(Known::of(program, term), known, "{program:?} {term:?}");
    }
}

#[test]
fn each_terminal_is_told_in_its_own_way() {
    assert_eq!(
        says(Known::Kitty, "Billing export"),
        "\x1b]99;i=servo-1-1:d=0;Billing export\x1b\\\
         \x1b]99;i=servo-1-1:p=body;Needs you: permission\x1b\\"
    );
    for known in [Known::Ghostty, Known::WezTerm] {
        assert_eq!(
            says(known, "Billing export"),
            "\x1b]777;notify;Billing export;Needs you: permission\x1b\\"
        );
    }
    assert_eq!(
        says(Known::ITerm, "Billing export"),
        "\x1b]9;Needs you: permission · Billing export\x1b\\"
    );
    assert_eq!(says(Known::Other, "Billing export"), "\x07");
}

/// A title is what a model or a file may have said.
#[test]
fn a_title_cannot_leave_its_place() {
    let title = "a;b\x1b\\\x07\u{9c}\n\x1b]52;c;aGk=\x07c";
    assert_eq!(
        says(Known::Ghostty, title),
        "\x1b]777;notify;a,b c;Needs you: permission\x1b\\"
    );
    // Neither of these is a progress report.
    assert!(says(Known::ITerm, "4;1;50").starts_with("\x1b]9;Needs you"));
    for known in [Known::Kitty, Known::ITerm] {
        let said = says(known, title);
        let sequences = if known == Known::Kitty { 2 } else { 1 };
        assert_eq!(said.matches("\x1b]").count(), sequences, "{said:?}");
        assert_eq!(said.matches("\x1b\\").count(), sequences, "{said:?}");
        assert!(!said.contains(['\x07', '\u{9c}', '\n']), "{said:?}");
    }
}

#[test]
fn a_session_without_a_title_is_called_servo() {
    let said = Known::Ghostty.says(NotifyMethod::Auto, None, &notice(), "1");
    let wanted = "\x1b]777;notify;Servo;Needs you: permission\x1b\\";
    assert_eq!(said.as_deref(), Some(wanted));
}

#[test]
fn the_method_that_was_chosen_goes_before_what_the_terminal_can_do() {
    for known in [Known::Kitty, Known::Ghostty, Known::ITerm, Known::Other] {
        let says = |method| known.says(method, Some("title"), &notice(), "1");
        assert_eq!(says(NotifyMethod::Bell).as_deref(), Some("\x07"));
        assert_eq!(says(NotifyMethod::Off), None);
    }
}

const SECOND: Duration = Duration::from_secs(1);

#[test]
fn a_terminal_that_reports_its_focus_is_believed() {
    let start = Instant::now();
    for known in [Known::Ghostty, Known::Other] {
        let mut presence = Presence::new(start);
        presence.is_in(known);
        presence.heard(&Event::FocusLost, false, start);
        assert!(presence.away(start), "{known:?}");
        presence.heard(&Event::FocusGained, false, start);
        assert!(!presence.away(start + AWAY * 10), "{known:?}");
    }
}

#[test]
fn before_any_report_a_known_terminal_is_in_front_and_any_other_goes_by_the_keys() {
    let start = Instant::now();
    let mut known = Presence::new(start);
    known.is_in(Known::ITerm);
    assert!(!known.away(start + AWAY * 10));

    let mut other = Presence::new(start);
    assert!(!other.away(start + AWAY - SECOND));
    assert!(other.away(start + AWAY));
    let key = Event::Paste("a".to_owned());
    other.heard(&key, true, start + AWAY);
    assert!(!other.away(start + AWAY + SECOND));
    // Not something the person did.
    other.heard(&Event::Resize(80, 24), false, start + AWAY * 2);
    assert!(other.away(start + AWAY * 2));
    other.edited(start + AWAY * 2);
    assert!(!other.away(start + AWAY * 2 + SECOND));
}

/// What stands between may drop a notification, and it forwards a bell.
#[test]
fn a_terminal_behind_a_multiplexer_is_rung() {
    for between in ["TMUX", "STY", "ZELLIJ"] {
        let behind = Known::behind(|name| match name {
            "TERM" => "xterm-ghostty".to_owned(),
            name if name == between => "1".to_owned(),
            _ => String::new(),
        });
        assert_eq!(behind, Known::Other, "{between}");
    }
}
