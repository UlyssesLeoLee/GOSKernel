# Phase 1 Spec — 第一个真实用户态进程端到端跑通

> 状态：**A-I 全部完成**（H 现场决定不做，记录见该节；其余 8 项均落地并验证) · 日期：2026-08-13 · 配套：[ADR-019](../../doc/03_详细设计/ADR-019-posix-process-graph-native-semantics.md)（§五 1-7 项机制已全部落地并探针验证，本文档是"接入真实调用路径"的实现规格）、[2026-08-11 V3 重定基](2026-08-11-v3-posix-process-line-design.md)

## 目标

ADR-019 §五的六项机制（loader 复用、`ModuleEntryPoint::Loaded` 类型、ring3 派发（函数指针间接调用）、`fork_process` 能力边克隆、`k_vmm` CoW、`sigaction`/`sigprocmask`）本次会话全部落地并用**独立探针**证明可行——但探针故意绕开了真实调用路径（`install_module`/`start_module` 生命周期、`Privilege::User` 门禁、`fork_process` 产生的子节点没有域）。本阶段把它们接成一条真实可用的路径：**一个仓库外构造的 ELF 模块，走 `install_module` → `start_module` 正常生命周期，真正在隔离域的 ring3 里运行**。

不做：真实文件系统装载（F.5 未完成，模块镜像仍是内嵌字节，见"范围外"）、完整 POSIX `execve()` 语义（替换一个*正在运行*进程的镜像——这是本阶段之后的下一步，不是本阶段的门槛）、`gpm` 真实安装路径（V3.4，依赖本阶段但不在本阶段内）。

## 背景：为什么探针能跑但真实路径不能

`loader_probe.rs`（§五-4）证明"loader → 隔离域 → ring3"链路可行，但**没有经过 `ModuleDescriptor`**——它直接用 `k_vmm::create_isolated_address_space` + `map_module_segments` + `ring3_probe::enter_ring3` 手工拼出一次性验证，全程不碰 `Supervisor::install_module`。真实路径要用 `ModuleDescriptor`，这暴露一个此前没写出来的真实缺口：

**`gos_loader::gosmod::LoadedModule` 解析出的入口不是 `ModuleEntryPoint::Loaded` 要的东西。** 现有 `LoadedModule` 通过 `.dynsym` 符号表解析 `module_init`/`module_event`/`module_stop` 三个偏移量（B.4.6.3 阶段的设计，服务于"外来模块=响应式插件"模型，和 23 个 builtin 的 `NodeExecutorVTable` 同构）。但 ADR-019 是 POSIX-native 单一入口模型（一个 `main`，同步运行，靠 syscall 与内核交互），这条边界从未被显式决定过——`ParsedElf.entry_offset` 其实已经读出了 ELF 头的真实 `e_entry`（[gos-loader/src/elf.rs:147](../../crates/gos-loader/src/elf.rs:147)），只是 `load_etdyn` 内部读完就丢，从没放进 `LoadedModule` 返回值。

第二个缺口：`ModuleDescriptor.segments: &'static [ModuleImageSegment]` 要求 `'static` 生命周期——为 23 个编译期常量 builtin 设计的形状。运行时解析出来的 `LoadedModule.segments: [LoadSegment; 8]` 是一个栈上定长数组，没有天然的 `'static` 引用。且 `ModuleImageSegment` 比 `LoadSegment` 多一个 `kind: ModuleSegmentKind` 字段（核对后确认这个字段在全仓库没有任何消费方，是可以安全推断的装饰性字段，不是阻塞点）。

## 设计

### A. `gos-loader`：暴露 ELF 入口点（小改动）

`LoadedModule` 新增一个字段：

```rust
pub struct LoadedModule {
    pub entry_offset: u64,  // 新增 —— 来自 ParsedElf.entry_offset (e_entry)，POSIX-native 单入口
    pub module_init_offset: Option<u64>,   // 保留，B.4.6.3 插件模型仍可能用到
    pub module_event_offset: Option<u64>,
    pub module_stop_offset: Option<u64>,
    ...
}
```

`load_etdyn` 里已经拿到 `parsed.entry_offset`（第 109 行 `parse_elf` 的返回值），照抄一份进 `LoadedModule` 构造即可，零解析逻辑变化。Host 测试：断言合成 ELF 的 `entry_offset` 往返正确（复用已有的 `gosmod_load_etdyn_pipelines_relocs_and_symbols` 测试夹具，加一个字段断言）。

### B. 段类型桥接 + 静态存储池

新增转换函数（放 `gos-supervisor`，因为只有它同时认识两种类型）：

