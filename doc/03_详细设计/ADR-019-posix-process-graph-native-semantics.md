# ADR-019：POSIX 原生用户态进程——fork/exec/信号的图论原生语义

| 项目 | 内容 |
|---|---|
| 文档编号 | GOS-DOC-03-05 |
| 所属阶段 | 03・详细设计（ADR） |
| 版本 / 状态 | v2.1 / **提案（Phase 1 spec 的 A-I 全部完成——第一个真实用户态进程端到端跑通；`fork` 图层/内存 CoW 已桥接（子节点域已建，调度化留给后续）；CoW 已接入真实 `#PF` 并隔离 QEMU 验证；§四信号已落地；CLOEXEC 字段现场决定不做；仍待做：`fork` 子节点可调度化（需要挂起寄存器现场基础设施）、`gpm` 真实安装路径）** |
| 作成 / 审核 / 批准 | GOS 核心团队 / 待全员评审 / §五-1~6 + §四均已落地，§二/§三均已选向，仅剩 `fork` 可调度化与 `gpm` 真实安装待实现 |
| 基线日期 | 2026-08-05 |
| 最终更新 | 2026-08-13（Phase 1 spec A-I 全部收尾：fork↔域桥接、CoW 接入真实 `#PF`、CLOEXEC 现场决定不做、故障注入 harness） |

**变更履历**

| 版本 | 日期 | 变更内容 | 作成者 |
|---|---|---|---|
| v1.0 | 2026-08-05 | 提案初版；§五-1「内核高半区重定位」（commit `cf6a840`/`d8380cf`）与 §五-2「CreateNode 参数化」（commit `fc4c19a`）已在提案当日先行落地 | GOS 核心团队 |
| v1.1 | 2026-08-11 | 纳入日系工程阶段目录（03_详细设计）；补充文档管理信息；核实 §五-3「ring3 syscall trampoline 验证」（commit `6e97f8a`）同日期（2026-08-05）也已落地，正文与 `doc/` 根目录原文一致，仅路径调整，未做实质改写 | GOS 核心团队 |
| v1.2 | 2026-08-11 | 记录 §二 fork-a/fork-b 选向（选 fork-a：内存留在图外，走 x86 硬件 CoW）；新增 §五-3.5「CreateNode 审计洞 + `ReceptiveEdgeKind::Call`」并已落地（commit `b32cf39`）——V3 路线图重定基（[docs/plans/2026-08-11-v3-posix-process-line-design.md](../../docs/plans/2026-08-11-v3-posix-process-line-design.md)）核对代码时发现的两个真实缺口，第 6 项（`fork`）的地基 | GOS 核心团队 |
| v1.3 | 2026-08-11 | 记录 §三 CLOEXEC 选向：新增 `EdgeSpec` 属性字段，不复用现有原语位——重读 ADR-001 §三后确认这不只是"倾向"而是宪法层面的必然（复用现有位会破坏正交性，与 ADR-001 驳回 `Subscribe` 做第 5 原语位同一论证）；故意不在本次铺开全仓库 15 处 `EdgeSpec` 构造点（今天没有消费方，留给 §五 第 5 项 `exec` 落地时一起做）。§二/§三均已闭环，§六门禁从"半开"变为"只待 fork/exec/信号自身实现"，无更多选向阻塞 | GOS 核心团队 |
| v1.4 | 2026-08-12 | 记录 §五 第 4 项核心机制落地：per-segment 页权限（`LoadSegment::perms()` + `k_vmm::map_module_segments`，commit `032bb94`）+ 真机实测（`loader_probe.rs`，QEMU 实测 `isolated-domain loader probe: PASS`，commit `457ad16`）——第一次证明通过真实 loader 管线加载的模块能在隔离域自己的页表里跑通 ring3。调研过程中发现两个此前未被记录的真实缺口（域镜像窗口整块 `NO_EXECUTE`、三个域窗口都没有 `USER_ACCESSIBLE`），已随本项修复。仍未接入 `gos-supervisor` 真实安装路径，留给第 5 项 | GOS 核心团队 |
| v1.5 | 2026-08-13 | 记录第 5 项（`exec`）阻塞点 (a) 已解决：`gos_protocol::ModuleEntryPoint`（`Native`/`Loaded { entry_offset }`）取代 `ModuleDescriptor.entry` 原来的 `ModuleEntry` 类型，核对后确认全部 23 个 builtin 从未真正使用过 lifecycle 回调，是零行为差异的纯类型扩展，非破坏性变更（commit `226c883`）。生产级 ring3 派发（挂死 bug 本身）仍未重试，`enter_loaded_module` 是文档化 stub | GOS 核心团队 |
| v1.6 | 2026-08-13 | 记录第 6 项（`fork`）图层落地：`gos_supervisor::fork_process`——不依赖第 4/5 项（完全在图层，从不触碰 ring3/CR3），只依赖已落地的第 1/2/3.5 项 + §二 fork-a 选向。内存 CoW 那一半（fork-a 明确留在图外）未实现，是这个函数以外的独立 `k_vmm` 工作（commit `bf2c7ea`） | GOS 核心团队 |
| v1.7 | 2026-08-13 | 记录 §四（信号）落地：`gos_runtime::{sigaction_set, sigaction_get, sigprocmask, post_posix_signal}`，全仓库唯一未被任何前序项阻塞的一节，只依赖已落地的第 2 项。修正原文"不需要新原语"的表述——投递载荷枚举 `Signal` 新增了 `Posix { number }` 变体（未复用 `Control`，正交性论证同 §三 CLOEXEC）；递送语义是真正 POSIX 正确的（阻塞信号计入 pending，解除屏蔽时补投，非简化丢弃）（commit `003f8dc`） | GOS 核心团队 |
| v1.8 | 2026-08-13 | 记录 §二 fork-a 内存 CoW 机制落地：`k_vmm::{fork_cow_range, resolve_cow_write_fault}`，独立 QEMU 探针（`cow_probe.rs`）实测 PASS（commit `b411739`）。与已落地的图层（`fork_process`，commit `bf2c7ea`）仍是两个分开验证、尚未接到一起的能力——真正的桥接（`fork_process` 拿到真实域根）留给下一次 | GOS 核心团队 |
| v1.9 | 2026-08-13 | 记录第 5 项挂死 bug 已解决：单变量隔离实验（`ring3_multidomain_probe.rs`）排除 domain 多重性，把怀疑收窄到 asm 跨 crate 复制本身；解法是彻底不复制——`gos_supervisor::{register_ring3_entry, ring3_enter_domain}` 通过启动时注册的函数指针调用 `gos-kernel` 自己未改动的 `enter_ring3`，新增 `SyscallNo::ModuleReturn`（`0x08`）复用 `return_to_kernel` 完成回跳。端到端 QEMU 实测 PASS（`ring3_indirect_probe.rs`）。`Privilege::User` 门禁仍未打开，真实安装路径仍不可达——这是故意的，同一节的一贯纪律（commit `46e290e`） | GOS 核心团队 |
| v2.0 | 2026-08-13 | Phase 1（[spec](../../docs/plans/2026-08-13-phase1-first-real-process-spec.md)）收尾：第一个真实用户态进程端到端跑通。`Privilege::User` 门禁打开（只拒绝 `Native+User`）、`install_loaded_module`/`map_module` 的 `Loaded` 分支接好、`real_process_probe.rs` 走真实 `install_loaded_module`+`bring_up_module` 生命周期验证。过程中发现并修复一个真实的、与第 5 项挂死无关的新 bug：`build_domain` 的 `stack_base` 偏移量算法从未对 `image_len` 做页对齐，真实模块的非页对齐段大小首次触发。QEMU 实测 6/6 探针 PASS，含端到端安装-运行探针（commit `aa3d209`，及 Phase 1 步骤 A-E 各自提交） | GOS 核心团队 |
| v2.1 | 2026-08-13 | Phase 1 剩余四项（F/G/H/I）全部收尾。**F**：`fork_process` 桥接到真实 `k_vmm` 域——新增 `Supervisor::fork_domain`/`fork_module_domain`，父模块 `Running` 时 CoW 克隆一个第二 `ModuleRecord`；子节点落 `Mapped` 不落 `Running`（诚实记录：还没有挂起 ring3 寄存器现场的基础设施，无处可调度进去，commit `dd6d0a9`）。**G**：CoW 接入 `k-idt` 真实 `#PF`（`gos_trap_normalizer` 新增 `resolve_cow_write_fault` 分支）——新增 `real_cow_fault_probe.rs` 让 CPU 自己抛真实缺页而非直调，隔离 QEMU 验证过程中发现并修复了探针自己的一个规范地址違反（不是被验证代码的 bug），修复后 7/7 探针 PASS 且 60+ 帧稳态无异常。**H**：`EdgeSpec.cloexec` 字段——真去加才发现全仓库 209 处构造点（不是 ADR 原估的 15），117 处是独立的 `graph_topoN` 测试夹具，已撤回，维持"和 `exec` 消费逻辑一起做"的原判。**I**：故障注入 harness——`install_loaded_module` 的坏 ELF/坏 magic 两个新测试；坏签名一类发现规格写之前就有覆盖；越权 syscall 一类记录为范围外（`rust_syscall_handler` 活在无 `[lib]` target 的 `gos-kernel` 二进制 crate 里，host-test 够不到）。至此 Phase 1 spec 的 A-I 全部有结论（H 是"决定不做"而非"做了"） | GOS 核心团队 |

