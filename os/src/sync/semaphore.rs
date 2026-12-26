//! Semaphore

use super::{deadlock::detect_if_enabled, task_tid, ResourceState, UPSafeCell};
use crate::task::{block_current_and_run_next, current_task, wakeup_task, TaskControlBlock};
use alloc::{collections::VecDeque, sync::Arc, vec::Vec};

/// semaphore structure
pub struct Semaphore {
    /// semaphore inner
    pub inner: UPSafeCell<SemaphoreInner>,
}

pub struct SemaphoreInner {
    pub count: isize,
    /// Thread ids holding acquired units (with multiplicity)
    pub holders: Vec<usize>,
    pub wait_queue: VecDeque<Arc<TaskControlBlock>>,
}

/// Remove one occurrence of `tid` from `holders`, falling back to any holder.
fn remove_one_holder(holders: &mut Vec<usize>, tid: usize) {
    if let Some(pos) = holders.iter().position(|&h| h == tid) {
        holders.remove(pos);
    } else if !holders.is_empty() {
        holders.remove(0);
    }
}

impl Semaphore {
    /// Create a new semaphore
    pub fn new(res_count: usize) -> Self {
        trace!("kernel: Semaphore::new");
        Self {
            inner: unsafe {
                UPSafeCell::new(SemaphoreInner {
                    count: res_count as isize,
                    holders: Vec::new(),
                    wait_queue: VecDeque::new(),
                })
            },
        }
    }

    /// Snapshot of this semaphore for deadlock detection
    pub fn resource_state(&self) -> ResourceState {
        let inner = self.inner.exclusive_access();
        ResourceState {
            available: inner.count.max(0),
            holders: inner.holders.clone(),
            waiters: inner.wait_queue.iter().map(task_tid).collect(),
        }
    }

    /// up operation of semaphore
    pub fn up(&self) {
        trace!("kernel: Semaphore::up");
        let mut inner = self.inner.exclusive_access();
        inner.count += 1;
        let tid = task_tid(&current_task().unwrap());
        if inner.count <= 0 {
            if let Some(task) = inner.wait_queue.pop_front() {
                // Transfer the released unit directly to the woken task so that
                // allocation accounting stays consistent with `count`.
                remove_one_holder(&mut inner.holders, tid);
                inner.holders.push(task_tid(&task));
                wakeup_task(task);
            }
        } else {
            remove_one_holder(&mut inner.holders, tid);
        }
    }

    /// down operation of semaphore, returns `-0xdead` if a deadlock is detected
    pub fn down(&self) -> isize {
        trace!("kernel: Semaphore::down");
        let mut inner = self.inner.exclusive_access();
        inner.count -= 1;
        if inner.count < 0 {
            let current = current_task().unwrap();
            inner.wait_queue.push_back(current);
            drop(inner);
            // The current task's pending request is visible in wait_queue now.
            // Release the inner borrow first because detection snapshots this semaphore.
            if detect_if_enabled() {
                let mut inner = self.inner.exclusive_access();
                inner.wait_queue.pop_back();
                inner.count += 1;
                return -0xdead;
            }
            block_current_and_run_next();
        } else {
            inner.holders.push(task_tid(&current_task().unwrap()));
        }
        0
    }
}
