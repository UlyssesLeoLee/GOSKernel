# GOS 优化计划

> 后续修订：[2026-12 优化计划](OPTIMIZATION_PLAN_2026-12.md)（时钟与输入、渲染、CI、代码结构；提案待批准）
>
> 起草：2026-04-25
> 范围：在 Phase B.4（domain CR3 隔离，详见 [`doc/PHASE_B4_DOMAIN_ISOLATION.md`](../doc/PHASE_B4_DOMAIN_ISOLATION.md)）之外，把 GOS 从"graph runtime"补成真正"操作系统"的并行工作流。
> 当前 main 已完成：Phase A、Phase B.1–B.3、Phase B.5。

---

## 总体路线

```
Phase D — 工程基线        ← 不动语义，先把开发回路立起来
Phase E — 抢占 + Ring 3   ← 让 OS 真正具备隔离与公平性
Phase F — 持久化           ← 解锁 "关机不丢"
Phase G — 真正的可扩展性    ← 外部模块 + 网络 + GPU 一等公民
Phase H — 自描述 OS         ← graph mutation / 分布式 / 形式化
```

D 和 E 可以并行启动；F 必须排在 D 之后；G 依赖 B.4 + E；H 是长期方向。

---

## Phase D — 工程基线（2–3 周）

**目标**：把 build / test / verify 做成 `cargo xtask <verb>` 一条命令。

### D.1 host-side 测试可跑通
- `host-tests/gos-supervisor-harness` 健康度验证（必须从该目录而非 workspace root 调用）
- 新增 `host-tests/gos-runtime-harness`：mock NodeExecutorVTable + signal 流量测试
- 在 supervisor harness 补 B.1（fault bridge）/ B.3（quota）/ B.5（degrade）回归
- 完成判据：`cargo xtask test` 全绿

### D.2 cargo xtask
- `xtask` crate 提供 `build / test / verify / qemu / lint`
- `verify` Rust 重写 `tools/verify-graph-architecture.ps1`
- `qemu` 装 ISO 跑 5 秒，串口看到 `boot: supervisor owns system cycle` 才算通过
- 完成判据：单条命令、CI 通过

### D.3 静态质量门槛
- `cargo clippy --workspace --all-targets -D warnings` 进 CI
- `rust-toolchain.toml` 锁定；bump `x86_64` / `linked_list_allocator`
- 修剪 dead_code（k-nim / k-serial / k-panic）

### D.4 结构化日志
- `gos-log` crate：`log!(level, module, instance, fmt, ...)`
- 双轨：串口（开发）+ 控制面 envelope（shell 订阅）
- 替换 hypervisor 的 `raw_serial_println!`

### D.5 ABI 版本三元组
- `GOS_ABI_VERSION` → `(major, minor, patch)`
- manifest 加载：major 必须一致、minor 兼容
- minor mismatch 的 mock manifest 被 `ModuleRejected`

---

## Phase E — 抢占式调度 + Ring 3（4–6 周）

**前置**：B.4.3（IST stack）必须先于 E 任何 Ring 切换。

### E.1 Tick-driven preemption ✅ 已完成（2026-04-26）
- PIT post stage 调用 `gos_runtime::tick_pulse()` → supervisor `on_tick`
- per-instance 时间片预算（`TIME_SLICE_DEFAULT_TICKS = 12`，约 100 ms）
- 用尽 → 设置 `preempt_requested` 标志 → 当前 native callback 返回后 runtime 检测 → re-enqueue + 状态升级为 `CellResult::Yield`
- 通过 `Scheduler { on_tick, should_preempt, clear_preempt }` hook 表解耦（runtime → supervisor 不会形成依赖环）
- 回归：`preempt_flag_re_enqueues_instance_and_reports_yield`（runtime harness）
- 限制：当前是软抢占（plugin 当前 callback 跑完才让出）；硬抢占（中断 plugin 代码）属 E.2/E.4 范围

