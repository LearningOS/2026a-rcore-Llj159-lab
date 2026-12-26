//! Mutex (spin-like and blocking(sleep))

use super::{deadlock::detect_if_enabled, task_tid, ResourceState, UPSafeCell};
use crate::task::TaskControlBlock;
use crate::task::{block_current_and_run_next, suspend_current_and_run_next};
use crate::task::{current_task, wakeup_task};
use alloc::{collections::VecDeque, sync::Arc};

/// Mutex trait
pub trait Mutex: Sync + Send {
    /// Lock the mutex; returns `-0xdead` if a deadlock is detected
    fn lock(&self) -> isize;
    /// Unlock the mutex
    fn unlock(&self);
    /// Snapshot of this mutex for deadlock detection
    fn resource_state(&self) -> ResourceState;
}

/// Spinlock Mutex struct
pub struct MutexSpin {
    locked: UPSafeCell<bool>,
}

impl MutexSpin {
    /// Create a new spinlock mutex
    pub fn new() -> Self {
        Self {
            locked: unsafe { UPSafeCell::new(false) },
        }
    }
}

impl Mutex for MutexSpin {
    /// Lock the spinlock mutex
    fn lock(&self) -> isize {
        trace!("kernel: MutexSpin::lock");
        loop {
            let mut locked = self.locked.exclusive_access();
            if *locked {
                drop(locked);
                suspend_current_and_run_next();
                continue;
            } else {
                *locked = true;
                return 0;
            }
        }
    }

    fn unlock(&self) {
        trace!("kernel: MutexSpin::unlock");
        let mut locked = self.locked.exclusive_access();
        *locked = false;
    }

    fn resource_state(&self) -> ResourceState {
        let locked = *self.locked.exclusive_access();
        ResourceState {
            available: if locked { 0 } else { 1 },
            holders: alloc::vec::Vec::new(),
            waiters: alloc::vec::Vec::new(),
        }
    }
}

/// Blocking Mutex struct
pub struct MutexBlocking {
    inner: UPSafeCell<MutexBlockingInner>,
}

pub struct MutexBlockingInner {
    locked: bool,
    holder: Option<usize>,
    wait_queue: VecDeque<Arc<TaskControlBlock>>,
}

impl MutexBlocking {
    /// Create a new blocking mutex
    pub fn new() -> Self {
        trace!("kernel: MutexBlocking::new");
        Self {
            inner: unsafe {
                UPSafeCell::new(MutexBlockingInner {
                    locked: false,
                    holder: None,
                    wait_queue: VecDeque::new(),
                })
            },
        }
    }
}

impl Mutex for MutexBlocking {
    /// lock the blocking mutex
    fn lock(&self) -> isize {
        trace!("kernel: MutexBlocking::lock");
        let mut mutex_inner = self.inner.exclusive_access();
        if mutex_inner.locked {
            let current = current_task().unwrap();
            mutex_inner.wait_queue.push_back(current);
            drop(mutex_inner);
            // The current task is in the wait queue, so a cycle involving it
            // can be detected before actually blocking. Release the inner
            // borrow first because detection snapshots this mutex too.
            if detect_if_enabled() {
                self.inner.exclusive_access().wait_queue.pop_back();
                return -0xdead;
            }
            block_current_and_run_next();
            0
        } else {
            mutex_inner.locked = true;
            mutex_inner.holder = Some(task_tid(&current_task().unwrap()));
            0
        }
    }

    /// unlock the blocking mutex
    fn unlock(&self) {
        trace!("kernel: MutexBlocking::unlock");
        let mut mutex_inner = self.inner.exclusive_access();
        assert!(mutex_inner.locked);
        if let Some(waking_task) = mutex_inner.wait_queue.pop_front() {
            mutex_inner.holder = Some(task_tid(&waking_task));
            wakeup_task(waking_task);
        } else {
            mutex_inner.locked = false;
            mutex_inner.holder = None;
        }
    }

    fn resource_state(&self) -> ResourceState {
        let inner = self.inner.exclusive_access();
        ResourceState {
            available: if inner.locked { 0 } else { 1 },
            holders: inner.holder.into_iter().collect(),
            waiters: inner.wait_queue.iter().map(task_tid).collect(),
        }
    }
}
