# 实验报告：文件系统与 I/O（ch6 / lab4）

## 一、实验目标

在 ch5 进程模型上接入基于 easy-fs 的简单文件系统与 VirtIO 块设备，完成文件与目录相关系统调用：

1. 扩展 easy-fs 支持硬链接（`link` / `unlink`）与 inode 链接计数 `nlink`；
2. 实现 `sys_fstat`、`sys_linkat`、`sys_unlinkat`；
3. 将 `sys_exec` / `sys_spawn` 的应用加载来源由静态打包数据切换为文件系统；
4. 适配 `sys_get_time`、`sys_mmap`、`sys_munmap`、`sys_set_priority` 到含文件描述符表的进程结构。

## 二、关键设计与实现

### 1. easy-fs 硬链接扩展

- `DiskInode` 新增 `nlink: u32` 字段，在 `initialize` 时初始化为 1，并提供 `inc_nlink` / `dec_nlink`；
- `Inode` 增加 `inode_id`、`is_dir`、`is_file`、`get_nlink`、`link`、`unlink` 接口；
- `link(name, target)`：确认目录项不存在后，先 `target.inc_nlink()`，再在目录中追加 `DirEntry::new(name, target.inode_id())`；
- `unlink(name)`：定位目录项并将其清零（空名不会匹配任何查找），随后 `target.dec_nlink()`；仅当 `nlink` 降为 0 时，回收数据块并调用 `EasyFileSystem::dealloc_inode` 释放 inode 位图位；
- `find_inode_id` 跳过空名目录项，避免已删除项被误匹配。

`File` trait 新增 `stat(&self) -> Stat`，`OSInode` 返回真实的 `dev/ino/mode/nlink`，`Stdin`/`Stdout` 返回默认值。

### 2. 系统调用

| 系统调用 | 实现要点 |
| --- | --- |
| `sys_fstat(fd, st)` | 从 `fd_table` 取文件并调用 `file.stat()`，通过 `translated_byte_buffer` 分段写回用户 `Stat`，支持跨页 |
| `sys_linkat(old, new)` | 逐字节读取用户路径字符串，`root_inode().find(old)` 后 `root_inode().link(new, &target)` |
| `sys_unlinkat(name)` | 调用 `root_inode().unlink(name)` |
| `sys_exec` / `sys_spawn` | 通过 `open_file(path, RDONLY).read_all()` 从磁盘读取应用 ELF，再替换地址空间或创建新进程 |

### 3. 性能调优

批量 `open/write/unlink` 测试（`ch6_file3`）在 30 秒 QEMU 超时内未能完成，主要瓶颈是块缓存抖动与释放块时的逐块清零：

- 将 `BLOCK_CACHE_SIZE` 从 16 提升到 256，使 inode、间接块与目录项在连续读写中保持驻留，显著减少 virtio-blk 读改写次数；
- `EasyFileSystem::dealloc_data` 仅释放数据位图，不再对每个释放块执行读-清零-写回。由于新文件在写入前已设定精确 `size` 且只读写该范围内数据，不残留旧数据可见性问题。

优化后 `ch6_file3` 在限定时间内完成 10 轮大文件写入与删除，全部 31 项检查通过。

## 三、编译与测试

官方检查器（`CHAPTER=ch6`）会在 `easy-fs-fuse` 中重新打包所有用户程序到 `fs.img`，并以 VirtIO 磁盘启动内核。`check/ch6.py` 结果：

- `ch6_file0`：文件创建、写入、关闭、重开与读取一致；
- `ch6_file1`：`fstat` 返回 `StatMode::FILE` 且 `nlink == 1`；
- `ch6_file2`：`link` 多次后 `nlink` 递增到 4，`unlink` 后递减，仍可通过硬链接读到原内容且 `dev/ino` 一致；
- `ch6_file3`：大规模 open/unlink 循环通过；
- ch2b/ch3/ch4/ch5 与 `ch6b` 全部回归测试通过。

最终 `Test passed: 31/31`，报告 `lab1.md` ~ `lab4.md` 齐全。

## 四、遇到的问题与收获

- `StatMode` 基于 bitflags 1.3，不自动实现 `Default`，因此为 `Stat` 手写 `Default` 实现而非 derive。
- `os/src/main.rs` 启用了 `#![deny(missing_docs)]`，直接 `pub use ROOT_INODE` 会让 `lazy_static!` 生成的隐藏结构体触发文档缺失错误；改为在 `fs` 模块提供有文档的 `root_inode()` 访问函数。
- `easy-fs` 的 `DiskInode` 布局同时被内核与 `easy-fs-fuse` 使用，新增 `nlink` 后两端同步重编译，磁盘镜像格式保持一致。
- 本章将进程的文件描述符表、easy-fs 的目录项/硬链接与 VirtIO 块驱动贯通，形成了完整的"系统调用 → 文件抽象 → 索引节点 → 块缓存 → 块设备"I/O 链路。
