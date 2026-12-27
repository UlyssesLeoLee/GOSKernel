# 模块 ABI 版本门禁（`gos-supervisor`）— Operator Guide

| 项目 | 内容 |
|---|---|
| 文档编号 | GOS-DOC-06-04 |
| 所属阶段 | 06・运维维护（运维笔记） |
| 版本 / 状态 | v1.1 / 现行 |
| 作成 / 审核 / 批准 | GOS 核心团队 |
| 基线日期 | 2026-06-30 |
| 最终更新 | 2026-08-24 |

**变更履历**

| 版本 | 日期 | 变更内容 | 作成者 |
|---|---|---|---|
| v1.0 | 2026-06-30 | 起草（分支 `claude/module-abi-version-gate`），原文为英文 | GOS 核心团队 |
| v1.1 | 2026-08-24 | 本轮核查确认该文档此前一直滞留于 `doc/` 根目录、从未纳入 06_运维维护 的文档管理票体系、未被 README.md 索引收录（属孤儿文档），且原文为纯英文，与文档管理规范"统一中文化"矛盾。本轮补齐文档管理票、逐段中文化并归位至 `06_运维维护/ops-notes/`，`doc/` 根目录原文件按既有惯例改为归位说明跳转存根；仅译语言，不改动版本号/路径/函数名/测试名/测试计数等既成事实 | GOS 核心团队 |

---

> 状态：已落地。分支 `claude/module-abi-version-gate`。

## 一、缺口

`gos-protocol` 携带**两条独立的 ABI 轴**：

1. `GOS_ABI_VERSION` / `PluginManifest.abi_version` — 插件清单轴。加载时经
   `gos_protocol::abi_compatible()` 校验，`gos-loader::validate_manifest` 与
   `hypervisor::builtin_bundle::validate_manifest` 两处均有实现，各自在不匹配时
   返回自己的 `AbiVersionMismatch` 错误。
2. `MODULE_ABI_VERSION` / `ModuleDescriptor.abi_version` — **模块 vtable 轴**：
   即 `ModuleAbiV1`（模块 `module_init`/`module_start` 入口点接收的函数指针
   结构体）的形状。这是真正跨越 supervisor↔模块调用边界、在运行时实际生效的轴。

轴 2 此前虽然在每个 `ModuleDescriptor`（内置或非内置）上都有设置，但在
`gos-supervisor` 中**从未被比对过**。一个针对未来 major 版本或更新 minor 版本
`MODULE_ABI_VERSION` 编译的模块，安装时（`install_module` 只跑 G.2 签名门禁）
会顺利通过 `validate_module`（只做依赖检查），直接进入 `map_module`/
`call_entry`，被塞入一个它从未按此形状编译过的 `ModuleAbiV1` vtable——静默地、
没有任何诊断信息，而不是快速失败。

## 二、修复

`gos_supervisor::Supervisor::validate_module`（`crates/gos-supervisor/
src/lib.rs`）现在会在既有依赖检查之前，对每个 `ModuleSource::Descriptor`
执行 `gos_protocol::abi_compatible(descriptor.abi_version, MODULE_ABI_VERSION)`
校验，位置与 `Installed`/`Stopped` → `Validated` 状态迁移相同——精确对标
`gos-loader::validate_manifest` 在轴 1 上的门禁，只是换到了另一条轴上。
不匹配时返回新增的 `SupervisorError::AbiVersionMismatch`（与既有的
`LoaderError::AbiVersionMismatch`、`BuiltinBootError::AbiVersionMismatch`
并列对称）；因为这一检查跑在 `bring_up_module` 的
validate→map→instantiate→start 流水线内部，模块会干净地回滚到 `Faulted`，
不留下任何实例/隔离域/claim 泄漏——与既有 `missing_dependency_is_rejected`
测试所验证的依赖检查路径遵循同一套"干净失败"形态。

`ModuleSource::Empty`（预 descriptor 时代遗留的内置模块路径）不携带
`abi_version`，本次有意不做校验——与 `gos-loader` 只对确实存在的清单做门禁
这一既有约定保持一致。

## 三、测试覆盖

新增 host-harness 测试
`incompatible_module_abi_version_is_rejected_at_bring_up`
（`host-tests/gos-supervisor-harness/tests/supervisor.rs`）：安装一个
`MODULE_ABI_VERSION + (1 << 24)`（major 版本升位，`abi_compatible` 规则中零容忍
的那一类）的 descriptor，断言 `bring_up_module` 返回
`Err(SupervisorError::AbiVersionMismatch)`，且模块最终落在 `Faulted`。
17/17 `gos-supervisor-harness` 测试通过（16 项既有 + 1 项新增）；
`cargo check -p gos-kernel` 干净无警告。

## 四、已知后续（本次未处理）

本次修复了此前一份设计笔记草稿（草案 ADR-015，目前仅存在于未合并的
`feat/v2-mutation-dispatcher` worktree 分支，尚未进入 `main`）指出的三轴缺口
中的轴 2：轴 1（插件清单）此前已有门禁，轴 2（模块 vtable）经本次修复已有
门禁，轴 3 —— `gos-journal` 挂在 `ControlPlaneEnvelope` 上的
`CONTROL_PLANE_PROTOCOL_VERSION` —— 仍然只是被 `deserialize_envelope` 读入，
从未被比对。该轴的形状不同（是一种线缆/journal 格式版本，而非加载期安装门禁），
应当作为独立、范围明确的改动处理，不适合并入本次修复。此缺口已由
[Journal 控制平面协议版本门禁](OPS_JOURNAL_PROTOCOL_VERSION_GATE.md) 一文补齐。
