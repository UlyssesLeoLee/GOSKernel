# GOS 当前架构与后续路线图

| 项目 | 内容 |
|---|---|
| 文档编号 | GOS-DOC-02-01 |
| 所属阶段 | 02・基本设计（主线架构文档） |
| 版本 / 状态 | v2.15 / 现行 |
| 作成 / 审核 / 批准 | GOS 核心团队 |
| 基线日期 | 2026-06-30 |
| 最终更新 | 2026-09-24 |

**变更履历**

| 版本 | 日期 | 变更内容 | 作成者 |
|---|---|---|---|
| v2.15 | 2026-09-24 | **§一/§二/§4.1 引导 crate 名称订正**：[ADR-011](../03_详细设计/ADR-011-hypervisor-rename-scope.md) 选项 A 已于 2026-08-03（commit `1213b9b`）将 `crates/hypervisor` 改名为 `crates/gos-kernel`，v2.14 已同步 §八表格与 ADR-011 状态栏，但正文 §一「系统身份」、§二「启动主链」、§4.1「核心 crate」三处仍以 `hypervisor` 描述现行结构，违反本文档「只讲当前事实」的口径，本版更正为 `gos-kernel`（保留原名注记）；**§4.4 新增**：补齐 workspace（根 `Cargo.toml` 47 个成员）中此前 §4.1/§4.2 未收录的 27 个 crate 的职责一览，职责描述逐一取自各 crate `src/lib.rs` 模块级文档注释（`//!`）或拓扑注释头，未新增技术判断——此缺口自 2026-07-01 起登记于 [task_v0_1_zh.md](../04_实施计划/task_v0_1_zh.md)「文档与治理同步项」，至此解决 | GOS 核心团队 |
| v2.14 | 2026-08-14 | 核查确认自 v2.13（2026-08-13）以来源仓库新增 3 次提交，硬化日志系列仍无新增迭代，全部集中在 ADR-019（POSIX 原生进程）：① `ed5e7f8` 自审 `fork_module_domain`（Phase1-F）发现真实资源泄漏——`fork_domain` 失败时子节点的 `ModuleRecord` 未回滚，遗留空域孤儿模块，已修复，**Phase 1 spec（步骤 A-I）至此正式收口**；② `d7d7219` 新增 [process-scheduler spec](../../docs/plans/2026-08-14-process-scheduler-spec.md) 提案——Phase 1 证明了 `fork` 能产出真实 CoW 克隆域，但子进程停在 `ModuleLifecycle::Mapped` 从未被调度执行，本提案规划"从父进程 fork 调用点的完整寄存器现场恢复执行"（非抢占式，vfork 语义），明确排除真正的抢占式多任务/SMP/`wait`/`execve`/信号投递等后续独立工作；③ `48edcc2` 落地该提案步骤 A——`k-gdt` 补齐 `TSS.privilege_stack_table[0]`（RSP0），此前仅配置 4 个 IST 槽位，常规可屏蔽中断触发的 CPL3→CPL0 切换会读到 0，纯地基工作，本身不改变现有行为（QEMU 7 项启动探针仍全部 PASS）。已更新下方 §八表格 ADR-019 行；**本轮另发现**：核对 §八表格逐行状态与 `git log` 时，确认 [ADR-011](../03_详细设计/ADR-011-hypervisor-rename-scope.md) 状态栏误标"提案待选向"，实际选项 A（`crates/hypervisor`→`crates/gos-kernel`）早在 2026-08-03（commit `1213b9b`）已落地，滞后约 5 周未同步，已更正 ADR-011 自身状态栏与下方 §八表格对应行；核实过程中一并确认 ADR-002/009/010/013/015 等文档 prose 中指向 `crates/hypervisor` 旧路径的历史链接，按 ADR-011 §1.2 自身既有论证（"历史快照，不强求随代码演进同步更新"）不做批量替换，不视为新增缺口 | GOS 核心团队 |
| v2.13 | 2026-08-13 | 核查确认自 v2.12（2026-08-11）以来源仓库新增 20 余次提交，硬化日志系列（拓扑指数族）仍无新增迭代，开发重心持续集中在 ADR-019（POSIX 原生进程）与 gos-kernel 3D 桌面图形交互（节点拖拽/gizmo，与本文档体系涉及的 doc/ 无直接对应，未收录）；ADR-019 正文由源仓库提交本身持续同步维护（v1.2→v1.9），本轮核实其 §五第 1-5 项（含 2026-08-13 解决的 ring3 派发挂死 bug）、第 6 项 fork 图层与内存 CoW 机制、§四信号均已落地，两半（fork 图层/CoW）尚未桥接，`Privilege::User` 门禁仍未开启；已更新下方 §八表格 ADR-019 行；**本轮主要工作**：ADR-002、ADR-006~ADR-017 共 13 篇 ADR 已全部按既有模板迁移至 [03_详细设计](../03_详细设计/)（文档管理票/变更履历齐备），至此 ADR-002、ADR-006~ADR-019 共 15 篇 ADR 模板化工作全部完成，本表 13 处链接同步指向新位置，详见 [README.md](../README.md) 本轮摘要 | GOS 核心团队 |
| v2.12 | 2026-08-11 | 核查确认自 v2.11（2026-08-05）以来源仓库无新增提交（`git log` 最新提交仍为 2026-08-05 的 `41184e1`），硬化日志系列维持截至 V3.128；核实 ADR-003 编号——`git log --all --diff-filter=A` 全历史检索确认该文件从未被创建过（非归档丢失、非误删除），已更新下方脚注与 [README.md](../README.md) 待跟进事项；ADR-018、ADR-019 已按 ADR-001/004/005 既有模板迁移至 [03_详细设计](../03_详细设计/)（补充文档管理票/变更履历），本表链接同步指向新位置；ADR-019 状态行更新为§五第 1-3 项（地基工作）均已核实落地（commit `cf6a840`/`d8380cf`/`fc4c19a`/`6e97f8a`，均为 2026-08-05） | GOS 核心团队 |
| v2.11 | 2026-08-05 | 核查确认自 v2.10（2026-07-30）以来硬化日志系列无新增迭代（仍截至 V3.128），但源仓库在同期新增了一整条此前从未在本文档收录的 ADR 驱动能力扩展线（ADR-002、ADR-006~ADR-019）；新增 §八「Phase D：ADR 驱动的能力扩展序列」逐条汇总现状（capability 图化查询、ABI 版本治理、真机显示、包管理、AI principal 统一、bootloader UEFI 迁移、POSIX 原生进程等），指向 `doc/` 根目录各 ADR 原文作为权威口径，不在本文档重复维护细节；同步在 [GRAPH_CLI_COMMANDS_zh.md](../03_详细设计/GRAPH_CLI_COMMANDS_zh.md)（v1.12→v1.13）补齐此前遗漏的 `gpm list`/`gpm install`（ADR-016）命令族 | GOS 核心团队 |
| v2.0 | 2026-06-30 | 纳入日系工程阶段目录（02_基本设计），确立为主线架构权威文档 | GOS 核心团队 |
| v2.1 | 2026-07-01 | 补充文档管理信息；与 [implementation_plan_v0_1_zh.md](../04_实施计划/implementation_plan_v0_1_zh.md)、[task_v0_1_zh.md](../04_实施计划/task_v0_1_zh.md) 的 Phase A/B 完成状态交叉核对一致 | GOS 核心团队 |
| v2.2 | 2026-07-02 | §5.1「终端与图导航」此前只列出核心图导航命令，未反映 V2.8~V2.42 新增的进程管理 / 拓扑巡检 / 图论分析命令族（约 34 项硬化日志），补充概述并指向 [GRAPH_CLI_COMMANDS_zh.md](../03_详细设计/GRAPH_CLI_COMMANDS_zh.md) 作为权威命令清单，避免双写口径漂移 | GOS 核心团队 |
| v2.3 | 2026-07-03 | §5.1 补充 V2.43~V2.65 新增的第二代图论分析（PageRank/HITS/community/spanning/color/mst/shortest/flow/between/attractor/sim）、图健康度指标（density/clustering/transitivity/kcore/assortativity）、节点属性存储（node attr，PAL_U32 图原生化重构）三条命令族概述，累计 623 host tests | GOS 核心团队 |
| v2.4 | 2026-07-06 | §5.1 补充 V2.66~V3.06（41 项硬化日志）新增的网络科学扩展指标、图分析工具化能力、第三代结构分解与经典图论算法套件三条命令族概述；累计 host tests 由 623 更新为 1033；同步归档 06_运维维护/hardening 下 V2.94~V3.06 共 13 份硬化日志 | GOS 核心团队 |
| v2.5 | 2026-07-15 | §5.1 补充 V3.07~V3.30（24 项硬化日志）新增的连通性/边染色/谱分析/信息熵/经典 Zagreb 指数补完，以及 `graph topo`~`graph topo19` 拓扑指数命令族（19 组、57 个分子图拓扑描述符）概述；累计 host tests 由 1033 更新为约 1273；此前 v2.4 概述截至 V3.06，V3.07 之后长期未同步至本文档 | GOS 核心团队 |
| v2.6 | 2026-07-19 | §5.1 补充 V3.31~V3.65（35 项硬化日志）新增的 Neighborhood S-variant 拓扑指数命令族 `graph topo20`~`graph topo54`（105 个指数）概述，指向 [GRAPH_CLI_COMMANDS_zh.md §十四](../03_详细设计/GRAPH_CLI_COMMANDS_zh.md) 作为权威口径；累计 host tests 由约 1273 更新为 1623（截至 V3.65）；同步归档 `doc/` 根目录孤儿硬化日志 V3.60、V3.63 至 06_运维维护/hardening，并将其中 12 篇纯英文硬化日志（V3.35/36/38/39/40/41/42/47/48/49/50/51）就地中文化 | GOS 核心团队 |
| v2.7 | 2026-07-20 | 文档体系维护：doc/ 根目录下 10 份孤儿硬化日志（V3.68~V3.81，含自动强化流水线并发生成的 V3.82）归位至 [06_运维维护/hardening](../06_运维维护/hardening/)，其中 3 份纯英文日志（V3.76/V3.79/V3.82）就地中文化，其余混合中英标题统一为「GOSKernel 强化日志 — Vx.xx」格式；doc/ 根目录下 17 份与 00~06 编号子目录内容重复、且缺少文档管理头/变更履历的过期设计文档（含本文件旧版）改写为指向权威版本的归位存根，消除单一信息源（SSOT）漂移风险；同步修正 AGENTS.md 中指向旧根路径的 3 处链接 | GOS 核心团队 |
| v2.8 | 2026-07-21 | §5.1 补充 V3.66~V3.104（39 项硬化日志，其中 V3.66/V3.102 文件缺失）新增的 Neighborhood S-variant 拓扑指数命令族 `graph topo55`~`graph topo93`（39 组、117 个指数）概述，指向 [GRAPH_CLI_COMMANDS_zh.md §十五](../03_详细设计/GRAPH_CLI_COMMANDS_zh.md) 作为权威口径；累计 host tests 由 1623 更新为约 2021（截至 V3.104）；同步将区间内 16 篇纯英文/双语硬化日志（V3.77/78/84/85/86/87/88/89/90/93/94/95/97/98/99/100）就地中文化；如实标注 V3.66/V3.102 硬化日志文件缺失、V3.99→V3.100 累计测试数口径不一致两处已知缺口，未擅自修正 | GOS 核心团队 |
| v2.9 | 2026-07-29 | §5.1 补充 V3.105~V3.125（21 项硬化迭代，其中 V3.110/V3.111/V3.113 三版本文件缺失）新增的 Neighborhood S-variant 拓扑指数命令族 `graph topo94`~`graph topo114`（21 组、63 个指数）概述，指向 [GRAPH_CLI_COMMANDS_zh.md §十五](../03_详细设计/GRAPH_CLI_COMMANDS_zh.md)（已扩展至 v1.9）作为权威口径；累计 host tests 由约 2021 更新为约 2221（截至 V3.125）；用 `git log --all --oneline` 核实 V3.110/V3.111/V3.113 与此前已知的 V3.66/V3.102 共 5 处硬化日志文件缺失，均为对应 `feat` 提交已合入但从未生成 `docs` 归档提交，属文档编写环节遗漏，非代码或测试缺失，解除上一轮「待核实」标记；如实标注 V3.117 硬化日志自述累计测试数与 V3.116 重复（应递增未递增）的口径小瑕疵，未擅自修正 | GOS 核心团队 |
| v2.10 | 2026-07-30 | 修正本表 v2.8/v2.9 两行此前的顺序颠倒（应按日期升序排列）；§5.1 补充 V3.126~V3.128（3 项硬化迭代）新增的 `graph topo115`~`graph topo117`（3 组、9 个指数）概述，指向 [GRAPH_CLI_COMMANDS_zh.md §十五](../03_详细设计/GRAPH_CLI_COMMANDS_zh.md)（已扩展至 v1.11）作为权威口径；累计 host tests 由约 2221 更新为约 2251（截至 V3.128）；V3.127 硬化日志原误存于 `docs/hardening/`（非本文档体系 `doc/`），本轮归位；V3.128 无任何归档提交，本轮首次尝试依据源码实现与测试套件重建硬化日志（而非仅标注缺失），详见 GRAPH_CLI_COMMANDS_zh.md §十五说明 | GOS 核心团队 |

