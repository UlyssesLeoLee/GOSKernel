# HARDENING LOG — V3.128（2026-07-29）

> **文档来源说明**：本篇硬化日志原文从未归档（仓库中仅存在 `feat(v3.128)` 源码提交 `bdb3b27`，无对应 `docs(v3.128)` 归档提交），属文档编写环节的一次性遗漏。本篇由 2026-07-30 轮次文档优化依据**源码实现**（`crates/gos-runtime/src/lib.rs::graph_topo_indices117_inner`）与**测试套件**（`host-tests/gos-graph-topo117-harness/tests/graph_topo117.rs`）如实重建，不臆造未见于源码/测试的内容。格式对齐既有硬化日志模板，供交叉核对。

## 摘要

在 V3.127（NENNAACTC，S⁹⁰，ennacontic 系列首个）基础上，新增三个 S-变体邻域拓扑指数
**NENNAMONOACTC**（S⁹¹）+ **NHENNAMONOACTC**（(S_u+S_v)⁹⁰）+ **NBHHSO**（SO^α，α=170），
新建 `gos-graph-topo117-harness`（10 个测试，全部通过）。

本次更新为 **ennacontic（90-99）系列第 2 个**（NENNAMONOACTC），NB 系列推进至第 34 个（字母组 "HH"，α=170）。VectorAddress L4 命名空间占用至 204。

## 新增拓扑指数定义

| 指数 | 公式 | 说明 |
|------|------|------|
| NENNAMONOACTC | Σ_v S(v)^91 | S-九十一次方顶点和；ennacontic 系列第 2 个（90-99），接续 NENNAACTC（S⁹⁰，topo116） |
| NHENNAMONOACTC | Σ_{uv∈E} (S_u+S_v)^90 | S-九十次方边和 |
| NBHHSO | Σ_{uv∈E} (S_u²+S_v²)^85 | S-变体 Sombor SO^α，α=170；NB 系列第 34 个（字母组 "HH"） |

其中 S(v) = Σ_{w∈N(v)} deg(w) 为邻域度和（S-变体）。

## 算法实现

源码位置：`crates/gos-runtime/src/lib.rs::graph_topo_indices117_inner()`；调度：`crates/k-shell/src/lib.rs::dispatch_graph_topo_indices117()`；命令路由：`crates/k-shell/src/proc.rs`（`graph topo117` / `gtopo117` 等 9 条别名，含 `gnennamonoactcnhennamonoactcnbhhso` 组合别名）。

- **s^91**：s90×s = s88×s2×s，91 = 64+16+8+2+1，共 10 次饱和乘法
- **ss^90**：ss88×ss2，90 = 64+16+8+2，共 9 次饱和乘法
- **s2s^85**：s2s84×s2s，85 = 64+16+4+1，共 9 次饱和乘法
- 全部计算使用 `u128` 饱和累加器，逐步 `saturating_mul`/`saturating_add`，最终截断至 `u64::MAX`
- 邻接表用 `u128` 位图表示（`MAX_NODES` 上限内），`S(v)` 通过遍历该位图对邻居度数求和得出

## 测试结果

`gos-graph-topo117-harness`（`host-tests/gos-graph-topo117-harness/tests/graph_topo117.rs`）10 项集成测试全部通过，VectorAddress L4=204：

| 测试 | 图 | NENNAMONOACTC | NHENNAMONOACTC | NBHHSO | 边数 | 节点数 |
|------|-----|-----------|-----------|--------|------|------|
| test_01_empty | 空图 | 0 | 0 | 0 | 0 | 0 |
| test_02_single_node | 单节点 | 0 | 0 | 0 | 0 | 1 |
| test_03_k2_edge | K₂（S=1） | **2**（精确） | SAT | SAT | 1 | 2 |
| test_04_path_p3 | P₃ | SAT | SAT | SAT | 2 | 3 |
| test_05_triangle_k3 | K₃ | SAT | SAT | SAT | 3 | 3 |
| test_06_star_k14 | K₁,₄（星图） | SAT | SAT | SAT | 4 | 5 |
| test_07_path_p4 | P₄ | SAT | SAT | SAT | 3 | 4 |
| test_08_complete_k4 | K₄ | SAT | SAT | SAT | 6 | 4 |
| test_09_two_isolated | 两孤立节点 | 0 | 0 | 0 | 0 | 2 |
| test_10_bipartite_k23 | K₂,₃ | SAT | SAT | SAT | 6 | 5 |

K₂ 精确值推导：NENNAMONOACTC = 2×1⁹¹ = **2**（S=1 时奇数次幂精确不饱和）；NHENNAMONOACTC = 1×(1+1)⁹⁰ = 2⁹⁰ > u64::MAX（饱和）；NBHHSO = 1×(1²+1²)⁸⁵ = 2⁸⁵ > u64::MAX（饱和）。

## 系列地位

- **NENNAMONOACTC**：ennacontic（90-99）系列第 2 个，接续 NENNAACTC（S⁹⁰，topo116，V3.127）
- **VectorAddress**：L4 = 204（topo117）
- **NB 系列**：NBHHSO 为第 34 个（字母组 "HH"），α=170；前项 NBGGSO，α=168（topo116）

## 修改文件（据源码推定）

- `crates/gos-runtime/src/lib.rs` — `graph_topo_indices117_inner()` + `graph_topo_indices117()`
- `crates/k-shell/src/lib.rs` — `dispatch_graph_topo_indices117()`
- `crates/k-shell/src/proc.rs` — `graph topo117` 等 9 条命令路由
- `host-tests/gos-graph-topo117-harness/` — 完整测试套件（10 项）