### E.2 Ring 3 切换基础（结构性 ✅ 已完成 2026-04-26；端到端待 E.3.x）
- k-gdt：Selectors 加 `user_code_selector / user_data_selector`，user code/data descriptor 在 GDT 中按 IA32_STAR sysret 要求的连续布局注册
- hypervisor 新增 `ring3` 模块：`init()` 写 `IA32_STAR / IA32_LSTAR / IA32_FMASK`，并启用 `EFER.SCE`
- `syscall_entry` naked 汇编 trampoline：保存 user RIP（RCX）/ user RFLAGS（R11），调度到 `rust_syscall_handler`，sysretq 返回
- `rust_syscall_handler` 当前是骨架：识别 4 个 syscall number（AllocPages / FreePages / EmitSignal / ResolveCapability），暂返回 0；实际转发到 gos-runtime ABI 的实现是 E.3 后续
- kernel_main 在第一个 `service_system_cycle()` 后（GDT 已经被 k-gdt 加载）调用 `unsafe { ring3::init(); }`
- 限制：今天没有 plugin 在 Ring 3 跑（B.4.6.x ELF loader 没有产出 user-mode .gosmod），所以 syscall trampoline 不会被实际执行；MSR 已就位

### E.3 Native plugin 迁到 Ring 3（结构性 ✅ 已完成 2026-04-26；plugin 迁移待 B.4.6.x）
- gos-protocol 新增 `Privilege::Kernel | Privilege::User` enum 和 `MODULE_FLAG_USER = 1 << 0` 常量
- `ModuleDescriptor.flags` bit 0 编码 privilege；`ModuleDescriptor::privilege()` 解码
- 选择 flags 字段而不是新加字段：所有现存 21 个 builtin 都写 `flags: 0`，零源码改动；priv 默认 Kernel
- supervisor `start_module` 拒绝启动 `Privilege::User` 模块（返回 `ModuleRejected`）—— 直到 Ring 3 dispatch trampoline 闭环之前，强制保留隔离不变式
- 回归：`user_level_module_is_rejected_at_start`（supervisor harness）
- 后续切片（依赖 B.4.6.x）：把 1–2 个 leaf plugin（k-cypher / k-ai）打成 ELF + 标 `MODULE_FLAG_USER`，验证 Ring 3 dispatch + syscall round trip

### E.4 SMP 启动（已延后到独立 phase）
- LAPIC + AP 唤醒 + per-CPU 数据 + TLB shootdown 是多周工作量
- 当前 `RUNTIME / SUPERVISOR / DOMAIN_SWITCH / FAULT_DISPATCH / SCHEDULER` 均为单 Mutex；SMP 需要至少分片 RUNTIME
- 完成判据：QEMU `-smp 4` 下 shell 显示 4 核都在跑
- 状态：作为 Phase H 之外的独立 future track 跟踪，不阻塞 Phase E 视为完成

---

## Phase F — 持久化（结构性 ✅ 已完成 2026-04-26；驱动/FS impl 后续切片）

### F.1 Block 驱动 — 结构性
- `gos_protocol::block::BlockDeviceVTable` C ABI：read_sector / write_sector / flush / geometry
- `BlockGeometry { sector_count, sector_size, flags }`、`BlockIoStatus` 错误分类
- `RESOURCE_BLOCK_DEVICE` ResourceId 注册到 supervisor 默认资源表
- 实际 AHCI / NVMe 驱动（F.1.1 / F.1.2）后续切片
- 回归：`vfs_trait_drives_a_synthetic_in_memory_filesystem`（runtime harness）通过合成 ramdisk 验证 ABI round-trip + out-of-bounds 错误码

