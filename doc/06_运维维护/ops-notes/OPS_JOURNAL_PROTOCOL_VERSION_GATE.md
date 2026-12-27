# Journal 控制平面协议版本门禁 — Operator Guide

| 项目 | 内容 |
|---|---|
| 文档编号 | GOS-DOC-06-05 |
| 所属阶段 | 06・运维维护（运维笔记） |
| 版本 / 状态 | v1.1 / 现行（硬化修复，无新增能力） |
| 作成 / 审核 / 批准 | GOS 核心团队 |
| 基线日期 | 2026-06-30 |
| 最终更新 | 2026-08-24 |

**变更履历**

| 版本 | 日期 | 变更内容 | 作成者 |
|---|---|---|---|
| v1.0 | 2026-06-30 | 起草，原文为英文 | GOS 核心团队 |
| v1.1 | 2026-08-24 | 本轮核查确认该文档此前一直滞留于 `doc/` 根目录、从未纳入 06_运维维护 的文档管理票体系、未被 README.md 索引收录（属孤儿文档），且原文为纯英文，与文档管理规范"统一中文化"矛盾。本轮补齐文档管理票、逐段中文化并归位至 `06_运维维护/ops-notes/`，`doc/` 根目录原文件按既有惯例改为归位说明跳转存根；仅译语言，不改动版本号/路径/函数名/测试名/测试计数等既成事实 | GOS 核心团队 |

---

> 状态：已落地（硬化修复，无新增能力）
> 涉及：`crates/gos-journal`、`host-tests/gos-runtime-harness`

## 一、缺口

`gos-protocol` 携带三条独立的 ABI/版本轴（见 ADR-015，起草于尚未合并的
`feat/v2-mutation-dispatcher` worktree 分支）：

1. `GOS_ABI_VERSION`（插件清单 / `KernelAbi`）—— 自 Phase D.5 起已经过
   `gos_protocol::abi_compatible` 在 `gos-loader::validate_manifest` 中门禁。
2. `MODULE_ABI_VERSION`（模块 vtable / `ModuleDescriptor`）—— 由未合并的
   `claude/module-abi-version-gate` 分支中 `gos_supervisor::validate_module`
   校验处理（详见
   [模块 ABI 版本门禁](OPS_MODULE_ABI_VERSION_GATE.md)）。
3. `CONTROL_PLANE_PROTOCOL_VERSION`（每个 `ControlPlaneEnvelope` 携带的
   线缆标签）—— **在发出时被写入**（`gos_runtime::emit_control_plane` 会把
   `CONTROL_PLANE_PROTOCOL_VERSION` 盖到每个 envelope 上），但在本次改动之前，
   **在任何读回 journal 记录的地方都从未被比对过**。

`gos_journal::JournalHeader::parse` 已经会拒绝自身 `JOURNAL_VERSION` 不匹配的
journal **容器**（那 8 字节 blob 头）。但这是另一条更粗粒度的轴——一个
blob/文件对应一个版本。逐记录的 `ControlPlaneEnvelope.version` 字段粒度更细：
它随每条独立的 40 字节记录一起传递，正是与 `CONTROL_PLANE_PROTOCOL_VERSION`
绑定的那条轴，也就是 ADR-015 中真正的线缆格式轴 #3。`deserialize_envelope`
此前会把这个字段读入解码后的结构体，但对任意取值一律静默接受——未来一旦
线缆格式发生升位（新增 envelope 字段、`arg0`/`arg1` 语义重新解释等），旧的
读取方会错误地按旧格式解读新记录，而不是拒绝它们。

## 二、修复

`crates/gos-journal/src/lib.rs`：

- 新增 `JournalError::UnsupportedProtocolVersion(u16)` 变体。
- `deserialize_envelope` 现在会在尝试解码 `kind`/`subject`/`arg0`/`arg1` 之前，
  先比对记录的 `version` 字段与 `gos_protocol::CONTROL_PLANE_PROTOCOL_VERSION`，
  不匹配时返回 `Err(UnsupportedProtocolVersion(got))`。`replay` 因为对每条记录
  都调用 `deserialize_envelope` 并通过 `?` 传播错误，自动继承这一拒绝逻辑。

这与 `JournalHeader::parse` 中 `JOURNAL_VERSION` 已经采用的严格相等风格一致
（轴 #3 是一个扁平的 `u16`，不像 `GOS_ABI_VERSION` 那样是打包的
major/minor/patch，因此这里用相等比较而不是 `abi_compatible` 式的
major/minor 比较才是正确的检查方式）。

## 三、测试

`host-tests/gos-runtime-harness/tests/runtime.rs`：
`journal_rejects_envelope_with_stale_protocol_version` —— 编码一个合法
envelope，先确认它能正常解码，再篡改该记录的 version 字段，断言
`deserialize_envelope` 会拒绝它；同时把这次篡改沿完整的
`JournalRing` → `flush_into` → `replay` 路径重跑一遍，确认拒绝行为能端到端
传导，而不仅仅在单条记录解码调用处生效。此项改动后 `gos-runtime-harness`
测试 25/25 通过（此前为 24）；`gos-protocol-harness`（8/8）与workspace 根目录的
`cargo check -p gos-kernel` 均保持绿色。

## 四、已知限制 / 后续可做

这道门禁是针对单一当前版本（`CONTROL_PLANE_PROTOCOL_VERSION = 1`）的严格相等
比较，没有兼容窗口——这个常量第一次升位时，所有 journal 读取方都必须同步升级，
否则旧的落盘 journal（一旦 F.5 接入真实持久化）就会变得不可读。ADR-015 的
"minor 升位检查清单"后续工作应当覆盖：轴 #3 是否也需要像轴 #1 那样做
major/minor 拆分，还是因为 journal 只是内部/易失的控制平面产物，而不是像
插件清单那样面向跨版本兼容的接口，严格相等就可以永久成立。
