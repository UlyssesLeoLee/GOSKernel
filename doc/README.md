# GOS 文档索引

| 项目 | 内容 |
|---|---|
| 文档编号 | GOS-DOC-00-00 |
| 所属阶段 | 全阶段（文档体系索引） |
| 版本 / 状态 | v2.1 / 现行 |
| 作成 / 审核 / 批准 | GOS 核心团队 |
| 基线日期 | 2026-06-30 |
| 最终更新 | 2026-11-19 |

**变更履历**

| 版本 | 日期 | 变更内容 | 作成者 |
|---|---|---|---|
| v2.0 | 2026-11-18 | 索引结构重构：移除文档内嵌的逐轮优化摘要、履历式作业记录与最终更新段（逐字迁入 [CHANGELOG_文档优化历程.md](CHANGELOG_文档优化历程.md)）；本索引保留目的、管理规则、文档体系、各阶段文档一览与未决事项；硬化日志索引改为折叠区块。各文档条目与正文未作改动 | GOS 核心团队 |
| v2.1 | 2026-11-19 | 定期核对：WIKI 架构决策索引 ADR-002 / ADR-003 行订正为现状；WIKI「创建链接」笔记补全（原为空文件）；第 5 节新增 ISSUE-11（ADR-005 票面与正文状态块不一致，需用户判断）。正式文档正文未改动 | GOS 核心团队 |

---

## 1 · 目的与适用范围

本索引收录 `doc/` 下全部文档，按日系软件工程生命周期分为 00〜06 阶段。同一主题通常同时提供 Markdown 正文与 Excel 结构化版本（中文），两者对应关系见各阶段文档一览。

## 2 · 文档管理规则

- 阶段核心文档在标题下方附文档管理票（文档编号 / 版本 / 状态 / 作成・审核・批准 / 最终更新），并附变更履历。
- 变更履历每条只记录该版的变更要点；核查过程、轮次摘要等作业记录不写入产品文档，归档于 [CHANGELOG_文档优化历程.md](CHANGELOG_文档优化历程.md)。
- 06_运维维护/hardening 为历史记录，事实不回溯改写；勘误以追加注记的方式处理。
- `doc/` 根目录残留的 ADR 文件多为指向 03_详细设计 正文的跳转存根，原路径保留，便于旧链接追溯。
- 标注「需用户判断」的事项超出文档优化的授权范围，未经用户决定不做修改（见第 5 节）。

## 3 · 文档体系

00 项目管理 → 01 需求定义 → 02 基本设计 → 03 详细设计 → 04 实施计划 → 05 测试验证 → 06 运维维护

ADR 归入 03 阶段，硬化日志与运维笔记归入 06 阶段。

## 4 · 各阶段文档一览

### 4.1 00 · 项目管理

| 文件 | 格式 | 内容 |
|------|------|------|
| [GOS_GOVERNANCE_v0_2.md](00_项目管理/GOS_GOVERNANCE_v0_2.md) | MD | 治理规则 v0.2 — 分支策略 / 代码口径 / 提交规范 |
| [RULE_GRAPH_PRIME.md](00_项目管理/RULE_GRAPH_PRIME.md) | MD | Graph Prime 规则 — 仓库不可谈判约束，所有变更的最终裁判 |
| [GITHUB_DESCRIPTION_020.md](00_项目管理/GITHUB_DESCRIPTION_020.md) | MD | GitHub 项目主页对外说明（v0.2 Vector Mesh 架构） |
| [GOS项目管理台账.xlsx](00_项目管理/GOS项目管理台账.xlsx) | **XLSX** | 里程碑状态表 / Prime 规则台账 / 治理规则摘要 |

---

### 4.2 01 · 需求定义

| 文件 | 格式 | 内容 |
|------|------|------|
| [GOS_RUNTIME_v0.1_SPEC.md](01_需求定义/GOS_RUNTIME_v0.1_SPEC.md) | MD | Graph Runtime v0.1 完整规范 — boot / 调度 / 存储 / 隔离 / 可观测性 |
| [GOS系统需求规格书.xlsx](01_需求定义/GOS系统需求规格书.xlsx) | **XLSX** | 功能需求 20 条（FR / NFR）× 优先级 / 阶段 / 状态 + 关键设计决策清单 |

---

### 4.3 02 · 基本设计

| 文件 | 格式 | 内容 |
|------|------|------|
| [GOS_ARCH_v2.md](02_基本设计/GOS_ARCH_v2.md) | MD | **主线架构文档** — 系统全景 + 路线图（已完成 vs 未完成明确区分）；§4.4 收录 workspace 全部 47 个 crate 职责（2026-09-24 补齐） |
| [design_v0_1_master_zh.md](02_基本设计/design_v0_1_master_zh.md) | MD | 工作区设计总览 — 模块划分 / 边代数 / 向量寻址空间 |
| [GRAPH_NATIVE_SCHEDULING_zh.md](02_基本设计/GRAPH_NATIVE_SCHEDULING_zh.md) | MD | 图原生执行模型 — CPU 上下文切换映射为纯 graph mutation |
| [GOS基本设计书.xlsx](02_基本设计/GOS基本设计书.xlsx) | **XLSX** | 模块职责表（workspace 47 crate 全覆盖，2026-09-24 同步）/ 启动序列 7 步骤 / 边语义表（10 条边 × primitive 分解） |

---

### 4.4 03 · 详细设计

| 文件 | 格式 | 内容 |
|------|------|------|
| [ADR-001-edge-algebra-constitution.md](03_详细设计/ADR-001-edge-algebra-constitution.md) | MD | 边代数宪法 — 4 primitive + 4 属性，宪法级，批准后不可向后兼容修改 |
| [ADR-002-rewrite-engine.md](03_详细设计/ADR-002-rewrite-engine.md) | MD | 图重写引擎语义 — §六渲染模型已批准（B「图即场景」），其余条款仍为提案（本轮 2026-08-13 迁移至本模板） |
| [ADR-004-mutation-visibility.md](03_详细设计/ADR-004-mutation-visibility.md) | MD | Cypher Mutation 可见性语义 — Epoch-Published 模型（已批准；2026-09-24 订正前置引用注记） |
| [ADR-006-capability-graph-migration.md](03_详细设计/ADR-006-capability-graph-migration.md) | MD | capability 检查迁向 Grant 图查询 — 已选向并落地（影子验证层，本轮 2026-08-13 迁移至本模板） |
| [ADR-007-display-hal-scope.md](03_详细设计/ADR-007-display-hal-scope.md) | MD | `gos-hal::display` trait 范围界定 — 已选向（本轮 2026-08-13 迁移至本模板） |
| [ADR-008-cross-domain-grant-mapping.md](03_详细设计/ADR-008-cross-domain-grant-mapping.md) | MD | `NodeId`↔`VectorAddress` 跨域映射 — 已选向，部分待 B.4.6（本轮 2026-08-13 迁移至本模板） |
| [ADR-009-f5-screenshot-scope.md](03_详细设计/ADR-009-f5-screenshot-scope.md) | MD | F.5 与截图落盘依赖范围 — 已选向（本轮 2026-08-13 迁移至本模板） |
| [ADR-010-f5-persistent-storage-path.md](03_详细设计/ADR-010-f5-persistent-storage-path.md) | MD | F.5 落地路径 — 已选向并落地（本轮 2026-08-13 迁移至本模板） |
| [ADR-011-hypervisor-rename-scope.md](03_详细设计/ADR-011-hypervisor-rename-scope.md) | MD | `crates/hypervisor` 改名范围 — 提案待选向（本轮 2026-08-13 迁移至本模板） |
| [ADR-012-fast-path-node-tagging.md](03_详细设计/ADR-012-fast-path-node-tagging.md) | MD | Fast-path 标签节点 — 已选向并落地（本轮 2026-08-13 迁移至本模板） |
| [ADR-013-real-hardware-display-mvp.md](03_详细设计/ADR-013-real-hardware-display-mvp.md) | MD | 真机显示 MVP — 已选向并部分落地（virtio-gpu 骨架；本轮 2026-08-13 迁移至本模板） |
| [ADR-014-process-as-subgraph-compat-strategy.md](03_详细设计/ADR-014-process-as-subgraph-compat-strategy.md) | MD | 进程＝子图模型 + 兼容层策略 — 已选向 B（POSIX-native-first，本轮 2026-08-13 迁移至本模板） |
| [ADR-015-abi-stability-versioning-policy.md](03_详细设计/ADR-015-abi-stability-versioning-policy.md) | MD | ABI 版本治理 — 已选向并落地（本轮 2026-08-13 迁移至本模板） |
| [ADR-016-package-as-subgraph-format.md](03_详细设计/ADR-016-package-as-subgraph-format.md) | MD | gpm 包格式 — 已选向并部分落地（本轮 2026-08-13 迁移至本模板） |
| [ADR-017-ai-principal-path-unification.md](03_详细设计/ADR-017-ai-principal-path-unification.md) | MD | AI principal 与通路统一 — 已选向并落地（本轮 2026-08-13 迁移至本模板） |
| [ADR-018-bootloader-uefi-migration.md](03_详细设计/ADR-018-bootloader-uefi-migration.md) | MD | bootloader 0.9→0.11+ 迁移 — UEFI 真机启动第一步（已落地，2026-08-04；本轮 2026-08-11 迁移至本模板） |
| [ADR-019-posix-process-graph-native-semantics.md](03_详细设计/ADR-019-posix-process-graph-native-semantics.md) | MD | POSIX 原生用户态进程 — fork/exec/信号图论原生语义（§五第 1-5 项、§四信号、第 6 项图层与 CoW 机制均已落地，两半尚待桥接；`Privilege::User` 门禁仍待开启；正文由源仓库提交持续同步维护，最新 2026-08-13） |
| [PHASE_B4_DOMAIN_ISOLATION.md](03_详细设计/PHASE_B4_DOMAIN_ISOLATION.md) | MD | Phase B.4 地址空间隔离设计 — CR3 / 模块镜像隔离（B.4.1~B.4.6） |
| [GRAPH_CLI_COMMANDS_zh.md](03_详细设计/GRAPH_CLI_COMMANDS_zh.md) | MD | k-shell CLI 完整指令手册（口径：仅记录已实现命令） |
| [CYPHER_NODE_zh.md](03_详细设计/CYPHER_NODE_zh.md) | MD | K_CYPHER 节点手册 — Cypher v1 子集语法 / 权限模型 |
| [NETWORK_NODE_zh.md](03_详细设计/NETWORK_NODE_zh.md) | MD | K_NET 网络节点说明 — QEMU 虚拟网卡接入与链路状态 API |
| [PHASE_I_GRAPHICS.md](03_详细设计/PHASE_I_GRAPHICS.md) | MD | Phase I 图形管线设计稿（Host-Bridged Vulkan，2026-05-17 起草）— 含独立"实施现状"追记：线 A host 端 wgpu 可视化、线 B 内核内软光栅 UI 均部分完成，测试工程化/真实 carrier 未启动（本轮 2026-08-24 从 `doc/` 根目录孤儿文档归位） |
| [GOS详细设计书.xlsx](03_详细设计/GOS详细设计书.xlsx) | **XLSX** | ADR 决策记录台账（ADR-001~ADR-019 共 18 行，2026-08-14 补齐）/ CLI 命令规格（37条）/ 节点规格表 / 地址空间隔离设计 |

