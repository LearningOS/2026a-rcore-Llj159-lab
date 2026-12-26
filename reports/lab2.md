# 实验报告：地址空间（ch4 / lab2）

## 一、实验目标

在 ch3 分时多任务内核上引入 SV39 三级页表，为每个任务建立独立地址空间，并实现与虚拟内存相关的系统调用：

1. `sys_get_time`：通过页表安全写入用户态 `TimeVal`（可能跨两个虚拟页）；
2. `sys_trace`：Read/Write 用户地址单字节、查询当前任务系统调用次数，必须遵循页表权限；
3. `sys_mmap` / `sys_munmap`：按请求建立与解除用户态帧映射，正确处理权限、对齐、重叠与回收。

## 二、关键设计与实现

### 1. 地址空间与映射管理

`TaskControlBlock` 持有 `MemorySet`（包含根页表 `PageTable` 和 `Vec<MapArea>`）；应用通过 ELF 加载建立代码/数据段映射，并映射 trampoline、trap context、用户栈与内核栈；进入/退出用户态时通过 `satp` 切换页表，`trap.S` 的 trampoline 保证切换过程中指令与 TrapContext 地址不变。

在 `MemorySet` 中新增三个接口：

- `insert_mmap(start_va, end_va, permission)`：用 VPN 区间 `[start.floor(), end.ceil())` 与现有所有 `MapArea` 做重叠检测；无冲突则 `push(MapArea::new(..., MapType::Framed, permission), None)` 分配物理帧并建立映射；
- `remove_mmap(start_va, end_va)`：仅当存在起止 VPN 完全一致的 `MapArea` 时解除映射并将其从 `areas` 移除；`MapArea` 析构时释放其中的 `FrameTracker` 物理帧；
- `user_access_ptr(vaddr, write)`：查询对应 VPN 的 PTE，要求 `V` 与 `U` 置位，并根据读/写请求检查 `R`/`W` 位，返回物理页内对应字节的内核可访问指针。

### 2. 系统调用实现

| 系统调用 | 参数校验 | 核心逻辑 |
| --- | --- | --- |
| `sys_mmap(start, len, prot)` | `start` 4KB 对齐、`len > 0`、`1 <= prot <= 7`、地址不溢出 | 权限为 `MapPermission::U \| ((prot << 1) as MapPermission)`，`prot` 的 R/W/X 位恰好对应 PTE 的 R/W/X 位；调用 `insert_mmap`，失败返回 -1 |
| `sys_munmap(start, len)` | `start` 对齐、`len > 0`、地址不溢出 | 调用 `remove_mmap` 精确匹配区域；起止不匹配返回 -1 |
| `sys_get_time(ts, _tz)` | 逐字节校验 16 字节用户区间可写 | 将 `sec`、`usec` 以 `to_ne_bytes()` 分两页写入，避免 `TimeVal` 跨越页边界时的越界访问 |
| `sys_trace(request, id, data)` | 逐字节校验 `V/U/R` 或 `V/U/W` | `Read` 读 1 字节（失败 -1）；`Write` 写 1 字节并返回 0（失败 -1）；`Syscall` 返回当前任务对应系统调用累计次数 |

`syscall()` 入口按紧凑槽位对每个任务独立递增 `syscall_count`，包括 `sys_trace` 自身，保证计数语义与 ch3 一致。所有用户指针访问都先做全范围权限预检，再以 `write_volatile`/`read_volatile` 执行，避免部分写入与编译器优化带来的问题。

需要注意 RISC-V 中 `W=1, R=0` 属于非法 PTE 组合，因此 `prot=2` 的映射会在用户读写时触发访存异常并被内核终止，符合测试用例 `ch4_mmap2` 的预期。

## 三、编译与测试

在 `nightly-2024-05-02` + QEMU 8.2.2 环境运行官方检查器（`CHAPTER=ch4`）：

- `ch4_mmap0`：读写已映射的 RW 区域，输出 `Test 04_1 OK!`；
- `ch4_mmap1` / `ch4_mmap2`：只读映射写入、非法 R/W 组合读取均触发访存异常被杀，未输出失败标记；
- `ch4_mmap3`：未对齐、重叠、`prot=0`、`prot>7` 均返回 -1；
- `ch4_unmap` / `ch4_unmap2`：精确解除与重建映射、错误 `munmap` 返回 -1；
- `ch4_trace1`：`trace_read`/`trace_write` 对合法栈地址、内核地址 `0x80200000`、非法高地址及只读 mmap 区域的行为均正确；
- 同时保留 ch2b/ch3/ch4b 全部回归测试。

最终检查输出 `Test passed: 16/16`，`reports/lab1.md` 与 `reports/lab2.md` 均已就位。

## 四、遇到的问题与收获

- `VirtAddr` 在本章地址类型中提供 `floor()`/`ceil()` 而非 `vpn()`，通过页表翻译要写 `VirtAddr::from(vaddr).floor()`。
- `MapArea::new` 内部已对结束地址向上取整，因此 `mmap(start - len, len + 1, prot)` 实际覆盖两个页面；重叠检测也必须使用相同的向上取整 VPN 区间，否则误判。
- 严格维护 PTE 权限检查非常重要：若 `sys_trace` 像 ch3 一样直接解引用用户指针，会绕过 MMU，导致 `ch4_trace1` 中对只读映射的写入和内核地址的访问无法返回 -1。
- 通过本章理解了从"所有任务共享物理地址空间"到"每任务独立 SV39 地址空间"的跃迁，以及 mmap/munmap 的帧生命周期管理。
