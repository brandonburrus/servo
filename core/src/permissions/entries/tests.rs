use proptest::prelude::*;

use servo_agent_plugin_sdk::NAMES_IGNORE_CASE;

use super::*;

proptest! {
    /// Leaving out an entry that would have matched would let a command run that it
    /// refuses. An unknown word stands for words like these.
    #[test]
    fn no_entry_that_matches_is_left_out(
        glob in "[aAb*/ .]{1,6}",
        name in "[aAb/ .]{1,5}",
        rest in prop::collection::vec("[ab]{0,2}".prop_map(Some), 0..3),
    ) {
        let Ok(glob) = CommandGlob::parse(&glob) else {
            return Ok(());
        };
        let test = NameTest::of(&glob);
        let mut words = vec![Some(name.clone())];
        words.extend(rest);
        if glob.touches(&words) || glob.covers(&words) {
            prop_assert!(test.allows(&Name::of(&name)), "{glob:?} {words:?}");
        }
    }
}

#[test]
fn an_entry_about_another_command_is_left_out() {
    let allows = |glob: &str, name: &str| {
        NameTest::of(&CommandGlob::parse(glob).expect("a glob")).allows(&Name::of(name))
    };
    assert!(allows("git push", "git"));
    assert!(allows("git push", "/usr/bin/git"));
    assert!(allows("npm*", "npmrc"));
    assert!(allows("*", "anything"));
    assert!(!allows("git push", "gitk"));
    // `rm $X` is no `rmdir`, whatever `$X` holds.
    assert!(!allows("rmdir", "rm"));
    assert!(!allows("git push", "cargo"));
    assert!(!allows("./git", "git"));
    assert_eq!(allows("RM", "rm"), NAMES_IGNORE_CASE);
}