---

> 口径说明：本文档描述的是 **当前仓库已经采用的系统主线**，并在文末单列后续路线图。未完成能力不会伪装成已完成能力。

## 一、系统身份

GOS 当前的推荐架构已经不是“loader 先行、运行时补图”的原型模型，而是：

- `gos-kernel`（原 `hypervisor`，2026-08-03 按 ADR-011 改名）只负责最小引导
- builtin graph 是启动时注册的第一份系统图
- `gos-runtime` 负责图登记、激活、路由、能力解析和图摘要
- `gos-supervisor` 负责模块描述符、模块域、能力发布、实例与资源控制，以及 steady-state system cycle
- node / edge / vector / capability / `mount` / `use` 是公开的一等执行结构

现有 legacy island 仍存在，但它只代表迁移中的技术债，不代表系统长期形态。

## 二、启动主链

当前启动链固定如下：

1. `gos-kernel` 的 `kernel_main`（`crates/gos-kernel/src/main.rs`）
   - 开启 CPU 必要特性
   - 初始化 `gos-hal::vaddr` 与 `gos-hal::meta`
2. `gos_supervisor::bootstrap(...)`
   - 建立 supervisor 控制面
   - 安装 builtin module descriptors
3. `builtin_bundle::boot_builtin_graph(...)`
   - 发现 builtin plugins
   - 注册 manifest、node、edge、capability import/export
   - 启动 builtin graph 中需要引导的节点
