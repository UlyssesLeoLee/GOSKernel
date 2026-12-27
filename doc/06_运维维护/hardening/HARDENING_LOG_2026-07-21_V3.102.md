# HARDENING LOG — V3.102（2026-07-21）

> **文档来源说明**：本篇硬化日志原文从未归档（仓库中仅存在 `feat(v3.102)` 源码提交 `e7d5c74`，无对应 `docs(v3.102)` 归档提交），属文档编写环节的一次性遗漏。本篇由 2026-07-31 轮次文档优化依据**源码实现**（`crates/gos-runtime/src/lib.rs::graph_topo_indices91_inner`，第 21006 行起）与**测试套件**（`host-tests/gos-graph-topo91-harness/tests/graph_topo91.rs`）如实重建，不臆造未见于源码/测试的内容。格式对齐既有硬化日志模板（参照 V3.128），供交叉核对。

## 摘要

在 NHEXATETRAACTC（S⁶⁴，topo90）基础上，新增三个 S-变体邻域拓扑指数
**NHEXAPENTACTC**（S⁶⁵）+ **NHHEXAPENTACTC**（(S_u+S_v)⁶⁴）+ **NBHSO**（SO^α，α=118），
新建 `gos-graph-topo91-harness`（10 个测试，全部通过）。

本次更新为 **hexacontic（60-69）系列第 6 个**（NHEXAPENTACTC），NB 系列推进至第 8 个（字母 "H"，α=118）。测试套件 VectorAddress L4 命名空间占用为 178。

## 新增拓扑指数定义

| 指数 | 公式 | 说明 |
|------|------|------|
| NHEXAPENTACTC | Σ_v S(v)⁶⁵ | S-六十五次方顶点和；hexacontic（60-69）系列第 6 个，接续 NHEXATETRAACTC（S⁶⁴，topo90） |
| NHHEXAPENTACTC | Σ_{uv∈E} (S_u+S_v)⁶⁴ | S-六十四次方边和 |
| NBHSO | Σ_{uv∈E} (S_u²+S_v²)⁵⁹ | S-变体 Sombor SO^α，α=118；NB 系列第 8 个（字母 "H"） |

其中 S(v) = Σ_{w∈N(v)} deg(w) 为邻域度和（S-变体）。

## 算法实现

源码位置：`crates/gos-runtime/src/lib.rs::graph_topo_indices91_inner()`（第 21006 行起）；调度：`crates/k-shell/src/lib.rs::dispatch_graph_topo_indices91()`（第 13532 行）；命令路由：`crates/k-shell/src/proc.rs`（`graph topo91` / `gtopo91` 等 7 条别名，含 `gnhexapentactcnhhexapentactcnbhso` 组合别名）。

- **s⁶⁵**：s⁶⁵ = s⁶⁴ × s，65 = 64+1，s⁶⁴=s³²×s³²，共 7 次乘法（含 6 次平方 + 1 次末位乘）
- **ss⁶⁴**：ss⁶⁴ = ss³² × ss³²，64 = 32+32，共 6 次平方，全部为 2 的幂次，效率最高
- **s2s⁵⁹**：s2s⁵⁹ = s2s³² × s2s¹⁶ × s2s⁸ × s2s² × s2s，59 = 32+16+8+2+1，共 5 次饱和乘法
- 全部计算使用 `u128` 饱和累加器，逐步 `saturating_mul`/`saturating_add`，最终截断至 `u64::MAX`
- 邻接表用 `u128` 位图表示（`MAX_NODES` 上限内），`S(v)` 通过遍历该位图对邻居度数求和得出

## 测试结果

`gos-graph-topo91-harness`（`host-tests/gos-graph-topo91-harness/tests/graph_topo91.rs`）10 项集成测试全部通过，VectorAddress L4=178：

| 测试 | 图 | NHEXAPENTACTC | NHHEXAPENTACTC | NBHSO | 边数 | 节点数 |
|------|-----|-----------|-----------|--------|------|------|
| test_01_empty | 空图 | 0 | 0 | 0 | 0 | 0 |
| test_02_single_node | 单节点 | 0 | 0 | 0 | 0 | 1 |
| test_03_k2_edge | K₂（S=1） | **2**（精确） | SAT | **576,460,752,303,423,488**（精确） | 1 | 2 |
| test_04_path_p3 | P₃ | SAT | SAT | SAT | 2 | 3 |
| test_05_triangle_k3 | K₃ | SAT | SAT | SAT | 3 | 3 |
| test_06_star_k14 | K₁,₄（星图） | SAT | SAT | SAT | 4 | 5 |
| test_07_path_p4 | P₄ | SAT | SAT | SAT | 3 | 4 |
| test_08_complete_k4 | K₄ | SAT | SAT | SAT | 6 | 4 |
| test_09_two_isolated | 两孤立节点 | 0 | 0 | 0 | 0 | 2 |
| test_10_k23_bipartite | K₂,₃ | SAT | SAT | SAT | 6 | 5 |

K₂ 精确值推导（S=1 均匀，1 条边，2 节点）：
- NHEXAPENTACTC = 1⁶⁵ + 1⁶⁵ = **2**（S=1 时任意次幂均不饱和）
- NHHEXAPENTACTC = (1+1)⁶⁴ = 2⁶⁴ = 18,446,744,073,709,551,616 > u64::MAX，**饱和**
- NBHSO = (1²+1²)⁵⁹ = 2⁵⁹ = **576,460,752,303,423,488**（精确，未超出 u64::MAX）

值得注意：NHHEXAPENTACTC 在 K₂ 上已因 2⁶⁴ 恰好越过 u64::MAX 边界而饱和（`|E|·(2S)^64` 对任意 S≥1、|E|≥1 恒饱和），而 NBHSO 因指数较低（59 次方 vs. 64 次方）在 K₂ 单边情形下仍保持精确。

## 系列地位

- **NHEXAPENTACTC**：hexacontic（60-69）系列第 6 个，接续 NHEXATETRAACTC（S⁶⁴，topo90）
- **VectorAddress**：测试套件 L4 = 178（topo91）
- **NB 系列**：NBHSO 为第 8 个（字母 "H"），α=118；前项 NBGSO，α=116（topo90）

## 修改文件（据源码推定）

- `crates/gos-runtime/src/lib.rs` — `graph_topo_indices91_inner()` + `graph_topo_indices91()`
- `crates/k-shell/src/lib.rs` — `dispatch_graph_topo_indices91()`
- `crates/k-shell/src/proc.rs` — `graph topo91` 等 7 条命令路由
- `host-tests/gos-graph-topo91-harness/` — 完整测试套件（10 项）
