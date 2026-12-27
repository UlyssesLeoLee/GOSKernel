# V3 路线图重定基 + POSIX 进程线近期切片

> 状态：已与用户对齐（brainstorming 会话，2026-08-11） · 配套：[V3_DEVELOPMENT_PLAN.md](../../plan/V3_DEVELOPMENT_PLAN.md)（本文档是它的重定基提案，尚未合并进正文）、[ADR-014](../../doc/ADR-014-process-as-subgraph-compat-strategy.md)（§六选向 B）、[ADR-019](../../doc/ADR-019-posix-process-graph-native-semantics.md)（§五 1-3 已落地，本文档接续 4-7 项）

## 背景

`plan/V3_DEVELOPMENT_PLAN.md` 通篇按 ADR-014 选项 A（WASI-first）写成：V3.2 = `k-wasm` 解释器兼容层，V3.5 = POSIX-lite 收尾。但用户在 ADR-014 §六已经明确选择**选项 B（POSIX-native-first）**，理由原话："这个是原生独创的操作系统，要从 0 到 1 啃硬骨头"，并追加约束"并且要做成适合图论构造的形式"。V3 计划因此有一整段依赖链失效，需要重定基而非小修。

同时，ADR-019 §五 的地基工作（1-3 项：内核高半区重定位、CreateNode 参数化、ring3 syscall trampoline 验证）已于 2026-08-05 全部落地，第 4-7 项（loader 复用、exec、fork、信号）待落地，且 §二 的 fork 内存分叉需要用户拍板。

本文档记录三个已对齐的决策 + 两层计划（上层路线图重定基、下层近期切片），供后续执行阶段（`superpowers:writing-plans`）细化为可执行任务列表。

## 已对齐的决策

1. **计划覆盖面**：两层——重定基 V3 上层路线图 + 近期可执行切片，不做纯战术清单，也不做单阶段深挖。
2. **ADR-019 §二 fork 内存分叉**：选 **fork-a**——内存留在图外，走 x86 硬件 CoW（页表标只读 + 缺页时复制）；图层只克隆能力边（`Use`/`Call`）。理由：复用成熟硬件机制，不必现场发明"页面节点粒度"，不撞 `MAX_NODES=128` 的墙。fork-b（内存本身进图）延后到有真实需求时再议。
3. **带宽分配**：深度优先——一口气把 POSIX 进程线（ADR-019 §五 4-7 项）跑通，V2.6 收尾项（installer 真机验证等）和 V3 文档同步让路。

## 第一层：V3 路线图重定基

### 因果链的变化

原计划：先进性(F1-F5) → 生态(包=子图+自举) → 兼容层(WASI，便宜的获客渠道，一次实现拿下全部 wasm 语言生态)。

选 B 之后：兼容层不再便宜，变成最贵的核心工作——**兼容本身就是先进性**（真实机器码用户进程被图管起来，强度高于解释器沙箱）。生态侧，原计划本就把"包=子图 + 自举"定为本体、"兼容层不是生态本体，是获客渠道"；选 B 之后这条本体不变，只是在 V3.2 移植面产出前，自举是生态**唯一**的一条腿。

### 阶段重排

| 新阶 | 主题 | 相对原计划的变化 | 前沿判据 |
|---|---|---|---|
| **V3.0** | 真实进程线：ADR-019 §五 4-7 项全落地 + `CreateNode` 审计洞修补 | 原 V3.0（`.gosmod` 内核插件热装）换血为 ring3 用户进程 + exec + fork(CoW) + 信号 | **F4 从原计划的 V3.2 提前到 V3.0**（真实机器码版本，非 wasm 解释器版本）；F2 位置不变（原计划本就排在 V3.0） |
| **V3.1** | 容量墙（`MAX_NODES=128`/`MAX_EDGES=512`）+ syscall 表 v1 冻结 + G.2 签名强制 | 新增阶——容量墙原计划完全未提及；G.2 从原 V3.0 移入 | — |
| **V3.2** | 移植面：薄 libc（`open`/`read`/`write`/`close`/`mmap`/`exit` 起步，ADR-014 §六已建议） + 1-2 个真实 C 程序移植 | 原 V3.5 提前，成为兼容支柱的唯一形态（原 V3.2 的 wasm 方案整体作废） | — |
| **V3.3** | 持久生态（F.5 全段：FAT32 write + journal fsync + 图集成） | 不变，仍可与主线并行 | — |
| **V3.4** | gpm 接上真实装载路径（验签 → loader → 隔离域进程节点） | 原 V3.1 后移，且性质改变：**不是"改造现有装载"，是"接上今天完全空缺的装载路径"**——`gpm_install` 今天只做 `CreateNode` + 一条 `Mount` 边，没有任何 ELF 加载/验签（见下方代码证据） | — |
| **V3.5** | 网络与分布式图（`k-net` 接入运行时图 + `gos-cluster` 真实传输） | 不变 | F5 |
| **V3.6** | 发布与社区 | 不变 | — |
| **随时可摘** | F3 端到端 demo（自然语言 → 同一 mutation gate → 图变更可视） | 从原 V3.1 解绑独立：`gos-ai-bridge` H.2 管线已存在，技术上不依赖 SDK 或包模型，之前被捆绑纯粹是延迟 | F3 |

