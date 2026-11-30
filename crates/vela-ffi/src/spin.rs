//! Trava simples (spinlock) que funciona com e sem `std`. As secoes
//! criticas do nucleo sao curtas (uma consulta ao pote ou ao Shield).

use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, Ordering};

pub struct SpinLock<T> {
    locked: AtomicBool,
    value: UnsafeCell<T>,
}

// SAFETY: o acesso a `value` e serializado por `locked`.
unsafe impl<T: Send> Sync for SpinLock<T> {}

impl<T> SpinLock<T> {
    pub const fn new(v: T) -> Self {
        Self { locked: AtomicBool::new(false), value: UnsafeCell::new(v) }
    }

    pub fn lock(&self) -> Guard<'_, T> {
        let mut spins = 0u32;
        while self.locked.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            spins = spins.wrapping_add(1);
            if spins.is_multiple_of(64) {
                yield_now();
            } else {
                core::hint::spin_loop();
            }
        }
        Guard { lock: self }
    }
}

#[cfg(feature = "std")]
fn yield_now() {
    std::thread::yield_now();
}

#[cfg(all(feature = "pulsar", not(feature = "std")))]
fn yield_now() {
    extern "C" {
        fn sys_yield();
    }
    // SAFETY: syscall sem argumentos.
    unsafe { sys_yield() }
}

#[cfg(not(any(feature = "std", feature = "pulsar")))]
fn yield_now() {}

pub struct Guard<'a, T> {
    lock: &'a SpinLock<T>,
}

impl<T> Deref for Guard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: a guarda detem a trava.
        unsafe { &*self.lock.value.get() }
    }
}

impl<T> DerefMut for Guard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: a guarda detem a trava com exclusividade.
        unsafe { &mut *self.lock.value.get() }
    }
}

impl<T> Drop for Guard<'_, T> {
    fn drop(&mut self) {
        self.lock.locked.store(false, Ordering::Release);
    }
}