4. `gos_supervisor::realize_boot_modules()`
   - 为模块准备 domain / capability / control-plane 视角
5. `gos_supervisor::service_system_cycle()`
   - 成为 steady-state 的统一服务入口

当前治理规则已经明确禁止：

- `kernel_main` 再走 `gos_loader::load_bundle`
- `kernel_main` 直接 `gos_runtime::pump`
- `kernel_main` 直接 `plugin_main(...)`
- `kernel_main` 手工 `post_signal(...)` 做业务启动

## 三、核心对象模型

### 3.1 身份与位置

| 概念 | 作用 |
|---|---|
| `PluginId` | 插件或模块的稳定归属身份 |
| `NodeId` | 由 `plugin_id + local_node_key` 派生出的逻辑身份 |
| `VectorAddress` | 运行时位置与图访问地址，不等于逻辑身份 |
| `EdgeId` | 由 `from_node + to_node + edge_key` 派生出的稳定边身份 |
| `EdgeVector` | 边在图控制台中的可读寻址形式 |

当前统一术语是：

- `NodeId` 是逻辑身份
- `VectorAddress` 是运行位置
- 任何热切换、迁移、重启方案都必须优先保持 `NodeId` 稳定

### 3.2 边的公开语义

当前 runtime 对以下语义边有一等支持：

- `Depend`
- `Call`
- `Spawn`
- `Signal`
- `Return`
- `Mount`
- `Sync`
- `Stream`
- `Use`

其中两个关键公开模型已经进入用户可见层：

- `theme.current -[use]-> theme.wabi|theme.shoji`
- `node -[mount]-> clipboard.mount`

它们不是 UI 特判，而是图中的真实节点关系。

### 3.3 capability 与挂载关系

跨插件协作遵循：

1. provider 通过 `exports` 暴露 capability
2. consumer 通过 `imports` 声明依赖
3. builtin graph 或 manifest 同步生成 `Mount` edges
4. runtime 通过 capability 解析与信号路由完成协作

因此，shell 访问网络、cypher、AI、clipboard、console，都是图结构上的依赖与挂载，而不是硬编码函数调用链。

## 四、当前工作区职责图

### 4.1 核心 crate

| crate | 当前职责 |
|---|---|
| `gos-kernel`（原 `hypervisor`） | 最小引导、builtin graph bootstrap、steady-state handoff |
| `gos-protocol` | 公共 ABI、graph 类型、module / instance / resource / heap 协议 |
| `gos-runtime` | 图登记、节点激活、边路由、capability 解析、图摘要 |
| `gos-supervisor` | module/domain 控制面、instance lanes、claims、heap grants、system cycle |
| `gos-hal` | 向量地址、元数据、低层兼容桥 |
| `gos-loader` | 仍在 workspace 中，但已不在 `kernel_main` 主启动路径 |

### 4.2 原生图节点 crate

| crate | 当前定位 |
|---|---|
| `k-shell` | 图控制终端、graph CLI、theme.current、clipboard.mount |
| `k-cypher` | 受控 Cypher v1 子集 |
| `k-ai` | AI supervisor client / control-plane consumer |
| `k-cuda-host` | host-backed CUDA bridge |
| `k-net` | 原生 uplink driver node |
| `k-ime` | 输入法控制 node |
| `k-mouse` | 指针与显示输入 node |
| `k-vga` | 显示与调色板输出 node |

### 4.3 legacy island 状态

**Phase A 已完成（2026-04-25）**。所有 crate 已完成迁出：

- `k-pit` — 最后一个 NodeCell/PluginEntry 使用者，已迁移至 `NodeExecutorVTable`
- `k-ps2`, `k-idt`, `k-pmm`, `k-vmm`, `k-heap` — 此前已完成迁出

`builtin_bundle::BuiltinModule` 枚举现在仅包含 `Native` 变体。`LegacyModule`、`LegacyNodeTemplate`、`legacy_node()`、`synchronize_legacy_graph()` 等 legacy 基础设施已完全移除。allowlist 为零。

