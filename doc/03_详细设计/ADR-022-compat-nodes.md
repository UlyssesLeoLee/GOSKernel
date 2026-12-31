# ADR-022：用兼容节点运行 Linux 与 Windows 程序

| 项目 | 内容 |
|---|---|
| 所属阶段 | 03・详细设计（ADR） |
| 状态 | 已实现，待评审 |
| 基线日期 | 2026-12-31 |

## 一、要解决的问题

GOS 要作为沙盒，直接运行现成的 Linux 与 Windows 程序，不修改也不重新编译它们。程序必须遵守 `RULE_GRAPH_PRIME.md`：每个运行中的程序是节点，它拥有的权利是边。

## 二、图中的样子

插件 `K_COMPAT` 有三个固定节点：

| 节点 | 地址 | 含义 |
|---|---|---|
| `compat.linux` | 6.12.0.0 | Linux 兼容节点 |
| `compat.windows` | 6.12.1.0 | Windows 兼容节点 |
| `compat.console` | 6.12.2.0 | 程序的终端 |

每个运行中的程序另有一个节点：

| 边 | 含义 |
|---|---|
| `程序 -[Use]-> compat.linux / compat.windows` | 它看到的是哪个系统 |
| `程序 -[Call]-> compat.console` | 它的终端 |
| `程序 -[Mount]-> files.store` | 它能访问文件。拆掉这条边，这个终端里的程序立即失去文件访问权 |
| `父程序 -[Link]-> 子程序` | 谁启动了谁 |
| `input.focus -[Use]-> compat.console` | 键盘正连到程序 |

- 启动程序时，桌面先向兼容节点发 `Spawn` 信号，得到处理后才启动。
- 对程序节点发 `Terminate` 信号会请程序退出；`kill` 使节点故障，程序立即结束。
- 运行时不能删除节点，所以程序结束后节点留着给下一个程序用，最多 24 个。

## 三、分层

| 部分 | 职责 |
|---|---|
| `crates/gos-compat` | 与硬件无关：加载 ELF 与 PE、Linux 系统调用、Win32 与 C 运行库、异常处理、进程、管道、终端 |
| `crates/k-compat` | 每个程序一套页表、进出 ring 3、时钟、程序节点、共享文件夹设备 |
| `crates/k-desk/src/programs.rs` | 把文件图与共享文件夹交给程序，把终端交给桌面 |
| `crates/gos-desk/src/apps.rs` | 程序列表与终端窗口 |
| `tools/gos-vm/src/share.rs` | 宿主机一侧的只读共享文件夹 |

Windows 程序调用的 DLL 函数由 `gos-compat` 自己实现，不含微软的文件。程序自带的 DLL 照常加载。

主循环每画一帧，程序至少得到与这一帧相同的时间，因此绘制再慢程序也会前进。时间以 120 Hz 节拍为准，TSC 只用于节拍之内。

## 四、隔离

- 程序在 ring 3 运行，只能看到自己的地址空间；没有端口、中断和内核内存的访问权。
- 可以读文件，但只能写自己的主目录。共享文件夹对 GOS 只读，路径不能离开该文件夹。
- 没有网络。
- 内存不足时只结束占用内存的程序。最多同时 16 个进程、128 个线程、8 个终端。

## 五、能运行什么

| 类型 | 情况 |
|---|---|
| Linux x86_64 静态链接程序 | 支持。已测 C、Rust、Go 和 busybox（含 shell、管道、vi） |
| Linux 动态链接程序 | 需要把它的解释器和库放进 `apps/lib` 或 `apps/lib64` |
| Windows x86_64 命令行程序 | 支持。已测 C、C++（含异常与 DLL）、Rust、Go |
| 使用 AVX、AVX2 的程序（x86-64-v3） | CPU 有 AVX 时支持；AVX-512 不对程序开放 |
| 图形界面程序 | 不支持 |
| 需要网络的程序 | 不支持 |
| 32 位程序、.NET 程序 | 不支持 |
| Windows 内存映射文件 | 不支持 |

程序用到没有实现的 Windows 函数时，终端会写出函数名，便于补充。

## 六、验证

- `host-tests/gos-compat-harness` 用本机编译器编译真实程序，在沙盒里运行并核对输出；还用随机损坏的程序检查加载器。
- 内核启动时自检：各运行一个最小的 Linux 与 Windows 程序，串口输出 `compat probe: PASS`。
- CI 在 KVM 上启动真实内核并运行同一源码的 Linux 与 Windows 版本。