```rust
fn load_segment_to_image_segment(seg: &LoadSegment) -> ModuleImageSegment {
    let (r, w, x) = seg.perms();
    let kind = if x { ModuleSegmentKind::Text }
               else if w { ModuleSegmentKind::Data }
               else { ModuleSegmentKind::Rodata };
    let _ = r; // 每段至少可读，ELF 规范保证，不需要额外判断
    ModuleImageSegment {
        kind, virt_addr: seg.virt_addr, mem_len: seg.mem_len,
        file_offset: seg.file_offset, file_len: seg.file_len,
        flags: seg.flags as u64,
    }
}
```

存储池——和 `MAX_NODES`/`MAX_COW_FRAMES` 同一种"定长数组 + 线性扫描"风格，不引入堆分配：

```rust
const MAX_LOADED_MODULES: usize = 8;  // 与 gos_loader::gosmod::MAX_LOAD_SEGMENTS 呼应量级
static SEGMENT_POOL: Mutex<[[ModuleImageSegment; MAX_LOAD_SEGMENTS]; MAX_LOADED_MODULES]> = ...;
static SEGMENT_POOL_USED: Mutex<[bool; MAX_LOADED_MODULES]> = ...;

/// 把段数组写入池里一个空槽，返回一个真正 'static 的切片引用。
/// 池条目从不释放（模块卸载不回收槽位）——这是一个真实的、
/// 记录在案的上限，不是占位符：8 个并发已加载模块对本阶段验证
/// 足够，真实数量需求出现后再扩容或换成引用计数回收。
fn lease_segment_slot(segs: &[ModuleImageSegment]) -> Result<&'static [ModuleImageSegment], &'static str>
```

### C. `gos-supervisor::install_loaded_module`

新增公开入口，和现有 `install_module(descriptor: ModuleDescriptor)` 并列：

```rust
pub fn install_loaded_module(image_bytes: &[u8]) -> Result<ModuleHandle, SupervisorError> {
    // 1. gos_loader::elf::parse + load_etdyn 到一块内部暂存 image buffer
    // 2. load_segment_to_image_segment 逐段转换 + lease_segment_slot
    // 3. 组装 ModuleDescriptor { image_format: ElfShared, entry: ModuleEntryPoint::Loaded { entry_offset }, flags: MODULE_FLAG_USER, segments, .. }
    // 4. SUPERVISOR.lock().install_descriptor(descriptor)
}
```

`image_bytes` 的来源在本阶段是内嵌字节（`include_bytes!` 或 boot 时构造的合成 ELF，与 `loader_probe.rs` 同一手法，只是这次通过真实生命周期而非探针直调）——真实文件系统装载是 V3.4 的范围，不在本阶段。

### D. `map_module` 的 Loaded 分支

现有 `map_module`（[gos-supervisor/src/lib.rs:1308](../../crates/gos-supervisor/src/lib.rs:1308)）调 `build_domain` 后直接结束——`build_domain`/`create_isolated_address_space` 只给镜像窗口整块映射，不区分段权限（§五-4 已发现并留给"真实安装路径"的缺口，现在补上）：

```rust
fn map_module(&mut self, handle: ModuleHandle) -> Result<(), SupervisorError> {
    ...
    self.modules[slot].domain = self.build_domain(source)?;
    if let ModuleSource::Descriptor(d) = source {
        if !d.segments.is_empty() {
            // 逐段重新映射镜像窗口，覆盖 build_domain 的整块映射
            // （复用 k_vmm::map_module_segments，§五-4 已证明可靠）
        }
    }
    ...
}
```

### E. 打开 `Privilege::User` 门禁

[gos-supervisor/src/lib.rs:1397](../../crates/gos-supervisor/src/lib.rs:1397) 现有的无条件拒绝改为：只有当 `ModuleEntryPoint` 是 `Native` 且 `Privilege::User` 同时成立时才拒绝（这个组合本来就没有意义——Ring0 编译进内核的函数指针没有理由整体当 ring3 代码跑）；`Loaded` + `User` 放行，落到 §五-5 已经接好的 `enter_loaded_module` → `ring3_enter_domain`。

### F. `fork_process` ↔ `k_vmm` 域桥接 —— 已完成（内存半边；可调度半边记录为后续范围）

落地方式和写这份规格时设想的不完全一样，记录一下现场决定：