> 状态：**Phase 1 spec 的 A-I 全部完成**（[spec](../../docs/plans/2026-08-13-phase1-first-real-process-spec.md)）：第一个真实用户态进程端到端跑通（`Privilege::User` 门禁打开，`install_loaded_module`+`bring_up_module` 真实生命周期，隔离域 ring3 执行）；`fork` 图层与内存 CoW 两半已桥接（`fork_module_domain`，子节点域已真实 CoW 克隆，但落 `Mapped` 未落 `Running`——可调度化是独立、更大的后续工作，需要挂起寄存器现场的保存/恢复机制，目前全仓库都还没有）；CoW 已接入 `k-idt` 真实 `#PF` 路径并通过隔离 QEMU 硬件级验证；§四（信号）已落地；CLOEXEC 字段现场决定不做（209 文件代价，维持原判）；故障注入 harness 完成两类，第三类（越权 syscall）记录为范围外。均 2026-08-13 · 提案日期：2026-08-05 · 配套：[ADR-014](./ADR-014-process-as-subgraph-compat-strategy.md)（§二进程=子图映射已落地；§六记录选向 B，本 ADR 是 B 自己要求的"各自独立 ADR"里第一个动笔的）、[ADR-018](./ADR-018-bootloader-uefi-migration.md)（真实 ELF header 解析证实内核当前加载在低半区 `0x200000`，是本 ADR §一发现的关键阻塞项的直接证据）
>
> 口径：用户在选定 ADR-014 选项 B 时明确追加约束（原话）："并且要做成适合图论构造的形式"——本 ADR 的方法论因此倒过来：先问"这件事在'一切皆图重写'模型里最自然的图操作是什么"，再检验它是否满足 POSIX 语义期望，不允许"POSIX 语义 + 图数据库外壳"这种退化写法。

## 一、问题陈述——三层真实地基，一个精确的单点阻塞

调研（读代码，不是猜)发现的现状,比 ADR-014 §三写下时能看到的更具体：

### 1.1 Ring3 syscall trampoline——真实存在，0 调用方

`crates/gos-kernel/src/ring3.rs`：`IA32_STAR`/`LSTAR`/`FMASK` 真实编程,`syscall_entry` 是真实的 naked-asm trampoline（保存/恢复调用者寄存器、`sysretq`)，`rust_syscall_handler` 分发到 4 个已存在的图原生 syscall（`AllocPages`/`FreePages`/`EmitSignal`/`ResolveCapability`)。代码自己的文档注释承认："Until an ELF-loaded plugin actually runs in Ring 3 ... no code path issues syscall"——这条路径**从未被真实执行过一次**。

### 1.2 ELF 解析器——真实存在，但服务于错误的隔离级别

`crates/gos-loader/src/elf.rs`（Phase B.4.6）：真实的 ET_DYN 解析 + `R_X86_64_RELATIVE` 重定位处理，`dynamic_segment`/`lookup_dynamic_symbol` 都是可用的真实代码。但它加载的目标是**内核态插件**（`module_init`/`event`/`stop` dynsym 入口，与 `k-net`/`k-vga` 同级，共享内核地址空间与 Ring 0 特权)——不是"独立地址空间、Ring 3 隔离的用户进程"。两者的**信任边界完全不同**：前者信任被加载的代码（它能看见整个内核地址空间)，后者恰恰是要否定这种信任。

### 1.3 每个 builtin 模块已经有真实的隔离域根——但 CR3 切换是文档化的 no-op

这是本次调研里最重要的发现，之前的会话（包括本 ADR 之前的 ADR-013/018 工作)都没有注意到：

- `k_vmm::create_isolated_address_space`（`crates/k-vmm/src/lib.rs:148`）是**真实实现**：分配一个全零页帧作为新 PML4 根，把当前活跃 PML4 的**索引 256..512（高半区，内核空间）**逐项克隆过去，再为 image/stack/ipc 三个窗口在**低半区（用户空间）**建立匿名映射。这不是占位符，是可以真正跑的分页代码。
- `gos-supervisor::create_domain_root`（`gos-supervisor/src/lib.rs:337`）在 `kernel-vmm` feature 下**为每一个注册的 builtin 模块调用上面这个函数**——即今天启动时，23 个 builtin 模块**每一个都已经拥有一个真实分配、真实映射好的隔离域根**（代码注释自称"Phase B.4.1"）。
- 但 `gos_supervisor::trampoline_enter`/`cr3_switch_into`（`gos-supervisor/src/lib.rs:2805-2865`，自称"Phase B.4.4"）——真正把 CR3 切换到这个域根的那一步——**是一个文档化的 no-op**，原话："no-op on real boot until the kernel image lives in the high half"。

