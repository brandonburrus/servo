//! Services: what one enabled plugin does for the others.
//!
//! A plugin offers a [`Service`] with [`Registry::service`](crate::Registry::service), and the
//! others reach it through the [`ServiceHandle`] of
//! [`HostContext::service`](crate::HostContext::service). A build has at most one of each: a
//! second is an error at startup that names both plugins. A new service is a trait, and
//! [`Service`] for its `dyn` type.

use std::any::{Any, TypeId};
use std::fmt;
use std::marker::PhantomData;
use std::sync::{Arc, OnceLock};

use crate::plugin::Registered;

/// The `dyn` type of a trait that one plugin implements for the others.
pub trait Service: Send + Sync + 'static {
    /// What a plugin with one installs, as an error calls it: `a secret store`.
    const WHAT: &'static str;
}

macro_rules! services {
    ($($service:ty => $what:literal),* $(,)?) => {
        $(impl $crate::service::Service for $service {
            const WHAT: &'static str = $what;
        })*
    };
}
pub(crate) use services;

/// One service that a plugin offered, whatever its type.
#[derive(Clone)]
struct Offered {
    service: TypeId,
    what: &'static str,
    plugin: String,
    /// The [`Registered`] of the service's type.
    item: Arc<dyn Any + Send + Sync>,
}

/// The services of a build, in the order the plugins registered them.
#[derive(Clone, Default)]
pub(crate) struct Services(Vec<Offered>);

impl Services {
    pub(crate) fn add<T: Service + ?Sized>(&mut self, registered: Registered<T>) {
        self.0.push(Offered {
            service: TypeId::of::<T>(),
            what: T::WHAT,
            plugin: registered.plugin().to_owned(),
            item: Arc::new(registered),
        });
    }

    pub(crate) fn extend(&mut self, others: Self) {
        self.0.extend(others.0);
    }

    pub(crate) fn get<T: Service + ?Sized>(&self) -> Option<&Registered<T>> {
        let offered = self.0.iter().find(|it| it.service == TypeId::of::<T>())?;
        offered.item.downcast_ref()
    }

    /// What two plugins both install, with the two of them.
    #[cfg(any(feature = "host", test))]
    pub(crate) fn doubled(&self) -> impl Iterator<Item = (&'static str, &str, &str)> {
        self.0.iter().enumerate().filter_map(|(at, second)| {
            let first = self.0[..at]
                .iter()
                .find(|it| it.service == second.service)?;
            Some((second.what, first.plugin.as_str(), second.plugin.as_str()))
        })
    }
}

impl fmt::Debug for Services {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map()
            .entries(self.0.iter().map(|it| (it.what, &it.plugin)))
            .finish()
    }
}

/// The build's services, which are known once every plugin has registered.
///
/// The host makes one for each set of plugins, gives it to them on the
/// [`HostContext`](crate::HostContext), and fills it at the end. Only the host can: a plugin
/// gets a [`ServiceHandle`], which reads.
#[derive(Clone, Default)]
pub struct ServiceSlot(Arc<OnceLock<Services>>);

#[cfg(any(feature = "host", test))]
impl ServiceSlot {
    /// One with nothing in it yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Fill it with what the plugins offer. A second call is ignored.
    pub fn fill(&self, contributions: &crate::Contributions) {
        let _ = self.0.set(contributions.services.clone());
    }

    pub(crate) fn fill_with<T: Service + ?Sized>(&self, service: Option<Arc<T>>) {
        let mut services = Services::default();
        if let Some(service) = service {
            services.add(Registered::new(String::new(), 0, service));
        }
        let _ = self.0.set(services);
    }

    /// One that holds what this one does, and `service` before it.
    pub(crate) fn beside<T: Service + ?Sized>(&self, service: Arc<T>) -> Self {
        let mut services = Services::default();
        services.add(Registered::new(String::new(), 0, service));
        services.extend(self.0.get().cloned().unwrap_or_default());
        Self(Arc::new(services.into()))
    }
}

impl ServiceSlot {
    pub(crate) fn handle<T: Service + ?Sized>(&self) -> ServiceHandle<T> {
        ServiceHandle {
            services: Self(Arc::clone(&self.0)),
            service: PhantomData,
        }
    }
}

impl PartialEq for ServiceSlot {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for ServiceSlot {}

impl fmt::Debug for ServiceSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ServiceSlot").field(&self.0.get()).finish()
    }
}

/// A plugin's way to a [`Service`] of another plugin.
///
/// A plugin registers before the one that offers the service may have. So it keeps the
/// handle, and asks it when a command runs or a hook fires. A reload builds a fresh one.
pub struct ServiceHandle<T: ?Sized> {
    pub(crate) services: ServiceSlot,
    service: PhantomData<fn() -> Arc<T>>,
}

impl<T: Service + ?Sized> ServiceHandle<T> {
    /// A handle with nothing behind it.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A handle that already has `service` behind it.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn of(service: Arc<T>) -> Self {
        ServiceSlot::default().beside(service).handle()
    }

    /// The service. `None` when no enabled plugin offers one, and always while the plugins
    /// are still registering.
    #[must_use]
    pub fn get(&self) -> Option<Arc<T>> {
        Some(self.services.0.get()?.get::<T>()?.item_arc())
    }
}

impl<T: ?Sized> Clone for ServiceHandle<T> {
    fn clone(&self) -> Self {
        Self {
            services: self.services.clone(),
            service: PhantomData,
        }
    }
}

impl<T: ?Sized> Default for ServiceHandle<T> {
    fn default() -> Self {
        Self {
            services: ServiceSlot::default(),
            service: PhantomData,
        }
    }
}

impl<T: ?Sized> PartialEq for ServiceHandle<T> {
    fn eq(&self, other: &Self) -> bool {
        self.services == other.services
    }
}

impl<T: ?Sized> Eq for ServiceHandle<T> {}

impl<T: Service + ?Sized> fmt::Debug for ServiceHandle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServiceHandle")
            .field("of", &T::WHAT)
            .field("provided", &self.get().is_some())
            .finish()
    }
}

#[cfg(test)]
mod tests;