---

### 4.5 04 · 实施计划

| 文件 | 格式 | 内容 |
|------|------|------|
| [implementation_plan_v0_1_zh.md](04_实施计划/implementation_plan_v0_1_zh.md) | MD | 当前实施路线图 — Phase A/B/C 阶段目标 / 退出条件 |
| [task_v0_1_zh.md](04_实施计划/task_v0_1_zh.md) | MD | 执行 Backlog — 已完成基线 + 待办任务清单 |
| [GOS实施计划书.xlsx](04_实施计划/GOS实施计划书.xlsx) | **XLSX** | 阶段路线图（Phase A/B/C/D）/ 任务 Backlog（44 条任务 × 优先级 / 状态，2026-09-24 同步至 V3.128 + Phase D） |

---

### 4.6 05 · 测试验证

| 文件 | 格式 | 内容 |
|------|------|------|
| [SYSTEM_TEST_REPORT.md](05_测试验证/SYSTEM_TEST_REPORT.md) | MD | 系统测试报告 2026-04-28 — QEMU 启动全流程验收 / PluginGroup 架构验证 |
| [GOS测试报告书.xlsx](05_测试验证/GOS测试报告书.xlsx) | **XLSX** | 测试结果总览（8项）/ Boot 序列详单（17 milestone）/ 测试环境配置 |

---

### 4.7 06 · 运维维护

| 文件 | 格式 | 内容 |
|------|------|------|
| [INSTALL_BARE_METAL_zh.md](06_运维维护/INSTALL_BARE_METAL_zh.md) | MD | 裸机安装指南 — 无开发环境目标机器的完整安装路径 |
| [ops-notes/OPS_MODULE_HEALTH.md](06_运维维护/ops-notes/OPS_MODULE_HEALTH.md) | MD | 模块健康与故障恢复 — `modules`/`restart <name>` 命令，故障策略状态机（本轮 2026-08-24 从 `doc/` 根目录孤儿文档归位） |
| [ops-notes/OPS_MODULE_RESTART_HISTORY_RESET.md](06_运维维护/ops-notes/OPS_MODULE_RESTART_HISTORY_RESET.md) | MD | 模块重启计数清零 — `unfault <name>` 命令，对标 `systemctl reset-failed`（本轮 2026-08-24 归位） |
| [ops-notes/OPS_MODULE_ABI_VERSION_GATE.md](06_运维维护/ops-notes/OPS_MODULE_ABI_VERSION_GATE.md) | MD | 模块 ABI 版本门禁 — `MODULE_ABI_VERSION` 轴校验（ADR-015 三轴之轴②）（本轮 2026-08-24 归位并中文化，原文为英文） |
| [ops-notes/OPS_JOURNAL_PROTOCOL_VERSION_GATE.md](06_运维维护/ops-notes/OPS_JOURNAL_PROTOCOL_VERSION_GATE.md) | MD | Journal 控制平面协议版本门禁 — `CONTROL_PLANE_PROTOCOL_VERSION` 轴校验（ADR-015 三轴之轴③）（本轮 2026-08-24 归位并中文化，原文为英文） |
| [ops-notes/OPS_SUPERVISOR_SNAPSHOT.md](06_运维维护/ops-notes/OPS_SUPERVISOR_SNAPSHOT.md) | MD | Supervisor 快照视图 — `sup`/`supervisor` 命令字段说明（本轮 2026-08-24 归位并中文化，原文为英文） |
| [ops-notes/OPS_INSTANCE_RESOURCE_USAGE.md](06_运维维护/ops-notes/OPS_INSTANCE_RESOURCE_USAGE.md) | MD | 实例资源占用视图 — `resources`/`res` 命令，堆/GPU 配额快照（本轮 2026-08-24 从 `doc/` 根目录孤儿文档归位） |
| [GOS运维日志汇总.xlsx](06_运维维护/GOS运维日志汇总.xlsx) | **XLSX** | 硬化日志汇总表（V2.0~V3.128，229次，2026-08-14 补齐）/ 裸机安装操作规程（7步骤） |

<details>
<summary>硬化日志索引（229 篇，点击展开）</summary>