**为什么**：`create_isolated_address_space` 克隆 PML4 索引 256..512 时，隐含假设"内核自己的映射都落在高半区（索引 ≥256，即规范高地址 `0xFFFF800000000000` 以上)"——这样克隆才有意义（子域和内核共享同一份高半区映射，用户区各自独立)。但 [ADR-018](./ADR-018-bootloader-uefi-migration.md) 的工作里，**直接解析编译出的 `gos-kernel` 二进制 ELF header 证实**：`PT_LOAD` 首段的 `virtual_addr = 0x200000`——内核实际加载在**低半区**（索引 0 附近)，不是索引 256+ 假设的高半区。`e_type = ET_EXEC` 也确认是固定地址、非 PIE。真的切换 CR3 到一个"只克隆了索引 256..512"的新根，会让内核自己的代码/数据（在索引 0 附近)瞬间从新页表里消失——这正是 no-op 注释想avoid 的那个坑。

**这意味着：本项目已经把"给每个模块/进程一个隔离地址空间"的地基铺了大半（B.4.1 的域根创建、B.4.4 的切换框架），只差一件事没做：把内核自己重定位到高半区**。这件事一旦完成，B.4.1/B.4.4 的现有代码几乎不需要改动就能真正激活——不是巧合，是这批代码原本就是照着"内核终将在高半区"这个假设写的，只是那个假设至今没有兑现。

### 1.4 `CreateNode` 无法铸造真正的"进程"形状

[ADR-014 §五](./ADR-014-process-as-subgraph-compat-strategy.md) 已经记录：`CypherMutation::CreateNode`/`create_provisional_node` 硬编码产出 `RuntimeNodeType::Vector`/`EntryPolicy::Manual`/`ExecutorId::ZERO`，无参数。§2.1 设想的进程节点形状（`RuntimeNodeType::Compute`/`EntryPolicy::OnDemand`/解释器自己的 `ExecutorId`）今天铸造不出来。这是四个缺口里最小、最独立的一个。

## 二、fork 的图论原生语义——核心分叉，需要用户选择

**先问图论问题，不先问 POSIX 问题**：既然"一个进程 = 一个 `CreateNode` 铸造的节点 + 它的 `Use`/`Call` 出边（fd，ADR-014 §2.2 已确立"不是类比，是同一个 Grant 位")"，那么"复制一个进程"在图上最自然的操作就是——**复制一个节点持有的能力边集合**，不是"复制一段内存"这种 POSIX 教科书式的、以内存为中心的视角。

**能力克隆本身语义清楚，直接可写**：`fork()` = 新 `CreateNode` 铸造子节点 + 遍历父节点的每条 `Use`/`Call` 出边，对每条边执行"以子节点为 `from`、同 `to`、同 `edge_kind`"的 `AddEdge`——逐条复制，走已经验证过的 `gos-cypher-mut` receptive 门禁，不发明批量克隆原语（"批量操作"在这个门禁模型里没有先例；逐条复制的每一步都是已经证明过安全的动作，组合起来的整体行为不需要新的信任假设）。

**真正没有答案的是内存**——POSIX `fork` 的语义要求父子内存内容相同但地址空间独立（通常用 CoW 优化）。今天的 `AllocPages`/`FreePages`（`ring3.rs` 已编程的两个 syscall）是**裸操作，完全不经过图**——内存目前不是图的一等公民，只有"通过 syscall 申请到的一段虚拟地址"，图上没有对应节点/边。这暴露一个本 ADR 无法替用户拍板的更深问题：

### 需要你选择的子分叉：内存要不要也进图？

- **子选项 fork-a（本 ADR 倾向）**：内存留在图外。`fork` 时对 `k_vmm` 的页表做**真正的写时复制**（标记只读 + 页错误时复制，x86 硬件原生支持，是 CoW 最"便宜"、最成熟的实现路径）；图层只克隆能力边（`Use`/`Call`），不表示内存本身。地址空间管理保持传统机制，只有"这个进程能碰哪些资源"这一层语义真正走图。
  - 优点：复用 x86 硬件 CoW，不需要设计"页面节点"的粒度问题；能力克隆（真正体现 Parity 不变式的部分）和内存管理（性能敏感、传统机制已经很成熟）解耦，互不拖累。
  - 代价：不是"彻底"的一切皆图——内存这一层游离在图之外，未来如果想对内存做图级别的审计/热插拔，这里会是个缝隙。
- **子选项 fork-b**：内存本身也成为图的一部分（每个已分配的映射/VMA 是一个节点，CoW 通过边的写时复制语义统一表达，和能力克隆是同一机制的两个实例）——更彻底地贯彻"一切皆图"，但需要先回答"页面节点的粒度"（单页太细，当前 `MAX_NODES=128` 撑不住任何真实进程的页表规模；按 VMA/mapping 粒度则需要设计一整套目前完全没有先例的图结构），且没有任何现成机制可以参考——是这两个子选项里工作量和风险都大得多的一个。

本 ADR 不在两者间拍板——这是"图论原生"这个约束第一次真正遇到"没有免费答案"的地方，值得你亲自决定。

**选向记录（2026-08-11）——fork-a**。理由：复用成熟的 x86 硬件 CoW 机制，不必现场发明"页面节点粒度"这个目前完全没有先例的问题；`MAX_NODES=128` 的容量墙（fork-b 会立刻撞上——每进程一节点、每 fd 一边，23 个 builtin 模块已占用节点在先）在有真实需求前不必提前背负。fork-b 延后到出现真实需求时再议，不是否定，只是排序。此选向解除了 §五 第 6 项（`fork`）依赖的一半（§三 CLOEXEC 位表示方式仍待选向，见该节）。详见 [docs/plans/2026-08-11-v3-posix-process-line-design.md](../../docs/plans/2026-08-11-v3-posix-process-line-design.md)。

**内存 CoW 机制已落地（2026-08-13）**——`k_vmm::{fork_cow_range, resolve_cow_write_fault}`（commit `b411739`）：`fork_cow_range` 把父域某段 VA 镜像进子域（只读页直接别名共享，永远安全；可写页转为"共享只读、直到任一方写入")；`resolve_cow_write_fault` 是故障侧的解析（最后一个共享方原地提权、不拷贝；其余任何人拿到真正的私有拷贝)。新增 `PageTableFlags::BIT_9`（硬件从不解释的 OS-available 位)作为"因 CoW 而只读"和"本来就永久只读"的判别标记，避免真正的只读页（.rodata 等)被一次杂散故障误提权。引用计数用一张有限大小的表（`MAX_COW_FRAMES=64`），只覆盖真正被 CoW 共享的帧，不是全物理内存——这是一个记录在案的真实上限，不是占位符。

**故意留白的两处**（都 mirror 第 5 项已验证有效的纪律——先在隔离环境证明机制，再决定要不要接进共享的实时路径）：(a) 未接入 `fork_process`——需要先把 `gos-supervisor` 的模块/域体系和 `fork_process` 目前纯图层的子节点做桥接，这是一个独立的架构决定，不是顺手就能做的事；(b) 未接入 `k-idt` 真实的 `#PF` 路径——这是本项目里唯一"共享、永远活着"的代码，故意留给机制本身被复核之后的一个小而明确的后续任务，而不是在机制尚未证明前就去碰它。验证方式：新增 `gos-kernel/src/cow_probe.rs`（照抄 `loader_probe.rs` 的模式)——两个隔离域共享一个物理帧，直接调用 `resolve_cow_write_fault`（不经过真实 `#PF`，因为那条路径还没接)，同时练到拷贝路径（2 个共享方）和原地提权路径（最后一个共享方），并核对两个域互不泄漏内容。独立 QEMU 实例（串口重定向到文件，与任何实时会话隔离)实测：`fork-a copy-on-write probe: PASS`，之后内核继续干净跑到 steady-state；CR3 记账不受影响（仍 13/13——这几个探针设计上就绕过受追踪的 supervisor trampoline，与 `ring3_probe`/`loader_probe` 同样处理)。`cargo check --workspace` 与真实 `x86_64-gos-kernel.json` 目标均干净，`verify-graph-architecture.ps1` 干净。

