//! Deadlock detection based on banker's safety / resource-allocation graph reduction.

use super::{Mutex, Semaphore};
use crate::task::{current_process, ProcessControlBlock, TaskControlBlock};
use alloc::{sync::Arc, vec, vec::Vec};

/// Snapshot of a synchronization resource used by the deadlock detector.
#[derive(Clone, Debug)]
pub struct ResourceState {
    /// Number of currently available units (0 or 1 for a blocking mutex)
    pub available: isize,
    /// Thread ids currently holding units of this resource (with multiplicity)
    pub holders: Vec<usize>,
    /// Thread ids blocked waiting for this resource
    pub waiters: Vec<usize>,
}

/// Return `true` if a deadlock currently exists among the threads of `process`.
///
/// The algorithm snapshots all synchronization objects of the process, builds an
/// `Allocation` and a `Need` matrix, then repeatedly finds a thread whose
/// remaining request can be satisfied by the currently available units. Such a
/// thread is assumed to finish and release everything it holds. If any blocked
/// thread cannot be reduced to completion, a deadlock is present.
pub fn deadlock_detect(process: &Arc<ProcessControlBlock>) -> bool {
    let pcb_inner = process.inner_exclusive_access();
    if !pcb_inner.deadlock_detect {
        return false;
    }
    let mutexes: Vec<Arc<dyn Mutex>> = pcb_inner
        .mutex_list
        .iter()
        .flatten()
        .map(Arc::clone)
        .collect();
    let semaphores: Vec<Arc<Semaphore>> = pcb_inner
        .semaphore_list
        .iter()
        .flatten()
        .map(Arc::clone)
        .collect();
    let tasks: Vec<Arc<TaskControlBlock>> = pcb_inner
        .tasks
        .iter()
        .flatten()
        .map(Arc::clone)
        .collect();
    drop(pcb_inner);

    let tids: Vec<usize> = tasks
        .iter()
        .filter_map(|t| t.inner_exclusive_access().res.as_ref().map(|r| r.tid))
        .collect();
    let mut states: Vec<ResourceState> = Vec::with_capacity(mutexes.len() + semaphores.len());
    for mutex in mutexes.iter() {
        states.push(mutex.resource_state());
    }
    for sem in semaphores.iter() {
        states.push(sem.resource_state());
    }

    let n = tids.len();
    let m = states.len();
    if n == 0 || m == 0 {
        return false;
    }

    let mut work: Vec<isize> = states.iter().map(|s| s.available.max(0)).collect();
    let mut alloc = vec![vec![0usize; m]; n];
    let mut need = vec![vec![0usize; m]; n];

    for (r, state) in states.iter().enumerate() {
        for tid in state.holders.iter() {
            if let Some(i) = tids.iter().position(|t| t == tid) {
                alloc[i][r] += 1;
            }
        }
        for tid in state.waiters.iter() {
            if let Some(i) = tids.iter().position(|t| t == tid) {
                need[i][r] += 1;
            }
        }
    }

    let mut finish = vec![false; n];
    loop {
        let mut progressed = false;
        for i in 0..n {
            if finish[i] {
                continue;
            }
            if (0..m).all(|r| (need[i][r] as isize) <= work[r]) {
                finish[i] = true;
                for r in 0..m {
                    work[r] += alloc[i][r] as isize;
                }
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }

    // A deadlock exists iff some blocked thread (nonzero Need) could not finish.
    (0..n).any(|i| !finish[i] && need[i].iter().any(|&v| v > 0))
}

/// Run deadlock detection for the current process if it has enabled the feature.
pub(crate) fn detect_if_enabled() -> bool {
    let process = current_process();
    let enabled = process.inner_exclusive_access().deadlock_detect;
    enabled && deadlock_detect(&process)
}
