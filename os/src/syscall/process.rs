//! Process management syscalls
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::{
    config::PAGE_SIZE,
    fs::{open_file, OpenFlags},
    mm::{translated_refmut, translated_str, MapPermission, VirtAddr},
    task::{
        add_task, current_task, current_user_token, exit_current_and_run_next,
        suspend_current_and_run_next, TaskControlBlock,
    },
    timer::get_time_us,
};

/// Verify that the whole user byte range is mapped with the required permission.
fn check_user_range(task: &Arc<TaskControlBlock>, start: usize, len: usize, write: bool) -> bool {
    let inner = task.inner_exclusive_access();
    (0..len).all(|i| inner.memory_set.user_access_ptr(start + i, write).is_some())
}

/// Write a byte slice into user space after validating every byte's permission.
fn write_user_bytes(task: &Arc<TaskControlBlock>, start: usize, bytes: &[u8]) -> bool {
    if !check_user_range(task, start, bytes.len(), true) {
        return false;
    }
    let inner = task.inner_exclusive_access();
    for (i, &byte) in bytes.iter().enumerate() {
        let ptr = inner.memory_set.user_access_ptr(start + i, true).unwrap();
        unsafe { core::ptr::write_volatile(ptr, byte) };
    }
    true
}

#[repr(C)]
#[derive(Debug)]
pub struct TimeVal {
    pub sec: usize,
    pub usec: usize,
}

/// task exits and submit an exit code
pub fn sys_exit(exit_code: i32) -> ! {
    trace!("kernel:pid[{}] sys_exit", current_task().unwrap().pid.0);
    exit_current_and_run_next(exit_code);
    panic!("Unreachable in sys_exit!");
}

/// current task gives up resources for other tasks
pub fn sys_yield() -> isize {
    trace!("kernel:pid[{}] sys_yield", current_task().unwrap().pid.0);
    suspend_current_and_run_next();
    0
}

pub fn sys_getpid() -> isize {
    trace!("kernel: sys_getpid pid:{}", current_task().unwrap().pid.0);
    current_task().unwrap().pid.0 as isize
}

pub fn sys_fork() -> isize {
    trace!("kernel:pid[{}] sys_fork", current_task().unwrap().pid.0);
    let current_task = current_task().unwrap();
    let new_task = current_task.fork();
    let new_pid = new_task.pid.0;
    // modify trap context of new_task, because it returns immediately after switching
    let trap_cx = new_task.inner_exclusive_access().get_trap_cx();
    // we do not have to move to next instruction since we have done it before
    // for child process, fork returns 0
    trap_cx.x[10] = 0;
    // add new task to scheduler
    add_task(new_task);
    new_pid as isize
}

pub fn sys_exec(path: *const u8) -> isize {
    trace!("kernel:pid[{}] sys_exec", current_task().unwrap().pid.0);
    let token = current_user_token();
    let path = translated_str(token, path);
    if let Some(app_inode) = open_file(path.as_str(), OpenFlags::RDONLY) {
        let all_data = app_inode.read_all();
        let task = current_task().unwrap();
        task.exec(all_data.as_slice());
        0
    } else {
        -1
    }
}

/// If there is not a child process whose pid is same as given, return -1.
/// Else if there is a child process but it is still running, return -2.
pub fn sys_waitpid(pid: isize, exit_code_ptr: *mut i32) -> isize {
    trace!("kernel::pid[{}] sys_waitpid [{}]", current_task().unwrap().pid.0, pid);
    let task = current_task().unwrap();
    // find a child process

    // ---- access current PCB exclusively
    let mut inner = task.inner_exclusive_access();
    if !inner
        .children
        .iter()
        .any(|p| pid == -1 || pid as usize == p.getpid())
    {
        return -1;
        // ---- release current PCB
    }
    let pair = inner.children.iter().enumerate().find(|(_, p)| {
        // ++++ temporarily access child PCB exclusively
        p.inner_exclusive_access().is_zombie() && (pid == -1 || pid as usize == p.getpid())
        // ++++ release child PCB
    });
    if let Some((idx, _)) = pair {
        let child = inner.children.remove(idx);
        // confirm that child will be deallocated after being removed from children list
        assert_eq!(Arc::strong_count(&child), 1);
        let found_pid = child.getpid();
        // ++++ temporarily access child PCB exclusively
        let exit_code = child.inner_exclusive_access().exit_code;
        // ++++ release child PCB
        *translated_refmut(inner.memory_set.token(), exit_code_ptr) = exit_code;
        found_pid as isize
    } else {
        -2
    }
    // ---- release current PCB automatically
}