## 三、exec 的图论原生语义

进程节点身份不变（`NodeId` 保留，对外"这仍是同一个进程"的语义不丢失）——`exec` = 替换该节点的 `executor_id`（从旧程序换成新程序自己的解释器/原生 executor）+ 释放旧镜像窗口、重新映射新镜像窗口（`k_vmm` 层面的操作，不是图操作）+ **清空所有未标记 CLOEXEC 的 `Use`/`Call` 出边，保留标记 CLOEXEC 的边**。

最后这一条是本节唯一需要新发明的部分：`RuntimeEdgeType` 现有的四个可变位（`Refer`/`Bind`/`Send`/`Grant`，[ADR-001 §2.3](./ADR-001-edge-algebra-constitution.md)）里没有空位表示"exec 后是否存活"。需要在选向时一并决定：复用某个现有位的语义（有风险，可能与该位原有含义冲突），还是给 receptive edge 家族新增一个属性字段（更干净，但要过 [ADR-015](./ADR-015-abi-stability-versioning-policy.md) 的 minor-bump checklist）。倾向后者，但同样留给你确认。

**选向记录（2026-08-11）——新增属性字段，不复用现有位**。重读 [ADR-001 §2.3](./ADR-001-edge-algebra-constitution.md)（"边代数宪法"本体）后，这不再只是"倾向"，而是宪法层面的必然结论：`Refer`/`Send`/`Bind`/`Grant` 是四个**正交**原语位，每一个都已经承载着确定、不可挪用的语义（可见性/因果性/生命周期/权限），ADR-001 §三本身就用"会破坏正交性"驳回过把 `Subscribe` 做成第 5 个原语位的提案——复用任意一个现有位表示 CLOEXEC，等于让该位同时承载两种不相关语义，是对宪法本身的违反，不只是"有风险"。

落地范围（今天只做决定 + 记录，不做字段的全仓库铺开）：CLOEXEC 应实现为 `gos_protocol::EdgeSpec` 的新增末尾字段（如 `pub cloexec: bool`，默认 `false`），对齐 [ADR-015](./ADR-015-abi-stability-versioning-policy.md) minor-bump checklist 规则二（"给 `PluginManifest`/`NodeSpec`/`EdgeSpec`/`ModuleDescriptor` 新增末尾字段且有默认值 → minor bump"，该 ADR 原文即以 `EdgeSpec` 为例）——只对 `Use`/`Call` 边有意义，对其余边种类默认 `false` 即可，与 `EdgeSpec` 现有的 `capability_namespace`/`capability_binding`（只对部分边种类有意义的可选字段）同一惯例，不需要发明新的属性容器抽象。

**故意不在本次落地**：全仓库 grep 到 15 处 `EdgeSpec { .. }` 字面量构造（`gos-loader`/`gos-runtime`/`gos-kernel::builtin_bundle`/`k-shell`/`gos-protocol` 共 5 个文件），今天没有任何代码会读这个字段（`exec` 本体，§五 第 5 项，仍在门禁之后、且依赖尚未落地的第 4 项）——现在就铺开这 15 处只是让一个字段挂在那里，跑不出任何行为差异，换 15 处 diff 才换来零验证价值。按本项目"ADR 先于实现"是"决定与构建一次到位"，不是"决定后先垫个空字段等着"：字段的新增与 `exec` 清空非 CLOEXEC 边这条真正消费它的逻辑，留到 §五 第 5 项落地时一起做，那时候一次性的改动同时有构造点和消费点，可测、可验证。

## 四、信号的图论原生语义

不需要新原语——直接复用已存在的 `RuntimeEdgeType::Signal`（`0x04`，[ADR-001 §2.3](./ADR-001-edge-algebra-constitution.md) 早已定义）和真实、已测试的 `post_signal`/`drain_control_signal` 投递路径。

真正缺的两样东西都不是图结构问题，是**进程节点的本地状态**问题：`sigprocmask`（屏蔽表）和 `sigaction`（handler 注册表）——建议作为进程节点 `ExecutorContext` 的本地字段（与 fd 表——ADR-014 §2.2 的 `[EdgeId; N]` 投影——同一个"本地缓存，图是事实来源"的既有风格），不需要图层面的新设计，只需要新的进程 state schema 字段。这一节相对确定，不构成本 ADR 门禁的一部分。

**已落地（2026-08-13）**——`gos_runtime::{sigaction_set, sigaction_get, sigprocmask, post_posix_signal}`（commit `003f8dc`）。落地时发现原文"不需要新原语"这句话需要一点修正：`RuntimeEdgeType::Signal`（图边种类）确实不需要动，但投递*载荷*枚举 `Signal` 新增了一个 `Posix { number: u8 }` 变体，没有复用已有的 `Signal::Control { cmd, val }`——`Control` 的 cmd 字节空间是已经被多个互不相关子系统（AI/net/chat/IME/GPU 的 `*_CONTROL_*` 常量)非正式瓜分的总线，而信号号受完全不同的状态（mask/disposition）门控，不是又一个子系统的 dispatch cmd；和 §三 CLOEXEC 拒绝复用现有位的正交性论证同源。新增变体触发的穷尽匹配连锁（编译器报错定位，非人工审计）touched：`gos-runtime` 自己的 trace/display 辅助函数、5 个共享同一份复制粘贴 `signal_kind_code` 的驱动 `pre.rs`、2 个完全穷尽的 `proc.rs` 派发——其余引用处本就带 `_ =>` 通配分支，未受影响。

状态用 `GraphRuntime` 已有的"结构体套数组"风格实现（与 `node_trace`/`node_log` 同款）：`sig_mask`/`sig_pending: [u64; MAX_NODES]`（每 bit 一个信号号，bit n = 信号 n+1，对齐 glibc `sigset_t` 惯例）+ `sig_disposition: [u128; MAX_NODES]`（每信号 2 bit）。`sigaction` 的"handler 注册"没有做成函数指针——这个模型里每个节点本来就只有一个 `on_event` 派发入口，`Catch` 的含义就是"放行到那个入口"，不是"调用另一个函数"。递送是真正符合 POSIX 语义的，不是简化版：被屏蔽的信号计入 `pending`，`sigprocmask` 解除屏蔽的那一刻立即补投，不会被静默丢弃；`SIGKILL`/`SIGSTOP` 完全绕过屏蔽/disposition 两道门，且它们的 mask/disposition 位永远无法被设置（真实 POSIX 同款行为，不是 GOSKernel 自创限制）。

**故意不做的部分**：每个信号号的默认*动作*（例如 `SIGTERM` 真实 POSIX 默认动作是终止进程）——`fork` 产生的子节点目前没有"终止任意一个图进程节点"这个通用原语可挂，这是比"信号状态"更深一层、本节原文没有要求的东西，留给需要它的调用方自己决定。验证：`gos-runtime-harness` 50/50（新增 5 个测试）、`gos-supervisor-harness` 27/27、`gos-shadow-kernel-harness` 19/19、`gos-boot-harness` 11/11、`cargo check --workspace` 与 `x86_64-gos-kernel.json` 目标均干净、`verify-graph-architecture.ps1` 干净。

