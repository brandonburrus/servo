//! What a plugin contributes to the live status row.

/// A live status a frontend can show while the session is otherwise not saying
/// anything about the moment.
///
/// A status is polled cheaply while a surface draws, so [`status`](Self::status)
/// must be fast, in-process, and side-effect free: it never touches the keychain,
/// the network, a prompt, or files. It reports condition the plugin already holds
/// in memory, such as a blocked secret read or a background operation.
///
/// The first non-empty status in plugin priority then registration order wins.
/// Statuses take precedence over owner questions and the frontend's built-in
/// turn status, and a status that returns `None` is silent.
pub trait StatusContribution: Send + Sync {
    /// The status's name inside its plugin, e.g. `keychain`.
    fn id(&self) -> &'static str;

    /// What to show now, or `None` when there is nothing to report.
    ///
    /// A frontend draws a short label on one line. Return one short sentence
    /// without trailing punctuation or control characters; whitespace is
    /// trimmed and only the first line is shown.
    fn status(&self) -> Option<String>;
}

#[cfg(test)]
mod tests {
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
}