**`fork_cow_range` 的 `virt_base` 参数是父子共用同一个数值**——它对父根和子根各查一次同一个 `va`，不是"父 va → 子 va"两个独立坐标。这意味着子域不能像 `build_domain` 正常路径那样用 `next_domain` 计数器铸造一段全新地址区间（那是"每个域系统级唯一 VA 窗口"的隔离惯例），而必须复用父域**完全相同**的 `image_base`/`stack_base` 数值——两个域各自有独立页表根（`root_table_phys` 依旧两两不同，隔离性不受影响），这和真实 Unix 进程惯例一致：不同进程的正文/栈按约定落在相同 VA，靠页表而不是地址本身分隔。为此新增了 `Supervisor::fork_domain(parent: &ModuleDomain) -> Result<ModuleDomain, SupervisorError>`，是 `build_domain` 的一个变体：镜像/栈窗口以 `len=0` 传给 `create_domain_root`（只占坑、不预填充，供后续 CoW 写入），IPC 窗口照常新分配（子进程不继承父进程的 IPC 端点，这不是"要不要拷贝内存"的问题）。`fork_cow_windows`（`gos-supervisor/src/lib.rs`）沿用 `create_domain_root`/`map_loaded_segments` 已有的三路 `cfg` 拆分（真实 `k_vmm` / host-testing 桩 / 无 feature 报错桩）对镜像+栈两个窗口调用 `k_vmm::fork_cow_range`。

**子节点↔ModuleRecord 绑定方式**（规格原文留白的点）：新增 `pub fn fork_module_domain(parent_module: ModuleHandle) -> Result<ModuleHandle, SupervisorError>`——对父模块的 `ModuleSource`（同一份镜像/段，未 `exec()` 前的 fork 本来就该跑同一个程序）再 `install_source` 出第二个 `ModuleRecord`，域用上面的 `fork_domain` 造。`fork_process`（图层）里新增一段 best-effort 桥接：若父 `NodeId` 的 `plugin_id`（`gos_runtime::plugin_id_for_node`）不是 `PROVISIONAL_PLUGIN_ID`（即真的被某个已装模块绑定过，`CycleRule` 故障路由已经在用这个 `PluginId`/`ModuleId` 字节相同的约定）就尝试 `fork_module_domain`；失败（模块没在跑、无隔离域、模块表满……)不让整个 `fork_process` 失败——图层 fork 已经成功，是这个函数对外的主承诺，域克隆是锦上添花,丢了不该拖累主路径。`fork_process_clones_use_and_call_edges_only` 这条既有测试的父节点是纯图节点（`PROVISIONAL_PLUGIN_ID`），验证了这条新增路径不影响原有行为。

**范围边界（诚实记录,不是留白)**：新子模块的生命周期状态落在 `Mapped`（域建好，没有实例）,不是 `Running`。原因不是懒省事——这个仓库目前哪里都没有"挂起的 ring3 寄存器上下文快照"这个概念（fork 返回点需要的 RIP/RSP/通用寄存器现场),没有这个,调度器压根没有地方可以把这个新 `ModuleHandle` 派进去执行,给它状态 `Running` 只会是一句谎言。让它可调度是一块单独的、明显更大的工作（大概率牵涉调度器/中断返回路径),不在"给 fork 接一个真域"这个任务的范围内。`SupervisorError::ForkCowShareFailed` 是新增的错误变体,对应 `fork_cow_windows` 内部失败(区别于子域根分配本身失败的 `DomainCreateFailed`)。

`host-tests/gos-supervisor-harness/tests/supervisor.rs` 新增两个测试：`fork_module_domain_clones_a_running_modules_isolated_domain`（直接调用,验证新 handle、`Mapped` 状态、`isolated_domains` 计数 +1、非 Running/未知 handle 干净拒绝）和 `fork_process_bridges_to_a_real_module_domain_when_parent_is_a_real_module`（验证 `fork_process` 的 best-effort 桥接真的触发了）。32/32（原 30 + 新增 2）通过；`gos-shadow-kernel-harness` 19/19、`cargo check --workspace`（真实内核 target）均无回归。

### G. CoW 接入真实 `#PF` 路径 —— 已完成，隔离 QEMU 验证通过

落地和规格原文写的一致：`k-idt::gos_trap_normalizer`（`frame.vector == TrapVector::PageFault as u64` 分支最前面）新增 `x86_64::registers::control::Cr3::read()` 读当前根 + `k_vmm::resolve_cow_write_fault(root_phys, cr2)` 一次尝试；`Ok(true)` 直接 `return`（此时 CR3 没变过，`#PF` 期间的地址一定就是触发那次的根，`iretq` 原样恢复到同一条触发指令重试）；`Ok(false)`/`Err` 原样落回现有逻辑。`k-idt` 新增 `k-vmm` 依赖（此前没有——`k-idt` 原本不知道 `k_vmm` 的存在，检查过没有反向依赖，不循环）。