## 五、建议的落地顺序（供参考，不是门禁内容）

1. **内核高半区重定位**——✅ **已落地（2026-08-05）**。§1.3 发现的单点阻塞，优先级最高：一旦完成，B.4.1（域根创建）+ B.4.4（CR3 切换框架）这两块已经写好的代码几乎不需要改动就能真正激活。实现：`x86_64-gos-kernel.json` 加 `code-model=kernel`，`.cargo/config.toml` 对该 target 加 `-C link-arg=--image-base=0xffffffff80000000`（PML4 index 511，落在 `create_isolated_address_space` 已经克隆的 256..512 范围内）。真机验证：ELF `PT_LOAD` 确实搬到高半区，QEMU+OVMF 端到端跑到 steady-state，一次成功。
   过程中发现并顺带修的一个更深的问题："B.4.4 只是等内核搬到高半区就能激活"这个假设本身不完整——boot-time PML4 index 诊断（临时加、验完即删）实测发现 bootloader_api 的动态映射（内核栈、`phys_offset` 窗口、`BootInfo`）落在低位索引（这次实测：栈=2、phys_offset=4、boot_info=6），根本不在 256..512 里；`k_vmm::create_isolated_address_space` 因此改为克隆**整个** PML4（而不只是 256..512），域私有窗口（`gos-supervisor::DOMAIN_BASE`）在克隆后显式清零以保持隔离性。修完之后把 `cr3_switch_into`/`cr3_restore`（B.4.4）从硬编码 no-op 换成真实的 `Cr3::read_raw`/`write_raw`，QEMU 实测：boot 期间 13 次 bracket 调用，13 次真实 CR3 写入，一一对应，内核仍然干净跑到 steady-state（23/23 模块、23/23 域、0 失败）；`gos-supervisor-harness` 25/25 host test 全过。这两次校验（switch count 对账）作为永久性 boot-time 健康检查保留在 `crates/gos-kernel/src/main.rs`。详见 commit `cf6a840`、`d8380cf`。
2. **`CreateNode` 参数化**——✅ **已落地（2026-08-05）**。§1.4 的独立小缺口。`CypherMutation::CreateNode` 从无字段变体改为 `{ node_type, entry_policy, executor_id }`，一路穿透 `MutationDispatcher::create_node` → `gos_runtime::create_provisional_node` → `create_provisional_node_locked`；所有现有调用方（k-shell 的 `gpm_install`、k-cypher 的 `CREATE (n)`、gos-ai-bridge 的 `create_node` 线协议）现在显式传 `Vector`/`Manual`/`ZERO`，行为不变。`gos_supervisor::apply_cypher_mutation`/`gos_runtime::apply_edge_mutation` 仍然整体拒绝 `CreateNode`（谁能请求非 Vector 节点类型是另一个更晚的策略问题，本项不解决），所以这一项本身不授予任何新能力。顺带把 `gos-shadow-kernel-harness` 里一个明确写着"这是已知未闭合缺口"的测试（`capability_granting_mutation_is_the_promote_trigger_adr014`，注释原话"`proc` stands in for it"）改成真的铸造 §2.1 要求的 `Compute`/`OnDemand`/真实 `ExecutorId` 形状，缺口闭合。验证：`gos-kernel` QEMU+OVMF 干净启动（CreateNode 不在启动路径上，未受影响）；`gos-runtime-harness` 47/47、`gos-shadow-kernel-harness` 19/19 host test 全过；`verify-graph-architecture.ps1` 干净。详见 commit `fc4c19a`。
3. **验证 ring3 syscall trampoline 真的工作**——✅ **已落地（2026-08-05）**。新增 `crates/gos-kernel/src/ring3_probe.rs`：往一个 `USER_ACCESSIBLE` 页里写几个字节的内联 shellcode（`mov eax, 哨兵号; syscall; jmp $`），手写 `iretq` 帧把 CPU 真的降到 CPL3（RFLAGS.IF 强制清零——这一步跑在 `interrupts::enable()` 之前，且 `k_gdt` 只填了 4 个 IST 栈槽，`TSS.RSP0` 从未设置，CPL3 下若真有可屏蔽中断打进来会没有安全栈可用），执行真实的 `syscall`，确认 `ring3::rust_syscall_handler` 真的接住了——在此之前，从未有任何代码在任何一次启动中真正从 ring3 发出过 `syscall`。
   第一次跑直接把内核挂死（静默自旋，QEMU 加 `-d int,cpu_reset` 手动起一次也没有任何异常向量、探针启动后 `0xffffffff80xxxxxx` 地址范围再无任何活动）。定位到两个 bug，一个在探针自己，一个是 `ring3.rs` 里预先存在、从未被跑到过的真实 bug：
   - 探针自己的 shellcode 忘了在 `syscall` 前把哨兵号真的写进 RAX。
   - `ring3::rust_syscall_handler` 的形参**名字**就是 `rax`/`rdi`/`rsi`/`rdx`/`rcx`/`r8`，但 `syscall_entry` 的汇编只把 syscall ABI 第 4 个参数（R10）挪进了 RCX 就直接 `call` 了——按真实 C 调用约定，handler 读到的每个"寄存器"其实都是 syscall ABI 里下一个寄存器的值（"rax" 实际收到的是 RDI 的值，"rdi" 收到的是 RSI 的值……），声明的第 7 个参数背后既没有寄存器也没有栈槽。修法：`syscall_entry` 显式把 `(RAX,RDI,RSI,RDX,R10,R8)` 搬到 C ABI 的 `(RDI,RSI,RDX,RCX,R8,R9)`，`rust_syscall_handler` 的形参改名为其真实语义（`syscall_no, arg0..arg3`）。
   验证：QEMU+OVMF 实测 `ring3 syscall trampoline probe: PASS`，启动其余部分（CR3 trampoline 校验、steady-state、desktop init）不受影响；`verify-graph-architecture.ps1` 干净（`KERNEL_RESUME_RSP` 用 `AtomicU64` 而非 `static mut`，满足仓库的 no-static-mut 规则）。详见 commit `6e97f8a`。