### 4.4 其余 workspace crate 职责一览（2026-09-24 补齐）

> 口径：根 `Cargo.toml` 共 47 个 workspace 成员。§4.1（6 个）、§4.2（8 个）、§4.3（6 个 Phase A 迁出 crate）之外的 27 个 crate 列于下表。「职责」列逐一取自各 crate `src/lib.rs` 的模块级文档注释（`//!`）或拓扑注释头（`// GOS KERNEL TOPOLOGY`），「所属阶段」沿用源码注释自身的 Phase 标注；本表只做索引，不替代各 crate 源码注释的权威性。`builtin_bundle.rs` 当前登记 23 个 `BuiltinModule::Native` 模块（2026-09-24 核对）。

**(1) 控制面 / 基础库**

| crate | 所属阶段 | 职责 |
|---|---|---|
| `gos-mutation-dispatch` | V2.2a | 重写引擎调度核心：边传播调度 + 静止性（quiescence）不变式，以因果深度计量取代旧 2048 硬上限（ADR-002 §3/§4） |
| `gos-rewrite` | V2.2 | 重写引擎 `match pattern → guard → emit` 骨架：`RewriteRule` = 结构谓词 + 快照守卫 + 输出 `CypherMutation` |
| `gos-cypher-mut` | Phase H.1 | Cypher 写路径：受限接受边变更、`Mount`/`Use` 重绑定与临时节点创建（ADR-005 选项 A）；拒绝节点删除 / NodeId 重分配 / manifest 变更；每次变更产出 `AuditedMutation` 审计记录 |
| `gos-ai-bridge` | Phase H.2 | `k-ai` 与内核间的类型化桥：`LlmRequest` 携带图上下文，`LlmResponse` 携带受限的 `CypherMutation` 候选，须经 `MutationGate` 人工确认后方可生效 |
| `gos-cluster` | Phase H.3 | 分布式图寻址：`RemoteVector` 类型系统与注册表；真实网络传输经 `RemoteTransportVTable` 预留，当前仅解析本机向量 |
| `gos-verify` | Phase H.4 | 形式化验证脚手架：关键 supervisor 安全性质的机检不变式（启用 `kani` feature 时走 Kani，否则以固定输入单元测试运行） |
| `gos-sign` | Phase G.2 | 模块签名校验门禁：对 `ModuleDescriptor` 的签名 / `policy_hash` 执行准入，Ed25519 原语经 `SignatureVerifier` 钩子表注入 |
| `gos-log` | Phase D.4 | 结构化日志：统一 `log!` 宏，扇出至串口后端与 control-plane 后端（`LogRecord`） |
| `gos-journal` | Phase F.4 | 图状态日志：`ControlPlaneEnvelope` 定长 40 字节落盘格式的追加式日志，启动时回放以恢复运行时图 |
| `gos-vfs` | Phase F.2 | 最小 VFS 类型面：`Inode` / `DirEntry` / `FileSystem` trait 与按实例的文件句柄台账（`RESOURCE_FILE_HANDLE` claim） |
| `k-fat32` | Phase F.3.1 / F.5 | FAT32 实现（库 crate）：基于 `BlockDeviceVTable` 实现 `gos_vfs::FileSystem`，读路径 + ADR-010 写路径（簇分配 / 写入 / 创建） |
| `gos-gfx-protocol` | Phase I.0 | 图形协议 ABI：`k-vk-host` 与宿主侧 `gos-gfx-bridge-host` 共用的 `RenderCommand` 线格式 |

**(2) 原生图节点（Phase A 已迁移的基础驱动）**

| crate | 职责 |
|---|---|
| `k-panic` / `k-serial` / `k-gdt` / `k-cpuid` / `k-pic` | panic 处理、串口输出、GDT/TSS、CPUID 探测、8259 PIC；均已迁至 manifest-native / executor-driven（Phase A，2026-04-25），与 §4.3 所列 6 个 crate 同批次 |

**(3) 原生图节点（V2 起新增）**

| crate | 所属阶段 | 职责 |
|---|---|---|
| `k-chat` | — | AI 对话桥插件：经 COM2 与宿主 `tools/chat-bridge.py` 交换 `GCHAT:` 帧，响应渲染至 VGA；按 ADR-017 接入 `gos-ai-bridge` |
| `k-nim` | — | NVIDIA NIM / OpenAI 兼容推理插件：经 `k-net` e1000 驱动直连 TCP 调用 `/v1/chat/completions`，无需串口桥 |
| `k-vk-host` | Phase I 前置 | 图原生可视化桥：将运行时图编码为 `@gos.vk` display list，经 COM3 发往宿主渲染（与 `k-cuda-host` 同构） |
| `k-virtio-gpu` | ADR-013 选项 A | virtio-gpu 发现骨架：PCI 发现 + BAR 映射 + 驱动状态机，止于 `STAGE_BAR_READY`，尚无 virtqueue 数据路径 |
| `k-core` | — | 上下文切换节点：解码 `CORE_CONTROL_SWITCH_CONTEXT` 控制信号并调用汇编 `switch_context`（`switch.S`） |

**(4) 内核内图形 / 物理库（Phase I 线 B 与 R0）**

| crate | 所属阶段 | 职责 |
|---|---|---|
| `k-fb` | Phase I.3.1 | VGA mode 13h（320×200×256 色）线性帧缓冲驱动 |
| `k-rast` | Phase I.3.8 | 内核内软件光栅器：将内核图渲染为可旋转 3D 场景，纯 CPU 计算 |
| `k-scene` | Phase I.2.0 | 图→`RenderCommand` 转换层：节点四边形已交付，边曲线 / 相机 / 主题 HUD 为后续切片 |
| `k-assets` | — | 预烘焙资产：离线光线追踪渲染并量化至 `k-fb` 调色板的 `.pal` 资产，`include_bytes!` 嵌入内核 |
| `k-rope` | Phase R0 | Verlet/XPBD 绳索求解器（纯 `no_std`、零分配库 crate，不持有图状态） |

> 注：`crates/gos-gfx-bridge-host`（Phase I.1.1，宿主侧 `wgpu` 桥实现）存在于 `crates/` 目录但**不是** workspace 成员，拥有独立的 `Cargo.toml` / `rust-toolchain.toml`，以宿主目标单独构建，故不计入上述 47 个成员。Phase I 各切片的设计背景见 [PHASE_I_GRAPHICS.md](../03_详细设计/PHASE_I_GRAPHICS.md)。