净变化：**F4 提前两阶**（V3.2 wasm 版 → V3.0 真实机器码版），**F3 从阶段捆绑中解绑**。F2/F5 位置维持原计划不动。

### 代码证据（自审阶段核实）

- `gpm_install`（[k-shell/src/lib.rs](../../crates/k-shell/src/lib.rs)）目前只执行 `CreateNode{Vector, Manual, ExecutorId::ZERO}` + 一条 `Mount` 边到 `PACKAGES_ROOT_NODE_VEC`，**没有 ELF 加载、没有 `.gosmod` 解析、没有验签**。V3.4 的任务范围是"从零接上装载路径"，不是"迁移装载目标"。
- 该函数自己的注释承认 `CreateNode` **绕过了 audited-envelope 门禁**——`apply_mutation` 的 `CreateNode` 分支没有 `EdgeId` 可返回给调用方，也没有 `{props}` 负载可审计。`AddEdge` 那一半规规矩矩盖了 `K_GPM` 审计戳，`CreateNode` 那一半完全没有审计记录。这与 V3 计划的 **Parity 不变式**（一切来源的一切变更走同一条 gate + 同一个 capability 检查）正面冲突。V3.0 一旦用 `CreateNode` 铸造真实进程节点，这个洞从"记账不全"升级为"进程创建无审计"——列为 V3.0 的切片 0（见下）。
- `gos-runtime` 的 `MAX_NODES = 128`、`MAX_EDGES = 512`（[gos-runtime/src/lib.rs:94-95](../../crates/gos-runtime/src/lib.rs:94)）。今天 23 个 builtin 模块已占用节点；POSIX `fork` 一旦开始运行（每进程一节点 + 每 fd 一边），这个上限会迅速顶到——V3.1 单列一阶专门处理，不能留到撞墙才发现。

### 待更新到 `plan/V3_DEVELOPMENT_PLAN.md` 正文的具体点

1. 阶段总览表（第二节）整表替换为上表。
2. 附录 A（ADR-014 选项预览）加一段"选向记录"，指向 ADR-014 §六 而非停留在"推荐 A"的旧措辞。
3. 风险登记册新增一行："容量墙（`MAX_NODES=128`）在 fork 语义落地后成为真实风险，非假设性风险"。
4. sequencing 铁律新增一条：Parity 不变式的审计完整性检查（`CreateNode`/`AddEdge` 两条路径审计戳必须同时存在）作为 V3.0 退出判据之一。

## 第二层：ADR-019 §五 4-7 项近期切片

### 关键发现：切片 6（fork）有一个原 ADR 未写出的前置阻塞

ADR-019 §二 描述 fork 的能力克隆机制为"遍历父节点每条 `Use`/`Call` 出边，对每条边执行 `AddEdge`"。但 [gos-cypher-mut/src/lib.rs:111](../../crates/gos-cypher-mut/src/lib.rs:111) 的 `ReceptiveEdgeKind`（`AddEdge` 唯一接受的边类型枚举）今天只有四个变体：`Mount`/`Use`/`Depend`/`Link`——**没有 `Call`**。`k-cypher` 自己的 `CREATE` verb 给 `AddEdge` 传参时也只用到 `Mount`/`Use`/`Link` 三种（[k-cypher/src/lib.rs:610-635](../../crates/k-cypher/src/lib.rs:610)）；`RuntimeEdgeType::Call` 虽然在运行时层广泛存在（k-shell 展示、k-vk-host 渲染、gos-loader 加载时创建），但从未有一条经审计门禁的**创建**路径。