### F.2 VFS 抽象 — 结构性
- 新 crate `gos-vfs`（no_std）：`Inode / DirEntry / InodeKind / MountId / InodeNum / VfsError / FileSystem trait / MountSource`
- `RESOURCE_FILE_HANDLE` 注册到 supervisor，plugin 可声明 file-handle claim
- 同上回归测试驱动一个 in-memory `TinyFs` impl，验证 lookup / read / read_dir 端到端

### F.3 FAT32 read-only
- F.3.1 ✅ 已完成（2026-04-26）—— 新 crate `k-fat32`，自研 no_std FAT32 reader
  - BPB 解析 + 严格校验（512-byte sector、power-of-two cluster、FAT32-only）
  - 实现 `gos_vfs::FileSystem`：`lookup` / `read` / `read_dir`
  - 8.3 短名解析（LFN slot 跳过）；attribute 解码 file/directory
  - 单 cluster 读（FAT chain walking 是 F.3.2）
  - 回归：手工拼装 32 KiB FAT32 image → 端到端 BPB / readdir / lookup / read（含 offset）/ NotFound 错误
- F.3.2 后续：FAT chain walking（>1-cluster 文件）
- F.3.3 后续：subdirectory traversal、LFN
- shell `ls / cat` 命令绑定（独立切片）

### F.4 Graph state 持久化 ✅ 已完成（2026-04-27 — serializer + replay）
- 新 crate `gos-journal`（no_std）
- 固定 40 字节 on-disk envelope 格式（独立于 `ControlPlaneEnvelope` 内存布局）
- `JournalHeader { magic="GOSJ", version=1, record_size=40 }` 8 字节文件头
- `JournalRing<N>`：bounded append buffer，`flush_into(out)` 把 header+records 序列化到调用方提供的 byte 缓冲
- `replay(blob, sink)`：解析 header、逐条 deserialize、回调 sink；trailing bytes / unknown kind / version mismatch 都有独立 `JournalError`
- 实际写盘 / 启动 replay 接入是 F.5（FAT32 write + supervisor boot hook）后续切片

### F.5 写路径 + 安全 — 后续切片（与 Phase I 并行，不阻塞 Gen-1 UI）
- FAT32 write、journal fsync
- 拔电后 journal 完整
- 详见 Phase F.5 独立 slice 计划（待 H.1.x + Phase I 启动后另起文档）

---

## Phase G — 可扩展性（4–5 周，与 B.4.6 衔接）

### G.1 ELF loader
- ET_DYN + R_X86_64_RELATIVE
- manifest 嵌在 `.gos.manifest` section
- shell `module load /apps/foo.gosmod`

### G.2 模块签名
- ed25519（`ed25519-dalek` no_std）
- trust root 内嵌；自签 / 篡改 / 无签名 → 通过 / 拒绝 / 拒绝

### G.3 socket + smoltcp（结构性 ✅ 已完成 2026-04-27）
- gos-protocol 新增 `socket` 子模块：`SocketDeviceVTable / SocketAddress / SocketOptions / SocketKind / SocketStatus`
- `RESOURCE_SOCKET` 注册到 supervisor 默认资源表
- 回归：`socket_vtable_round_trips_open_send_recv_close`（runtime harness）— stub vtable 跑 open→send→recv→close，每个 callback 命中计数 + 参数检查
- 后续切片：smoltcp 接入 + 替换 k-net 当前 ad-hoc ARP/ICMP

### G.4 GPU 资源化 ✅ 已完成（2026-04-27）
- `RESOURCE_GPU_MEMORY` 单独注册（`RESOURCE_GPU_ACCEL` 保留为 "want GPU compute" 语义）
- `InstanceRecord` 新增 `gpu_bytes_used / gpu_bytes_quota`
- supervisor public API：`set_gpu_quota / charge_gpu_bytes / credit_gpu_bytes / instance_gpu_usage`
- 不变量：默认 quota=0（即拒绝任何 GPU 分配）；degraded module 拒绝；超过 quota 返回 `HeapQuotaExceeded`
- 回归：`g3_g4_resources_registered_and_gpu_quota_enforced` — claim → quota=0 拒绝 → set 1 MiB → 512 KiB 通过 → 600 KiB 超额拒绝 → credit 256 KiB → 600 KiB 通过