## 五、当前用户可见图控制面

### 5.1 终端与图导航

`k-shell` 当前已经支持：

- `show`
- `back`
- `node <vector>`
- `edge <vector>`
- `where`
- `select clear`
- `activate`
- `spawn`
- `PgUp` / `PgDn`
- `Up` / `Down` 历史输入回放

自 V2.8 起，`k-shell` 在此基础上持续扩展了三类命令族（合计约 34 项硬化日志、约 340 项 host 测试覆盖）：

- **进程 / 拓扑巡检**：`nodes` `edges` `proc/ps` `stat` `graph diff` `graph topo` `graph health` `metrics export` `journal` `boot verify`（V2.8~V2.20）
- **节点生命周期管理**：`plugins/lsmod` `kill` `resume` `node info` `node trace` `node log` `uname` `graph watch`（V2.21~V2.30）
- **图论分析命令族**：`graph path` `cycles` `toposort` `scc` `condensation` `reachable` `bipartite` `degree` `centrality` `closeness` `eccentricity` `katz`（V2.31~V2.42，第一代图论算法套件已收官）

V2.43 起，图论分析与图健康度诊断进一步扩展为第二代命令族（V2.43~V2.65，共 23 项硬化日志、约 190 项 host 测试覆盖）：

- **排名与结构分析**：`graph pagerank` `graph hits` `graph community` `graph spanning` `graph color` `graph mst` `graph shortest` `graph flow` `graph between` `graph attractor` `graph sim`（V2.43~V2.54）
- **节点属性存储（PAL_U32 图原生化重构）**：`node attr set/get/list` `node attr list u8`（V2.55~V2.62，将硬编码调色板常量迁移为图节点属性）
- **图健康度指标**：`graph density` `graph clustering` `graph transitivity` `graph kcore` `graph assortativity`（V2.59~V2.65）

V2.66 起，命令族建设进入第三阶段，先后覆盖网络科学扩展指标、分析工具化、以及以经典图论 NP-hard 问题近似/精确算法为主的结构分解套件（V2.66~V3.06，共 41 项硬化日志、约 410 项 host 测试覆盖）：

- **网络科学与拓扑健康度扩展**：`graph reciprocity` `graph modularity` `graph rich-club` `graph girth` `graph wiener` `graph harmonic` `graph peripheral` `graph center` `graph efficiency` `graph avg clustering` `graph local efficiency` `graph small-world` `graph scale-free` `graph summary` `graph powerlaw` `graph diameter/gdiameter`（V2.66~V2.82，17 项）
- **图分析工具化**：`graph snapshot save/compare`（指标快照留存与差分对比）、`graph predict`（CN / Jaccard / Adamic-Adar / Resource Allocation 四种链路预测算法）（V2.83~V2.84，2 项）
- **第三代结构分解与经典图论算法套件**：`graph articulation`（割点，Tarjan）`graph bridges`（割边，Tarjan）`graph eulerian`（欧拉路径/回路）`graph dag longest`（DAG 最长路/关键路径）`graph dag layers`（拓扑层级/并行执行层）`graph domtree`（支配树，Cooper et al. 2001）`graph feedback arc`（反馈弧集，DFS 三染色）`graph bipartite match`（最大二分匹配，Kuhn 算法）`graph 2ecc`（2 边连通分量）`graph truss`（k-truss 分解）`graph clique`（最大团，迭代 Bron-Kerbosch + Tomita pivot）`graph indep`（最大独立集，BK 补图法）`graph vertex cover`（最小顶点覆盖，König + 2-近似）`graph dominating set`（最小支配集，贪心 ln(Δ)+1 近似）`graph min path cover`（DAG 最小路径覆盖，König/Dilworth）`graph arborescence`（最小生成树形图，Chu-Liu/Edmonds 1967）`graph fvs`（最小反馈点集，贪心 Kahn 法）`graph min cut`（全局最小割，Stoer-Wagner 1997）`graph hamiltonian`（Hamiltonian 路径/回路检测，迭代回溯 DFS）`graph chordal`（弦图识别，LexBFS + PEO 验证）`graph bcc`（双连通分量，Tarjan 迭代边栈法）`graph ebc`（边介数中心性，Brandes 2001）（V2.85~V3.06，22 项）

至此宿主测试总数累计 **1033 个**（106 次硬化迭代，截至 V3.06）。完整命令语法、别名与逐版本对应关系以 [GRAPH_CLI_COMMANDS_zh.md](../03_详细设计/GRAPH_CLI_COMMANDS_zh.md) 为唯一权威口径，本文档不重复维护逐条命令细节，避免多处口径漂移。

V3.07 起，命令族建设进入谱分析与化学图论「拓扑指数」阶段（V3.07~V3.30，共 24 项硬化日志、约 240 项 host 测试覆盖）：

- **连通性 / 染色 / 谱 / 信息熵 / 经典指数补完**：`graph vconn`（点连通度，Even 1975）`graph ecolor`（边染色，贪心 Vizing）`graph spectral`（谱半径 ρ(A) + 代数连通度 λ₂(L)）`graph entropy`（度数分布香农熵）`graph zagreb`（Zagreb M1/M2 + Randić R + Albertson I）（V3.07~V3.11，5 项）
- **拓扑指数命令族 `graph topo` ~ `graph topo19`**：自 V3.12 起每组固定新增 3 个分子图拓扑描述符并配套 10 项 harness 测试，累计 19 组、57 个指数，覆盖 Zagreb 系（含超-Zagreb、补图指数、邻域 Zagreb、跳跃 Zagreb）、Randić 系（含乘积连通性、倒数 Randić）、距离系（Wiener、Szeged、Harary、超-Wiener）、离心率系（含 Zagreb 离心率）、传输量系（Balaban J、传输 Zagreb）等（V3.12~V3.30，19 项）

至此宿主测试总数累计约 **1273 个**（130 次硬化迭代，截至 V3.30）。完整命令语法、别名与逐版本对应关系以 [GRAPH_CLI_COMMANDS_zh.md §十三](../03_详细设计/GRAPH_CLI_COMMANDS_zh.md) 为唯一权威口径，本文档不重复维护逐条命令细节。

