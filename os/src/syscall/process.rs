//! Process management syscalls
use crate::config::PAGE_SIZE;
use crate::mm::{MapPermission, VirtAddr};
use crate::task::{
    change_program_brk, exit_current_and_run_next, suspend_current_and_run_next, with_current_task,
};
use crate::timer::get_time_us;

const TRACE_READ: usize = 0;
const TRACE_WRITE: usize = 1;
const TRACE_SYSCALL: usize = 2;

/// Verify that the whole user byte range is mapped with the required permission.
fn check_user_range(start: usize, len: usize, write: bool) -> bool {
    with_current_task(|task| {
        (0..len).all(|i| task.memory_set.user_access_ptr(start + i, write).is_some())
    })
}

/// Write a byte slice into user space after validating every byte's permission.
fn write_user_bytes(start: usize, bytes: &[u8]) -> bool {
    if !check_user_range(start, bytes.len(), true) {
        return false;
    }
    with_current_task(|task| {
        for (i, &byte) in bytes.iter().enumerate() {
            let ptr = task.memory_set.user_access_ptr(start + i, true).unwrap();
            unsafe { core::ptr::write_volatile(ptr, byte) };
        }
    });
    true
}

#[repr(C)]
#[derive(Debug)]
pub struct TimeVal {
    pub sec: usize,
    pub usec: usize,
}

/// task exits and submit an exit code
pub fn sys_exit(_exit_code: i32) -> ! {
    trace!("kernel: sys_exit");
    exit_current_and_run_next();
    panic!("Unreachable in sys_exit!");
}

/// current task gives up resources for other tasks
pub fn sys_yield() -> isize {
    trace!("kernel: sys_yield");
    suspend_current_and_run_next();
    0
}

/// Get time with second and microsecond, handling `TimeVal` spanning two pages.
pub fn sys_get_time(ts: *mut TimeVal, _tz: usize) -> isize {
    trace!("kernel: sys_get_time");
    let us = get_time_us();
    let mut buf = [0u8; core::mem::size_of::<TimeVal>()];
    buf[..core::mem::size_of::<usize>()].copy_from_slice(&(us / 1_000_000).to_ne_bytes());
    buf[core::mem::size_of::<usize>()..].copy_from_slice(&(us % 1_000_000).to_ne_bytes());
    if write_user_bytes(ts as usize, &buf) {
        0
    } else {
        -1
    }
}

/// Trace user memory access or query per-task syscall invocation counts.
pub fn sys_trace(trace_request: usize, id: usize, data: usize) -> isize {
    trace!("kernel: sys_trace request {} id {:#x} data {}", trace_request, id, data);
    match trace_request {
        TRACE_READ => {
            if !check_user_range(id, 1, false) {
                return -1;
            }
            with_current_task(|task| {
                unsafe { core::ptr::read_volatile(task.memory_set.user_access_ptr(id, false).unwrap()) as isize }
            })
        }
        TRACE_WRITE => {
            if write_user_bytes(id, &[data as u8]) {
                0
            } else {
                -1
            }
        }
        TRACE_SYSCALL => crate::syscall::syscall_slot(id)
            .map(|slot| with_current_task(|task| task.syscall_count[slot] as isize))
            .unwrap_or(-1),
        _ => -1,
    }
}

/// Map a new user-accessible framed area with the requested R/W/X protection bits.
pub fn sys_mmap(start: usize, len: usize, prot: usize) -> isize {
    trace!("kernel: sys_mmap start={:#x} len={:#x} prot={}", start, len, prot);
    if start % PAGE_SIZE != 0 || len == 0 || prot == 0 || prot > 7 {
        return -1;
    }
    let end = match start.checked_add(len) {
        Some(end) if end > start => end,
        _ => return -1,
    };
    let permission = MapPermission::U | MapPermission::from_bits((prot << 1) as u8).unwrap();
    let ok = with_current_task(|task| {
        task.memory_set
            .insert_mmap(VirtAddr::from(start), VirtAddr::from(end), permission)
    });
    if ok { 0 } else { -1 }
}

/// Unmap an exact previously mapped area and release its physical frames.
pub fn sys_munmap(start: usize, len: usize) -> isize {
    trace!("kernel: sys_munmap start={:#x} len={:#x}", start, len);
    if start % PAGE_SIZE != 0 || len == 0 {
        return -1;
    }
    let end = match start.checked_add(len) {
        Some(end) if end > start => end,
        _ => return -1,
    };
    let ok = with_current_task(|task| {
        task.memory_set
            .remove_mmap(VirtAddr::from(start), VirtAddr::from(end))
    });
    if ok { 0 } else { -1 }
}
/// change data segment size
pub fn sys_sbrk(size: i32) -> isize {
    trace!("kernel: sys_sbrk");
    if let Some(old_brk) = change_program_brk(size) {
        old_brk as isize
    } else {
        -1
    }
}
