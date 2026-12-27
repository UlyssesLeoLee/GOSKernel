# GOS 当前执行 Backlog

| 项目 | 内容 |
|---|---|
| 文档编号 | GOS-DOC-04-02 |
| 所属阶段 | 04・实施计划 |
| 版本 / 状态 | v1.8 / 现行 |
| 作成 / 审核 / 批准 | GOS 核心团队 |
| 基线日期 | 2026-06-30 |
| 最终更新 | 2026-09-24 |

**变更履历**

| 版本 | 日期 | 变更内容 | 作成者 |
|---|---|---|---|
| v1.8 | 2026-09-24 | **勾选状态与正文一致性订正（3 处）**：① Phase D「ADR-011」条目正文写明"本条视为已完成"但勾选框为 `[ ]`，改为 `[x]`；②「文档与治理同步项」中 `GOS_ARCH_v2.md` crate 职责补齐一项，随 [GOS_ARCH_v2.md](../02_基本设计/GOS_ARCH_v2.md) v2.15 新增 §4.4 而解决，改为 `[x]`；③ 同节「补齐 ADR-002 / ADR-003」一项的两个前提（ADR-002 模板化、ADR-003 缺档核实）分别已于 2026-08-13、2026-08-11 满足但长期未勾选，改为 `[x]` 并注明结案依据 | GOS 核心团队 |
| v1.7 | 2026-09-18 | **补齐连续多轮标记的最高优先级待跟进项**：Phase C 勾选清单自 v1.5（2026-07-06，V3.06 基线）起停滞的 V3.07~V3.128（122 次硬化迭代）缺口，按既有分组风格补充为 4 组已完成子项（图论算法套件收官、图熵与经典拓扑指数基础族、拓扑指数命令族第一/第二阶段）；新增「Phase D：ADR 驱动的能力扩展序列」清单，登记 ADR-002、ADR-006~ADR-019 共 15 篇 ADR 的落地状态，口径取自各 ADR 自身文档管理票与 [GOS_ARCH_v2.md §八](../02_基本设计/GOS_ARCH_v2.md)（均为已审校口径，未新增技术判断）。**本项待跟进事项标记为已解决**，见 [README.md 待跟进事项](../README.md#待跟进事项) | GOS 核心团队 |
| v1.6 | 2026-07-30 | **轻量状态同步**（非逐迭代 backlog 核对）：本文档 Phase 勾选清单自 v1.5（2026-07-06，V3.06 基线，1033 host tests）起未再更新，期间 V3.07~V3.128 已交付 122 次硬化迭代、累计约 2251 host tests。本轮仅补充顶部统计口径提示，**不**逐条勾选新增子项——完整的逐迭代 backlog 核对已连续多轮标记为独立任务，规模已达 122 项，建议专门安排一轮处理 | GOS 核心团队 |
| v1.0 | 2026-06-30 | 纳入日系工程阶段目录（04_实施计划） | GOS 核心团队 |
| v1.1 | 2026-07-01 | 补充文档管理信息 | GOS 核心团队 |
| v1.2 | 2026-07-01 | **口径修正**：Phase A 两条未勾选项与 [implementation_plan_v0_1_zh.md](./implementation_plan_v0_1_zh.md)、[GOS_ARCH_v2.md](../02_基本设计/GOS_ARCH_v2.md) 记载的"Phase A 已于 2026-04-25 完成、allowlist 为零"相矛盾，予以勾选并补充说明；同步补充 Phase B 已完成项 | GOS 核心团队 |
| v1.3 | 2026-07-02 | **口径修正**：Phase C「开发者工作流、调试、观测、可视化」一项此前长期显示为完全未完成，与 V2.8~V2.42 期间已交付的进程管理 / 图论分析命令族（共 34 项硬化日志、约 340 项 host 测试）事实不符，补充展开为已完成子项清单；父项因可视化 GUI 与开发者工作流仍未开工而保持未勾选 | GOS 核心团队 |
| v1.4 | 2026-07-03 | 补充 V2.43~V2.65 已交付的第二代图论分析、图健康度指标、节点属性存储三条命令族（共 23 项硬化日志、约 190 项 host 测试）为 Phase C 已完成子项；父项仍因 GUI 可视化与开发者调试指南未开工而保持未勾选 | GOS 核心团队 |
| v1.5 | 2026-07-06 | 补充 V2.66~V3.06 已交付的网络科学扩展指标、图分析工具化、第三代结构分解与经典图论算法套件三条命令族（共 41 项硬化日志、累计 host tests 达 1033）为 Phase C 已完成子项；归档 V2.94~V3.06 共 13 份硬化日志至 `06_运维维护/hardening/`；新增识别到的文档债项：V2.95~V3.06 中多篇硬化日志仍为纯英文撰写，中文化缺口尚未清零 | GOS 核心团队 |

> 文件路径沿用历史名称，内容已切换为当前版本的执行清单。

> **现状同步提示（2026-09-18，v1.7）**：以下勾选清单此前仅详细列举至 V3.06（1033 host tests，2026-07-06），V3.07~V3.128 共 122 次硬化迭代已于本轮补齐为 Phase C 下方 4 组已完成子项；ADR-002、ADR-006~ADR-019 共 15 篇 ADR 已于本轮补齐为新增的「Phase D」清单。权威技术口径仍以 [GRAPH_CLI_COMMANDS_zh.md](../03_详细设计/GRAPH_CLI_COMMANDS_zh.md)、[GOS_ARCH_v2.md](../02_基本设计/GOS_ARCH_v2.md)、[implementation_plan_v0_1_zh.md](./implementation_plan_v0_1_zh.md) 为准，本清单只做完成状态汇总，不重复维护细节。

## 已完成基线

- [x] `hypervisor` 切到 minimal bootstrap
- [x] builtin graph 启动链接管主启动路径
- [x] `gos-supervisor::service_system_cycle` 成为 steady-state 服务入口
- [x] `k-shell` 支持 graph CLI、theme.current、clipboard.mount、输入历史
- [x] `k-cypher` 提供受控 Cypher v1 子集
- [x] `k-cuda-host` 提供 host-backed CUDA bridge

## Phase A：清零 legacy island — ✅ 已完成（2026-04-25）

- [x] 为每个 legacy crate 指定迁移 owner 和迁移顺序（迁移已全部完成，历史 owner 分配记录见提交历史）
- [x] `k-panic` 已迁到 manifest-native / executor-driven
- [x] `k-serial` 已迁到 manifest-native / executor-driven
- [x] `k-gdt` 已迁到 manifest-native / executor-driven
- [x] `k-cpuid` 已迁到 manifest-native / executor-driven
- [x] `k-pic` 已迁到 manifest-native / executor-driven
- [x] `k-pit` 迁到 manifest-native / executor-driven
- [x] `k-ps2` 迁到 manifest-native / executor-driven
- [x] `k-idt` 迁到 manifest-native / executor-driven
- [x] `k-pmm` 迁到 manifest-native / executor-driven
- [x] `k-vmm` 迁到 manifest-native / executor-driven
- [x] `k-heap` 迁到 bootstrap/legacy-provider 过渡角色后继续收缩
- [x] 每迁完一个 crate，就同步收紧 verifier allowlist（allowlist 现已收敛为零，`BuiltinModule` 仅剩 `Native` 变体）

## Phase B：补齐原子化底座 — ✅ 主干已完成（2026-04-26），子分片持续收口

- [x] 真实模块镜像格式与装载路径（ELF 最小切片，见 B.4.6）
- [x] 独立 module image map / relocate（`R_X86_64_RELATIVE` 重定位已实现；其余重定位类型待续）
- [x] 独立 domain page table 创建（B.4.1 `create_isolated_address_space`）
- [x] CR3 切换执行与返回 supervisor（B.4.4 trampoline + `DomainGuard` RAII）
- [x] `NodeTemplate -> NodeInstance` 派生与销毁（B.2）
- [x] ready lane / restart lane / revoke lane 完整闭环
- [x] `ResourceId` 注册与 claim/revoke/epoch fencing
- [x] `HeapQuota`、授页、回收、超限拒绝（B.3）
- [x] fault attribution 与 restart / degraded mode（B.1、B.5）
- [x] host harness 与 QEMU smoke 同步覆盖这些底座能力
- [ ] B.4.6.2 — dynamic symbol table 解析（`module_init`/`module_event`/`module_stop` 入口偏移）
- [ ] B.4.6.3 — 外部 `.gosmod` 文件从 FAT32 装载并启动
- [ ] B.4.6.4 — manifest 嵌入 `.gos.manifest` section + 完整性校验
- [ ] 真实跨 domain 越权访问端到端验证（需至少两个外部 ELF 模块）

## Phase C：图原生控制面

- [ ] shell 只保留图客户端与控制职责
- [ ] cypher 文档与行为继续严格限制在受控子集
- [ ] AI 控制面统一走 supervisor / runtime 可审计路径
- [ ] CUDA bridge 绑定稳定的 resource / instance 模型
- [ ] 开发者工作流、调试、观测、可视化在底座稳定后再增强
  - [x] 进程 / 边巡检：`nodes` `edges` `proc/ps` `stat`（V2.8~V2.15，5 项硬化日志）
  - [x] 拓扑变更与健康巡检：`graph diff <epoch>` `graph topo` `graph health`（V2.13、V2.16~V2.18，4 项硬化日志）
  - [x] 遥测 / 日志 / 启动校验：`metrics export` `journal` `boot verify`（V2.9~V2.11，3 项硬化日志）
  - [x] 节点生命周期管理：`plugins/lsmod` `kill` `resume` `node info` `node trace(+clear)` `node log(+clear)` `uname` `node stat clear`（V2.20~V2.29，10 项硬化日志）
  - [x] 实时监视：`graph watch / watch proc`（V2.30）
  - [x] 图论分析命令族（第一代）：`path` `cycles` `toposort` `scc` `condensation` `reachable` `bipartite` `degree` `centrality` `closeness` `eccentricity` `katz`（V2.31~V2.42，12 项硬化日志，第一代图论算法套件收官）
  - [x] 排名与结构分析（第二代）：`pagerank` `hits` `community` `spanning` `color` `mst` `shortest` `flow` `between` `attractor` `sim`（V2.43~V2.54，12 项硬化日志）
  - [x] 节点属性存储（PAL_U32 图原生化重构）：`node attr set/get/list` `node attr list u8`（V2.55~V2.62，8 项硬化日志）
  - [x] 图健康度指标：`density` `clustering` `transitivity` `kcore` `assortativity`（V2.59~V2.65，5 项硬化日志）
  - [x] 网络科学扩展指标：`reciprocity` `modularity` `rich club` `girth` `wiener` `harmonic` `peripheral` `center` `efficiency` `avg clustering` `local efficiency` `small world` `scale free` `power law` `summary` `diameter`（V2.66~V2.82，17 项硬化日志）
  - [x] 图分析工具化：指标快照留存 / 对比（`graph snapshot` `graph compare`）、链路预测（`graph predict`，CN/Jaccard/Adamic-Adar/RA）（V2.83~V2.84，2 项硬化日志）
  - [x] 第三代结构分解与经典图论算法套件：割点/割边、欧拉路径、DAG 关键路径与分层、支配树、反馈弧集、二分匹配、2ECC、k-truss、最大团、最大独立集、最小顶点覆盖、最小支配集、最小路径覆盖、最小生成树形图、反馈点集、全局最小割、Hamiltonian 检测、弦图识别、双连通分量、边介数中心性（V2.85~V3.06，22 项硬化日志）
  - [x] 图论算法套件收官：`vertex connectivity`（Even 1975 节点分裂最大流）`edge coloring`（贪心 Vizing）`graph spectral analysis`（谱半径 + 代数连通度）（V3.07~V3.09，3 项硬化日志）
  - [x] 图信息论与经典拓扑指数基础族：`graph entropy`（度数分布香农熵）`graph zagreb`（Zagreb M1/M2 + Randić R + Albertson I）（V3.10~V3.11，2 项硬化日志）
  - [x] 拓扑指数命令族第一阶段：`graph topo`~`graph topo19`（SC/GA/AZI、H/ABC/F、距离系 Wiener/Szeged/Harary、传输量系、离心率系、补图指数等 19 组、57 个分子图拓扑描述符）（V3.12~V3.30，19 项硬化日志）
  - [x] 拓扑指数命令族第二阶段（Neighborhood S-variant，以邻域度和 S(v) 替代顶点度数 d(v) 代入已有公式衍生）：`graph topo20`~`graph topo117`（Sombor 变体、顶点/边幂次序列等 98 组、294 个邻域拓扑指数）（V3.31~V3.128，98 项硬化日志）；至此拓扑指数命令族累计 117 组、约 351 个描述符，累计约 2251 个 host tests，权威口径见 [GRAPH_CLI_COMMANDS_zh.md §十五~§十七](../03_详细设计/GRAPH_CLI_COMMANDS_zh.md)
  - [ ] 图形化 / 可视化界面（当前仅有文本终端 `k-shell` + VECTOR DECK 面板，无独立 GUI 工具）
  - [ ] 面向外部开发者的调试工作流文档（当前 CLI 手册见 [GRAPH_CLI_COMMANDS_zh.md](../03_详细设计/GRAPH_CLI_COMMANDS_zh.md)，但尚无面向新贡献者的调试指南）
  - [ ] 硬化日志中文化缺口：截至本轮，`06_运维维护/hardening/` 内仍有少量历史迭代维持双语或存在个别口径瑕疵（V3.100/V3.117 测试计数问题，详见 [README.md 待跟进事项](../README.md#待跟进事项)），整体中文化覆盖率已很高，非新增缺口
  - 完整命令清单与版本对应关系见 [GRAPH_CLI_COMMANDS_zh.md](../03_详细设计/GRAPH_CLI_COMMANDS_zh.md) §七~§十七

## Phase D：ADR 驱动的能力扩展序列（对应 [GOS_ARCH_v2.md §八](../02_基本设计/GOS_ARCH_v2.md)）

> V3.128 前后，开发重心从"拓扑指数硬化迭代"转向 ADR（Architecture Decision Record）驱动的能力扩展。以下状态口径取自各 ADR 自身文档管理票，本清单只做完成度汇总。

- [x] ADR-001 边代数宪法 — 提案（待批准），property test 已全绿
- [x] ADR-002 图重写引擎语义 — §六渲染模型已批准（图即场景），其余条款仍为提案
- [x] ADR-004 Cypher Mutation 可见性语义 — 已批准（Epoch-Published 模型）
- [x] ADR-006 capability 检查迁向 Grant 图查询 — 已选向并落地（影子验证层）
- [x] ADR-007 `gos-hal::display` trait 范围界定 — 已选向
- [x] ADR-008 `NodeId`↔`VectorAddress` 跨域映射 — 已选向，部分待 B.4.6
- [x] ADR-009 F.5 与截图落盘依赖范围 — 已选向
- [x] ADR-010 F.5 落地路径 — 已选向并落地
- [x] ADR-011 `crates/hypervisor` 改名范围 — 选项 A 已落地（2026-08-03，commit `1213b9b`），文档状态已同步更正（v1.8 订正：此前正文写明"视为已完成"但勾选框仍为未勾选，形式与内容不一致）
- [x] ADR-012 Fast-path 标签节点 — 已选向并落地
- [x] ADR-013 真机显示 MVP — 已选向并部分落地（virtio-gpu 骨架）
- [x] ADR-014 进程＝子图模型 + 兼容层策略 — 已选向 B（POSIX-native-first）
- [x] ADR-015 ABI 版本治理 — 已选向并落地
- [x] ADR-016 gpm 包格式 — 已选向并部分落地（`gpm list`/`gpm install` 已在 [GRAPH_CLI_COMMANDS_zh.md §十六](../03_详细设计/GRAPH_CLI_COMMANDS_zh.md) 登记）
- [x] ADR-017 AI principal 与通路统一 — 已选向并落地
- [x] ADR-018 bootloader 0.9→0.11+ UEFI 迁移 — 已落地（2026-08-04）
- [x] ADR-019 POSIX 原生用户态进程 — §五第 1-6 项、§四信号均已落地，`fork` 图层与内存 CoW 机制两半尚待桥接，`Privilege::User` 门禁仍待开启（正文由源仓库持续同步维护）
- [ ] k-rope 绳索物理子系统（V3.103 起，XPBD 应变限制 + 材质属性测试，18 项测试）目前无对应 CLI 命令，属拓扑指数系列之外的独立分支，暂不计入 Phase C/D 任一清单
- 完整 ADR 决策记录见 [GOS详细设计书.xlsx](../03_详细设计/GOS详细设计书.xlsx) ADR 决策记录 sheet 与 [03_详细设计](../03_详细设计/) 目录下各 ADR 原文

## 文档与治理同步项

- [x] 架构文档只讲当前事实 + 后续路线图（GOS_ARCH_v2.md）
- [x] 治理文档固定为零新增 legacy 口径（GOS_GOVERNANCE_v0_2.md、RULE_GRAPH_PRIME.md）
- [x] README 与 CLI/Cypher/Network 文档持续和实现对齐（2026-07-01 已对照 `k-shell/src/proc.rs` 源码补齐 `nodes`/`edges`/`graph diff`/`journal`/`metrics export`/`boot verify`/`proc` 命令族；2026-07-02 补齐 V2.16~V2.42 图拓扑 / 进程管理 / 图论分析命令族；2026-07-03 补齐 V2.43~V2.65 第二代图论分析 / 图健康度 / 节点属性存储命令族；2026-07-06 补齐 V2.66~V3.06 网络科学扩展指标 / 图分析工具化 / 第三代结构分解算法套件命令族，详见 [GRAPH_CLI_COMMANDS_zh.md](../03_详细设计/GRAPH_CLI_COMMANDS_zh.md)）
- [ ] 硬化日志系列中文化缺口清零（2026-07-02 发现 V2.15~V2.41 共 23 篇硬化日志仍为英文、V2.15 未归位至 `06_运维维护/hardening/`，已全部核对源码后中文化并补齐索引；2026-07-03 补齐 V2.43~V2.49、V2.51~V2.54 共 11 篇纯英文硬化日志的中文化；2026-07-06 归档 V2.94~V3.06 时发现该批次内 V2.95~V3.06 等多篇硬化日志再次以纯英文撰写，缺口重新出现，尚未中文化，详见 [doc/README.md](../README.md)）
- [x] 所有核心文档统一 `NodeId` / `VectorAddress` / `ModuleDescriptor` / `NodeInstance` 术语
- [x] `GOS_ARCH_v2.md` 补齐 `gos-ai-bridge`/`gos-cluster`/`gos-cypher-mut`/`gos-journal`/`gos-log`/`gos-rewrite`/`gos-sign`/`gos-verify`/`gos-vfs`/`k-core`/`k-chat`/`k-fat32`/`k-nim`/`k-vk-host` 等 V2 阶段新增 crate 的职责说明（2026-07-01 审阅发现的文档缺口）——**2026-09-24 已解决**：[GOS_ARCH_v2.md §4.4](../02_基本设计/GOS_ARCH_v2.md)（v2.15）按根 `Cargo.toml` 47 个成员全量核对，补齐此前未收录的 27 个 crate（含本条所列 14 个及 `k-fb`/`k-rast`/`k-scene`/`k-assets`/`k-rope`/`k-virtio-gpu`/`gos-gfx-protocol`/`gos-mutation-dispatch` 等）
- [x] 补齐 ADR-002 / ADR-003 文档或在 ADR-004 中移除失效引用（2026-07-01 审阅发现）——**已解决**：ADR-002 已于 2026-08-13 模板化迁入 [03_详细设计](../03_详细设计/ADR-002-rewrite-engine.md)；ADR-003 经 2026-08-11 全历史检索确认从未对应过任何文件（见 [GOS_ARCH_v2.md §八](../02_基本设计/GOS_ARCH_v2.md) 脚注），ADR-004 中的引用按"不回溯改写历史文本"原则保留，并已于 2026-09-24 在 ADR-004 前置说明处追加现状注记。本条此前两项前提均已满足但未同步勾选，2026-09-24 订正
