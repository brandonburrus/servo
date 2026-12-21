//! Type-keyed host metadata that travels with a host context or plugin config.
//!
//! The host and a plugin agree on the metadata's type, never on another
//! plugin-specific field in the SDK, so a new host-supplied value does not widen
//! the core contract.

use std::any::{Any, TypeId};
use std::collections::BTreeMap;
use std::fmt;

trait HostExtension: Any + fmt::Debug + Send + Sync {
    fn as_any(&self) -> &dyn Any;
    fn clone_box(&self) -> Box<dyn HostExtension>;
    fn eq_dyn(&self, other: &dyn HostExtension) -> bool;
    fn type_name(&self) -> &'static str;
}

impl<T> HostExtension for T
where
    T: Any + Clone + fmt::Debug + PartialEq + Send + Sync,
{
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn clone_box(&self) -> Box<dyn HostExtension> {
        Box::new(self.clone())
    }

    fn eq_dyn(&self, other: &dyn HostExtension) -> bool {
        other.as_any().downcast_ref::<T>() == Some(self)
    }

    fn type_name(&self) -> &'static str {
        std::any::type_name::<T>()
    }
}

/// Host metadata keyed by its Rust type. One value per type.
#[derive(Default)]
pub(crate) struct Extensions {
    values: BTreeMap<TypeId, Box<dyn HostExtension>>,
}

impl Extensions {
    #[cfg(any(feature = "host", test))]
    pub(crate) fn insert<T>(&mut self, value: T)
    where
        T: Any + Clone + fmt::Debug + PartialEq + Send + Sync,
    {
        self.values.insert(TypeId::of::<T>(), Box::new(value));
    }

    pub(crate) fn get<T: Any>(&self) -> Option<&T> {
        self.values
            .get(&TypeId::of::<T>())
            .and_then(|value| value.as_any().downcast_ref::<T>())
    }
}

impl Clone for Extensions {
    fn clone(&self) -> Self {
        Self {
            values: self
                .values
                .iter()
                .map(|(id, value)| (*id, value.clone_box()))
                .collect(),
        }
    }
}

impl fmt::Debug for Extensions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&'static str> = self
            .values
            .values()
            .map(|value| value.type_name())
            .collect();
        f.debug_tuple("Extensions").field(&names).finish()
    }
}

impl PartialEq for Extensions {
    fn eq(&self, other: &Self) -> bool {
        self.values.len() == other.values.len()
            && self.values.iter().all(|(id, value)| {
                other
                    .values
                    .get(id)
                    .is_some_and(|other| value.eq_dyn(other.as_ref()))
            })
    }
}

impl Eq for Extensions {}
