// SPDX-License-Identifier: LGPL-2.1-or-later
#[cfg(not(target_os = "none"))]
pub use std::sync::Mutex;

#[cfg(target_os = "none")]
pub use native::Mutex;

#[cfg(target_os = "none")]
mod native {
    use core::cell::UnsafeCell;
    use core::ops::{Deref, DerefMut};
    use core::sync::atomic::{AtomicBool, Ordering};

    pub struct Mutex<T> {
        held: AtomicBool,
        value: UnsafeCell<T>,
    }

    // The atomic lock exclusively guards the value.
    unsafe impl<T: Send> Sync for Mutex<T> {}

    impl<T> Mutex<T> {
        pub fn new(value: T) -> Self {
            Self { held: AtomicBool::new(false), value: UnsafeCell::new(value) }
        }

        pub fn lock(&self) -> Result<Guard<'_, T>, ()> {
            while self.held.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
                core::hint::spin_loop();
            }
            Ok(Guard(self))
        }
    }

    impl<T: Default> Default for Mutex<T> {
        fn default() -> Self { Self::new(T::default()) }
    }

    pub struct Guard<'a, T>(&'a Mutex<T>);

    impl<T> Deref for Guard<'_, T> {
        type Target = T;
        fn deref(&self) -> &T { unsafe { &*self.0.value.get() } }
    }

    impl<T> DerefMut for Guard<'_, T> {
        fn deref_mut(&mut self) -> &mut T { unsafe { &mut *self.0.value.get() } }
    }

    impl<T> Drop for Guard<'_, T> {
        fn drop(&mut self) { self.0.held.store(false, Ordering::Release); }
    }
}