**验证方式**：新增 `gos-kernel/src/real_cow_fault_probe.rs`，复用 `cow_probe.rs` 的父子域拓扑,但不再手动调用 `resolve_cow_write_fault`——切到子域 CR3 后直接对共享页做一次普通 `write_bytes`,让 CPU 自己抛出真实 `#PF`,走当前活着的 IDT 门。这是 `cow_probe.rs` 自己文档注释里明确留白的下一步（"Deliberately calls `resolve_cow_write_fault` directly instead of triggering a real `#PF`"）。按本会话一贯的纪律,在隔离 QEMU（独立 headless 实例,`-serial file:` 接 COM1,COM2/COM3 走 TCP 占位保持拓扑和 `xtask::run_interactive` 一致）里验证,不碰任何共享/实时会话。

**过程中一个真实发现（不是 k-idt 逻辑的问题）**：第一次跑,探针在"切到子域 CR3"之前就卡死——加了临时诊断打印（`k-idt` 侧一次性引入 `k-serial` 依赖打日志,`real_cow_fault_probe.rs` 里加 `raw_serial_println`）后定位到:连"即将写入"这条最早的诊断都没打出来,说明连子域都没建好。原因是我给这个新探针挑的地址 `0x0000_9000_0000_0000` 违反了 x86-64 规范地址约束——48 位分页下合法地址要求 bit 63:47 全 0 或全 1,`0x9` 这个最高 nibble 的最高位正好是 bit 47,设了它但 bit 48-63 仍是 0,不满足这个约束,第一次真正解引用就该 `#GP`（很可能在 `x86_64::VirtAddr::new` 内部触发,不是 `k_vmm`/`k-idt` 的锅）。所有既有探针占用的 PML4 高位 nibble 都在 `0x0`-`0x7`（`cow_probe`=0x4,`ring3_probe`/`loader_probe` 的 CODE_VADDR=0x6,`loader_probe` 的 DOMAIN_BASE=0x7,`ring3_indirect_probe`=0x3,`ring3_multidomain_probe`=0x5）——换成 `0x2`（未占用,同样在合法区间）后探针立刻正常跑通。这是我自己新探针的 bug,不是被验证代码的 bug,但值得记一笔：挑新 PML4 slot 时"nibble 必须落在 0x0-0x7"这个约束不是显然的,以后新增探针复用这份检查清单。

**结果**：修好地址后,隔离 QEMU 里全部 6 个既有启动探针 + 新探针共 7 个全部 PASS（`ring3 syscall trampoline` / `isolated-domain loader` / `fork-a copy-on-write`（直调版) / **`fork-a real #PF copy-on-write`（新,真实硬件 #PF 路径)** / `ring3 multi-domain` / `ring3 indirect-entry` / `real process install-and-run`),内核正常进入 steady-state 并稳定跑满 60+ 帧渲染循环无异常。诊断打印和临时 `k-serial` 依赖已移除,最终 diff 只保留真正的 fix（`k-idt` 的 `#PF` 分支 + 新探针文件,探针本身的诊断打印也已清理为和其它探针一致的"只在最后报 PASS/FAIL"风格)。

### H. CLOEXEC 属性字段 —— 尝试后撤回，维持原判

`gos_protocol::EdgeSpec` 新增 `pub cloexec: bool` 在结构体定义层面很小，但真正试着加了之后发现：全仓库 `grep "EdgeSpec {"` 命中 **209 个文件**，不是本 ADR 当初记录的 15 个——差距的主体是 117 个 `graph_topoN` host-test harness，每个都有自己的字面量构造点，不经过任何共享工厂函数。Rust 的字段新增没有"默认值"这回事，除非每个构造点都显式加 `..Default::default()`（今天没有一个这么写)，所以"新增一个末尾字段"在这里等价于"必须动 209 个文件"。这比 ADR §三原文估计的成本高一个数量级,原文那句"现在铺开只是让字段挂在那里,换 15 处 diff 换不来验证价值"的论证只会更成立,不会不成立——已撤回（`git checkout`），维持"字段与 exec 真正的消费逻辑（清空非 CLOEXEC 边）一起落地"这个原判,不在本阶段单独做。

### I. 故障注入 harness —— 已完成（2/3 类，第三类记录为范围外）