3.5. **CreateNode 审计洞 + `ReceptiveEdgeKind::Call`**——✅ **已落地（2026-08-11）**。在为 V3 路线图重定基（[V3 计划](../../plan/V3_DEVELOPMENT_PLAN.md)，见 [docs/plans/2026-08-11-v3-posix-process-line-design.md](../../docs/plans/2026-08-11-v3-posix-process-line-design.md)）核对代码时发现的两个真实缺口，均是第 6 项（`fork`）动手前必须先补的地基：
   - **CreateNode 绕过审计门禁**：`gos_supervisor::apply_cypher_mutation` 是 edge-scoped 的，整体拒绝 `CreateNode`，导致两个真实调用点（`k-shell::gpm_install_raw`、`k-chat::ai_approve`）都直接掉到 `gos_cypher_mut::apply_mutation` 对裸 `RuntimeDispatcher` 调用，完全跳过审计信封——这是一个当下就存在的 Parity 不变式缺口，不是假设性风险。新增 `gos_supervisor::apply_cypher_create_node`（`NodeId` 返回值，不做 owner-lifecycle 门禁——新节点此刻还不存在，没有"owner"可言）作为 `apply_cypher_mutation` 的姊妹函数，两个调用点均已改接。谁能请求非 Vector 节点类型仍然不在本次范围内，行为不变。
   - **`ReceptiveEdgeKind` 缺 `Call` 变体**：§二 fork 的能力克隆机制（"遍历父节点每条 `Use`/`Call` 出边，对每条边执行 `AddEdge`"）today 没有 `Call` 这个边类型可传——原枚举只有 `Mount`/`Use`/`Depend`/`Link`。补上后，穿透了全部穷尽匹配点，包括第一遍排查漏掉的两处：`edge_exists_by_kind` 与 `GraphRuntime` 自己的另一份独立 `MutationDispatcher` 实现（服务于 boot-manifest 自愈路径）——后者的边键字符串约定（`"cypher.Call"`，大写）与 `RuntimeDispatcher` 实现（`"cypher.call"`，小写）本就不一致，这是修复前就存在的分歧，本次未统一，按兼容各自局部约定处理。没有 shell 关键字暴露 `Call`（与 `Depend` 同一先例），只有特权 Rust 侧调用方（未来的 fork 实现）能直接构造它。
   验证：四个受影响 host-test harness 全绿（`gos-runtime-harness` 43/43、`gos-supervisor-harness` 26/26、`gos-boot-harness` 11/11、`gos-shadow-kernel-harness` 19/19），`cargo check --workspace` 干净。详见 commit `b32cf39`。
4. **`gos-loader` 的 ET_DYN 解析器复用到新的隔离加载路径**——✅ **核心机制已落地并实测通过（2026-08-12）**。分两片：
   - **切片一（per-segment 页权限）**：调研发现两个此前从未被记录过的真实缺口——`k_vmm::create_isolated_address_space` 的镜像窗口整体映射成一块 `NO_EXECUTE`，不区分 PT_LOAD 段各自的 R/W/X（`LoadSegment` 自己的文档注释早就说"decide page protection per segment"，但下游从未真的读过 `PF_X`/`PF_W`/`PF_R`）；三个域窗口（镜像/栈/IPC）都没设 `USER_ACCESSIBLE`——ring3 syscall trampoline 探针（§五-3）能跑通，纯粹是因为它自己另外映射了一个 `USER_ACCESSIBLE` 页，从没有代码真的通过这条路径够到过 ring3。新增 `LoadSegment::perms()`（`gos-loader`，host 测试覆盖，纯 bool 返回值不依赖 `x86_64` 类型）+ `k_vmm::map_module_segments`（真正逐段映射，正确 R/W/X + `USER_ACCESSIBLE`，从已铺好的 `load_etdyn` 镜像缓冲区按页对齐拷贝字节——自审时在编译前抓到一处真实的偏移量算错：把目的页内偏移和源段内偏移搞混，段不是恰好页对齐时会导致拷贝错位，已修正）。`gos-runtime-harness` 45/45（含新增的多段权限/`.bss` 覆盖测试）。详见 commit `032bb94`。
   - **切片二（真机实测）**：`crates/gos-kernel/src/loader_probe.rs`——用真实 `gos_loader::gosmod::load_etdyn` 管线（而非手写字节)构造一个最小 ET_DYN，跑通"解析 → 拷贝进已分配好的隔离域 → 逐段映射正确权限 → CR3 切换进域 → ring3 执行 → 触发哨兵 syscall → 域外确认"全链路，复用（不修改、不重复）§五-3 已证明可靠的 `enter_ring3` 裸汇编——只把 `enter_ring3`/`FIRED` 提升到 `pub(crate)`，CR3 切换本身在安全 Rust 里做,能不碰这段 asm 就不碰。QEMU 实测：`isolated-domain loader probe: PASS`，CR3 记账仍然 13/13 平衡，boot 其余部分（graph ready 28/66、steady-state）不受影响；`xtask qemu` 无头冒烟测试确认没有把内核挂死（这条探针在 boot 路径上无条件跑，真正的风险是挂起而不是逻辑错误）。详见 commit `457ad16`。
   **仍未做、留给第 5 项（`exec`）**：还没接进 `gos-supervisor` 真实的模块安装路径（探针自己选了独立的 VA，没有用域自己预留的镜像/栈/IPC 窗口）；域自己三个预留窗口的 `USER_ACCESSIBLE` 缺口已随后修复（见下方 commit `fd80985`），但镜像窗口本身仍是整块映射——真实模块安装路径要用到 per-segment 权限时仍需补。
   - **顺手修复**：`create_isolated_address_space` 的镜像/栈/IPC 三个窗口补上 `USER_ACCESSIBLE`（纯加法，对现有 23 个 CPL0/共享内核 CR3 的 builtin 模块零行为影响——该 flag 只放宽 CPL3 可达性，不影响 CPL0 已有的访问)。QEMU 实测两个探针仍 PASS，CR3 记账仍 13/13，`gos-supervisor-harness` 26/26。详见 commit `fd80985`。
