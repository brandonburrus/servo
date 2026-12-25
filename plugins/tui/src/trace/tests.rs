use super::*;

/// The benchmark reads a file of `key=value` pairs, so a frame that was drawn
/// has to be a line in it — and the first one has to carry cold start.
#[test]
fn a_named_file_gets_the_frames_the_surface_drew() {
    let path = std::env::temp_dir().join(format!("servo-agent-tui-trace-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    install_at(&path);
    let mut frames = crate::surface::Frames::new();
    frames.drawn(std::time::Duration::from_micros(7));
    frames.attached();
    frames.drawn(std::time::Duration::from_micros(9));

    let written = std::fs::read_to_string(&path).expect("the trace file");
    let _ = std::fs::remove_file(&path);
    assert!(written.contains("frame=1"), "{written}");
    assert!(written.contains("frame=2"), "{written}");
    assert!(written.contains("render_us=7"), "{written}");
    assert!(written.contains("since_start_us="), "{written}");
    assert!(written.contains("at_unix_us="), "{written}");
    let ready: Vec<bool> = written
        .lines()
        .map(|line| line.contains("ready=true"))
        .collect();
    assert_eq!(ready, [false, true], "{written}");
}

/// Another crate logging at debug is not a frame: the trace is a file the
/// benchmark counts lines in, and a retry logged between two frames would be
/// counted as one and timed as one.
#[test]
fn only_this_surface_writes_lines() {
    let frames = frames();
    assert!(frames.would_enable(TARGET, &tracing::Level::DEBUG));
    assert!(!frames.would_enable("hyper_util", &tracing::Level::DEBUG));
    assert!(!frames.would_enable("servo_agent_core", &tracing::Level::DEBUG));
}
