use super::*;

struct Fixed {
    id: &'static str,
    status: Option<String>,
}

impl StatusContribution for Fixed {
    fn id(&self) -> &'static str {
        self.id
    }

    fn status(&self) -> Option<String> {
        self.status.clone()
    }
}

/// Statuses are handed out behind a trait object, so the borrowed and owned
/// forms both have to compile.
#[test]
fn a_contribution_is_usable_as_a_trait_object() {
    fn borrowed(_: &dyn StatusContribution) {}
    fn owned(_: Box<dyn StatusContribution>) {}
    fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn StatusContribution>();
    let _: [fn(&dyn StatusContribution); 1] = [borrowed];
    let _: [fn(Box<dyn StatusContribution>); 1] = [owned];
}

#[test]
fn the_status_can_decline_to_show() {
    let silent = Fixed {
        id: "silent",
        status: None,
    };
    assert_eq!(silent.id(), "silent");
    assert_eq!(silent.status(), None);
    let shown = Fixed {
        id: "shown",
        status: Some("Waiting".into()),
    };
    assert_eq!(shown.status().as_deref(), Some("Waiting"));
}

/// A status on its own is only shown: most of what a plugin is busy with needs nobody.
#[test]
fn a_status_needs_nobody_unless_it_says_so() {
    struct Locked;
    impl StatusContribution for Locked {
        fn id(&self) -> &'static str {
            "locked"
        }

        fn status(&self) -> Option<String> {
            None
        }

        fn needs_owner(&self) -> Option<crate::OwnerNeed> {
            Some(crate::OwnerNeed::Keychain)
        }
    }

    let shown = Fixed {
        id: "shown",
        status: Some("Waiting".into()),
    };
    assert_eq!(shown.needs_owner(), None);
    assert_eq!(Locked.needs_owner(), Some(crate::OwnerNeed::Keychain));
}

#[test]
fn a_status_can_be_named_at_run_time() {
    struct Remote(String);
    impl StatusContribution for Remote {
        fn id(&self) -> &str {
            &self.0
        }

        fn status(&self) -> Option<String> {
            None
        }
    }

    assert_eq!(Remote(format!("remote-{}", 1)).id(), "remote-1");
}