5. **`exec`**——依赖第 1、2、4 项，不依赖 `fork`，可以先做。第 4 项的核心机制已证明可行，但"接进真实安装路径"是 `exec` 落地前仍需完成的部分，且这条路上有一个真实的、当晚未解决的阻塞：

   **`gos-supervisor::call_entry` 的 `Privilege::User` 门禁**（`gos-supervisor/src/lib.rs:1394-1399`，"Phase E.3: User-level modules require the Ring 3 dispatch trampoline... Until that lands we refuse to start them"）今晚发现——两个前置条件（loader 管线 + ring3 trampoline)现在都已具备，门禁本可以打开。但打开它需要先回答一个真实的 API 形状问题：`ModuleDescriptor.entry: ModuleEntry` 今天只能装真实的 Rust 函数指针（内建模块编译进内核本体的调用约定)，装不下"隔离域里某个虚拟地址"这种 ELF 加载模块的入口形态——这不是"接一下就行"，是核心描述符类型的真实扩展决策，会影响所有 23 个现有 builtin 模块共用的类型。

   **尝试并回退的实现**：当晚试着绕开这个决策，先只证明"生产级 ring3 入口机制"本身（不经过 `ModuleDescriptor`，直接给一个新 `ModuleReturn` syscall (`0x08`) + `gos_supervisor::call_entry_ring3`/`ring3_module_return`，复用（不修改）已证明可靠的 `enter_ring3` 裸汇编"形状"，但在 `gos-supervisor` 里重新实现一份而非跨 crate 复用——因为 `gos-supervisor` 不能反向依赖 `gos-kernel`，这点 mirrors `cr3_switch_into` 已有的先例）。真机实测**在 iretq 之前就挂死**——诊断串口打点确认：CR3 切换成功、传入 `enter_va`/`stack_top`/`user_cs`/`user_ss` 的值全部合理（GDT selector 的 RPL/index 都对），但连 iretq 前一条诊断标记都没打出来，说明卡在寄存器保存/段寄存器加载那一段，不是 `iretq` 本身。花了数轮 `xtask qemu` 无头冒烟测试 + 串口打点定位，仍未找到根因就已经排除了"地址冲突"（另一个真发现，见下方）——鉴于这是复制一份已证明可靠但**从未在"新 crate + 第三个独立 domain"组合下验证过**的裸汇编，怀疑与该组合本身有关，但当晚没能确证。已完整回退（`git checkout` 到 commit `fd80985`)，不留半成品在树上。

   **顺带发现的真问题（与上面的挂死无关，是过程中撞见的)**：`create_isolated_address_space` 只显式清零它自己三个窗口（镜像/栈/IPC)所在的 PML4 slot；任何**其它** PML4 slot 的克隆表项仍然指向和内核/其它域**共享**的同一套下级页表——这是设计使然（否则内核映射在切 CR3 后就消失了),但意味着"探针自己选的、不在那三个保留窗口里的地址"实际上**不是**真正域私有的：两个探针复用同一 PML4 slot 的地址就会在物理页表层面打架（第一次踩到时报错是 `map_to failed`，即"已经被映射"，不是内存耗尽)。修法是每个探针用独立的 PML4 slot，本身不难,但这是"探针选地址时要小心"这一类此前完全没写下来的隐性规则，值得记录。

   **下次接续的建议**：(a) 先决定 `ModuleDescriptor`/`ModuleEntry` 怎么表示 ELF 入口地址（新增字段？还是 `Privilege::User` 模块走完全独立的安装函数、不复用 `ModuleEntry`？)——这是真正的门槛,不是挂死 bug；(b) 生产级 ring3 入口机制本身要不要在换个思路（比如先在 `gos-kernel` 里做,不急着挪到 `gos-supervisor`,搞清楚"新 crate + 新 domain"组合能不能工作后再决定要不要复制)前先跑通;(c) `ModuleReturn` syscall 号（`0x08`)本身的设计没问题,可以保留复用。

   **(a) 已解决（2026-08-13）**——`gos_protocol::ModuleEntryPoint`：`Native(ModuleEntry)` | `Loaded { entry_offset: u64 }`，取代 `ModuleDescriptor.entry` 原来的 `ModuleEntry` 类型。`entry_offset` 相对域的 `image_base`，供未来的 `enter_loaded_module` 在域映射完成后解析成绝对 VA。核对后发现全仓库只有 4 个生产构造点（23 个 builtin 共用同一个 `const fn` 构造器）+ 2 个测试专用描述符，且**全部**已经是 `ModuleEntry::NONE` 或纯 lifecycle-callback 字面量——`call_entry`/`instantiate_module`/`start_module`/`stop_module` 里 `entry.module_init/start/stop` 对所有 23 个真实 builtin 从未被调用过（真正的驱动 bring-up 走另一条独立路径，`main.rs`/`builtin_bundle.rs` 里各有注释印证），所以这不是"影响所有 23 个 builtin"的破坏性变更，是纯类型形状扩展，零行为差异。`start_module` 现有的 `Privilege::User` 门禁原样保留未动，`ModuleEntryPoint::Loaded` 分支新增的 `Supervisor::enter_loaded_module`（当前固定返回 `ModuleRejected`，注释指回本节的挂死记录)因此在门禁打开之前是不可达代码——先把类型形状铺好，真正的 ring3 派发留给挂死 bug 有新线索时再接，不在这次顺带重试。验证：`gos-supervisor-harness` 26/26、`gos-shadow-kernel-harness` 19/19、`cargo check --workspace` 与 `x86_64-gos-kernel.json` 目标均干净。详见 commit `226c883`。(b)(c) 仍未动，留给挂死 bug 本身的下一次尝试。

   **(b) 已解决（2026-08-13）**——挂死 bug 本身。按系统化调试纪律（先隔离变量，别对着同一个组合再猜）分两步：

   **第一步——单变量隔离实验**：当晚的失败尝试同时改了两个变量（asm 挪进新 crate + 用一个"不是本次启动第一个"的 domain）。新增 `gos-kernel/src/ring3_multidomain_probe.rs`：完全不碰 asm，直接复用（不修改、不复制）已证明可靠的 `ring3_probe::enter_ring3`，但放进一个"本次启动第 4 个"的隔离 domain（`loader_probe` 的 + `cow_probe` 的两个已经先创建)。QEMU 实测 PASS——domain 多重性本身被排除，怀疑范围收窄到"asm 复制到新 crate"这一件事本身。

   **第二步——不再猜，绕开这个变量**：与其继续找"复制的 asm 为什么在新 crate 里挂"，不如干脆不复制。`gos-supervisor` 不能反向依赖 `gos-kernel`，但可以持有一个函数指针——`gos_supervisor::register_ring3_entry`（新增)存一个指向 `gos-kernel` 自己那份未改动、已证明可靠的 `enter_ring3` 的指针，启动时（`ring3::init()` 之后）由 `gos-kernel` 主动注册一次；`gos_supervisor::ring3_enter_domain`（新增)通过这个指针调用，`gos-supervisor` 自己永远不用再拥有第二份 asm。这不是本项目里的新模式——`ModuleAbiV1`/`KernelAbi` 早就是同样的"内核把能力函数指针注册进模块"形状，只是这次反过来（模块侧的 `gos-supervisor` 反向持有内核侧的能力)。新增 `SyscallNo::ModuleReturn`（`0x08`)复用（不修改)`ring3_probe::return_to_kernel` 完成回跳，与探针自己的哨兵信号分开记（`ring3_probe::MODULE_RETURN_FIRED`)，避免把"真实模块返回了"和"某个探针自测通过"混在一起。`Supervisor::enter_loaded_module`（第 5 项 (a) 里新增的、此前固定返回 `ModuleRejected` 的桩)现在真的调用它。

   **第三步——端到端实测**：新增 `gos-kernel/src/ring3_indirect_probe.rs`，走 `gos_supervisor` 公开 API + 注册指针间接调用 + 真实 `ModuleReturn` syscall（不是探针自己的哨兵号)全链路。QEMU 实测：`ring3 indirect-entry (ModuleReturn) probe: PASS`，启动继续干净跑到 steady-state。

   **仍然故意不做的**：`Supervisor::start_module` 的 `Privilege::User` 门禁原样保留未动——`install_module`/`start_module` 真实生命周期目前仍然到不了 `enter_loaded_module`。打开这道门禁是一个独立决定，延续本项目这一整节的纪律：先在隔离环境证明机制，再决定要不要接进共享的实时路径。验证：`gos-supervisor-harness` 27/27、`gos-shadow-kernel-harness` 19/19、`gos-boot-harness` 11/11、`cargo check --workspace` 与 `x86_64-gos-kernel.json` 目标均干净、`verify-graph-architecture.ps1` 干净。详见 commit `46e290e`。(c) `ModuleReturn` syscall 号沿用了原设计，无需改动。

   **第一个真实用户态进程端到端跑通（2026-08-13，见 [Phase 1 spec](../../docs/plans/2026-08-13-phase1-first-real-process-spec.md)）**——`Privilege::User` 门禁本身也打开了：`start_module` 现在只拒绝 `Native + User` 这个从未有意义的组合（编译进内核本体的 Ring0 函数指针没有办法降到 CPL3），`Loaded + User` 放行，真正走到 `enter_loaded_module`。配套接上了 `gos_supervisor::install_loaded_module`（运行时解析 ELF 的真实公开入口，`ModuleDescriptor.segments`/`image_bytes` 新增两个小型定长追加池,解决"运行时数据没有天然 `'static` 归宿"的问题)+ `map_module` 的 `Loaded` 分支（域的真实 `image_base` 出现后才重跑 `load_etdyn` 做重定位、再用 `k_vmm::map_module_segments` 按段权限映射，覆盖 `create_domain_root` 的整块映射)。

   新增 `gos-kernel/src/real_process_probe.rs`——不是又一个独立探针，是走 `install_loaded_module` + `bring_up_module` 这条**真实公开生命周期**的验证,证明门禁、映射、ring3 派发三样东西接在一起、按真实调用方会走的路径也能用,不只是分开各自能用。第一次真机跑**在 iretq 之后挂死**（临时加的 iretq 前串口打点确认——这次不是"没到 iretq"，是完全不同于本节前面那次挂死的新症状,不是回归)。根因：`build_domain` 算 `stack_base` 用的 `image_base + image_len + 0x10_000` 从来没把 `image_len` 对齐到页边界——此前每个调用方的 `image_len` 都来自 `DEFAULT_IMAGE_WINDOW`（天然页对齐),这个 bug 因此从未被触发过；一个真实加载模块的 `image_len` 是段的真实字节数（这次的合成模块是 9 字节),而 `map_anonymous_window` 底层的 `Page::containing_address` 不管请求地址对不对齐都会把**实际映射的**栈窗口向下取整到页边界——于是 `stack_top`（`enter_ring3` 用作 ring3 RSP)算出来的地址比真正映射的栈窗口尾部多出几个字节,落进了未映射内存。修法：`image_len` 用于后续窗口偏移计算前先向上取整到页边界。QEMU 实测：全部 6 个探针 PASS（含新增的 "real process install-and-run probe: PASS"),启动继续干净跑到 steady-state（观察到 4000+ 帧稳定渲染)。验证：`gos-supervisor-harness` 28/28、`gos-shadow-kernel-harness` 19/19、`gos-boot-harness` 11/11、`gos-runtime-harness` 50/50、`cargo check --workspace` 与 `x86_64-gos-kernel.json` 目标均干净、`verify-graph-architecture.ps1` 干净。详见 commit `aa3d209`（以及铺垫它的 Phase 1 步骤 A-E 各自的提交)。