/// Get time with second and microsecond, handling `TimeVal` spanning two pages.
pub fn sys_get_time(ts: *mut TimeVal, _tz: usize) -> isize {
    trace!("kernel:pid[{}] sys_get_time", current_task().unwrap().pid.0);
    let us = get_time_us();
    let mut buf = [0u8; core::mem::size_of::<TimeVal>()];
    buf[..core::mem::size_of::<usize>()].copy_from_slice(&(us / 1_000_000).to_ne_bytes());
    buf[core::mem::size_of::<usize>()..].copy_from_slice(&(us % 1_000_000).to_ne_bytes());
    let task = current_task().unwrap();
    if write_user_bytes(&task, ts as usize, &buf) {
        0
    } else {
        -1
    }
}

/// Map a new user-accessible framed area with the requested R/W/X protection bits.
pub fn sys_mmap(start: usize, len: usize, prot: usize) -> isize {
    trace!(
        "kernel:pid[{}] sys_mmap start={:#x} len={:#x} prot={}",
        current_task().unwrap().pid.0,
        start,
        len,
        prot
    );
    if start % PAGE_SIZE != 0 || len == 0 || prot == 0 || prot > 7 {
        return -1;
    }
    let end = match start.checked_add(len) {
        Some(end) if end > start => end,
        _ => return -1,
    };
    let permission = MapPermission::U | MapPermission::from_bits((prot << 1) as u8).unwrap();
    let task = current_task().unwrap();
    let ok = task
        .inner_exclusive_access()
        .memory_set
        .insert_mmap(VirtAddr::from(start), VirtAddr::from(end), permission);
    if ok { 0 } else { -1 }
}

/// Unmap an exact previously mapped area and release its physical frames.
pub fn sys_munmap(start: usize, len: usize) -> isize {
    trace!(
        "kernel:pid[{}] sys_munmap start={:#x} len={:#x}",
        current_task().unwrap().pid.0,
        start,
        len
    );
    if start % PAGE_SIZE != 0 || len == 0 {
        return -1;
    }
    let end = match start.checked_add(len) {
        Some(end) if end > start => end,
        _ => return -1,
    };
    let task = current_task().unwrap();
    let ok = task
        .inner_exclusive_access()
        .memory_set
        .remove_mmap(VirtAddr::from(start), VirtAddr::from(end));
    if ok { 0 } else { -1 }
}

/// change data segment size
pub fn sys_sbrk(size: i32) -> isize {
    trace!("kernel:pid[{}] sys_sbrk", current_task().unwrap().pid.0);
    if let Some(old_brk) = current_task().unwrap().change_program_brk(size) {
        old_brk as isize
    } else {
        -1
    }
}

/// Spawn a new process directly from an application ELF without forking the parent.
pub fn sys_spawn(path: *const u8) -> isize {
    let parent = current_task().unwrap();
    trace!("kernel:pid[{}] sys_spawn", parent.pid.0);
    let name = {
        let inner = parent.inner_exclusive_access();
        let mut buf = Vec::new();
        let mut addr = path as usize;
        loop {
            match inner.memory_set.user_access_ptr(addr, false) {
                Some(ptr) => {
                    let byte = unsafe { core::ptr::read_volatile(ptr) };
                    if byte == 0 {
                        break;
                    }
                    buf.push(byte);
                    if buf.len() > 64 {
                        return -1;
                    }
                }
                None => return -1,
            }
            addr += 1;
        }
        match String::from_utf8(buf) {
            Ok(name) => name,
            Err(_) => return -1,
        }
    };
    let elf = match open_file(name.as_str(), OpenFlags::RDONLY) {
        Some(inode) => inode.read_all(),
        None => return -1,
    };
    let task = Arc::new(TaskControlBlock::new(&elf));
    let pid = task.getpid();
    task.inner_exclusive_access().parent = Some(Arc::downgrade(&parent));
    parent.inner_exclusive_access().children.push(task.clone());
    add_task(task);
    pid as isize
}

/// Set the scheduling priority of the current process (>= 2 is valid).
pub fn sys_set_priority(prio: isize) -> isize {
    trace!("kernel:pid[{}] sys_set_priority {}", current_task().unwrap().pid.0, prio);
    if prio < 2 {
        return -1;
    }
    current_task()
        .unwrap()
        .inner_exclusive_access()
        .priority = prio as usize;
    prio
}
