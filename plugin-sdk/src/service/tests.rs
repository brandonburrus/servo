use super::*;
use crate::plugin::{Contributions, HostContext, Registry};

trait Greets: Send + Sync {
    fn greet(&self) -> &str;
}

trait Counts: Send + Sync {}

services!(dyn Greets => "a greeter", dyn Counts => "a counter");

struct Says(&'static str);

impl Greets for Says {
    fn greet(&self) -> &str {
        self.0
    }
}

impl Counts for Says {}

fn of(plugins: &[(&str, &'static str)]) -> Contributions {
    let mut all = Contributions::default();
    for &(plugin, says) in plugins {
        let mut registry = Registry::new(plugin);
        registry.service::<dyn Greets>(Arc::new(Says(says)));
        all.add(registry);
    }
    all
}

/// A plugin keeps a handle while it registers and asks it long after, so filling the slot
/// reaches each of them.
#[test]
fn a_handle_answers_once_the_host_filled_the_slot() {
    let slot = ServiceSlot::new();
    let host = HostContext::new().with_services(slot.clone());
    let kept: ServiceHandle<dyn Greets> = host.service();
    let clone = kept.clone();
    assert!(kept.get().is_none(), "the plugins still register");
    assert_eq!(kept, clone);

    slot.fill(&of(&[("a", "hello")]));

    assert_eq!(kept.get().expect("filled").greet(), "hello");
    assert_eq!(clone.get().expect("filled").greet(), "hello");
    let other: ServiceHandle<dyn Counts> = host.service();
    assert!(other.get().is_none(), "no plugin offers it");
}

/// A set without the service settles it: none may appear while a session runs.
#[test]
fn a_slot_is_filled_once() {
    let slot = ServiceSlot::new();
    slot.fill(&of(&[]));
    slot.fill(&of(&[("late", "hello")]));
    assert!(slot.handle::<dyn Greets>().get().is_none());
}

#[test]
fn a_host_without_services_gives_empty_handles() {
    let handle: ServiceHandle<dyn Greets> = HostContext::new().service();
    assert!(handle.get().is_none());
    assert_ne!(handle, ServiceHandle::default());
}

#[test]
fn a_service_given_by_itself_stands_beside_the_others() {
    let host = HostContext::new()
        .with_service::<dyn Greets>(Arc::new(Says("hello")))
        .with_service::<dyn Counts>(Arc::new(Says("")));
    assert!(host.service::<dyn Greets>().get().is_some());
    assert!(host.service::<dyn Counts>().get().is_some());
}

#[test]
fn two_plugins_with_one_service_are_named() {
    assert_eq!(of(&[("a", "hello")]).doubled_services().count(), 0);
    let both = of(&[("a", "hello"), ("b", "hi")]);
    let doubled: Vec<_> = both.doubled_services().collect();
    assert_eq!(doubled, [("a greeter", "a", "b")]);
    let first = both.service::<dyn Greets>().expect("one");
    assert_eq!((first.plugin(), first.item().greet()), ("a", "hello"));
}

#[test]
fn a_handle_prints_what_it_is_for_and_nothing_of_the_service() {
    let handle = ServiceHandle::<dyn Greets>::of(Arc::new(Says("hello")));
    assert_eq!(
        format!("{handle:?}"),
        r#"ServiceHandle { of: "a greeter", provided: true }"#
    );
}
