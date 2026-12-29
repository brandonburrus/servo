use super::*;

#[test]
fn what_is_ticked_comes_back_as_it_was() {
    let all = [
        Settings::default(),
        Settings::NOTHING,
        Settings {
            resolve: true,
            reply: true,
            merge: Merge::Auto,
            ..Settings::NOTHING
        },
    ];
    for settings in all {
        let form = form(settings, true);
        let on: Vec<bool> = form.switches.iter().map(|switch| switch.on).collect();
        assert_eq!(filled(&on, form.level), settings);
    }
    let none = Settings {
        merge: Merge::default(),
        ..Settings::NOTHING
    };
    assert_eq!(filled(&[], 99), none);
}

#[test]
fn what_needs_gh_says_so() {
    let labels = |gh| -> Vec<String> {
        let form = form(Settings::default(), gh);
        form.switches
            .into_iter()
            .map(|switch| switch.label)
            .collect()
    };
    assert_eq!(labels(true)[4], "Let it reply to comments (posts as you)");
    assert!(labels(false)[3].ends_with("Needs gh, which is not installed"));
    assert!(!labels(false)[1].contains("gh"));
}
