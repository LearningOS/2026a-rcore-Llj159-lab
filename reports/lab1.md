# 实验报告：多道程序与分时多任务（ch3 / lab1）

## 一、实验目标

在 rCore 第三章的批处理内核基础上，实现多道程序与分时多任务：

1. 为应用建立任务控制块（TCB），记录任务状态和上下文；
2. 通过 `__switch` 汇编例程在任务间保存/恢复上下文，实现协作式让出（`sys_yield`）、退出（`sys_exit`）以及基于时钟中断的抢占式轮转调度；
3. 实现系统调用追踪 `sys_trace`（TraceRequest = Read / Write / Syscall），为后续实验提供观测用户态内存与系统调用行为的手段。

## 二、关键设计与实现

### 1. 任务管理

`TaskControlBlock` 包含 `task_status`、`task_cx` 以及本次实验新增的 `syscall_count: [usize; 5]`（按 `syscall_slot()` 将 5 个受追踪的系统调用号映射到紧凑槽位：write/exit/yield/get_time/trace）。`TaskManager.inner` 用 `UPSafeCell` 包住任务数组与 `current_task`，保证在关闭中断的单核环境下互斥访问：

- `run_first_task`：将 0 号任务置为 `Running`，`__switch` 切入其上下文；
- `suspend_current_and_run_next`：当前任务置为 `Ready` 后寻找下一个 `Ready` 任务；
- `exit_current_and_run_next`：当前任务置为 `Exited` 后切换；无就绪任务时内核结束运行；
- `find_next_task`：从 `current_task + 1` 开始环形扫描，形成 round-robin 调度。

时钟中断在 `trap_handler` 中调用 `suspend_current_and_run_next`，使长时间占用 CPU 的应用被强制让出，达到分时效果。

### 2. sys_trace 实现

用户库 `user_lib` 通过 `syscall(SYSCALL_TRACE, [request, id, data])` 传入三种请求：

| request | 值 | 语义 | 返回值 |
| --- | --- | --- | --- |
| `TraceRequest::Read` | 0 | 从用户地址 `id` 读取 1 字节 | 字节值；空指针返回 -1 |
| `TraceRequest::Write` | 1 | 向用户地址 `id` 写入 `data as u8` | 0；空指针返回 -1 |
| `TraceRequest::Syscall` | 2 | 查询当前任务对 `id` 号系统调用的累计次数 | 调用次数；id 越界返回 -1 |

核心实现要点：

- 计数统一记录在 `syscall()` 分发入口：每次进入系统调用先调用 `crate::task::record_syscall(syscall_id)`，因此 `sys_trace` 自身的调用也被计入 `SYSCALL_TRACE`，这与 `ch3_trace` 中 `count_syscall(SYSCALL_TRACE)` 期望返回 2、7 的行为一致；
- 计数按任务存放在各自 TCB 的 5 槽 `syscall_count` 数组中，多道程序交替执行时不会相互污染；
- 第三章尚未引入地址空间与页表，内核与应用共享同一物理地址空间，因此 Read/Write 通过 `core::ptr::read_volatile` / `write_volatile` 直接访问用户指针，避免编译器优化并保证写入对应用可见。

## 三、编译与测试

使用课程固定环境 `nightly-2024-05-02`、`riscv64gc-unknown-none-elf` 与 QEMU 8.2.2，运行官方检查器：

```sh
python3 .github/scripts/rcore_grade.py   # CHAPTER=ch3
```

检查器以 `BASE=2` 构建 ch2/ch3 基础与进阶测试程序，启动 QEMU 运行内核，并用 `check/ch3.py`、`check/ch2b.py` 校验输出。修复前 `ch3_trace` 因 `sys_trace` 恒返回 -1 触发断言失败，检查为 `5/7`；补全实现后 `ch3_trace` 输出 `string from task trace test` 与 `Test trace OK!`，检查达到 `7/7`，同时 `ch2b` 的 4 项基础断言全部保持通过。

## 四、遇到的问题与收获

- **计数时机**：若只在 `sys_trace` 内部递增 `SYSCALL_TRACE`，查询结果会比测试期望少 1；将计数放在系统调用统一入口后语义自洽。
- **每任务独立计数**：初版容易写成全局静态数组，在多道程序调度下会串扰，放入 TCB 后隔离清晰。
- **volatile 访问**：读写用户变量必须防止被优化掉，且要考虑应用后续 `read_volatile` 能立即看到写入结果。
- **内核启动栈限制**：初版在 TCB 中直接放入 `[usize; 512]` 计数表，使 `TaskManagerInner` 达到约 66KB，在仅 64KB 的 `boot_stack` 上构造该数组时发生栈溢出，踩坏相邻 `.bss` 数据，表现为时钟读数恒为 0、测试超时；改为 5 槽紧凑映射后恢复正常，测试达到 7/7。这也提醒了 bare-metal 内核中大对象构造对启动栈的约束。
- 通过本章实践，理解了从批处理到分时多任务的过渡：上下文切换提供并发的底层能力，时钟中断提供抢占，系统调用接口则是内核向用户暴露状态观测与控制能力的边界。