---

## 当前主线 (2026-05-17 起)

**H.1.x → Phase I (Vulkan Gen-1) 串行；F.5 持久化与之并行。**

理由：Gen-1 "次世代图论 3D UI" 的灵魂演示是 `MATCH ... CREATE/DELETE` 后下一帧场景实时变化。这强依赖 H.1.x（让 Cypher 写真的改 runtime 边表），不依赖 F.5（关机持久化）。F.5 可以并行推进，不阻塞 Gen-1 UI 可用。

排序：

```
H.1.x (Cypher 写接通 runtime) ──> Phase I.0~I.3 (Vulkan host-bridge Gen-1)
                                  │
F.5 (FAT32 write + journal fsync) ─┴── 并行，Gen-1 release 前并入
D.1/D.2 补完 (xtask qemu / CI)    ── Phase I 测试基础设施前置
```

完整 Phase I 设计见 [`doc/PHASE_I_GRAPHICS.md`](../doc/PHASE_I_GRAPHICS.md)。

---

## Phase H — 自描述 OS（结构性 ✅ 已完成 2026-04-27）

| 子项 | 状态 | 落地内容 |
|---|---|---|
| H.1 Cypher 写支持 | ✅ | 新 crate `gos-cypher-mut`：`CypherMutation` enum（AddEdge/RemoveEdge/RebindUse 三种受控变体）、`ReceptiveEdgeKind`（Mount/Use 限定）、`MutationDispatcher` trait、`AuditedMutation` -> control-plane envelope |
| H.2 LLM-driven 控制面 | ✅ | 新 crate `gos-ai-bridge`：`LlmRequest/LlmResponse/AcceptanceMode`、`LlmBackend` hook、`MutationGate` 操作员审批队列；建议必须通过 H.1 `pre_validate` |
| H.3 分布式图 | ✅ | 新 crate `gos-cluster`：`HostId/RemoteVector/PeerRecord`、`announce_peer/forget_peer`、`RemoteTransportVTable` + `route_remote_signal`；本地地址被显式拒绝 |
| H.4 形式化验证 | ✅ | 新 crate `gos-verify`：`pick_u32_sweep` + `assume_pred!` 双模式（Kani feature on / off），首批 invariants：charge_heap 单调、credit_heap 不下溢 |
| H.5 Snapshot / migration | ✅ | `gos-journal` 扩展：`SnapshotHeader/SnapshotNode/SnapshotEdge` 固定字节布局、`replay_snapshot(blob, on_node, on_edge)` 回调式遍历 |

**后续切片（独立追踪，不阻塞 Phase H 视为完成）：**
- **H.1.x — supervisor 实现 `MutationDispatcher`，接到 runtime 边表 ← 当前主线**
  - H.1.x.1 — `gos-runtime` 暴露 `apply_edge_mutation(AuditedMutation) -> Result<EdgeId, MutationError>` 公开 API；内部走现有边表 + restart_generation 簿记
  - H.1.x.2 — supervisor `MutationDispatcher` impl：策略 gate（degraded module 拒绝 / 跨 domain 边拒绝 / mount target 必须是 mount-capable）→ 调 runtime → 产 `AuditedMutation` → 推 control-plane envelope 队列 → 推 journal ring
  - H.1.x.3 — `k-cypher` parser 接受 `CREATE (a)-[:Mount]->(b)`、`MATCH (a)-[r:Mount]->(b) DELETE r`、`MATCH (theme.current)-[r:Use]->() CREATE (theme.current)-[:Use]->(target)` 三种语句，调 dispatcher
  - H.1.x.4 — control-plane envelope 订阅：shell `show mutations` 实时显示最近 N 条；这是 Phase I `k-scene` 的输入源
  - H.1.x.5 — 测试工程化：
    - `host-tests/gos-runtime-harness` 加 `apply_edge_mutation_round_trip`：构造合成 graph → AddEdge → 断言 edge 存在 + envelope 已发 + journal ring 已写
    - `host-tests/gos-supervisor-harness` 加 `mutation_gate_rejects_*`：degraded module / 跨 domain / 不存在端点 / non-receptive 边类型
    - `gos-cypher-mut` property test（kani 模式）：对任意合法 mutation 序列，runtime 边表与 journal replay 结果一致
