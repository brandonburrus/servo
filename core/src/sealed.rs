//! A shared value whose type the compiler looks into only once.

use std::any::Any;
use std::fmt;
use std::marker::PhantomData;
use std::ops::Deref;
use std::sync::Arc;

/// An `Arc<T>` that is `Send` and `Sync` by its own type, whatever `T` holds.
///
/// It is for what a session is held together by. The compiler works out whether a type is
/// `Send` from all that the type holds, and it keeps no answer for types that hold each
/// other in a loop, as a session, its agents, and their sessions do. It asks for nearly
/// every `async` function, which was most of the time that this crate took to compile. Here
/// it asks once, in [`Sealed::new`].
pub(crate) struct Sealed<T> {
    /// Always a `T`.
    value: Arc<dyn Any + Send + Sync>,
    /// A function pointer, because that is `Send` and `Sync` for every `T`.
    of: PhantomData<fn() -> T>,
}

impl<T: Send + Sync + 'static> Sealed<T> {
    pub(crate) fn new(value: T) -> Self {
        Self {
            value: Arc::new(value),
            of: PhantomData,
        }
    }
}

impl<T: Default + Send + Sync + 'static> Default for Sealed<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

/// Another handle on the same value.
impl<T> Clone for Sealed<T> {
    fn clone(&self) -> Self {
        Self {
            value: Arc::clone(&self.value),
            of: PhantomData,
        }
    }
}

impl<T: 'static> Deref for Sealed<T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.value
            .downcast_ref()
            .expect("a sealed value is made from its own type")
    }
}

impl<T: fmt::Debug + 'static> fmt::Debug for Sealed<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[test]
    fn a_clone_reaches_the_same_value() {
        let one = Sealed::new(Mutex::new(1));
        let other = one.clone();
        *one.lock().expect("lock") = 2;
        assert_eq!(*other.lock().expect("lock"), 2);
    }

    #[test]
    fn it_starts_as_the_default_and_prints_as_its_value() {
        let sealed = Sealed::<Vec<u8>>::default();
        assert!(sealed.is_empty());
        assert_eq!(format!("{:?}", Sealed::new(vec![1, 2])), "[1, 2]");
    }

    #[test]
    fn the_value_goes_with_the_last_handle() {
        let value = Arc::new(());
        let one = Sealed::new(Arc::clone(&value));
        let other = one.clone();
        drop(one);
        assert_eq!(Arc::strong_count(&value), 2);
        drop(other);
        assert_eq!(Arc::strong_count(&value), 1);
    }
}