`gos-supervisor-harness` 新增两个测试 `install_loaded_module_rejects_truncated_elf` / `install_loaded_module_rejects_bad_magic`：分别构造一个短于 ELF 头（64 字节）的缓冲区和一个 magic 字节被破坏的 64 字节缓冲区，断言 `gos_supervisor::install_loaded_module` 干净返回 `Err(SupervisorError::ModuleRejected)`（`gos_loader::elf::parse` 早已对两种情况分别返回 `ElfError::TooSmall`/`BadMagic`，这里验证的是错误确实一路传播到 `install_loaded_module` 而不是被吞掉或引发 panic），并断言拒绝后 `snapshot().live_instances == 0`（没有状态泄漏）。

坏签名一类**在写这份规格前就已经存在**：`signature_gate_honours_security_policy`（[supervisor.rs:576](../../host-tests/gos-supervisor-harness/tests/supervisor.rs:576)）已经覆盖 `SecurityPolicy::RequireSigned` 下未签名模块被拒绝，以及 verifier 拒绝/接受两个分支——本阶段不需要再新增。

第三类"越权 syscall 走 ENOSYS"**不做**：`rust_syscall_handler`（[gos-kernel/src/ring3.rs:188](../../crates/gos-kernel/src/ring3.rs:188)）的 `_ => u64::MAX` 分支本来就已经实现且本会话未改动过它——真正的缺口不是行为，是"这个函数活在 `gos-kernel` 这个只有 `main.rs`（`#![no_std] #![no_main]`，无 `[lib]`）的二进制 crate 里"，全仓库其他所有 host-testable 逻辑（`gos-supervisor`/`gos-runtime`/`gos-loader`/`gos-sign`……）都活在能同时编译到 host 和 `x86_64-gos-kernel.json` 的库 crate 里，这是本仓库一贯的分层方式，`ring3.rs` 只是因为要挨着 `syscall_entry` 的裸汇编所以留在了内核二进制里。要让它 host-testable 需要给 `gos-kernel` 加一个 `[lib]` target 单纯为了导出一个测试用函数——这个改动比这个测试本身的价值大,且原规格写"host-test，无需 QEMU"这个假设没有先核实"这段代码host能不能编译"就写了下去。真要验证只能走 QEMU（构造一段发送越界 syscall 号的 ring3 shellcode，观察内核既不崩溃也不挂起），这个成本和本阶段"低风险、可并行"的定位不匹配，留到需要真正验证 syscall 边界安全性的场景（比如 §五-G 之后需要写更完整的 ring3 ABI 回归测试时）一起做。

## 实现顺序

```
A (loader 暴露 entry_offset)
  └─→ B (段类型桥接 + 存储池)
        └─→ C (install_loaded_module)
              └─→ D (map_module Loaded 分支)
                    └─→ E (打开 Privilege::User 门禁)
                          └─→ 端到端探针验证（真实 install_module→start_module，非独立探针）
                                └─→ I (故障注入 harness)

F (fork↔域桥接) —— 独立于 A-E，可并行
G (CoW→真实 #PF) —— 独立于 A-E，可并行，风险最高（改的是共享代码），最后做、单独验证
H (CLOEXEC 字段) —— 独立，随时可做，无强依赖
```

## 验证计划

- 每个子步骤：`cargo check --workspace` + `x86_64-gos-kernel.json` 目标 + 相关 host-test harness。
- A-E 收尾：新增 `gos-kernel/src/real_process_probe.rs`（或直接扩展现有 boot 序列）——不再是独立探针调用底层机制，而是走 `gos_supervisor::install_loaded_module` + `start_module` 的**真实公开入口**，QEMU 实测 PASS。
- G：**必须**先在隔离 QEMU 实例验证（不touch 用户可能在用的实时会话）——这是本阶段风险最高的一步，改的是 `#PF` 这条全内核共享的路径，参照本次会话 ring3-entry 挂死问题的处理纪律：先证明"新分支在没有 CoW 标记页时完全不可达"，再合流。
- I：host-test，无需 QEMU。

## 范围外（明确不做）

- 真实文件系统装载（依赖 F.5，V3.3）。
- 完整 `execve()` 语义（替换运行中进程的镜像 + 清空非 CLOEXEC 边）——本阶段只做"进程第一次获得镜像"，不做"已运行进程换镜像"。
- `gpm` 真实安装路径（V3.4）。
- 进程默认信号动作/进程终止原语（§四已记录的已知缺口，被 `fork` 的完整生命周期需要，但不阻塞本阶段的"一个进程能跑起来"）。

## 实现时需要现场决定的点

- F 的子节点↔`ModuleRecord` 绑定方式：`fork_process` 是否应该反过来调用 supervisor 侧的一个新函数（而不是 supervisor 单方面感知 fork_process 产生的节点），具体函数签名留到写代码时定，不影响本规格的其余部分。