V3.31 起，拓扑指数命令族的构造方式发生系统性变化：不再直接对顶点度数 `d(v)` 取指数公式，而是先计算**邻域度和** `S(v) = Σ_{w∈N(v)} deg(w)`，再对 `S(v)` 套用已有的拓扑指数公式，得到"Neighborhood S-variant"（邻域 S-变体）版本。该模式自 topo18（V3.29）起步，V3.31~V3.65（35 项硬化日志）持续扩展 `graph topo20`~`graph topo54` 共 35 组、105 个 S-变体指数，覆盖 Sombor 系列变体（修正/约化/简化/α=3~40 广义 Sombor）、顶点幂次序列（S²~S¹⁴）、边幂次序列（(S+S)²~(S+S)¹³）等。至此宿主测试总数累计 **1623 个**（截至 V3.65）。完整命令语法、别名、逐组对应关系与公式推导以 [GRAPH_CLI_COMMANDS_zh.md §十四](../03_详细设计/GRAPH_CLI_COMMANDS_zh.md) 为唯一权威口径，本文档不重复维护逐条命令细节。

V3.66 起，Neighborhood S-variant 拓扑指数命令族继续沿顶点/边幂次序列与 Sombor α 序列扩展（V3.66~V3.104，39 次硬化迭代，其中 V3.66、V3.102 两版本文件缺失，详见 [GRAPH_CLI_COMMANDS_zh.md §十五](../03_详细设计/GRAPH_CLI_COMMANDS_zh.md) 的缺口说明），新增 `graph topo55`~`graph topo93` 共 39 组、117 个指数：顶点/边幂次由 30 次幂推进至 67 次幂，依次跨越 triacontic（30余次幂）尾段、tetracontic（40余次幂）段、pentacontic（50余次幂）段、hexacontic（60余次幂）段前 8 个；Sombor 变体 α 由 46 推进至 122，命名法历经第2轮单字母复用（NASO~NZSO）、第3轮双字母 "AA"~"AZ"、第4轮双字母 "BA"~"BJ" 三次进位。本轮同时将 V3.66~V3.104 区间内 16 篇纯英文/双语硬化日志（V3.77/78/84/85/86/87/88/89/90/93/94/95/97/98/99/100）就地中文化，仅译语言，不改动版本号/文件路径/函数名/测试名/测试计数。至此宿主测试总数累计约 **2021 个**（截至 V3.104，具体数值另见硬化日志逐版本累计数，其中 V3.99→V3.100 的自述累计数存在 10 项误差，已在硬化日志译文与 GRAPH_CLI_COMMANDS_zh.md §十五中如实标注、未擅自改动）。完整命令语法、别名、逐组对应关系与公式推导以 [GRAPH_CLI_COMMANDS_zh.md §十五](../03_详细设计/GRAPH_CLI_COMMANDS_zh.md) 为唯一权威口径，本文档不重复维护逐条命令细节。

V3.105 起，Neighborhood S-variant 拓扑指数命令族继续沿顶点/边幂次序列与 Sombor α 序列扩展（V3.105~V3.125，21 次硬化迭代，其中 V3.110、V3.111、V3.113 三版本文件缺失，均已用 `git log --all --oneline` 核实为对应 `feat` 提交已合入但从未生成 `docs` 归档提交的文档编写遗漏，非代码或测试缺失），新增 `graph topo94`~`graph topo114` 共 21 组、63 个指数：顶点/边幂次由 68 次幂推进至 88 次幂，先后收官 hexacontic（60余次幂）、heptacontic（70余次幂）两段，并开启 octacontic（80余次幂）段；Sombor 变体 α 由 124 推进至 164，命名标识经历单字母 K~Z 收尾后，自 topo110（V3.121）起切换为硬化日志自述的 "AA"、单字母 "B"、重复双字母 "CC"/"DD"/"EE" 等标识（本文档仅转录硬化日志自述结果，不代为归纳统一规则）。本轮同时发现 V3.117（topo106）硬化日志自述累计测试数与 V3.116（topo105）完全相同（应递增 10 而未递增），经与 V3.118 起始基数交叉核对，确认仅为落款时的复制遗漏，未影响后续版本真实累计数，如实标注不擅自修正。至此宿主测试总数累计约 **2221 个**（截至 V3.125）。完整命令语法、别名、逐组对应关系与公式推导以 [GRAPH_CLI_COMMANDS_zh.md §十五](../03_详细设计/GRAPH_CLI_COMMANDS_zh.md) 为唯一权威口径，本文档不重复维护逐条命令细节。

V3.126 起，Neighborhood S-variant 拓扑指数命令族收官 octacontic（80余次幂）段并开启 ennacontic（90余次幂）段（V3.126~V3.128，3 次硬化迭代），新增 `graph topo115`~`graph topo117` 共 3 组、9 个指数：顶点/边幂次由 89 次幂推进至 91 次幂，Sombor 变体 α 由 166 推进至 170（NB 系列第 32~34 组，标识 "FF"/"GG"/"HH"）。其中 V3.127 硬化日志原稿误存于仓库 `docs/hardening/` 目录（与本文档体系的 `doc/` 根目录同名但非同一路径，命名格式亦不合规范），本轮已转录归位；V3.128 在仓库中无任何形式的归档记录（既无 `doc/`/`docs/` 下的 markdown 文件，也无 `docs(v3.128)` 提交），本轮依据其源码实现（`gos-runtime::graph_topo_indices117_inner`）与测试套件（`gos-graph-topo117-harness`）重建了硬化日志，为首次尝试以「源码 + 测试」代替「仅标注缺失」处理此类缺口，重建性质已在文中如实标注。至此宿主测试总数累计约 **2251 个**（截至 V3.128）。完整命令语法、别名、逐组对应关系与公式推导以 [GRAPH_CLI_COMMANDS_zh.md §十五](../03_详细设计/GRAPH_CLI_COMMANDS_zh.md) 为唯一权威口径，本文档不重复维护逐条命令细节。

### 5.2 主题图

当前主题系统是一个显式的图模型：

| 向量 | 节点 |
|---|---|
| `6.1.1.0` | `theme.wabi` |
| `6.1.2.0` | `theme.shoji` |
| `6.1.3.0` | `theme.current` |

只有 `theme.current` 持有排他的 `Use` edge。  
主题切换的本质是重新指向：

- `theme.current -[use]-> theme.wabi`
- 或 `theme.current -[use]-> theme.shoji`