- H.2.1 — 真实 LLM backend 注入（k-ai host bridge 缺典型化协议接通）
- H.3.1 — 真实 cluster transport（TCP-over-smoltcp / 共享内存 IPC）
- H.4.x — 更多 invariants（fault_module 收敛、charge_gpu_bytes 不超 quota、journal 序列化是恒等）
- H.5.1 — snapshot 写盘 + boot 时优先于 journal replay 加载

---

## 时间线汇总

```
month 1: D 全套                                     | E.1
month 2: E.2 + E.3                                  | F.1
          I.1（manifest 契约）+ I.3（重启退避）     |        ← 与主线并行，不阻塞
month 3: B.4.1–B.4.5                                | F.2
          I.4（ADR-005 + verify 脚本）              |        ← D 完成后可立即动
month 4: F.3 + F.4                                  | E.4 或推迟
          I.2（idempotency key，ADR-004 后）        |        ← V2.1 MutationDispatcher 前必须落地
month 5: G.1 + G.2                                  | F.5
month 6: G.3                                        | H 子项试点
```

| 里程碑 | 完成判据 |
|---|---|
| **M1: 可调试 OS** | D 全部完成；CI 绿；shell 看得到结构化日志 |
| **M2: 真正的 OS** | E.1+E.2+E.3 + B.4 完成；至少一个 plugin 在 Ring 3 + 独立 CR3 |
| **M2.5: 健壮插件架构** | I.1–I.4 全部完成；verify 脚本进 CI；harness 全绿 |
| **M3: 持久 OS** | F.4 完成；reboot 后状态保留 |
| **M4: 可扩展 OS** | G.1+G.2 完成；外部签名模块装载运行 |
| **M5: 联网 OS** | G.3 完成；shell 能跑出站 TCP |
| **M6: 自描述 OS** | H 任一子项试点跑通 |

---

## Phase I — 插件架构健壮性（与 V2.1–V2.2 并行）

> 来源：对当前插件边界设计的系统性审查，补齐三个现有盲点：manifest 契约、mutation 幂等性、重启退避。
> 前置：D 全套（harness 可跑）。与 V2.1（`MutationDispatcher`）协调，I.2 必须在 ADR-004 批准后落地。

### I.1 Manifest 契约补全

当前 `PluginManifest` 已有 `depends_on / permissions / exports / imports / required`，但缺少执行语义声明。

**落地内容（`gos-protocol`）**：

- `NodeSpec` 新增 `timeout_ms: Option<u32>`：节点单次 `on_event` 允许消耗的最长时间预算；`None` 表示无限制（仅限 bootstrap 节点）。supervisor `on_tick` 预算超出时按 `ExecStatus::Fault` 处理，触发 `ModuleFaultPolicy`。
- `ImportSpec` 新增 `fallback_executor: Option<ExecutorId>`：当 import 的 capability 不可用时，自动降级到该 executor；`None` 保持现行行为（`ModuleRejected`）。
- `PluginManifest` 新增 `min_host_abi_minor: u8`：声明自己依赖的最低 minor 版本，与现有 `abi_compatible()` 联动，比纯 major 匹配更精确。

**完成判据**：supervisor harness 新增三个测试——timeout 超出触发 fault policy；fallback executor 在主 import 缺失时被激活；`min_host_abi_minor` 不满足时返回 `ModuleRejected`。所有现有 builtin 的 `timeout_ms: None`，零改动。

