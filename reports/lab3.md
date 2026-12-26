# 实验报告：进程管理（ch5 / lab3）

## 一、实验目标

在 ch4 地址空间的基础上引入进程概念，由 `TaskControlBlock` + `Arc` 管理进程生命周期，完成：

1. 进程创建与替换：`fork`、`exec`、以及本实验要求实现的 `spawn`；
2. 进程等待与回收：`waitpid` 检查僵尸子进程、回写退出码并释放 PCB；
3. 进程优先级接口 `set_priority`；
4. 将 ch4 的 `get_time`、`mmap`、`munmap` 适配到基于 `Arc<TaskControlBlock>` 的进程模型。

## 二、关键设计与实现

### 1. 进程控制块与调度框架

`TaskControlBlock` 分为不可变部分（`pid: PidHandle`、`kernel_stack: KernelStack`）和由 `UPSafeCell` 保护的可变 `TaskControlBlockInner`（地址空间 `memory_set`、trap context 物理页号、任务上下文、状态、父子关系 `parent/children`、`exit_code`、堆边界与本次新增的 `priority`）。

`Processor` 记录当前占用 CPU 的 `Option<Arc<TaskControlBlock>>`；`TaskManager` 维护就绪队列 `VecDeque<Arc<TaskControlBlock>>`。进程切换时，先 `take_current_task()` 取回当前进程并压回就绪队列（或唤醒/回收），再从就绪队列 `fetch_task()` 选出下一个进程，切换 `satp` 与内核栈，经由 trampoline 返回用户态。

### 2. sys_spawn 实现

与 `fork + exec` 不同，`spawn` 直接根据应用名从内核已打包的 ELF 数据创建一个全新进程，避免复制父进程地址空间：

1. 通过当前进程页表逐字节读取以 `\0` 结尾的应用名（限制长度 ≤ 64，任何不可读字节返回 -1）；
2. 用 `get_app_data_by_name()` 在应用列表中定位 ELF，未找到返回 -1；
3. 调用 `TaskControlBlock::new(elf)` 分配新 PID、内核栈与独立地址空间，初始化 TrapContext；
4. 设置新进程的 `parent = Some(Arc::downgrade(&parent))`，把新进程 `Arc` 加入父进程 `children`，再 `add_task()` 放入就绪队列；
5. 返回子进程 PID。

父子关系通过 `Weak` + `Arc` 表达：父进程持有子进程强引用直到 `waitpid` 回收，子进程只弱引用父进程，避免引用环导致内存泄漏。

### 3. sys_set_priority 与内存相关系统调用

- `sys_set_priority(prio)`：仅 `prio >= 2` 为合法优先级，写入当前进程 `TaskControlBlockInner.priority` 并返回 `prio`；否则返回 -1。当前模板使用 FIFO 就绪队列，优先级字段为 stride 等优先级调度策略提供扩展点。
- `sys_get_time` / `sys_mmap` / `sys_munmap`：沿用 ch4 的页权限校验与区间重叠检测逻辑；通过 `current_task().unwrap().inner_exclusive_access().memory_set` 访问进程私有地址空间，保证多进程之间映射互不干扰。`get_time` 仍按字节写入，天然支持跨页 `TimeVal`。

## 三、编译与测试

在 `nightly-2024-05-02` + QEMU 8.2.2 下运行官方检查器（`CHAPTER=ch5`），`check/ch5.py` 检查结果：

- `ch5_spawn0`：连续 spawn 40 个 `ch5_getpid` 子进程并逐一 wait，输出 `Test spawn0 OK!`；
- `ch5_spawn1`：验证 `wait`/`waitpid` 返回指定子进程 PID 与正确退出码，输出 `Test wait OK!`、`Test waitpid OK!`；
- `ch5_setprio`：合法值（10、`isize::MAX`）返回原值，非法值（0、1、-10）返回 -1，输出 `Test set_priority OK!`；
- ch2b/ch3/ch4 与 fork/exec 回归测试全部保持通过。

最终 `Test passed: 15/15`，报告 `lab1.md` ~ `lab3.md` 齐全。

## 四、遇到的问题与收获

- `spawn` 的路径字符串位于用户地址空间，必须按当前进程页表逐字节读取直到 `\0`；直接当作内核指针访问会在开启 MMU 后触发访存异常。
- `waitpid` 中回收子进程要求 `Arc::strong_count(&child) == 1`，因此 `spawn` 必须把子进程加入 `parent.children` 且不能在其他长期结构中额外持强引用。
- 将 ch4 的 `sys_mmap` 逻辑移植到 ch5 时，需要通过 `Arc<TCB>` 的 `inner_exclusive_access()` 获取 `memory_set`，而不能像 ch4 那样直接访问全局 `TaskManager` 数组。
- 本章把"任务"升级为"进程"：独立的地址空间、PID、父子关系与退出码回收共同构成了完整的进程抽象。
