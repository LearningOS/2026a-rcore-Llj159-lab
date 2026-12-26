# 实验 5：同步原语与死锁检测（ch8）

## 1. 实验目标

在 rCore-Tutorial 的进程/线程模型之上实现 `sys_enable_deadlock_detect`，使内核能够在用户主动开启检测后，发现线程因竞争互斥锁与信号量形成的循环等待，并向触发阻塞的系统调用返回 `-0xdead`，从而避免系统整体挂起；同时保证不存在死锁的场景不被误判。

## 2. 关键数据结构设计

1. `ProcessControlBlockInner` 新增 `deadlock_detect: bool`，由 `sys_enable_deadlock_detect(enabled)` 设置并在 `fork` 时继承给子进程。
2. `MutexBlockingInner` 新增 `holder: Option<usize>`，记录当前持有阻塞互斥锁的线程 tid；`unlock` 时若等待队列非空，则直接将锁转交给队首线程并更新 `holder`，保持 `locked == true`。
3. `SemaphoreInner` 新增 `holders: Vec<usize>`，以可重入列表记录当前已获得资源的线程 tid（支持计数信号量与不同线程执行 `up` 的语义）。`up` 时若 `count <= 0` 且有等待者，则把一个 holder 名额转移给被唤醒线程，保证 `available = max(count, 0)` 与 `holders.len()` 的分配账目一致。
4. `Mutex` trait 增加 `resource_state(&self) -> ResourceState`，`Semaphore` 提供同名方法；`ResourceState { available, holders, waiters }` 为死锁检测器提供统一资源快照，其中 `waiters` 由等待队列中各任务的 tid 组成。

## 3. 死锁检测算法

`sync/deadlock.rs::deadlock_detect` 先快照当前进程的所有互斥锁、信号量以及存活线程 tid（跳过 `res == None` 的已退出线程），构造 `Allocation[i][r]`（线程 i 持有资源 r 的份数）与 `Need[i][r]`（线程 i 在资源 r 的等待队列中出现的次数），然后执行资源分配图约简（银行家安全性检查）：

- `work[r] = max(available[r], 0)`，`finish[i] = false`；
- 反复寻找满足 `Need[i][*] <= work[*]` 的未完成线程，令其 `finish[i] = true` 并释放 `work += Allocation[i][*]`；
- 若无法继续约简，则存在未完成且 `Need` 非零的阻塞线程，返回 `true`（检测到死锁）。

阻塞前先把当前任务加入对应资源的 `wait_queue`，再调用 `detect_if_enabled()`；若判定死锁，则将当前任务从等待队列撤回、恢复信号量 `count` 并返回 `-0xdead`，否则调用 `block_current_and_run_next()`。

## 4. 调试与修正记录

- **UPSafeCell 重复借用**：最初在仍持有互斥锁/信号量 `inner.exclusive_access()` 时调用检测，而检测会读取同一资源的 `resource_state()`，触发 `already borrowed: BorrowMutError` 内核 panic。修正为先 `drop(inner)` 再检测，检测后按需重新借用并撤回等待项。
- **`sys_get_time` 未实现导致用户态 `sleep()` 死循环**：用户库 `sleep()` 基于 `get_time()` 自旋等待，ch8 模板将 `sys_get_time` 置为返回 -1，导致 `ch8_deadlock_sem1/sem2` 主线程永远无法到达唤醒屏障的 `semaphore_up`。补全 `sys_get_time`（通过 `get_time_us()` 写入 `TimeVal` 的 `sec`/`usec`）后解决。
- **误判风险**：屏障信号量等“临时等待”在检测时因其他线程尚未请求后续资源而仍可约简，算法正确返回无死锁；`ch8_deadlock_sem2` 验证了这一点。

## 5. 验证结果

- `ch8_deadlock_mutex1`：同一线程重复加锁阻塞互斥锁，第二次 `mutex_lock` 返回 `-0xdead`，打印 `deadlock test mutex 1 OK!`。
- `ch8_deadlock_sem1`：三线程循环等待（1→sem1、2→sem3、3→sem2），检测到死锁并返回 `-0xdead`，至少一个子线程非零退出，打印 `deadlock test semaphore 1 OK!`。
- `ch8_deadlock_sem2`：无死锁场景，所有子线程正常退出，打印 `deadlock test semaphore 2 OK!`。
- 官方检查器 `make test CHAPTER=8`：25/25 全部通过，lab1~lab5 报告齐全。
