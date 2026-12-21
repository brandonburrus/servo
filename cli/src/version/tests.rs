use super::*;

#[test]
fn the_line_is_the_version_and_the_target_on_one_line() {
    assert_eq!(line(), format!("{VERSION} ({TARGET})"));
    assert!(!line().contains('\n'), "{}", line());
}

#[test]
fn the_line_is_what_a_script_can_compare_against() {
    // The first word of the line is the version, with no program name in
    // front of it, so `servo --version | cut -d' ' -f1` is the version.
    let line = line();
    let first = line.split(' ').next().unwrap_or_default();
    assert_eq!(first, VERSION, "{line}");
    assert!(!line.starts_with("servo"), "{line}");
}

#[test]
fn the_target_is_a_triple_rather_than_empty() {
    // A build script that failed to read `TARGET` would leave this empty and
    // the line would read `0.1.0 ()`, which says nothing about what was
    // compiled.
    assert!(TARGET.contains('-'), "{TARGET:?}");
}