6. **`fork`**——依赖第 1、2、3.5 项 + 你在 §二 fork-a/fork-b 之间的选择（已选 fork-a，2026-08-11：内存留在图外，走 x86 硬件 CoW，见 [V3 路线图重定基](../../docs/plans/2026-08-11-v3-posix-process-line-design.md)）。**图这一半已落地（2026-08-13）**——`gos_supervisor::fork_process`：`apply_cypher_create_node` 铸造子节点（沿用父节点的 `node_type`/`entry_policy`/`executor_id`）+ 遍历父节点出边、逐条对 `Use`/`Call` 边执行 `apply_cypher_mutation(AddEdge{from:子, to:同, edge_kind:同})`，走已验证过的门禁，不发明批量克隆原语。这一项之所以能跳过第 4/5 项先落地，是因为它完全在图层，从不触碰 ring3/CR3——与第 4/5 项共用的只是"进程=节点"这个第 1/2 项已经确立的地基，不依赖 loader/ring3 机制本身。**故意不做的一半**：x86 硬件 CoW（`k_vmm` 页表层面的写时复制)——fork-a 选向明确把内存留在图外，这是这个函数以外的独立 `k_vmm` 操作，未实现；调用方想要完整 POSIX `fork()` 语义需要自己把这一半接上。新增 `MUTATION_GATE_FORK_SOURCE_UNKNOWN`（1005）。验证：`gos-supervisor-harness` 27/27（新增 `fork_process_clones_use_and_call_edges_only`）、`gos-shadow-kernel-harness` 19/19、`cargo check --workspace` 与 `x86_64-gos-kernel.json` 目标均干净。详见 commit `bf2c7ea`。

   **内存 CoW 那一半，机制本身也已落地（2026-08-13）**——`k_vmm::{fork_cow_range, resolve_cow_write_fault}`，详见 §二自己的记录（commit `b411739`）。但 `fork_process` 还没有调用它——两半目前是分开验证过、但没有接到一起的两个独立能力。真正的"一次 `fork()` 调用同时产生图边克隆 + 内存 CoW"仍待做，需要先决定 `fork_process` 这个纯图层子节点要怎么获得一个真正的 `k_vmm` 域根（今天只有 `gos-supervisor` 追踪的 `ModuleRecord` 才有域；`fork_process` 铸造的子节点完全不在那套体系里）——这是比"接一下就行"更深的桥接决定，不在本次范围内。
7. **信号**——依赖第 2 项（进程节点要先能被参数化铸造），§四本身语义已经清楚，实现上相对独立。

## 六、门禁

**2026-08-11 更新——门禁从"选向未闭环"变为"选向已闭环，只待实现"**：§二（fork-a vs fork-b）与§三（CLOEXEC 位的表示方式）均已选向（fork-a；新增 `EdgeSpec` 属性字段），延续 ADR-014 §六"门禁降低不是解除"的纪律——选向闭环解除的是"没有 ADR 就不准写代码"这层门禁，不代表 `fork`/`exec`/信号/`crates/k-libc` 可以立刻落地：§五第 4 项（`gos-loader` 复用到隔离域）仍是尚未开始的真实前置依赖，第 5-7 项（`exec`/`fork`/信号）依次依赖第 4 项或彼此。§五落地顺序里的第 1-3.5 项（高半区重定位、`CreateNode` 参数化、ring3 trampoline 验证、CreateNode 审计洞 + `ReceptiveEdgeKind::Call`）是选项无关的地基工作，已经先行落地——mirrors ADR-014 §二"进程=子图映射不管 A/B/C 都可以先接线"的同一处理方式。

**2026-08-13 更新——第 6 项依赖关系比原表述更松**：§五落地顺序表把 `fork` 排在 `exec` 之后，暗示串行依赖，但重新核对第 6 项自己的依赖行（"依赖第 1、2、3.5 项 + fork-a/fork-b 选择"）发现它从未真正依赖第 4/5 项——`fork_process` 的能力克隆完全在图层（`CreateNode` + `AddEdge`），不触碰 ring3/CR3，所以第 5 项的挂死 bug 没有挡住它。已落地（`fork_process`，图层那一半）。这不是重新排序落地顺序表本身（`exec` 仍是更早写下的条目），只是记录"排在后面 ≠ 依赖前面"这个当时没写清楚的区别，供下次读顺序表时别误判依赖关系。

---

> **文档管理备注**：本文档正文与 `doc/ADR-019-posix-process-graph-native-semantics.md`（迁移前原文，保留作为历史存档，不做删除）内容曾一致，v1.2 起本文档（`doc/03_详细设计/` 路径）新增内容不再回写旧路径存根。截至本轮（2026-08-12）核实，§五第 1-4 项均已落地（commit `cf6a840`/`d8380cf`/`fc4c19a`/`6e97f8a`/`b32cf39`/`032bb94`/`457ad16`），§二/§三均已选向，门禁不再因"选向未定"而挡住实现——下一个真实、无待选向阻塞的可执行步骤是§五第 5 项（`exec`），第一步是把第 4 项证明可行的机制接入 `gos-supervisor` 真实安装路径。
