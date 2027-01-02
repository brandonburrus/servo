use super::*;

fn var(name: &str, value: &str) -> (String, String) {
    (name.to_owned(), value.to_owned())
}

#[test]
fn a_command_that_goes_another_way_keeps_its_own_variables() {
    let passage = Passage::new("/run/a.sock")
        .with_env(vec![var("TOOL_HOME", "/ours")])
        .with_unless(vec!["TOOL_TOKEN".to_owned()]);

    let mut plain = vec![var("PATH", "/bin"), var("TOOL_HOME", "/theirs")];
    passage.name_in(&mut plain);
    assert_eq!(plain, [var("PATH", "/bin"), var("TOOL_HOME", "/ours")]);

    let own = vec![var("TOOL_TOKEN", "t")];
    let mut kept = own.clone();
    passage.name_in(&mut kept);
    assert_eq!(kept, own);
}

#[test]
fn what_listens_is_held_by_every_copy() {
    struct Refuses;
    impl PassageEnd for Refuses {
        fn refused_since(&self, _: Instant) -> Vec<Denial> {
            vec![Denial::new("tool-change", "theirs")]
        }
    }
    let listens = Arc::new(Refuses);
    let passage = Passage::new("/run/a.sock");
    assert!(passage.refused_since(Instant::now()).is_empty());
    let passage = passage.held_open_by(listens.clone());
    let copy = passage.clone();
    drop(passage);
    assert_eq!(Arc::strong_count(&listens), 2);
    assert_eq!(copy.refused_since(Instant::now()).len(), 1);
    assert!(format!("{copy:?}").contains("a.sock"));
    drop(copy);
    assert_eq!(Arc::strong_count(&listens), 1);
}
