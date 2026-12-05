//! Retention for the owner's native resources (the driver pin and the
//! mailbox over the InpOut port).
//!
//! Managed's catch retains every acquisition resource for the process when
//! an outcome is unknown (`Program.cs` 324-362: `Thread.Sleep(Infinite)`
//! with `GC.KeepAlive`), and a held Stop is never ended by a release. Here a
//! [`Kept`] resource is released only by an explicit [`Kept::into_inner`]
//! on a path that has established it may be released. Dropping it, whether
//! a held owner or a recovery is dropped or a panic unwinds through it,
//! leaks it on purpose, so FE is never left active behind a closed port or a
//! released pin.

use core::ops::{Deref, DerefMut};

pub(super) struct Kept<T>(Option<T>);

impl<T> Kept<T> {
    pub(super) const fn new(value: T) -> Self {
        Self(Some(value))
    }

    /// Hands the resource back for an explicit release.
    pub(super) fn into_inner(mut self) -> T {
        self.0
            .take()
            .expect("a kept resource is taken only by into_inner")
    }
}

impl<T> Deref for Kept<T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.0
            .as_ref()
            .expect("a kept resource is taken only by into_inner")
    }
}

impl<T> DerefMut for Kept<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.0
            .as_mut()
            .expect("a kept resource is taken only by into_inner")
    }
}

impl<T> Drop for Kept<T> {
    fn drop(&mut self) {
        // Never release a native resource implicitly.
        core::mem::forget(self.0.take());
    }
}