| 文件 | 格式 | 内容 |
|------|------|------|
| [hardening/HARDENING_LOG_2026-06-30.md](06_运维维护/hardening/HARDENING_LOG_2026-06-30.md) | MD | V2.0 — 消除全工作区 clippy 警告 |
| [hardening/HARDENING_LOG_2026-06-30_V2.1.md](06_运维维护/hardening/HARDENING_LOG_2026-06-30_V2.1.md) | MD | V2.1 — MutationDispatcher 接入真实 runtime |
| [hardening/HARDENING_LOG_2026-06-30_V2.2.md](06_运维维护/hardening/HARDENING_LOG_2026-06-30_V2.2.md) | MD | V2.2 — fault attribution audit 路径 + ADR-004 |
| [hardening/HARDENING_LOG_2026-06-30_V2.3.md](06_运维维护/hardening/HARDENING_LOG_2026-06-30_V2.3.md) | MD | V2.3 — RewriteEngine match→guard→emit 骨架 |
| [hardening/HARDENING_LOG_2026-06-30_V2.4.md](06_运维维护/hardening/HARDENING_LOG_2026-06-30_V2.4.md) | MD | V2.4 — Supervisor 接入 RewriteEngine + Quiescence |
| [hardening/HARDENING_LOG_2026-06-30_V2.5.md](06_运维维护/hardening/HARDENING_LOG_2026-06-30_V2.5.md) | MD | V2.5 — Subscribe 反应式机制 + epoch-diff 空帧跳过 |
| [hardening/HARDENING_LOG_2026-06-30_V2.6.md](06_运维维护/hardening/HARDENING_LOG_2026-06-30_V2.6.md) | MD | V2.6 — metrics 命令 + epoch-diff idle skip |
| [hardening/HARDENING_LOG_2026-06-30_V2.7.md](06_运维维护/hardening/HARDENING_LOG_2026-06-30_V2.7.md) | MD | V2.7 — Boot Manifest 静态图 + 27 条 EdgeAbsent 自愈规则 |
| [hardening/HARDENING_LOG_2026-07-01_V2.8.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.8.md) | MD | V2.8 — nodes / nodes faulted / nodes summary 命令 |
| [hardening/HARDENING_LOG_2026-07-01_V2.9.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.9.md) | MD | V2.9 — boot verify / boot status 命令 |
| [hardening/HARDENING_LOG_2026-07-01_V2.10.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.10.md) | MD | V2.10 — metrics export 命令 + telemetry API harness |
| [hardening/HARDENING_LOG_2026-07-01_V2.11.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.11.md) | MD | V2.11 — journal 命令 + decode_kind 修复 + 14 测试 |
| [hardening/HARDENING_LOG_2026-07-01_V2.12.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.12.md) | MD | V2.12 — edges 命令 + gos-edge-inspect-harness 10 测试 |
| [hardening/HARDENING_LOG_2026-07-01_V2.13.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.13.md) | MD | V2.13 — graph diff 命令 + 结构突变差分环 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-01_V2.14.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.14.md) | MD | V2.14 — proc/ps 命令 + 每节点信号计数器 + gos-proc-harness 10 测试（原英文版已归位并中文化） |
| [hardening/HARDENING_LOG_2026-07-01_V2.15.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.15.md) | MD | V2.15 — stat/node stat 单节点详情命令 + proc_stat_for_vector + gos-stat-harness 10 测试（本轮从 doc 根目录补建中文版并归位） |
| [hardening/HARDENING_LOG_2026-07-01_V2.16.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.16.md) | MD | V2.16 — graph diff \<epoch\> 命令 + parse_epoch_decimal + gos-graph-diff-epoch-harness 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-01_V2.17.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.17.md) | MD | V2.17 — graph topo 命令 + L4-domain 拓扑 API + gos-graph-topo-harness 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-01_V2.18.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.18.md) | MD | V2.18 — graph health 命令 + faulted_node_count + diff_ring_fill + gos-graph-health-harness 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-01_V2.19.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.19.md) | MD | V2.19 — Theme Palette Nodes + Subscribe 自动重绘 + fire_subscribers Signal 投递 + gos-theme-node-harness 10 测试 |
| [hardening/HARDENING_LOG_2026-07-01_V2.20.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.20.md) | MD | V2.20 — plugins/lsmod 命令 + Plugin Inventory API + gos-plugin-list-harness 10 测试 |
| [hardening/HARDENING_LOG_2026-07-01_V2.21.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.21.md) | MD | V2.21 — kill/node-fault 命令 + fault_node API + gos-kill-harness 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-01_V2.22.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.22.md) | MD | V2.22 — resume/node-resume 命令 + resume_node API + gos-resume-harness 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-01_V2.23.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.23.md) | MD | V2.23 — node info/ninfo 命令 + dispatch_node_info + gos-node-info-harness 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-01_V2.24.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.24.md) | MD | V2.24 — node trace/ntrace 命令 + 每节点信号追踪环 + gos-node-trace-harness 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-01_V2.25.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.25.md) | MD | V2.25 — node log/nlog 命令 + NodeLogEntry 生命周期日志环 + gos-node-log-harness 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-01_V2.26.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.26.md) | MD | V2.26 — node log clear/nlog clear 命令 + clear_node_log API + gos-node-log-clear-harness 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-01_V2.27.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.27.md) | MD | V2.27 — node trace clear/ntrace clear 命令 + clear_node_trace API + gos-node-trace-clear-harness 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-01_V2.28.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.28.md) | MD | V2.28 — uname/ver 命令（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-01_V2.29.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.29.md) | MD | V2.29 — node stat clear/nstat clear 命令 + 20 项 harness 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-01_V2.30.md](06_运维维护/hardening/HARDENING_LOG_2026-07-01_V2.30.md) | MD | V2.30 — graph watch / watch proc 命令 + 实时 VECTOR DECK proc 面板 + gos-watch-harness 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-02_V2.31.md](06_运维维护/hardening/HARDENING_LOG_2026-07-02_V2.31.md) | MD | V2.31 — graph path \<from\> \<to\> 命令 + BFS 最短路径追踪 + gos-graph-path-harness 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-02_V2.32.md](06_运维维护/hardening/HARDENING_LOG_2026-07-02_V2.32.md) | MD | V2.32 — graph cycles / cycles 命令 + 有向环检测 + gos-graph-cycles-harness 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-02_V2.33.md](06_运维维护/hardening/HARDENING_LOG_2026-07-02_V2.33.md) | MD | V2.33 — graph toposort / toposort 命令 + Kahn BFS 拓扑排序 + gos-graph-toposort-harness 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-02_V2.34.md](06_运维维护/hardening/HARDENING_LOG_2026-07-02_V2.34.md) | MD | V2.34 — graph scc / scc 命令 + Kosaraju 强连通分量分解 + gos-graph-scc-harness 10 测试 |
| [hardening/HARDENING_LOG_2026-07-02_V2.35.md](06_运维维护/hardening/HARDENING_LOG_2026-07-02_V2.35.md) | MD | V2.35 — graph condensation / condense 命令 + 缩点 DAG + gos-graph-condensation-harness 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-02_V2.36.md](06_运维维护/hardening/HARDENING_LOG_2026-07-02_V2.36.md) | MD | V2.36 — graph reachable / reachable 命令 + 传递可达性 DFS + gos-graph-reachable-harness 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-02_V2.37.md](06_运维维护/hardening/HARDENING_LOG_2026-07-02_V2.37.md) | MD | V2.37 — graph bipartite / bipartite 命令 + BFS 二染色检测 + gos-graph-bipartite-harness 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-02_V2.38.md](06_运维维护/hardening/HARDENING_LOG_2026-07-02_V2.38.md) | MD | V2.38 — graph degree / degree 命令 + 入/出度普查 + hub 识别 + gos-graph-degree-harness 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-02_V2.39.md](06_运维维护/hardening/HARDENING_LOG_2026-07-02_V2.39.md) | MD | V2.39 — graph centrality / centrality 命令 + Brandes 介数中心性 + gos-graph-centrality-harness 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-02_V2.40.md](06_运维维护/hardening/HARDENING_LOG_2026-07-02_V2.40.md) | MD | V2.40 — graph closeness / closeness 命令 + 出向紧密中心性 + gos-graph-closeness-harness 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-02_V2.41.md](06_运维维护/hardening/HARDENING_LOG_2026-07-02_V2.41.md) | MD | V2.41 — graph eccentricity / radius / diameter 命令 + gos-graph-eccentricity-harness 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-02_V2.42.md](06_运维维护/hardening/HARDENING_LOG_2026-07-02_V2.42.md) | MD | V2.42 — graph katz 命令 + 入向 Katz 中心性 + 图论算法套件（V2.32~V2.42）收官 |
| [hardening/HARDENING_LOG_2026-07-02_V2.43.md](06_运维维护/hardening/HARDENING_LOG_2026-07-02_V2.43.md) | MD | V2.43 — graph pagerank 命令 + 经典 PageRank 随机游走中心性 + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-02_V2.44.md](06_运维维护/hardening/HARDENING_LOG_2026-07-02_V2.44.md) | MD | V2.44 — graph hits 命令 + Kleinberg HITS hub/authority 分解 + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-02_V2.45.md](06_运维维护/hardening/HARDENING_LOG_2026-07-02_V2.45.md) | MD | V2.45 — graph community 命令 + 标签传播社区发现 + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-02_V2.46.md](06_运维维护/hardening/HARDENING_LOG_2026-07-02_V2.46.md) | MD | V2.46 — graph spanning 命令 + BFS 生成森林 + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-02_V2.47.md](06_运维维护/hardening/HARDENING_LOG_2026-07-02_V2.47.md) | MD | V2.47 — graph color 命令 + Welsh-Powell 贪心图着色 + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-02_V2.48.md](06_运维维护/hardening/HARDENING_LOG_2026-07-02_V2.48.md) | MD | V2.48 — graph mst 命令 + Prim 最小生成森林 + edge_weight 快照基础设施 + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-02_V2.49.md](06_运维维护/hardening/HARDENING_LOG_2026-07-02_V2.49.md) | MD | V2.49 — graph shortest 命令 + Dijkstra 单源最短路径 + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-02_V2.50.md](06_运维维护/hardening/HARDENING_LOG_2026-07-02_V2.50.md) | MD | V2.50 — graph flow 命令 + Edmonds-Karp 最大流 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-02_V2.51.md](06_运维维护/hardening/HARDENING_LOG_2026-07-02_V2.51.md) | MD | V2.51 — node checkpoint 命令 + 节点状态快照写入 diff ring + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-02_V2.52.md](06_运维维护/hardening/HARDENING_LOG_2026-07-02_V2.52.md) | MD | V2.52 — graph sim 命令 + xorshift32 随机游走信号流量模拟 + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-03_V2.53.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.53.md) | MD | V2.53 — graph between 命令 + Brandes+Dijkstra 加权介数中心性 + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-03_V2.54.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.54.md) | MD | V2.54 — graph attractor 命令 + Kosaraju 缩点吸引子集合分类 + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-03_V2.55.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.55.md) | MD | V2.55 — node attr set/get 命令 + 每节点 u32 属性存储（PAL_U32 图原生化第1步）+ 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.56.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.56.md) | MD | V2.56 — 引导时为 theme.wabi/theme.shoji 节点写入调色板 u32 属性（第2步）+ 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.57.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.57.md) | MD | V2.57 — Desktop 渲染路径改由 node_attr_get 读取调色板（第3步）+ 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.58.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.58.md) | MD | V2.58 — node attr list 命令 + u32 属性表诊断枚举 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.59.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.59.md) | MD | V2.59 — graph density 命令 + E/(N·(N-1)) 图密度指标 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.60.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.60.md) | MD | V2.60 — node attr list u8 命令 + u8 属性表枚举（与 u32 表对称）+ 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.61.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.61.md) | MD | V2.61 — graph clustering 命令 + Watts-Strogatz 全局聚类系数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.62.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.62.md) | MD | V2.62 — palette.cyan/palette.gold 图节点补全调色板图原生化（第4步）+ 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.63.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.63.md) | MD | V2.63 — graph transitivity 命令 + 原始三角形/三元组计数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.64.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.64.md) | MD | V2.64 — graph kcore 命令 + Batagelj-Zaversnik k-核分解/退化度 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.65.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.65.md) | MD | V2.65 — graph assortativity 命令 + Newman(2002) 度同配系数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.66.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.66.md) | MD | V2.66 — graph reciprocity 命令 + 有向图互惠性度量 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.67.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.67.md) | MD | V2.67 — graph modularity 命令 + Newman-Girvan 模块度 Q（LPA 分区）+ 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.68.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.68.md) | MD | V2.68 — graph rich-club 系数命令 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.69.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.69.md) | MD | V2.69 — graph girth 命令 + 有向图最短环长度 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.70.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.70.md) | MD | V2.70 — graph Wiener 指数命令 + 节点对 BFS 距离和 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.71.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.71.md) | MD | V2.71 — graph harmonic 命令 + 调和中心性（倒数 BFS 距离和）+ 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.72.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.72.md) | MD | V2.72 — graph peripheral 命令 + 离心率=直径的外围节点集 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.73.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.73.md) | MD | V2.73 — graph center 命令 + 离心率=半径的中心节点集 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.74.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.74.md) | MD | V2.74 — graph global efficiency 命令 + 全局效率 E(G) + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.75.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.75.md) | MD | V2.75 — graph avg clustering 命令 + 平均聚类系数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.76.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.76.md) | MD | V2.76 — graph local efficiency 命令 + 局部效率 E_loc + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.77.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.77.md) | MD | V2.77 — graph small-world 命令 + 小世界系数 σ + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.78.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.78.md) | MD | V2.78 — graph scale-free 命令 + 度异质性指数 κ=⟨k²⟩/⟨k⟩ + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.79.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.79.md) | MD | V2.79 — graph summary 命令 + 拓扑一站式报告（密度+CC+效率+σ+κ）+ 10 测试 |
| [hardening/HARDENING_LOG_2026-07-03_V2.80.md](06_运维维护/hardening/HARDENING_LOG_2026-07-03_V2.80.md) | MD | V2.80 — power-law exponent MLE 命令 + 幂律指数极大似然估计 γ̂ + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-04_V2.81.md](06_运维维护/hardening/HARDENING_LOG_2026-07-04_V2.81.md) | MD | V2.81 — γ̂ 集成进 graph summary 面板 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-04_V2.82.md](06_运维维护/hardening/HARDENING_LOG_2026-07-04_V2.82.md) | MD | V2.82 — graph diameter 组合视图（中心+外围合并面板）+ 10 测试 |
| [hardening/HARDENING_LOG_2026-07-04_V2.83.md](06_运维维护/hardening/HARDENING_LOG_2026-07-04_V2.83.md) | MD | V2.83 — graph metric snapshot 保存与比较命令 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-04_V2.84.md](06_运维维护/hardening/HARDENING_LOG_2026-07-04_V2.84.md) | MD | V2.84 — graph link prediction 命令 + CN/Jaccard/Adamic-Adar/RA 节点对链路预测 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-04_V2.85.md](06_运维维护/hardening/HARDENING_LOG_2026-07-04_V2.85.md) | MD | V2.85 — graph articulation 命令 + Tarjan 割点检测 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-04_V2.86.md](06_运维维护/hardening/HARDENING_LOG_2026-07-04_V2.86.md) | MD | V2.86 — graph bridges 命令 + Tarjan low-link 割边检测 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-04_V2.87.md](06_运维维护/hardening/HARDENING_LOG_2026-07-04_V2.87.md) | MD | V2.87 — Eulerian path/circuit 检测命令 + O(V+E) 度数+BFS 判定 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-04_V2.88.md](06_运维维护/hardening/HARDENING_LOG_2026-07-04_V2.88.md) | MD | V2.88 — DAG 最长路径（关键路径）命令 + Kahn BFS+DP + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-04_V2.89.md](06_运维维护/hardening/HARDENING_LOG_2026-07-04_V2.89.md) | MD | V2.89 — DAG 拓扑分层命令 + Kahn BFS+DP 并行执行层级 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-05_V2.90.md](06_运维维护/hardening/HARDENING_LOG_2026-07-05_V2.90.md) | MD | V2.90 — graph dominator tree 命令 + Cooper et al. 2001 迭代 RPO 支配树 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-05_V2.91.md](06_运维维护/hardening/HARDENING_LOG_2026-07-05_V2.91.md) | MD | V2.91 — feedback arc set 命令 + 迭代 DFS 三染色 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-05_V2.92.md](06_运维维护/hardening/HARDENING_LOG_2026-07-05_V2.92.md) | MD | V2.92 — maximum bipartite matching 命令 + Kuhn 迭代 DFS 匹配 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-05_V2.93.md](06_运维维护/hardening/HARDENING_LOG_2026-07-05_V2.93.md) | MD | V2.93 — 2-edge-connected components 命令 + Tarjan 桥检测 + BFS + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-05_V2.94.md](06_运维维护/hardening/HARDENING_LOG_2026-07-05_V2.94.md) | MD | V2.94 — k-truss 分解命令 + 边剥离算法（k-core 的边级精化）+ 10 测试 |
| [hardening/HARDENING_LOG_2026-07-05_V2.95.md](06_运维维护/hardening/HARDENING_LOG_2026-07-05_V2.95.md) | MD | V2.95 — maximum clique 命令 + Bron-Kerbosch + Tomita 主元优化 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-05_V2.96.md](06_运维维护/hardening/HARDENING_LOG_2026-07-05_V2.96.md) | MD | V2.96 — maximum independent set 命令 + 补图上的 Bron-Kerbosch + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-05_V2.97.md](06_运维维护/hardening/HARDENING_LOG_2026-07-05_V2.97.md) | MD | V2.97 — minimum vertex cover 命令 + König 精确解（二部图）+ 2-近似（一般图）+ 10 测试 |
| [hardening/HARDENING_LOG_2026-07-06_V2.98.md](06_运维维护/hardening/HARDENING_LOG_2026-07-06_V2.98.md) | MD | V2.98 — minimum dominating set 命令 + 贪心 ln(Δ)+1 近似 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-06_V2.99.md](06_运维维护/hardening/HARDENING_LOG_2026-07-06_V2.99.md) | MD | V2.99 — minimum path cover 命令 + König/Dilworth DAG 算法 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-06_V3.00.md](06_运维维护/hardening/HARDENING_LOG_2026-07-06_V3.00.md) | MD | V3.00 — minimum spanning arborescence 命令 + Chu-Liu/Edmonds 1967 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-06_V3.01.md](06_运维维护/hardening/HARDENING_LOG_2026-07-06_V3.01.md) | MD | V3.01 — feedback vertex set 命令 + 贪心 Kahn FVS + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-06_V3.02.md](06_运维维护/hardening/HARDENING_LOG_2026-07-06_V3.02.md) | MD | V3.02 — global min cut 命令 + Stoer-Wagner 1997 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-06_V3.03.md](06_运维维护/hardening/HARDENING_LOG_2026-07-06_V3.03.md) | MD | V3.03 — Hamiltonian path/circuit 命令 + 迭代回溯 DFS + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-06_V3.04.md](06_运维维护/hardening/HARDENING_LOG_2026-07-06_V3.04.md) | MD | V3.04 — chordal graph recognition 命令 + LexBFS PEO 验证 + 10 测试（本轮从 doc 根目录中文化归位） |
| [hardening/HARDENING_LOG_2026-07-06_V3.05.md](06_运维维护/hardening/HARDENING_LOG_2026-07-06_V3.05.md) | MD | V3.05 — biconnected components 命令 + Tarjan 边栈 BCC + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-06_V3.06.md](06_运维维护/hardening/HARDENING_LOG_2026-07-06_V3.06.md) | MD | V3.06 — edge betweenness centrality 命令 + Brandes 边介数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-06_V3.07.md](06_运维维护/hardening/HARDENING_LOG_2026-07-06_V3.07.md) | MD | V3.07 — vertex connectivity 命令 + Even 1975 节点分裂最大流 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-06_V3.08.md](06_运维维护/hardening/HARDENING_LOG_2026-07-06_V3.08.md) | MD | V3.08 — edge coloring 命令 + 贪心 Vizing χ'(G) + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-06_V3.09.md](06_运维维护/hardening/HARDENING_LOG_2026-07-06_V3.09.md) | MD | V3.09 — graph spectral analysis 命令 + 谱半径 ρ(A) + 代数连通度 λ₂(L) + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-06_V3.10.md](06_运维维护/hardening/HARDENING_LOG_2026-07-06_V3.10.md) | MD | V3.10 — graph entropy 命令 + 度数分布香农熵 H(G) + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-06_V3.11.md](06_运维维护/hardening/HARDENING_LOG_2026-07-06_V3.11.md) | MD | V3.11 — graph zagreb 命令 + Zagreb M1/M2 + Randić R + Albertson I + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-06_V3.12.md](06_运维维护/hardening/HARDENING_LOG_2026-07-06_V3.12.md) | MD | V3.12 — graph topo 命令 + SC/GA/AZI 拓扑指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-06_V3.13.md](06_运维维护/hardening/HARDENING_LOG_2026-07-06_V3.13.md) | MD | V3.13 — graph topo2 命令 + H/ABC/F 拓扑指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-06_V3.14.md](06_运维维护/hardening/HARDENING_LOG_2026-07-06_V3.14.md) | MD | V3.14 — graph topo3 命令 + SDD/ISI/Nirmala 拓扑指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-06_V3.15.md](06_运维维护/hardening/HARDENING_LOG_2026-07-06_V3.15.md) | MD | V3.15 — graph topo4 命令 + Sombor/RM₂/Sigma 拓扑指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-06_V3.16.md](06_运维维护/hardening/HARDENING_LOG_2026-07-06_V3.16.md) | MD | V3.16 — graph topo5 命令 + HM₁/HM₂/AG 拓扑指数 + 10 测试（本轮从 doc 根目录中文化归位） |
| [hardening/HARDENING_LOG_2026-07-06_V3.17.md](06_运维维护/hardening/HARDENING_LOG_2026-07-06_V3.17.md) | MD | V3.17 — graph topo6 命令 + EM₁/ABS/RRR 拓扑指数 + 10 测试（本轮从 doc 根目录中文化归位） |
| [hardening/HARDENING_LOG_2026-07-06_V3.18.md](06_运维维护/hardening/HARDENING_LOG_2026-07-06_V3.18.md) | MD | V3.18 — graph topo7 命令 + Wiener/Harary/超-Wiener 基于距离拓扑指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-07_V3.19.md](06_运维维护/hardening/HARDENING_LOG_2026-07-07_V3.19.md) | MD | V3.19 — graph topo8 命令 + ECI/直径/半径/平均离心率拓扑指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-07_V3.20.md](06_运维维护/hardening/HARDENING_LOG_2026-07-07_V3.20.md) | MD | V3.20 — graph topo9 命令 + Schultz MTI/Gutman/连通离心指数 度数-距离混合指数 + 10 测试（本轮从 doc 根目录中文化归位） |
| [hardening/HARDENING_LOG_2026-07-07_V3.21.md](06_运维维护/hardening/HARDENING_LOG_2026-07-07_V3.21.md) | MD | V3.21 — graph topo10 命令 + Szeged/修订 Szeged/Mostar 边划分距离指数 + 10 测试（本轮从 doc 根目录中文化归位） |
| [hardening/HARDENING_LOG_2026-07-07_V3.22.md](06_运维维护/hardening/HARDENING_LOG_2026-07-07_V3.22.md) | MD | V3.22 — graph topo11 命令 + Balaban J/传输不规则度/顶点 PI 传输类指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-07_V3.23.md](06_运维维护/hardening/HARDENING_LOG_2026-07-07_V3.23.md) | MD | V3.23 — graph topo12 命令 + Zagreb 离心率 M1\*/M2\*/M3\* + 10 测试（本轮从 doc 根目录中文化归位） |
| [hardening/HARDENING_LOG_2026-07-07_V3.24.md](06_运维维护/hardening/HARDENING_LOG_2026-07-07_V3.24.md) | MD | V3.24 — graph topo13 命令 + 传输 Zagreb TM1/TM2/GA_t 指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-08_V3.25.md](06_运维维护/hardening/HARDENING_LOG_2026-07-08_V3.25.md) | MD | V3.25 — graph topo14 命令 + 总离心率/离心距离和/几何-算术离心率 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-08_V3.26.md](06_运维维护/hardening/HARDENING_LOG_2026-07-08_V3.26.md) | MD | V3.26 — graph topo15 命令 + 跳跃 Zagreb LM1/LM2/LM3（二距离度数）指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-08_V3.27.md](06_运维维护/hardening/HARDENING_LOG_2026-07-08_V3.27.md) | MD | V3.27 — graph topo16 命令 + 乘积连通性 R_{1/2}/倒数 Randić R_{-1}/兰州指数 Lz + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-08_V3.28.md](06_运维维护/hardening/HARDENING_LOG_2026-07-08_V3.28.md) | MD | V3.28 — graph topo17 命令 + Zagreb 补图指数 M̄₁/M̄₂/F̄ + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-08_V3.29.md](06_运维维护/hardening/HARDENING_LOG_2026-07-08_V3.29.md) | MD | V3.29 — graph topo18 命令 + 邻域 Zagreb NM₁/NM₂/GA₂ 指数 + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-08_V3.30.md](06_运维维护/hardening/HARDENING_LOG_2026-07-08_V3.30.md) | MD | V3.30 — graph topo19 命令 + 反向 Wiener Λ/RCW/终端 Wiener TW 指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-15_V3.31.md](06_运维维护/hardening/HARDENING_LOG_2026-07-15_V3.31.md) | MD | V3.31 — graph topo20 命令 + SO\*/RSO/rSO Sombor 族变体指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-15_V3.32.md](06_运维维护/hardening/HARDENING_LOG_2026-07-15_V3.32.md) | MD | V3.32 — graph topo21 命令 + ABC₄/NH/NSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-15_V3.33.md](06_运维维护/hardening/HARDENING_LOG_2026-07-15_V3.33.md) | MD | V3.33 — graph topo22 命令 + NR/NF/NSC 邻域指数（S-variant 族首组）+ 10 测试 |
| [hardening/HARDENING_LOG_2026-07-15_V3.34.md](06_运维维护/hardening/HARDENING_LOG_2026-07-15_V3.34.md) | MD | V3.34 — graph topo23 命令 + NHM1/NSDD/NM3 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-15_V3.35.md](06_运维维护/hardening/HARDENING_LOG_2026-07-15_V3.35.md) | MD | V3.35 — graph topo24 命令 + NISI/NAZI/NEM1 邻域指数 + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-15_V3.36.md](06_运维维护/hardening/HARDENING_LOG_2026-07-15_V3.36.md) | MD | V3.36 — graph topo25 命令 + NHM2/NAG/NABS 邻域指数 + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-16_V3.37.md](06_运维维护/hardening/HARDENING_LOG_2026-07-16_V3.37.md) | MD | V3.37 — graph topo26 命令 + NPC/NRM₂/NRSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-16_V3.38.md](06_运维维护/hardening/HARDENING_LOG_2026-07-16_V3.38.md) | MD | V3.38 — graph topo27 命令 + NRR/NSO\*/NrSO 邻域指数 + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-16_V3.39.md](06_运维维护/hardening/HARDENING_LOG_2026-07-16_V3.39.md) | MD | V3.39 — graph topo28 命令 + NNI/NNMI/NSM1 邻域 Nirmala 指数 + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-16_V3.40.md](06_运维维护/hardening/HARDENING_LOG_2026-07-16_V3.40.md) | MD | V3.40 — graph topo29 命令 + NZ₀/NEM₂/NSe 邻域指数 + 修复 topo28 k-shell 缺口 + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-16_V3.41.md](06_运维维护/hardening/HARDENING_LOG_2026-07-16_V3.41.md) | MD | V3.41 — graph topo30 命令 + NVQ/NRGS/NHCS 邻域高阶幂次指数 + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-16_V3.42.md](06_运维维护/hardening/HARDENING_LOG_2026-07-16_V3.42.md) | MD | V3.42 — graph topo31 命令 + NSig/NHQS/NPS 邻域指数 + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-16_V3.43.md](06_运维维护/hardening/HARDENING_LOG_2026-07-16_V3.43.md) | MD | V3.43 — graph topo32 命令 + NSH/NHPS/NWSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-16_V3.44.md](06_运维维护/hardening/HARDENING_LOG_2026-07-16_V3.44.md) | MD | V3.44 — graph topo33 命令 + NSHP/NHSE/NCSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-16_V3.45.md](06_运维维护/hardening/HARDENING_LOG_2026-07-16_V3.45.md) | MD | V3.45 — graph topo34 命令 + NOC/NHHS/NFSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-16_V3.46.md](06_运维维护/hardening/HARDENING_LOG_2026-07-16_V3.46.md) | MD | V3.46 — graph topo35 命令 + NNC/NHOC/NHSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-16_V3.47.md](06_运维维护/hardening/HARDENING_LOG_2026-07-16_V3.47.md) | MD | V3.47 — graph topo36 命令 + NDC/NHNC/NOSO 邻域指数（S¹⁰系）+ 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-16_V3.48.md](06_运维维护/hardening/HARDENING_LOG_2026-07-16_V3.48.md) | MD | V3.48 — graph topo37 命令 + NUC/NHDC/NTSO 邻域指数（S¹¹系）+ 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-16_V3.49.md](06_运维维护/hardening/HARDENING_LOG_2026-07-16_V3.49.md) | MD | V3.49 — graph topo38 命令 + NDoC/NHUC/NDSO 邻域指数（S¹²系）+ 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-16_V3.50.md](06_运维维护/hardening/HARDENING_LOG_2026-07-16_V3.50.md) | MD | V3.50 — graph topo39 命令 + NTC/NHDOC/NESO 邻域指数（S¹³系）+ 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-16_V3.51.md](06_运维维护/hardening/HARDENING_LOG_2026-07-16_V3.51.md) | MD | V3.51 — graph topo40 命令 + NQTC/NHTC/NGSO 邻域指数（S¹⁴系）+ 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-16_V3.52.md](06_运维维护/hardening/HARDENING_LOG_2026-07-16_V3.52.md) | MD | V3.52 — graph topo41 命令 + NPTC/NHQTC/NIOSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-16_V3.53.md](06_运维维护/hardening/HARDENING_LOG_2026-07-16_V3.53.md) | MD | V3.53 — graph topo42 命令 + NSTC/NHPTC/NJSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-16_V3.54.md](06_运维维护/hardening/HARDENING_LOG_2026-07-16_V3.54.md) | MD | V3.54 — graph topo43 命令 + NHEPTC/NHSTC/NKSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-16_V3.55.md](06_运维维护/hardening/HARDENING_LOG_2026-07-16_V3.55.md) | MD | V3.55 — graph topo44 命令 + NOCTC/NHOCTC/NLSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-16_V3.56.md](06_运维维护/hardening/HARDENING_LOG_2026-07-16_V3.56.md) | MD | V3.56 — graph topo45 命令 + NNONTC/NHNONTC/NMSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-16_V3.57.md](06_运维维护/hardening/HARDENING_LOG_2026-07-16_V3.57.md) | MD | V3.57 — graph topo46 命令 + NEICTC/NHEICTC/NNSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-16_V3.58.md](06_运维维护/hardening/HARDENING_LOG_2026-07-16_V3.58.md) | MD | V3.58 — graph topo47 命令 + NHENTC/NHHENTC/NPSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-17_V3.59.md](06_运维维护/hardening/HARDENING_LOG_2026-07-17_V3.59.md) | MD | V3.59 — graph topo48 命令 + NDOCTC/NHDOCTC/NQSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-17_V3.60.md](06_运维维护/hardening/HARDENING_LOG_2026-07-17_V3.60.md) | MD | V3.60 — graph topo49 命令 + NTRICTC/NHTRICTC/NRSO 邻域指数 + 10 测试（本轮从 doc 根目录归位） |
| [hardening/HARDENING_LOG_2026-07-17_V3.61.md](06_运维维护/hardening/HARDENING_LOG_2026-07-17_V3.61.md) | MD | V3.61 — graph topo50 命令 + NTETRTC/NHTETRTC/NSSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-17_V3.62.md](06_运维维护/hardening/HARDENING_LOG_2026-07-17_V3.62.md) | MD | V3.62 — graph topo51 命令 + NPENTTC/NHPENTTC/NUSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-17_V3.63.md](06_运维维护/hardening/HARDENING_LOG_2026-07-17_V3.63.md) | MD | V3.63 — graph topo52 命令 + NHEXATC/NHHEXATC/NVSO 邻域指数 + 10 测试（本轮从 doc 根目录归位） |
| [hardening/HARDENING_LOG_2026-07-17_V3.64.md](06_运维维护/hardening/HARDENING_LOG_2026-07-17_V3.64.md) | MD | V3.64 — graph topo53 命令 + NHEPTATC/NHHEPTATC/NXSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-17_V3.65.md](06_运维维护/hardening/HARDENING_LOG_2026-07-17_V3.65.md) | MD | V3.65 — graph topo54 命令 + NOCTATC/NHOCTATC/NYSO 邻域指数 + 10 测试（累计 1623 host tests） |
| [hardening/HARDENING_LOG_2026-07-17_V3.66.md](06_运维维护/hardening/HARDENING_LOG_2026-07-17_V3.66.md) | MD | V3.66 — graph topo55 命令 + NNONATC/NHNONATC/NZSO（α=46）邻域指数 + 10 测试（本轮依据源码与测试套件重建，原文件从未归档） |
| [hardening/HARDENING_LOG_2026-07-19_V3.67.md](06_运维维护/hardening/HARDENING_LOG_2026-07-19_V3.67.md) | MD | V3.67 — graph topo56 命令 + NTRIACTC/NHTRIACTC/NASO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-19_V3.68.md](06_运维维护/hardening/HARDENING_LOG_2026-07-19_V3.68.md) | MD | V3.68 — graph topo57 命令 + NHENTRIACTC/NHHENTRIACTC/NBSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-19_V3.69.md](06_运维维护/hardening/HARDENING_LOG_2026-07-19_V3.69.md) | MD | V3.69 — graph topo58 命令 + NDOTRIACTC/NHDOTRIACTC/NAASO（双字母序列起点）邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-19_V3.70.md](06_运维维护/hardening/HARDENING_LOG_2026-07-19_V3.70.md) | MD | V3.70 — graph topo59 命令 + NTRITRIACTC/NHTRITRIACTC/NABSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-19_V3.71.md](06_运维维护/hardening/HARDENING_LOG_2026-07-19_V3.71.md) | MD | V3.71 — graph topo60 命令 + NTETRTRIACTC/NHTETRTRIACTC/NACSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-19_V3.72.md](06_运维维护/hardening/HARDENING_LOG_2026-07-19_V3.72.md) | MD | V3.72 — graph topo61 命令 + NPENTTRIACTC/NHPENTTRIACTC/NADSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-20_V3.73.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.73.md) | MD | V3.73 — graph topo62 命令 + NHEXATRIACTC/NHHEXATRIACTC/NAESO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-20_V3.74.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.74.md) | MD | V3.74 — graph topo63 命令 + NHEPTATRIACTC/NHHEPTATRIACTC/NAFSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-20_V3.75.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.75.md) | MD | V3.75 — graph topo64 命令 + NOCTATRIACTC/NHOCTATRIACTC/NAGSO 邻域指数 + 10 测试（累计 1723 host tests） |
| [hardening/HARDENING_LOG_2026-07-20_V3.76.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.76.md) | MD | V3.76 — graph topo65 命令 + NNONATRIACTC/NHNONATRIACTC/NAHSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-20_V3.77.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.77.md) | MD | V3.77 — graph topo66 命令 + NTETRAACTC/NHTETRAACTC/NAISO 邻域指数 + 10 测试（累计 1743 host tests，本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-20_V3.78.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.78.md) | MD | V3.78 — graph topo67 命令 + NHENTETRAACTC/NHHENTETRAACTC/NAJSO 邻域指数 + 10 测试（本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-20_V3.79.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.79.md) | MD | V3.79 — graph topo68 命令 + NDOTETRAACTC/NHDOTETRAACTC/NAKSO 邻域指数（补齐 topo66/67 k-shell 派发函数）+ 10 测试 |
| [hardening/HARDENING_LOG_2026-07-20_V3.80.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.80.md) | MD | V3.80 — graph topo69 命令 + NTRITETRAACTC/NHTRITETRAACTC/NALSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-20_V3.81.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.81.md) | MD | V3.81 — graph topo70 命令 + NTETRATETRAACTC/NHTETRATETRAACTC/NAMSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-20_V3.82.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.82.md) | MD | V3.82 — graph topo71 命令 + NPENTETRAACTC/NHPENTETRAACTC/NANSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-20_V3.83.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.83.md) | MD | V3.83 — graph topo72 命令 + NHEXTETRAACTC/NHHEXTETRAACTC/NAOSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-20_V3.84.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.84.md) | MD | V3.84 — graph topo73 命令 + NHEPTETRAACTC/NHHEPTETRAACTC/NAPSO 邻域指数 + 10 测试（累计 1813 host tests，本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-20_V3.85.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.85.md) | MD | V3.85 — graph topo74 命令 + NOCTOTETRAACTC/NHOCTOTETRAACTC/NAQSO 邻域指数 + 10 测试（累计 1823 host tests，本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-20_V3.86.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.86.md) | MD | V3.86 — graph topo75 命令 + NNONATETRAACTC/NHNONATETRAACTC/NARSO 邻域指数 + 10 测试（累计 1833 host tests，本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-20_V3.87.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.87.md) | MD | V3.87 — graph topo76 命令 + NPENTAACTC/NHPENTAACTC/NASSO 邻域指数（pentacontic 系列首个）+ 10 测试（累计 1843 host tests，本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-20_V3.88.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.88.md) | MD | V3.88 — graph topo77 命令 + NHENPENTAACTC/NHHENPENTAACTC/NATSO 邻域指数 + 10 测试（累计 1853 host tests，本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-20_V3.89.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.89.md) | MD | V3.89 — graph topo78 命令 + NDOPENTAACTC/NHDOPENTAACTC/NAUSO 邻域指数 + 10 测试（累计 1863 host tests，本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-20_V3.90.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.90.md) | MD | V3.90 — graph topo79 命令 + NTRIPENTAACTC/NHTRIPENTAACTC/NAVSO 邻域指数 + 10 测试（累计 1873 host tests，本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-20_V3.91.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.91.md) | MD | V3.91 — graph topo80 命令 + NTETRAPENTAACTC/NHTETRAPENTAACTC/NAWSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-20_V3.92.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.92.md) | MD | V3.92 — graph topo81 命令 + NPENTAPENTAACTC/NHPENTAPENTAACTC/NAXSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-20_V3.93.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.93.md) | MD | V3.93 — graph topo82 命令 + NHEXPENTAACTC/NHHEXPENTAACTC/NAYSO（Centyl Sombor）邻域指数 + 10 测试（累计 1903 host tests，本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-20_V3.94.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.94.md) | MD | V3.94 — graph topo83 命令 + NHEPTPENTAACTC/NHHEPTPENTAACTC/NAZSO（第3轮双字母收官）邻域指数 + 10 测试（累计 1913 host tests，本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-20_V3.95.md](06_运维维护/hardening/HARDENING_LOG_2026-07-20_V3.95.md) | MD | V3.95 — graph topo84 命令 + NOCTOPENTAACTC/NHOCTOPENTAACTC/NBASO（第4轮双字母起点）邻域指数 + 10 测试（累计 1923 host tests，本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-21_V3.96.md](06_运维维护/hardening/HARDENING_LOG_2026-07-21_V3.96.md) | MD | V3.96 — graph topo85 命令 + NNONAPENTAACTC/NHNONAPENTAACTC/NBBSO（pentacontic 系列收官）邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-21_V3.97.md](06_运维维护/hardening/HARDENING_LOG_2026-07-21_V3.97.md) | MD | V3.97 — graph topo86 命令 + NHEXAACTC/NHHEXAACTC/NBCSO（hexacontic 系列首个）邻域指数 + 10 测试（累计 1943 host tests，本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-21_V3.98.md](06_运维维护/hardening/HARDENING_LOG_2026-07-21_V3.98.md) | MD | V3.98 — graph topo87 命令 + NHEXAENACTC/NHHEXAENACTC/NBDSO 邻域指数 + 10 测试（累计 1953 host tests，本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-21_V3.99.md](06_运维维护/hardening/HARDENING_LOG_2026-07-21_V3.99.md) | MD | V3.99 — graph topo88 命令 + NHEXADYACTC/NHHEXADYACTC/NBESO 邻域指数 + 10 测试（累计 1963 host tests，本轮中文化） |
| [hardening/HARDENING_LOG_2026-07-21_V3.100.md](06_运维维护/hardening/HARDENING_LOG_2026-07-21_V3.100.md) | MD | V3.100 — graph topo89 命令 + NHEXATRIACTC/NHHEXATRIACTC/NBFSO 邻域指数（首个三位数版本号里程碑）+ 10 测试（本轮中文化；自述累计 host tests 与 V3.99 存在 10 项口径矛盾，已如实标注） |
| [hardening/HARDENING_LOG_2026-07-21_V3.101.md](06_运维维护/hardening/HARDENING_LOG_2026-07-21_V3.101.md) | MD | V3.101 — graph topo90 命令 + NHEXATETRAACTC/NHHEXATETRAACTC/NBGSO 邻域指数 + 10 测试 |
| [hardening/HARDENING_LOG_2026-07-21_V3.102.md](06_运维维护/hardening/HARDENING_LOG_2026-07-21_V3.102.md) | MD | V3.102 — graph topo91 命令 + NHEXAPENTACTC/NHHEXAPENTACTC/NBHSO（α=118）邻域指数 + 10 测试（本轮依据源码与测试套件重建，原文件从未归档） |
| [hardening/HARDENING_LOG_2026-07-21_V3.103.md](06_运维维护/hardening/HARDENING_LOG_2026-07-21_V3.103.md) | MD | V3.103 — graph topo92 命令 + NHEXAHEXAACTC/NHHEXAHEXAACTC/NBISOS 邻域指数 + k-rope 应变限制双向扫描修复 + rope 物理测试套件首次入库（gos-rope-harness 12 测试 + gos-rope-material-harness 6 测试）+ 10 测试（累计约 2011 host tests） |
| [hardening/HARDENING_LOG_2026-07-21_V3.104.md](06_运维维护/hardening/HARDENING_LOG_2026-07-21_V3.104.md) | MD | V3.104 — graph topo93 命令 + NHEXAHEPTACTC/NHHEXAHEPTACTC/NBJSO 邻域指数 + 10 测试（累计约 2021 host tests） |
| [hardening/HARDENING_LOG_2026-07-21_V3.105.md](06_运维维护/hardening/HARDENING_LOG_2026-07-21_V3.105.md) | MD | V3.105 — graph topo94 命令 + NHEXAOCTACTC/NHHEXAOCTACTC/NBKSO（NB第11个，α=124）邻域指数 + 10 测试（累计约 2031 host tests） |
| [hardening/HARDENING_LOG_2026-07-21_V3.106.md](06_运维维护/hardening/HARDENING_LOG_2026-07-21_V3.106.md) | MD | V3.106 — graph topo95 命令 + NHEXAENNACTC/NHHEXAENNACTC/NBLSO（NB第12个，α=126，hexacontic 系列收官）邻域指数 + 10 测试（累计约 2041 host tests） |
| [hardening/HARDENING_LOG_2026-07-21_V3.107.md](06_运维维护/hardening/HARDENING_LOG_2026-07-21_V3.107.md) | MD | V3.107 — graph topo96 命令 + NHEPTAACTC/NHHEPTAACTC/NBMSO（α=128，heptacontic 系列首个）邻域指数 + 10 测试（累计 2051 host tests） |
| [hardening/HARDENING_LOG_2026-07-21_V3.108.md](06_运维维护/hardening/HARDENING_LOG_2026-07-21_V3.108.md) | MD | V3.108 — graph topo97 命令 + NHEPTAENACTC/NHHEPTAENACTC/NBNSO（α=130）邻域指数 + 10 测试（累计 2061 host tests） |
| [hardening/HARDENING_LOG_2026-07-21_V3.109.md](06_运维维护/hardening/HARDENING_LOG_2026-07-21_V3.109.md) | MD | V3.109 — graph topo98 命令 + NHEPTADIACTC/NHHEPTADIACTC/NBOSO（α=132）邻域指数 + 10 测试（累计 2071 host tests） |
| [hardening/HARDENING_LOG_2026-07-22_V3.110.md](06_运维维护/hardening/HARDENING_LOG_2026-07-22_V3.110.md) | MD | V3.110 — graph topo99 命令 + NHEPTATRIACTC/NHHEPTATRIACTC/NBPSO（α=134）邻域指数 + 10 测试（本轮依据源码与测试套件重建，原文件从未归档） |
| [hardening/HARDENING_LOG_2026-07-22_V3.111.md](06_运维维护/hardening/HARDENING_LOG_2026-07-22_V3.111.md) | MD | V3.111 — graph topo100 命令 + NHEPTATETRAACTC/NHHEPTATETRAACTC/NBQSO（α=136）邻域指数 + 10 测试（本轮依据源码与测试套件重建，原文件从未归档） |
| [hardening/HARDENING_LOG_2026-07-22_V3.112.md](06_运维维护/hardening/HARDENING_LOG_2026-07-22_V3.112.md) | MD | V3.112 — graph topo101 命令 + NHEPTAPENTACTC/NHHEPTAPENTACTC/NBRSO（α=138）邻域指数 + 10 测试（累计 2101 host tests） |
| [hardening/HARDENING_LOG_2026-07-22_V3.113.md](06_运维维护/hardening/HARDENING_LOG_2026-07-22_V3.113.md) | MD | V3.113 — graph topo102 命令 + NHEPTAHEXAACTC/NHHEPTAHEXAACTC/NBSSO（α=140）邻域指数 + 10 测试（本轮依据源码与测试套件重建，原文件从未归档） |
| [hardening/HARDENING_LOG_2026-07-22_V3.114.md](06_运维维护/hardening/HARDENING_LOG_2026-07-22_V3.114.md) | MD | V3.114 — graph topo103 命令 + NHEPTAHEPTAACTC/NHHEPTAHEPTAACTC/NBTSO（α=142）邻域指数 + 10 测试（累计 2121 host tests） |
| [hardening/HARDENING_LOG_2026-07-22_V3.115.md](06_运维维护/hardening/HARDENING_LOG_2026-07-22_V3.115.md) | MD | V3.115 — graph topo104 命令 + NHEPTAOCTAACTC/NHHEPTAOCTAACTC/NBUSO（α=144）邻域指数 + 10 测试（累计 2131 host tests） |
| [hardening/HARDENING_LOG_2026-07-22_V3.116.md](06_运维维护/hardening/HARDENING_LOG_2026-07-22_V3.116.md) | MD | V3.116 — graph topo105 命令 + NHEPTAENNACTC/NHHEPTAENNACTC/NBVSO（α=146，heptacontic 系列收官）邻域指数 + 10 测试（累计 2141 host tests） |
| [hardening/HARDENING_LOG_2026-07-22_V3.117.md](06_运维维护/hardening/HARDENING_LOG_2026-07-22_V3.117.md) | MD | V3.117 — graph topo106 命令 + NOCTAACTC/NHOCTAACTC/NBWSO（α=148，octacontic 系列首个）邻域指数 + 10 测试（自述累计测试数「2141」与 V3.116 重复，应为 2151，已如实标注） |
| [hardening/HARDENING_LOG_2026-07-28_V3.118.md](06_运维维护/hardening/HARDENING_LOG_2026-07-28_V3.118.md) | MD | V3.118 — graph topo107 命令 + NOCTAMONOACTC/NHOCTAMONOACTC/NBXSO（α=150）邻域指数 + 10 测试（累计 2151 host tests） |
| [hardening/HARDENING_LOG_2026-07-29_V3.119.md](06_运维维护/hardening/HARDENING_LOG_2026-07-29_V3.119.md) | MD | V3.119 — graph topo108 命令 + NOCTADIACTC/NHOCTADIACTC/NBYSO（α=152）邻域指数 + 10 测试（累计 2161 host tests） |
| [hardening/HARDENING_LOG_2026-07-29_V3.120.md](06_运维维护/hardening/HARDENING_LOG_2026-07-29_V3.120.md) | MD | V3.120 — graph topo109 命令 + NOCTATRIACTC/NHOCTATRIACTC/NBZSO（α=154）邻域指数 + 10 测试（累计 2171 host tests） |
| [hardening/HARDENING_LOG_2026-07-29_V3.121.md](06_运维维护/hardening/HARDENING_LOG_2026-07-29_V3.121.md) | MD | V3.121 — graph topo110 命令 + NOCTATETRAACTC/NHOCTATETRAACTC/NBAASO（α=156）邻域指数 + 10 测试（累计 2181 host tests） |
| [hardening/HARDENING_LOG_2026-07-29_V3.122.md](06_运维维护/hardening/HARDENING_LOG_2026-07-29_V3.122.md) | MD | V3.122 — graph topo111 命令 + NOCTAPENTACTC/NHOCTAPENTACTC/NBBSO（α=158）邻域指数 + 10 测试（累计 2191 host tests） |
| [hardening/HARDENING_LOG_2026-07-29_V3.123.md](06_运维维护/hardening/HARDENING_LOG_2026-07-29_V3.123.md) | MD | V3.123 — graph topo112 命令 + NOCTAHEXACTC/NHOCTAHEXACTC/NBCCSO（α=160）邻域指数 + 10 测试（累计 2201 host tests） |
| [hardening/HARDENING_LOG_2026-07-29_V3.124.md](06_运维维护/hardening/HARDENING_LOG_2026-07-29_V3.124.md) | MD | V3.124 — graph topo113 命令 + NOCTAHEPTACTC/NHOCTAHEPTACTC/NBDDSO（α=162）邻域指数 + 10 测试（累计 2211 host tests） |
| [hardening/HARDENING_LOG_2026-07-29_V3.125.md](06_运维维护/hardening/HARDENING_LOG_2026-07-29_V3.125.md) | MD | V3.125 — graph topo114 命令 + NOCTAOCTACTC/NHOCTAOCTACTC/NBEESO（α=164）邻域指数 + 10 测试（累计约 2221 host tests） |
| [hardening/HARDENING_LOG_2026-07-29_V3.126.md](06_运维维护/hardening/HARDENING_LOG_2026-07-29_V3.126.md) | MD | V3.126 — graph topo115 命令 + NOCTAENNACTC/NHOCTAENNACTC/NBFFSO（α=166，八旬系列收官）邻域指数 + 10 测试（累计 2231 host tests） |
| [hardening/HARDENING_LOG_2026-07-29_V3.127.md](06_运维维护/hardening/HARDENING_LOG_2026-07-29_V3.127.md) | MD | V3.127 — graph topo116 命令 + NENNAACTC/NHENNAACTC/NBGGSO（α=168，ennacontic 系列首个）邻域指数 + 10 测试（累计 2241 host tests；原稿误存于 `docs/hardening/`，本轮归位并保留原路径跳转说明） |
| [hardening/HARDENING_LOG_2026-07-29_V3.128.md](06_运维维护/hardening/HARDENING_LOG_2026-07-29_V3.128.md) | MD | V3.128 — graph topo117 命令 + NENNAMONOACTC/NHENNAMONOACTC/NBHHSO（α=170）邻域指数 + 10 测试（累计约 2251 host tests，本轮最新；仓库中无原始归档记录，本篇由本轮依据源码与测试套件重建，文中已标注） |

