//! Synchronization and interior mutability primitives

mod condvar;
mod deadlock;
mod mutex;
mod semaphore;
mod up;

use alloc::sync::Arc;
use crate::task::TaskControlBlock;

pub use condvar::Condvar;
pub use deadlock::{deadlock_detect, ResourceState};
pub use mutex::{Mutex, MutexBlocking, MutexSpin};
pub use semaphore::Semaphore;
pub use up::UPSafeCell;

/// Return the numeric thread id of a task control block.
pub(crate) fn task_tid(task: &Arc<TaskControlBlock>) -> usize {
    task.inner_exclusive_access()
        .res
        .as_ref()
        .unwrap()
        .tid as usize
}
