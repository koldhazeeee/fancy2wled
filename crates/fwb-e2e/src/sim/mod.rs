//! Stand-ins for everything the relay talks to.

pub(crate) mod govee;
pub(crate) mod mqtt;
pub(crate) mod sync_box;
pub(crate) mod wled;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

pub(crate) type Shared<T> = Arc<Mutex<T>>;

/// A stand-in thread that died must not take the test down with it.
pub(crate) fn lock<T>(shared: &Shared<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Polls until `done` returns true; false when `limit` passes first.
pub(crate) fn wait_for(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + limit;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