</details>

---

## 5 · 未决事项（待跟进）

### 课题管理表（未结课题一览，2026-09-24 建立）

> 口径：下表只收录**未结**课题，是本节的权威一览；各课题的经纬记录已迁入 [CHANGELOG_文档优化历程.md](CHANGELOG_文档优化历程.md) 的「履历式记录」节（原文保留，不回溯改写）。已结课题不再入表，其结案经纬见履历条目与 [CHANGELOG_文档优化历程.md](CHANGELOG_文档优化历程.md)。优先度：A＝影响文档正确性 / B＝影响一致性或可追溯性 / C＝体例或环境整理。「需用户判断」表示超出文档优化授权范围，自动化轮次不得擅自执行。

| 编号 | 课题 | 对象 | 优先度 | 状态 | 完成条件 | 登记日 |
|---|---|---|---|---|---|---|
| ISSUE-01 | V3.99→V3.100 累计测试数口径矛盾（1963 重复，差 10 项） | hardening/V3.100 | B | 未着手（需构建环境） | 实际执行 host-tests 取得真实计数后追加勘误注记 | 2026-07-21 |
| ISSUE-02 | GOS运维日志汇总.xlsx「Commit 摘要」「Clippy」列统一为「—」、「测试数」列未人工复核 | 06_运维维护 xlsx | B | 未着手 | 分模板解析或抽样人工核对后回填 | 2026-08-14 |
| ISSUE-03 | 需求规格书 D-05（POSIX 兼容层）缺少指向 ADR-014 选向结果的交叉引用 | 01_需求定义 xlsx | C | 未着手 | 在 D-05 后追加「实现路径已由 ADR-014 选向 B」批注 | 2026-09-24 |
| ISSUE-06 | 7 处 LibreOffice 陈旧锁文件（`.~lock.*.xlsx#`，2026-07-01 自动化会话残留） | 00~06 各目录 | C | 需用户判断 | 用户确认后删除 | 2026-08-25 |
| ISSUE-07 | `doc/` 下 2026-08-24 以来全部文档优化成果均未 `git commit` | 仓库 | B | 需用户判断 | 用户决定提交时机与粒度 | 2026-09-16 |
| ISSUE-08 | xlsx「内容仍准确」类核查仅对照 Markdown、未对照源码，存在共同滞后漏检风险（本日第 1 轮已实际发生一次） | 全部 xlsx | B | 对策已定 | 今后各轮核查至少抽样对照一次源码事实（`Cargo.toml`、`builtin_bundle.rs` 等） | 2026-09-24 |
| ISSUE-09 | 规范类文档仍以 `hypervisor` 指称引导 crate（已改名 `gos-kernel`）：[RULE_GRAPH_PRIME.md](00_项目管理/RULE_GRAPH_PRIME.md) §2.1、[GOS_GOVERNANCE_v0_2.md](00_项目管理/GOS_GOVERNANCE_v0_2.md) §一/§2.1，及其 xlsx 映射（项目管理台账「Prime规则台账」C6、需求规格书「需求总览」C9）。2026-09-24 已全量检索 7 份 xlsx：其余命中均为 ADR-011 标题、历史任务名或 2026-04-28 测试快照，属正当历史记述，不订正 | 00/01 | B | 需用户判断 | RULE_GRAPH_PRIME 为宪法级（「修改需全员评审」），规则文本即便仅改名也须经评审，自动化轮次不擅自修改；评审通过后两份 MD 与两处 xlsx 同步改名 | 2026-09-24 |
| ISSUE-10 | ADR-005 双主题编号冲突（`doc/` 根目录 `ADR-005-node-mutation.md` 与 03 目录 `ADR-005-topo-indices-snapshot-refactor.md`） | 03_详细设计 | C | 已解决 | 后者改编号为 ADR-020（`ADR-020-topo-indices-snapshot-refactor.md`），2026-12-27 | 2026-08 |
| ISSUE-11 | ADR-020（原编号 ADR-005，拓扑指标）状态自相矛盾：文档管理票记「已实施（方案 B）」，正文状态块记「提案（待批准）」；WIKI 架构决策索引沿用正文口径 | 03_详细设计 | B | 需用户判断 | 用户裁定实际批准状态后，统一票面与正文状态块，并同步 WIKI 索引与 GOS_ARCH_v2 §八 | 2026-11-19 |

## 6 · 变更管理

各文档的变更履历位于各文档正文；本索引的轮次摘要、已结课题的经纬记录及维护作业日志见 [CHANGELOG_文档优化历程.md](CHANGELOG_文档优化历程.md)。

---

*最终更新：2026-11-19（索引 v2.1）*