### I.2 MutationBatch idempotency key（配合 V2.1）

当前 `gos-cypher-mut` 的 `AuditedMutation` 没有幂等性保证。V2.1 的 `MutationDispatcher::apply` 在 retry 场景下会产生重复写入。

**落地内容**（在 ADR-004 批准后、V2.1 `MutationDispatcher` 落地前）：

- `MutationBatch` 增加 `idempotency_key: [u8; 16]`，由调用方用 `derive_stable_id(node_id, op_hash)` 派生。
- `MutationDispatcher::apply` 在提交前查本 epoch 内的 key set：重复 key 直接返回 `Ok(prev_epoch)`，不重复写；epoch 提交后 key set 随 epoch 一起清理（与 epoch-published 语义天然对齐）。
- `MutFault` 新增 `DuplicateKey` 变体，供调用方区分"真实失败"与"幂等重放"。

**完成判据**：harness 验证——同一 key 提交两次，第二次返回 `Ok(same_epoch)` 且 graph 只写了一次；不同 key 的两次提交都生效。

### I.3 Supervisor 重启退避（retry with jitter）

当前 `process_next_restart` 在发现 fault 后立即重试，最多 `MAX_RESTARTS_BEFORE_DEGRADE = 5` 次。网络抖动或资源竞争场景下，多个模块可能在同一 tick 同时重启，形成重启风暴。

**落地内容（`gos-supervisor`）**：

- `ModuleRecord` 新增 `next_restart_tick: u64`（下次允许重启的最早绝对 tick）。
- 退避公式：`delay = BASE_TICKS << min(restart_generation, 6)`，`BASE_TICKS = 12`（约 100 ms）。上限 `MAX_RESTART_BACKOFF_TICKS = 3600`（约 30 s @ 120 Hz PIT）。
- Jitter：`jitter = (module_id.0[0] as u64 ^ restart_generation as u64) % BASE_TICKS`，用 module_id 字节做确定性扰动，避免同时重启的多个模块落在同一 tick。
- `process_next_restart` 在 `next_restart_tick > current_tick` 时把 handle 重新压回队尾，跳过本轮；`gos_runtime::current_tick()` 提供当前 tick。
- 全局 tick 计数由现有 `tick_pulse()` 路径维护，无需新增硬件依赖。

**完成判据**：harness 验证——第 1 次重启延迟 ≥ BASE_TICKS；第 2 次 ≥ 2×BASE_TICKS；第 6 次及以后 ≤ MAX_RESTART_BACKOFF_TICKS；两个不同 module_id 在同代次的延迟不完全相同（jitter 有效）。

### I.4 Plugin 划分治理（ADR-005）

三条硬性规则写进 ADR-005，由 `cargo xtask verify` 机械执行：

1. **Boot critical path 不可再细分**：`EntryPolicy::Bootstrap` 的节点（k-gdt/k-idt/k-pic/k-pit/k-pmm）不得依赖任何 `EntryPolicy::OnDemand` 或 `Background` 节点。违反 → CI 失败。
2. **可降级能力必须声明 fallback 或标记 `required: false`**：所有 `PluginTier::App` 的 import，若 `required: true` 且无 `fallback_executor`，视为架构错误。验证脚本在 manifest 加载时检查。
3. **禁止粒度退化**：不得新增单一功能函数级的 plugin（判据：plugin 的 `nodes` 数组长度 = 1 且 node 名含 `parse_` / `create_` / `render_` 前缀）。

---

## 立刻可启动的两条线

- **主线**：B.4.1 — Domain PML4 构造（设计文档已就绪）
- **支线**：D.1 + D.2 — 工程回路立起来，所有后续阶段受益

本 plan 第一步：**D.1 — host harness 健康度验证 + 补 B.1/B.5 回归测试**。
