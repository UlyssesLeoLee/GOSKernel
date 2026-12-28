# Supervisor 快照视图 — Operator Guide

| 项目 | 内容 |
|---|---|
| 文档编号 | GOS-DOC-06-06 |
| 所属阶段 | 06・运维维护（运维笔记） |
| 版本 / 状态 | v1.1 / 现行 |
| 作成 / 审核 / 批准 | GOS 核心团队 |
| 基线日期 | 2026-06-30 |
| 最终更新 | 2026-08-24 |

**变更履历**

| 版本 | 日期 | 变更内容 | 作成者 |
|---|---|---|---|
| v1.0 | 2026-06-30 | 起草（自动硬化 firing 7），原文为英文 | GOS 核心团队 |
| v1.1 | 2026-08-24 | 本轮核查确认该文档此前一直滞留于 `doc/` 根目录、从未纳入 06_运维维护 的文档管理票体系、未被 README.md 索引收录（属孤儿文档），且原文为纯英文，与文档管理规范"统一中文化"矛盾。本轮补齐文档管理票、逐段中文化并归位至 `06_运维维护/ops-notes/`，`doc/` 根目录原文件按既有惯例改为归位说明跳转存根；仅译语言，不改动版本号/路径/函数名/测试名/测试计数、输出示例文本等既成事实 | GOS 核心团队 |

---

**Shell 命令**：`sup`（别名：`supervisor`）
**新增日期**：2026-06-30（自动硬化流程，firing 7）
**涉及 crate**：`k-shell`

## 一、这个命令做什么

打印 GOS supervisor 内部记账状态的结构化快照。这是 supervisor 层面的健康视图
——不同于展示节点/边/插件计数的 runtime 图快照（`info`/`graph`），也不同于展示
逐模块生命周期状态的 `modules`。

快照数据由 `gos_supervisor::snapshot()` 填充，该函数读取实时的 `SUPERVISOR`
锁，返回一份时间点快照 `SupervisorSnapshot`。

## 二、输出格式

```
 supervisor snapshot
  modules    installed:8  running:6
  instances  live:14  ready:3  waiting:2  suspended:0
  templates  registered:8  domains:6
  resources  registered:4  claims:12  revokes:0  restarts_q:0
  memory     heap_grants:8  heap_pages:24
  ipc        caps:16  endpoints:16  queued_msgs:0
  lanes      ctrl:2  io:1  compute:3  bg:1
```

字段含义：

| 分区 | 字段 | 含义 |
|---|---|---|
| modules | installed | 已在 supervisor 注册的模块数 |
| modules | running | 当前处于 `Running` 生命周期状态的模块数 |
| instances | live | 已分配的 `NodeInstance` 条目总数 |
| instances | ready | 就绪队列上的实例数 |
| instances | waiting | 阻塞在资源或 IPC 回复上的实例数 |
| instances | suspended | 已暂停的实例数（例如触发了 Suspend 策略） |
| templates | registered | 由已安装模块派生出的 `NodeTemplate` 条目数 |
| templates | domains | 为模块创建的独立页表隔离域数 |
| resources | registered | 已向 supervisor 声明的硬件资源数 |
| resources | claims | 活跃的 `ResourceClaim` 租约数 |
| resources | revokes | 排队等待撤销的 claim 数 |
| resources | restarts_q | 排队等待 supervisor 管理式重启的模块数 |
| memory | heap_grants | grant 表中的堆窗口授予数 |
| memory | heap_pages | 当前所有实例累计计费的堆页总数 |
| ipc | caps | 已发布的 capability 槽位数 |
| ipc | endpoints | 已注册的 capability 端点数 |
| ipc | queued_msgs | 排队在模块间队列中的消息数 |
| lanes | ctrl/io/compute/bg | 按执行通道类别划分的就绪队列实例数 |

## 三、为什么新增这个命令

在此命令之前，操作员没有任何途径查看 supervisor 自身内部计数器。`info`
命令展示的是 runtime 图快照（插件/节点/边/队列计数），`modules` 展示的是
逐模块健康状态，但两者都不展示：

- 有多少个隔离域（页表）处于存活状态
- 资源 claim 表或堆 grant 表是否承压
- 实例在各执行通道类别间的分布情况
- IPC 队列中是否有消息卡住

这个缺口使得难以诊断"已降级但未故障"的状况（例如堆 grant 表逼近
`MAX_HEAP_GRANTS=256`，或排队的重启数增长速度超过
`service_system_cycle` 的消化速度）。

## 四、实现说明

- `gos_supervisor::snapshot()` 早已存在于
  `gos-supervisor/src/lib.rs:2661`；本次改动只是在
  `k-shell/src/proc.rs` 中为它加了一个 shell 呈现层。
- `gos-supervisor` 没有新增任何公开 API。
- 如果 supervisor 尚未完成 bootstrap（例如 `bootstrap()` 调用之前的
  早期 boot 阶段），该命令会打印错误而不是 panic —— 底层的
  `ensure_bootstrapped()` 会返回 `Err(SupervisorError::NotBootstrapped)`。

## 五、已知限制

- 快照是在 supervisor 锁下取的时间点快照，不是持续刷新的实时视图。要刷新
  需要再次调用 `sup`。
- `queued_messages` 统计的是 supervisor 自身 IPC 队列中的消息，不包括
  缓冲在各插件节点内部的消息。