这意味着 fork 的地基不是 CoW 页表，而是先给 `ReceptiveEdgeKind` 补 `Call` 变体——顺带也回答了"外部（未来 SDK/gpm）能否合法创建 Call 边"这个门禁范围问题，避免重演 `CreateNode` 那种"能力先于审计"的漏洞。

### 切片表

| 切片 | 内容 | 依赖 | 落点文件 |
|---|---|---|---|
| **0** | 补 `CreateNode` 审计洞：`apply_mutation` 的 `CreateNode` 分支要产出可审计的记录（`EdgeId`/`{props}` 负载缺口，见第一层证据段） | 无 | `gos-cypher-mut` CreateNode 分支 |
| **0.5** | `ReceptiveEdgeKind` 加 `Call` 变体，`gos_runtime::apply_edge_mutation` 接住它；同时定门禁范围（谁能创建 Call 边） | 无 | `gos-cypher-mut/src/lib.rs:111`、`gos_runtime` |
| **4** | loader 复用到隔离域：`gos-loader/src/elf.rs` 的 ET_DYN 解析/`R_X86_64_RELATIVE` 重定位逻辑不变，加载目标从内核空间换成 `k_vmm::create_isolated_address_space`（[k-vmm/src/lib.rs:149](../../crates/k-vmm/src/lib.rs:149)）分配的域根；入口从 `module_init`/`module_event` dynsym 换成 ring3 跳板（`trampoline_enter`/`cr3_switch_into`，[gos-supervisor/src/lib.rs:2812](../../crates/gos-supervisor/src/lib.rs:2812)，已是真代码非 no-op） | 无（地基已在 ADR-019 §五 1-3 落地） | `gos-loader/src/elf.rs`、`gos-supervisor/src/lib.rs` |
| **5** | exec：进程节点 `NodeId` 不变，`executor_id` 原地替换 + 释放旧镜像窗口/重映射新镜像窗口（`k_vmm` 层操作）+ 清空非 CLOEXEC 的 `Use`/`Call` 出边。**需要一个小决定**：CLOEXEC 复用 `RuntimeEdgeType` 现有可变位还是新增属性字段（ADR-019 §三留的口子；新字段需过 ADR-015 minor-bump checklist，倾向新字段更干净） | 切片 4 | `gos-protocol` 边属性、`gos-supervisor` |
| **6** | fork(CoW)：新 `CreateNode`（用切片 0 修好的审计路径）铸造子节点 + 逐条 `AddEdge`（用切片 0.5 的 `Call` 变体）复制父节点 `Use`/`Call` 出边；`k_vmm` 页表标只读 + 缺页时复制（x86 硬件原生 CoW） | 切片 0、0.5，ADR-019 §五 2 项（已落地），fork-a 已选定 | `k_vmm`、`gos-cypher-mut` |
| **7** | 信号：`sigprocmask`（屏蔽表）/`sigaction`（handler 注册表）作为 `ExecutorContext`（[gos-protocol/src/lib.rs:1633](../../crates/gos-protocol/src/lib.rs:1633)，与 fd 表同一种"本地缓存、图是事实来源"风格）本地字段；投递路径直接复用现有 `post_signal`/`drain_control_signal`，不新增图设计 | ADR-019 §五 2 项（已落地） | `gos-protocol::ExecutorContext` |

依赖顺序：`0`/`0.5` 互相独立，可并行；`4` 独立于 `0`/`0.5`；`5` 只依赖 `4`；`6` 依赖 `0`+`0.5`+ADR-019 已落地的第2项；`7` 只依赖 ADR-019 已落地的第2项，可以最早开始或最后收尾都行。

## 未决事项（留给执行阶段前确认）

- 切片 5 的 CLOEXEC 复用位 vs 新字段——倾向新字段，需要过 ADR-015 minor-bump checklist，执行时应先确认。
- 切片 0/0.5 是否需要独立 ADR，还是作为 ADR-019 的补充章节直接落地——两者工作量都很小（各自不超过一个函数签名的改动+ 门禁范围文档化），建议不开新 ADR，在 ADR-019 里加一节记录即可，但这是执行时可以重新评估的判断。
