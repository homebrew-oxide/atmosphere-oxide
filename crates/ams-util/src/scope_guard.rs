// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::fmt;

/// Runs a closure at the end of a scope unless it is cancelled.
///
/// ```
/// use ams_util::ScopeGuard;
///
/// fn open(fail: bool, closed: &mut bool) -> Result<(), ()> {
///     let guard = ScopeGuard::new(|| *closed = true);
///     if fail {
///         return Err(());
///     }
///     guard.cancel();
///     Ok(())
/// }
///
/// let mut closed = false;
/// open(true, &mut closed).unwrap_err();
/// assert!(closed);
/// ```
#[must_use = "the closure runs as soon as the guard is dropped"]
#[doc(alias = "ON_SCOPE_EXIT")]
#[doc(alias = "SCOPE_GUARD")]
pub struct ScopeGuard<F: FnOnce()>(Option<F>);

impl<F: FnOnce()> ScopeGuard<F> {
    pub const fn new(f: F) -> Self {
        Self(Some(f))
    }

    /// Drops the closure without running it.
    #[doc(alias = "Cancel")]
    pub fn cancel(mut self) {
        self.0 = None;
    }
}

impl<F: FnOnce()> Drop for ScopeGuard<F> {
    fn drop(&mut self) {
        if let Some(f) = self.0.take() {
            f();
        }
    }
}

impl<F: FnOnce()> fmt::Debug for ScopeGuard<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScopeGuard").finish_non_exhaustive()
    }
}