### 5.3 共享剪贴板图

当前共享剪贴板是独立的挂载节点：

| 向量 | 节点 |
|---|---|
| `6.1.4.0` | `clipboard.mount` |

它的关系是非排他的 `Mount`：

- 任意 node 都可以同时挂载到 `clipboard.mount`
- shell 当前支持 `clipboard mount <vector>` / `clipboard unmount <vector>`
- `Ctrl+C / Ctrl+X / Ctrl+V` 通过该挂载节点复用复制、剪切、粘贴能力

### 5.4 Cypher 与控制查询

`k-cypher` 当前不是通用图数据库解释器，而是受控的 runtime 查询与激活客户端。  
支持的能力集中在：

- 浏览 node
- 浏览 edge
- `CALL activate(n)`
- `CALL spawn(n)`
- `CALL route(e)`

不支持图结构写入、属性写回、事务或任意 mutation。

## 六、当前 supervisor 控制面

`gos-supervisor` 当前已经引入的控制面对象包括：

- `ModuleDescriptor`
- `ModuleDomain`
- `NodeTemplateId`
- `NodeInstanceId`
- `ExecutionLaneClass`
- `ResourceId`
- `ClaimId`
- `LeaseEpoch`
- `HeapQuota`

当前状态可概括为：

- module descriptor install 已存在
- boot module realization 已存在
- instance lane / ready queue / restart queue 已存在
- claim / revoke / heap grant 控制表已存在
- host 测试 harness 已存在

但以下底座仍未完全闭环：

- 真实模块镜像装载与重定位
- 独立 CR3 下的真实模块执行
- 所有 legacy island 的完全迁出
- 私有 heap 的全面替代

## 七、当前验证与治理

当前仓库的权威机械约束来自：

- `tools/verify-graph-architecture.ps1`
- `cargo check -p gos-kernel`
- `cargo check -p k-shell`
- `gos-supervisor` host harness

治理脚本当前强制：

- `kernel_main` 必须经过 `boot_builtin_graph`
- `kernel_main` 必须委托 `gos_supervisor::service_system_cycle`
- 新 crate 不得引入新的 legacy trait 路径
- `NodeSpec` / `EdgeSpec` literal 必须显式声明 `vector_ref`

## 八、后续路线图

### Phase A：清零剩余 legacy island ✅ 已完成（2026-04-25）

- 所有 crate 已迁移至 `NodeExecutorVTable` 原生插件模型
- `NodeCell / PluginEntry / try_mount_cell` 已从主线代码库清除
- `BuiltinModule` 仅剩 `Native` 变体，allowlist 为零
- 文档已更新，legacy 仅作为历史记录存在

### Phase B：补齐原子化底座 ✅ 已完成（2026-04-26）

| 子阶段 | 内容 | 状态 |
|---|---|---|
| B.1 | Fault attribution bridge: runtime ExecStatus::Fault → supervisor fault_module | ✅ |
| B.2 | NodeTemplate → NodeInstance binding；supervisor lane-class 调度 → runtime pump | ✅ |
| B.3 | Per-instance HeapQuota + k-heap backend + 不变式扫描 | ✅ |
| B.4.1 | Domain PML4 构造 + 可观察性 | ✅ |
| B.4.2 | Domain-aware page mapping | ✅ |
| B.4.3 | IST stacks + CPU-fault dispatch hook | ✅ |
| B.4.4 | CR3 trampoline + native dispatch RAII 包装 | ✅ |
| B.4.5 | Cross-domain capability invocation | ✅（结构已具备，端到端验证待 B.4.6.x） |
| B.4.6 | ELF loader 最小切片（解析） | ✅（relocation / symbol / loading 后续独立切片） |
| B.5 | Degraded mode + restart cap + fault telemetry envelope | ✅ |

### Phase B.5：Degraded mode + fault telemetry ✅ 已完成（2026-04-25）

- `ModuleFaultPolicy::FaultKernelDegraded` 走真实路径：撤销能力、清空消息、销毁实例、保持 Faulted 状态
- `Restart / RestartAlways` 在连续重启达到 `MAX_RESTARTS_BEFORE_DEGRADE`（5）后自动降级
- `claim_resource` 与 `charge_heap` 对 Faulted 模块返回 `ModuleRejected`
- `fault_module` 在每次失败时发出 `ControlPlaneMessageKind::Fault` envelope
- shell `where` 视图显示 `DEGRADED` marker、`restarts=N`、`audit: boot-fallback allocs N`

### Phase C：底座完成后的图原生控制面

在 Phase A/B 收口后，再推进：

- shell / cypher / AI 成为纯图客户端与控制面
- host-backed CUDA / AI orchestration 继续保留，但必须建立在稳定的资源与实例模型上
- 开发者体验与更丰富 UI/查询能力作为第三优先级推进

### Phase D：ADR 驱动的能力扩展序列（ADR-002、ADR-006~ADR-019，进行中）

在 Phase A/B/C 描述的底座之上，仓库另循 ADR（Architecture Decision Record）流程持续推进了一条独立的能力扩展序列。**本轮（2026-08-13）**已将 ADR-002、ADR-006~ADR-017 共 13 篇 ADR 按 ADR-001/004/005/018/019 既有模板全部迁移至 [03_详细设计](../03_详细设计/)（文档管理票/变更履历齐备）——至此 ADR-002、ADR-006~ADR-019 共 15 篇 ADR **全部**完成模板化，`doc/` 根目录原文件均改为归位说明跳转存根。本节只汇总现状口径，细节以各 ADR 正文为准，不在此重复维护：

| ADR | 主题 | 现状 |
|---|---|---|
| [ADR-002](../03_详细设计/ADR-002-rewrite-engine.md) | 图重写引擎语义（Rewrite Engine） | §六渲染模型已批准 = 选项 B「图即场景」；其余条款仍为提案 |
| [ADR-006](../03_详细设计/ADR-006-capability-graph-migration.md) | capability 检查从 `gos-supervisor` 表查询迁向 Grant 图查询 | 已选向：选项 A（影子验证层）已落地 |
| [ADR-007](../03_详细设计/ADR-007-display-hal-scope.md) | `gos-hal::display` trait 范围与 `k-vga`/`k-vk-host` 的关系 | 已选向：选项 C 的现状澄清 + 选项 A 的措辞调整 |
| [ADR-008](../03_详细设计/ADR-008-cross-domain-grant-mapping.md) | `NodeId`（V2 图身份）↔ `VectorAddress`（运行时身份）映射 | 已选向：选项 B（`node_id_for_vector`）已落地；选项 A 仍待 B.4.6 |
| [ADR-009](../03_详细设计/ADR-009-f5-screenshot-scope.md) | F.5（FAT32 write + journal fsync）与截图依赖落盘的范围 | 已选向：选项 A（F.5 整体移入 V2.6） |
| [ADR-010](../03_详细设计/ADR-010-f5-persistent-storage-path.md) | F.5 落地路径——`persistent` 边存储层分阶段建设 | 已选向：选项 A（F.5-logic 先行）· 已落地 |
| [ADR-011](../03_详细设计/ADR-011-hypervisor-rename-scope.md) | `crates/hypervisor` 改名范围 | **已选向并落地（选项 A，commit `1213b9b`，2026-08-03）**：`crates/hypervisor` → `crates/gos-kernel`；本轮（2026-08-14）核实此前文档状态栏误标"提案待选向"约 5 周未同步，已更正 |
| [ADR-012](../03_详细设计/ADR-012-fast-path-node-tagging.md) | Fast-path 标签节点 | 已选向：选项 B（`PermissionKind::FastPathSnapshot`）· 已落地 |
| [ADR-013](../03_详细设计/ADR-013-real-hardware-display-mvp.md) | 真机显示 MVP（virtio-gpu vs UEFI GOP，两种成本拆分处理） | 选项 A 已选向；virtio-gpu 发现骨架已落地；UEFI GOP 半部依赖 ADR-018 |
| [ADR-014](../03_详细设计/ADR-014-process-as-subgraph-compat-strategy.md) | 进程＝子图模型 + 兼容层策略（WASI-first / POSIX-native-first） | 已选向 B（POSIX-native-first），2026-08-05 |
| [ADR-015](../03_详细设计/ADR-015-abi-stability-versioning-policy.md) | ABI 版本治理——三条轴线 | 已选向：选项 A（审计 + 补齐轴线②）· 已落地 |
| [ADR-016](../03_详细设计/ADR-016-package-as-subgraph-format.md) | gpm 包格式 | 已选向：选项 A（`manifest.cypher v0` + `gpm` 作为 k-shell 子命令，命令口径见 [GRAPH_CLI_COMMANDS_zh.md §十六](../03_详细设计/GRAPH_CLI_COMMANDS_zh.md)）已落地；选项 B（`ReceptiveEdgeKind` 扩 Imports/Exports/DependsOn）未落地 |
| [ADR-017](../03_详细设计/ADR-017-ai-principal-path-unification.md) | AI principal 与通路统一——k-chat 接入 `gos-ai-bridge` | 已选向：选项 A · 已落地 |
| [ADR-018](../03_详细设计/ADR-018-bootloader-uefi-migration.md) | bootloader 0.9→0.11+ 迁移——UEFI 真机启动第一步 | **已落地（UEFI-only，2026-08-04）**：`crates/gos-kernel` 迁移到 `bootloader_api = "=0.11.9"`，`xtask qemu` 端到端验证通过（23/23 builtin 模块、steady-state、framebuffer 全部工作）；BIOS 双启动产线经评估后明确放弃（原因见 ADR-018 §六）。本轮（2026-08-11）已迁移至 03_详细设计 模板 |
| [ADR-019](../03_详细设计/ADR-019-posix-process-graph-native-semantics.md) | POSIX 原生用户态进程——fork/exec/信号的图论原生语义 | §二（fork-a，内存留在图外走硬件 CoW）、§三（CLOEXEC 新增 `EdgeSpec` 属性字段）均已选向；§五第 1～5 项（内核高半区重定位、CreateNode 参数化、ring3 syscall trampoline 验证、loader 隔离域加载、ring3 派发挂死 bug 解决）均已落地；第 6 项（`fork`）图层（`fork_process`）与内存 CoW 机制（`k_vmm::fork_cow_range`/`resolve_cow_write_fault`）均已落地但两半尚未桥接；§四（信号 `sigaction`/`sigprocmask`）已落地。**第一个真实用户态进程端到端跑通 + Phase 1 spec（步骤 A-I）已于 2026-08-14 正式收口**（自审修复 `fork_module_domain` 失败时的 `ModuleRecord` 泄漏，commit `ed5e7f8`）。**新阶段（2026-08-14 提案中）**：[process-scheduler spec](../../docs/plans/2026-08-14-process-scheduler-spec.md)——让 fork 出的子进程能从父进程 fork 调用点的完整寄存器现场恢复执行（vfork 语义，非抢占式），步骤 A（`TSS.privilege_stack_table[0]`/RSP0 补齐，commit `48edcc2`）已落地，步骤 B 起（`SavedRing3Context`/`resume_ring3`）待实现。仍待：`Privilege::User` 门禁开启、真实模块安装路径、抢占式调度器（明确排除在本提案范围外）。本轮（2026-08-11）已迁移至 03_详细设计 模板，正文由源仓库提交同步维护，本轮（2026-08-14）复核与源文档一致 |

> 说明：ADR-003 编号在仓库中缺档——ADR-004 引用了 ADR-002/ADR-003，但只有 ADR-002 存在对应文件。该缺口曾在 2026-07-01 轮次的 README.md 待跟进事项中短暂提及，此后多轮未持续追踪；**本轮（2026-08-11）已核实**：对源仓库执行 `git log --all --diff-filter=A -- '*ADR-003*'` 与 `git log --all -i --grep="ADR-003"` 全历史检索，均无结果——ADR-003 这个编号在本仓库的提交历史中**从未对应过任何文件**，可判定为编号预留后从未落笔（例如决策被合并进 ADR-002，或计划变更），而非归档丢失或误删除。ADR-004 中的引用维持原样存档（如实反映历史文本），不做回溯改写；本条待跟进事项标记为已解决，详见 [README.md](../README.md) 待跟进事项。

## 九、当前默认结论

- GOS 当前的系统身份是 graph-native + supervisor-native
- legacy island 是待清零技术债，不是架构中心
- 文档与实现都必须围绕 builtin graph boot、runtime graph semantics、supervisor system cycle 这三条主轴展开
