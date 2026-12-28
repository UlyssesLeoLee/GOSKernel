//! Graph metrics and algorithms over a copy of the kernel graph's topology.
//!
//! Nothing here can reach the runtime: every algorithm works on a
//! [`GraphTopology`], which `gos-runtime` fills under its lock and hands over.
//! A slow metric therefore never blocks scheduling, interrupts or mutations.
//!
//! Frozen: do not add another numbered `graph_topo_indicesN` (see AGENTS.md).
#![no_std]

use gos_protocol::{NodeId, RuntimeEdgeType, VectorAddress};

/// Must equal the runtime's capacities; `gos-runtime` asserts it.
pub const MAX_NODES: usize = 128;
pub const MAX_EDGES: usize = 512;

#[derive(Clone, Copy)]
pub struct Node {
    pub vector: VectorAddress,
    pub spec: NodeKey,
}

#[derive(Clone, Copy)]
pub struct NodeKey {
    pub node_id: NodeId,
}

#[derive(Clone, Copy)]
pub struct Edge {
    pub spec: EdgeKey,
}

#[derive(Clone, Copy)]
pub struct EdgeKey {
    pub from_node: NodeId,
    pub to_node: NodeId,
    pub weight: f32,
    pub edge_type: RuntimeEdgeType,
}

/// The graph as it was at `graph_epoch`.  Slot numbers match the runtime's.
pub struct GraphTopology {
    pub nodes: [Option<Node>; MAX_NODES],
    pub edges: [Option<Edge>; MAX_EDGES],
    pub graph_epoch: u64,
}

/// Compact read-only snapshot of live graph topology.
/// Built under RUNTIME lock; analytics run on this copy so the lock
/// is released before the O(V×E) iteration begins, preventing deadlock
/// with interrupt-context callers such as `post_irq_signal`.
pub struct GraphTopologySnapshot {
    node_slots:  [usize; MAX_NODES],
    node_count:  usize,
    slot_live:   [bool; MAX_NODES],
    slot_id:     [NodeId; MAX_NODES],
    slot_vec:    [VectorAddress; MAX_NODES],
    edge_live:   [bool; MAX_EDGES],
    edge_from:   [NodeId; MAX_EDGES],
    edge_to:     [NodeId; MAX_EDGES],
    edge_weight: [f32; MAX_EDGES],
}

impl GraphTopologySnapshot {
    fn node_slot_by_id(&self, id: NodeId) -> Option<usize> {
        for si in 0..self.node_count {
            let s = self.node_slots[si];
            if self.slot_id[s] == id { return Some(s); }
        }
        None
    }
}

/// ADR-020 (03_详细设计, Plan B) — shared adjacency-construction helper for
/// the `graph_topo_indicesN` family. Extracted from ~117 byte-identical
/// (modulo whitespace) copies of the same "compact node index + undirected
/// adjacency bitmask" preamble. Pure function of a snapshot — no lock,
/// no `self` — so every `_inner` function that calls it no longer needs
/// `&GraphRuntime` at all, just `&GraphTopologySnapshot` (ADR-020's Problem
/// 1: none of them may run under the RUNTIME lock any more).
///
/// Returns `(adj, node_count)`. Callers that need per-node degree or a
/// total undirected edge count derive them from `adj` via `count_ones()`
/// (see call sites) — both are provably equal to what each function used
/// to compute inline, since both are just "bits set in the final adjacency
/// bitmask", independent of how/when they were tallied during construction.
fn snapshot_compact_adjacency(snap: &GraphTopologySnapshot) -> ([u128; MAX_NODES], usize) {
    // 1. Compact node index.
    let mut slot_to_ci = [usize::MAX; MAX_NODES];
    let mut nc = 0usize;
    for si in 0..snap.node_count {
        let slot = snap.node_slots[si];
        slot_to_ci[slot] = nc;
        nc += 1;
    }

    // 2. Undirected adjacency bitmasks (directed→undirected dedup, self-loops excluded).
    let mut adj = [0u128; MAX_NODES];
    for ei in 0..MAX_EDGES {
        if !snap.edge_live[ei] { continue; }
        let f_sl = match snap.node_slot_by_id(snap.edge_from[ei]) { Some(s) => s, None => continue };
        let t_sl = match snap.node_slot_by_id(snap.edge_to[ei])   { Some(s) => s, None => continue };
        let f_ci = slot_to_ci[f_sl];
        let t_ci = slot_to_ci[t_sl];
        if f_ci == usize::MAX || t_ci == usize::MAX || f_ci == t_ci { continue; }
        if (adj[f_ci] >> t_ci) & 1 == 0 {
            adj[f_ci] |= 1u128 << t_ci;
            adj[t_ci] |= 1u128 << f_ci;
        }
    }

    (adj, nc)
}

/// V2.83: Snapshot of all topology metrics captured at a single point in time.
///
/// Produced by `graph_snapshot_save` and returned by `graph_snapshot_compare`.
/// All ppm fields are ×1_000_000 (parts-per-million integer representation).
#[derive(Copy, Clone)]
pub struct MetricSnapshot {
    /// false only for the initial unset static; true after first `graph_snapshot_save`.
    pub valid: bool,
    /// `graph_epoch` at time of save (bumped by every structural mutation).
    pub epoch: u64,
    /// Total live nodes.
    pub node_count: usize,
    /// Total directed edges.
    pub edge_count: usize,
    /// Graph density × 1_000_000.
    pub density_ppm: u32,
    /// Global transitivity (3×triangles/triplets) × 1_000_000.
    pub trans_ppm: u32,
    /// Average clustering coefficient (Watts-Strogatz) × 1_000_000.
    pub avgcc_ppm: u32,
    /// Global efficiency E(G) × 1_000_000  (u64: same width as `graph_global_efficiency`).
    pub geff_ppm: u64,
    /// Local efficiency E_loc(G) × 1_000_000.
    pub leff_ppm: u32,
    /// Small-world coefficient σ × 1_000_000  (0 = undefined/insufficient connectivity).
    pub sigma_ppm: u32,
    /// Degree heterogeneity index κ × 1_000_000  (0 = no edges).
    pub kappa_ppm: u32,
    /// Power-law exponent γ̂ × 1_000_000  (0 = undefined: all k=1 or no edges).
    pub gamma_ppm: u32,
}

impl GraphTopology {
    fn node_slot_by_id(&self, node_id: NodeId) -> Option<usize> {
        self.nodes.iter().position(|slot| {
            slot.map(|record| record.spec.node_id == node_id)
                .unwrap_or(false)
        })
    }

    fn node_slot_by_vec(&self, vector: VectorAddress) -> Option<usize> {
        self.nodes.iter().position(|slot| {
            slot.map(|record| record.vector == vector).unwrap_or(false)
        })
    }

    pub fn topology_snapshot(&self) -> GraphTopologySnapshot {
        const ZERO_ID:  NodeId        = NodeId([0u8; 16]);
        const ZERO_VEC: VectorAddress = VectorAddress::new(0, 0, 0, 0);
        let mut snap = GraphTopologySnapshot {
            node_slots:  [0usize; MAX_NODES],
            node_count:  0,
            slot_live:   [false; MAX_NODES],
            slot_id:     [ZERO_ID;  MAX_NODES],
            slot_vec:    [ZERO_VEC; MAX_NODES],
            edge_live:   [false; MAX_EDGES],
            edge_from:   [ZERO_ID;  MAX_EDGES],
            edge_to:     [ZERO_ID;  MAX_EDGES],
            edge_weight: [1.0f32; MAX_EDGES],
        };
        for i in 0..MAX_NODES {
            if let Some(r) = self.nodes[i] {
                snap.node_slots[snap.node_count] = i;
                snap.node_count += 1;
                snap.slot_live[i] = true;
                snap.slot_id[i]   = r.spec.node_id;
                snap.slot_vec[i]  = r.vector;
            }
        }
        for i in 0..MAX_EDGES {
            if let Some(e) = self.edges[i] {
                snap.edge_live[i]   = true;
                snap.edge_from[i]   = e.spec.from_node;
                snap.edge_to[i]     = e.spec.to_node;
                snap.edge_weight[i] = e.spec.weight;
            }
        }
        snap
    }

    /// V2.61: Global graph clustering coefficient (Watts-Strogatz style).
    /// For each node v with >= 2 undirected neighbors, counts edge-pairs among
    /// those neighbors (treating directed edges as undirected).
    /// Returns (clustering_ppm, total_node_count).
    /// clustering_ppm = total_triangle_pairs * 1_000_000 / total_pair_triplets.
    /// Returns (0, n) when no node has >= 2 neighbors (metric undefined).
    pub fn graph_clustering_inner(&self) -> (u32, usize) {
        let n = self.nodes.iter().filter(|s| s.is_some()).count();
        let mut total_triangles: u64 = 0;
        let mut total_triplets: u64 = 0;

        for slot in 0..MAX_NODES {
            let record = match self.nodes[slot] {
                Some(ref r) => r,
                None => continue,
            };
            let vid = record.spec.node_id;

            // Collect undirected neighbors (deduplicated, self excluded).
            let mut neighbors = [NodeId::ZERO; MAX_NODES];
            let mut nb = 0usize;
            for edge in self.edges.iter().flatten() {
                let other = if edge.spec.from_node == vid {
                    edge.spec.to_node
                } else if edge.spec.to_node == vid {
                    edge.spec.from_node
                } else {
                    continue;
                };
                if other == vid { continue; }
                if !neighbors[..nb].contains(&other) {
                    neighbors[nb] = other;
                    nb += 1;
                    if nb >= MAX_NODES { break; }
                }
            }

            if nb < 2 { continue; }

            let k = nb as u64;
            total_triplets += k * (k - 1) / 2;

            // Count edges among neighbors (undirected), one per unordered pair.
            for i in 0..nb {
                for j in (i + 1)..nb {
                    let b = neighbors[i];
                    let c = neighbors[j];
                    let connected = self.edges.iter().flatten().any(|e| {
                        (e.spec.from_node == b && e.spec.to_node == c)
                            || (e.spec.from_node == c && e.spec.to_node == b)
                    });
                    if connected {
                        total_triangles += 1;
                    }
                }
            }
        }

        if total_triplets == 0 {
            return (0, n);
        }
        let ppm = ((total_triangles * 1_000_000) / total_triplets).min(1_000_000) as u32;
        (ppm, n)
    }

    /// V2.63: Global graph transitivity — 3 × triangles / open_triplets.
    ///
    /// Differs from graph_clustering (V2.61, Watts-Strogatz): that averages
    /// per-node local CCs; this computes a single global ratio of closed
    /// to total triplets, giving more weight to high-degree nodes.
    ///
    /// Returns (transitivity_ppm, triangle_count, triplet_count, node_count).
    /// transitivity_ppm = total_triangles * 1_000_000 / total_triplets.
    /// Returns (0, 0, 0, n) when no node has >= 2 neighbors.
    pub fn graph_transitivity_inner(&self) -> (u32, u64, u64, usize) {
        let n = self.nodes.iter().filter(|s| s.is_some()).count();
        let mut total_triangles: u64 = 0;
        let mut total_triplets: u64 = 0;

        for slot in 0..MAX_NODES {
            let record = match self.nodes[slot] {
                Some(ref r) => r,
                None => continue,
            };
            let vid = record.spec.node_id;

            let mut neighbors = [NodeId::ZERO; MAX_NODES];
            let mut nb = 0usize;
            for edge in self.edges.iter().flatten() {
                let other = if edge.spec.from_node == vid {
                    edge.spec.to_node
                } else if edge.spec.to_node == vid {
                    edge.spec.from_node
                } else {
                    continue;
                };
                if other == vid { continue; }
                if !neighbors[..nb].contains(&other) {
                    neighbors[nb] = other;
                    nb += 1;
                    if nb >= MAX_NODES { break; }
                }
            }

            if nb < 2 { continue; }

            let k = nb as u64;
            total_triplets += k * (k - 1) / 2;

            for i in 0..nb {
                for j in (i + 1)..nb {
                    let b = neighbors[i];
                    let c = neighbors[j];
                    let connected = self.edges.iter().flatten().any(|e| {
                        (e.spec.from_node == b && e.spec.to_node == c)
                            || (e.spec.from_node == c && e.spec.to_node == b)
                    });
                    if connected {
                        total_triangles += 1;
                    }
                }
            }
        }

        if total_triplets == 0 {
            return (0, 0, 0, n);
        }
        let ppm = ((total_triangles * 1_000_000) / total_triplets).min(1_000_000) as u32;
        (ppm, total_triangles, total_triplets, n)
    }

    /// V2.64: Graph k-core decomposition (Batagelj-Zaversnik peeling).
    ///
    /// Computes the coreness of each live node: the largest k such that the
    /// node belongs to the k-core (the maximal subgraph where every node has
    /// undirected degree ≥ k).  Peels iteratively for k = 1, 2, … removing
    /// nodes whose current effective degree < k and updating neighbours.
    ///
    /// Returns (vecs, coreness, n, max_coreness):
    ///   vecs[0..n]     — nodes sorted by coreness descending
    ///   coreness[0..n] — coreness value (0 = isolated, not in any 1-core)
    ///   n              — total live node count
    ///   max_coreness   — graph degeneracy (highest coreness)
    pub fn graph_kcore_inner<const N: usize>(&self) -> ([VectorAddress; N], [u8; N], usize, u8) {
        const ZERO_VEC: VectorAddress = VectorAddress::new(0, 0, 0, 0);

        // Compact slot list.
        let mut node_slots = [0usize; MAX_NODES];
        let mut nc = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[nc] = i;
                nc += 1;
            }
        }
        if nc == 0 {
            return ([ZERO_VEC; N], [0u8; N], 0, 0);
        }

        // Compute initial undirected effective degree (deduped, no self-loops).
        let mut eff_deg = [0u8; MAX_NODES];
        for ki in 0..nc {
            let slot = node_slots[ki];
            let vid  = self.nodes[slot].as_ref().unwrap().spec.node_id;
            let mut seen = [NodeId::ZERO; MAX_NODES];
            let mut nb   = 0usize;
            for edge in self.edges.iter().flatten() {
                let other = if edge.spec.from_node == vid {
                    edge.spec.to_node
                } else if edge.spec.to_node == vid {
                    edge.spec.from_node
                } else {
                    continue;
                };
                if other == vid { continue; }
                if !seen[..nb].contains(&other) {
                    seen[nb] = other;
                    nb += 1;
                    if nb >= MAX_NODES { break; }
                }
            }
            eff_deg[slot] = nb.min(255) as u8;
        }

        // Determine upper bound for k.
        let mut max_deg = 0u8;
        for ki in 0..nc {
            let d = eff_deg[node_slots[ki]];
            if d > max_deg { max_deg = d; }
        }

        // Peeling phase.
        let mut coreness = [0u8; MAX_NODES];
        let mut removed  = [false; MAX_NODES];
        let mut remaining = nc;

        let mut k: u8 = 1;
        while k <= max_deg && remaining > 0 {
            let mut changed = true;
            while changed {
                changed = false;
                for ki in 0..nc {
                    let slot = node_slots[ki];
                    if removed[slot] { continue; }
                    if eff_deg[slot] < k {
                        coreness[slot]  = k.saturating_sub(1);
                        removed[slot]   = true;
                        remaining      -= 1;
                        changed         = true;
                        // Decrement each distinct non-removed neighbour's degree.
                        let vid = self.nodes[slot].as_ref().unwrap().spec.node_id;
                        let mut seen_u = [NodeId::ZERO; MAX_NODES];
                        let mut nb_u   = 0usize;
                        for edge in self.edges.iter().flatten() {
                            let other = if edge.spec.from_node == vid {
                                edge.spec.to_node
                            } else if edge.spec.to_node == vid {
                                edge.spec.from_node
                            } else {
                                continue;
                            };
                            if other == vid { continue; }
                            if seen_u[..nb_u].contains(&other) { continue; }
                            if nb_u < MAX_NODES {
                                seen_u[nb_u] = other;
                                nb_u += 1;
                            }
                            if let Some(ns) = self.node_slot_by_id(other) {
                                if !removed[ns] && eff_deg[ns] > 0 {
                                    eff_deg[ns] -= 1;
                                }
                            }
                        }
                    }
                }
            }
            k = k.saturating_add(1);
        }

        // Nodes that survived all rounds get coreness = k - 1.
        let final_k = k.saturating_sub(1);
        for ki in 0..nc {
            let slot = node_slots[ki];
            if !removed[slot] {
                coreness[slot] = final_k;
            }
        }

        // Sort by coreness descending (insertion sort on slots).
        let mut sorted = node_slots;
        for i in 1..nc {
            let key_slot = sorted[i];
            let key_core = coreness[key_slot];
            let mut j    = i;
            while j > 0 && coreness[sorted[j - 1]] < key_core {
                sorted[j] = sorted[j - 1];
                j -= 1;
            }
            sorted[j] = key_slot;
        }

        // Pack output.
        let copy_len = nc.min(N);
        let mut out_vecs = [ZERO_VEC; N];
        let mut out_core = [0u8; N];
        for i in 0..copy_len {
            let slot     = sorted[i];
            out_vecs[i]  = self.nodes[slot].map(|r| r.vector).unwrap_or(ZERO_VEC);
            out_core[i]  = coreness[slot];
        }
        let max_coreness = if copy_len > 0 { out_core[0] } else { 0 };
        (out_vecs, out_core, nc, max_coreness)
    }

    /// V2.65: Degree assortativity coefficient (Newman 2002).
    ///
    /// Measures the tendency of nodes to connect to other nodes of similar degree.
    /// Uses each stored directed edge (u→v) once; degree = undirected neighbor count
    /// (same definition as used by graph_clustering and graph_transitivity).
    ///
    /// Formula (integer arithmetic, no float):
    ///   M  = directed edge count
    ///   For each edge (u,v): j = undirected_deg(u), k = undirected_deg(v)
    ///     S1 += j*k
    ///     T  += j+k
    ///     Q  += j²+k²
    ///   Numerator   = 4·M·S1 − T²
    ///   Denominator = 2·M·Q  − T²
    ///   r_ppm = Numerator·1_000_000 / Denominator   (clamped to [−1e6, +1e6])
    ///
    /// Returns (assortativity_ppm, edge_count, node_count).
    ///   +1_000_000 → perfectly assortative (hubs link to hubs)
    ///   −1_000_000 → perfectly disassortative (hubs link to leaves)
    ///        0     → uncorrelated or undefined (no edges / all same degree)
    pub fn graph_assortativity_inner(&self) -> (i32, usize, usize) {
        let n = self.nodes.iter().filter(|s| s.is_some()).count();
        let m = self.edges.iter().filter(|s| s.is_some()).count();
        if m == 0 {
            return (0, 0, n);
        }

        // Pre-compute undirected degree for each node slot.
        let mut deg = [0u32; MAX_NODES];
        for slot in 0..MAX_NODES {
            let record = match self.nodes[slot] {
                Some(ref r) => r,
                None => continue,
            };
            let vid = record.spec.node_id;
            let mut seen = [NodeId::ZERO; MAX_NODES];
            let mut nb = 0usize;
            for edge in self.edges.iter().flatten() {
                let other = if edge.spec.from_node == vid {
                    edge.spec.to_node
                } else if edge.spec.to_node == vid {
                    edge.spec.from_node
                } else {
                    continue;
                };
                if other == vid { continue; }
                if !seen[..nb].contains(&other) {
                    seen[nb] = other;
                    nb += 1;
                    if nb >= MAX_NODES { break; }
                }
            }
            deg[slot] = nb as u32;
        }

        // Compute Newman sums over stored directed edges.
        let mut s1: i64 = 0;
        let mut t:  i64 = 0;
        let mut q:  i64 = 0;
        for edge in self.edges.iter().flatten() {
            let u = edge.spec.from_node;
            let v = edge.spec.to_node;
            if u == v { continue; }
            let j = match self.node_slot_by_id(u) { Some(s) => deg[s] as i64, None => continue };
            let k = match self.node_slot_by_id(v) { Some(s) => deg[s] as i64, None => continue };
            s1 += j * k;
            t  += j + k;
            q  += j * j + k * k;
        }

        let m_i = m as i64;
        let numer = 4 * m_i * s1 - t * t;
        let denom = 2 * m_i * q  - t * t;
        if denom == 0 {
            return (0, m, n);
        }
        let r_ppm = ((numer * 1_000_000) / denom)
            .max(-1_000_000)
            .min(1_000_000) as i32;
        (r_ppm, m, n)
    }

    /// V2.66: Graph reciprocity — fraction of directed edges that are mutual.
    ///
    /// For each directed edge (u→v), checks whether the reverse edge (v→u) also
    /// exists. Self-loops are excluded from both counts.
    ///
    /// reciprocity_ppm = mutual_edges / total_edges × 1_000_000
    ///   mutual_edges  = count of directed edges (u,v) where (v,u) also exists
    ///   total_edges   = directed edge count (self-loops excluded)
    ///
    /// Returns (reciprocity_ppm, mutual_edges, total_edges).
    ///   1_000_000 → fully reciprocal (all edges bidirectional)
    ///       0     → no mutual edges, or no edges at all
    pub fn graph_reciprocity_inner(&self) -> (u32, usize, usize) {
        // Collect (from, to) for every non-self-loop edge.
        let mut from_ids = [NodeId::ZERO; MAX_EDGES];
        let mut to_ids   = [NodeId::ZERO; MAX_EDGES];
        let mut m = 0usize;
        for edge in self.edges.iter().flatten() {
            let u = edge.spec.from_node;
            let v = edge.spec.to_node;
            if u == v { continue; }
            if m < MAX_EDGES {
                from_ids[m] = u;
                to_ids[m]   = v;
                m += 1;
            }
        }
        if m == 0 {
            return (0, 0, 0);
        }
        // For each edge (u,v) check if (v,u) also exists.
        let mut mutual = 0usize;
        for i in 0..m {
            let u = from_ids[i];
            let v = to_ids[i];
            for j in 0..m {
                if from_ids[j] == v && to_ids[j] == u {
                    mutual += 1;
                    break;
                }
            }
        }
        let reciprocity_ppm = ((mutual as u64 * 1_000_000) / m as u64) as u32;
        (reciprocity_ppm, mutual, m)
    }

    /// V2.67: Graph modularity — quality of the LPA community partition.
    ///
    /// Runs the same Label Propagation Algorithm as `graph_community` to detect
    /// communities, then evaluates Newman–Girvan modularity Q over that partition.
    ///
    ///   Q = Σ_c [ L_c / m  −  (d_c / (2m))² ]
    ///
    /// where m = undirected edge count (directed pair counted once), L_c = undirected
    /// edges with both endpoints in community c, d_c = Σ degree of nodes in c.
    /// Directed edges are treated as undirected (consistent with LPA). Self-loops excluded.
    ///
    /// Integer arithmetic (avoids float, no_std safe):
    ///   Q_ppm = (4m·ΣL_c − Σd_c²) × 1_000_000 / (4m²)
    ///
    /// Returns (modularity_ppm, community_count, undirected_edge_count, node_count).
    ///   1_000_000 → hypothetically perfect partition; 0 → single community or no edges.
    pub fn graph_modularity_inner(snap: &GraphTopologySnapshot) -> (i32, usize, usize, usize) {
        const ITERS: usize = 20;

        let node_count = snap.node_count;
        if node_count == 0 {
            return (0, 0, 0, 0);
        }

        // ── 1. LPA (identical to graph_community_inner, without final remapping) ──
        let mut label = [0u8; MAX_NODES];
        for si in 0..node_count {
            label[snap.node_slots[si]] = snap.node_slots[si] as u8;
        }

        for _iter in 0..ITERS {
            for si in 0..node_count {
                let v    = snap.node_slots[si];
                let v_id = snap.slot_id[v];

                let mut freq = [0u8; MAX_NODES];
                for ei in 0..MAX_EDGES {
                    if !snap.edge_live[ei] { continue; }
                    let nb_id = if snap.edge_from[ei] == v_id {
                        snap.edge_to[ei]
                    } else if snap.edge_to[ei] == v_id {
                        snap.edge_from[ei]
                    } else {
                        continue;
                    };
                    if nb_id == v_id { continue; }
                    if let Some(nb) = snap.node_slot_by_id(nb_id) {
                        let l = label[nb] as usize;
                        if l < MAX_NODES { freq[l] = freq[l].saturating_add(1); }
                    }
                }

                let mut best_l    = MAX_NODES;
                let mut best_freq = 0u8;
                for l in 0..MAX_NODES {
                    if freq[l] == 0 { continue; }
                    if freq[l] > best_freq
                        || (freq[l] == best_freq && (best_l >= MAX_NODES || l < best_l))
                    {
                        best_freq = freq[l];
                        best_l    = l;
                    }
                }
                if best_l < MAX_NODES {
                    label[v] = best_l as u8;
                }
            }
        }

        // ── 2. Count distinct communities ────────────────────────────────────────
        let mut comm_present = [false; MAX_NODES];
        for si in 0..node_count {
            let l = label[snap.node_slots[si]] as usize;
            if l < MAX_NODES { comm_present[l] = true; }
        }
        let comm_count = comm_present.iter().filter(|&&p| p).count();

        // ── 3. Deduplicate directed edges → undirected edge set, compute m ────────
        // Record (from, to); when we encounter (v, u) and (u, v) already recorded
        // it is the same undirected edge — skip it.
        let mut seen_from = [NodeId::ZERO; MAX_EDGES];
        let mut seen_to   = [NodeId::ZERO; MAX_EDGES];
        let mut m = 0usize;

        for ei in 0..MAX_EDGES {
            if !snap.edge_live[ei] { continue; }
            let u = snap.edge_from[ei];
            let v = snap.edge_to[ei];
            if u == v { continue; }
            let already = (0..m).any(|j| seen_from[j] == v && seen_to[j] == u);
            if !already && m < MAX_EDGES {
                seen_from[m] = u;
                seen_to[m]   = v;
                m += 1;
            }
        }

        if m == 0 {
            return (0, comm_count, 0, node_count);
        }

        // ── 4. Undirected degree per slot ─────────────────────────────────────────
        let mut deg = [0u32; MAX_NODES];
        for si in 0..node_count {
            let v    = snap.node_slots[si];
            let v_id = snap.slot_id[v];
            let mut nb_seen = [NodeId::ZERO; MAX_NODES];
            let mut nb = 0usize;
            for ei in 0..MAX_EDGES {
                if !snap.edge_live[ei] { continue; }
                let other = if snap.edge_from[ei] == v_id {
                    snap.edge_to[ei]
                } else if snap.edge_to[ei] == v_id {
                    snap.edge_from[ei]
                } else {
                    continue;
                };
                if other == v_id { continue; }
                if !nb_seen[..nb].contains(&other) && nb < MAX_NODES {
                    nb_seen[nb] = other;
                    nb += 1;
                }
            }
            deg[v] = nb as u32;
        }

        // ── 5. ΣL_c: count intra-community undirected edges ──────────────────────
        let mut sum_l = 0i64;
        for ei in 0..m {
            let u = seen_from[ei];
            let v = seen_to[ei];
            if let (Some(su), Some(sv)) = (snap.node_slot_by_id(u), snap.node_slot_by_id(v)) {
                if label[su] == label[sv] {
                    sum_l += 1;
                }
            }
        }

        // ── 6. Σd_c²: per-community degree sum, then squared ─────────────────────
        let mut dc = [0i64; MAX_NODES];
        for si in 0..node_count {
            let slot = snap.node_slots[si];
            let l    = label[slot] as usize;
            if l < MAX_NODES { dc[l] += deg[slot] as i64; }
        }
        let mut sum_d2 = 0i64;
        for l in 0..MAX_NODES { sum_d2 += dc[l] * dc[l]; }

        // ── 7. Q_ppm = (4m·ΣL − Σd²) × 1_000_000 / (4m²) ──────────────────────
        let m_i   = m as i64;
        let numer = (4 * m_i * sum_l - sum_d2) * 1_000_000;
        let denom = 4 * m_i * m_i;
        let q_ppm = (numer / denom).max(-1_000_000).min(1_000_000) as i32;

        (q_ppm, comm_count, m, node_count)
    }

    /// V2.68: Graph rich-club coefficient for degree threshold `k`.
    ///
    /// The rich-club coefficient ρ(k) measures how densely the "rich" nodes
    /// (those with undirected degree > k) are connected to each other:
    ///
    ///   ρ(k) = E_{>k} / [N_{>k} × (N_{>k} − 1) / 2]
    ///
    /// where N_{>k} = |{v : deg(v) > k}|  and  E_{>k} = undirected edges
    /// with both endpoints in that set.  Directed edges are treated as
    /// undirected (same convention as modularity/assortativity). Self-loops
    /// are excluded.
    ///
    /// Integer arithmetic (no_std safe):
    ///   ρ_ppm(k) = E_{>k} × 2_000_000 / (N_{>k} × (N_{>k} − 1))
    ///
    /// Returns (rich_club_ppm, rich_node_count, edges_among_rich).
    ///   1_000_000 → all rich nodes form a clique.
    ///   0         → no rich nodes or no edges among them.
    pub fn graph_rich_club_inner(snap: &GraphTopologySnapshot, k: u8) -> (u32, usize, usize) {
        let node_count = snap.node_count;
        if node_count == 0 {
            return (0, 0, 0);
        }

        // ── 1. Undirected degree per slot (neighbour deduplication) ───────────────
        let mut deg = [0u32; MAX_NODES];
        for si in 0..node_count {
            let v    = snap.node_slots[si];
            let v_id = snap.slot_id[v];
            let mut nb_seen = [NodeId::ZERO; MAX_NODES];
            let mut nb = 0usize;
            for ei in 0..MAX_EDGES {
                if !snap.edge_live[ei] { continue; }
                let other = if snap.edge_from[ei] == v_id {
                    snap.edge_to[ei]
                } else if snap.edge_to[ei] == v_id {
                    snap.edge_from[ei]
                } else {
                    continue;
                };
                if other == v_id { continue; }
                if !nb_seen[..nb].contains(&other) && nb < MAX_NODES {
                    nb_seen[nb] = other;
                    nb += 1;
                }
            }
            deg[v] = nb as u32;
        }

        // ── 2. Collect "rich" node slots (degree > k) ─────────────────────────────
        let mut rich_slots = [0usize; MAX_NODES];
        let mut rich_ids   = [NodeId::ZERO; MAX_NODES];
        let mut n_rich = 0usize;
        for si in 0..node_count {
            let v = snap.node_slots[si];
            if deg[v] > k as u32 && n_rich < MAX_NODES {
                rich_slots[n_rich] = v;
                rich_ids[n_rich]   = snap.slot_id[v];
                n_rich += 1;
            }
        }

        if n_rich < 2 {
            return (0, n_rich, 0);
        }

        // ── 3. Deduplicate directed edges → undirected; keep only rich–rich ───────
        let mut seen_from = [NodeId::ZERO; MAX_EDGES];
        let mut seen_to   = [NodeId::ZERO; MAX_EDGES];
        let mut e_rich = 0usize;

        for ei in 0..MAX_EDGES {
            if !snap.edge_live[ei] { continue; }
            let u = snap.edge_from[ei];
            let v = snap.edge_to[ei];
            if u == v { continue; }
            // Both endpoints must be "rich".
            let u_rich = rich_ids[..n_rich].contains(&u);
            let v_rich = rich_ids[..n_rich].contains(&v);
            if !u_rich || !v_rich { continue; }
            // Dedup: skip if reverse direction already seen.
            let already = (0..e_rich).any(|j| seen_from[j] == v && seen_to[j] == u);
            if !already && e_rich < MAX_EDGES {
                seen_from[e_rich] = u;
                seen_to[e_rich]   = v;
                e_rich += 1;
            }
        }

        // ── 4. ρ_ppm = E_{>k} × 2_000_000 / (N_{>k} × (N_{>k} − 1)) ─────────────
        let denom = (n_rich as u64) * ((n_rich as u64) - 1);
        let rho_ppm = ((e_rich as u64) * 2_000_000 / denom) as u32;

        (rho_ppm, n_rich, e_rich)
    }

    /// V2.69: Graph girth — length of the shortest directed cycle.
    ///
    /// Runs BFS from every live node as source; detects the shortest directed
    /// cycle by watching for out-edges that return to the source node.
    ///
    ///   girth = 1       → self-loop (node with an edge to itself)
    ///   girth = 2       → mutual pair A↔B (two opposing directed edges)
    ///   girth = k       → shortest directed cycle traverses k edges
    ///   girth = u32::MAX → no directed cycle (acyclic / DAG)
    ///
    /// Returns `(girth, is_acyclic, node_count)`.
    ///   is_acyclic = girth == u32::MAX.
    /// Directed edges only; self-loops are counted.
    /// O(V × (V + E)) overall — acceptable for V ≤ 128, E ≤ 512.
    pub fn graph_girth_inner(&self) -> (u32, bool, usize) {
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        let mut min_girth: u32 = u32::MAX;

        for si in 0..node_count {
            if min_girth == 1 { break; } // girth cannot be shorter than 1

            let s = node_slots[si];
            let s_id = match self.nodes[s] {
                Some(r) => r.spec.node_id,
                None    => continue,
            };

            // BFS distance table; u32::MAX = unvisited.
            let mut dist = [u32::MAX; MAX_NODES];
            dist[s] = 0;

            let mut queue = [0usize; MAX_NODES];
            let mut q_head = 0usize;
            let mut q_tail = 0usize;
            queue[q_tail] = s;
            q_tail += 1;

            while q_head < q_tail {
                let cur = queue[q_head];
                q_head += 1;
                let cur_dist = dist[cur];

                // Prune: a cycle found from this frontier can't be shorter.
                if cur_dist + 1 >= min_girth { continue; }

                let cur_id = match self.nodes[cur] {
                    Some(r) => r.spec.node_id,
                    None    => continue,
                };

                for ei in 0..MAX_EDGES {
                    let edge = match self.edges[ei] { Some(e) => e, None => continue };
                    if edge.spec.from_node != cur_id { continue; }

                    let nbr_id = edge.spec.to_node;

                    // Back-edge to source → directed cycle found.
                    if nbr_id == s_id {
                        let cycle = cur_dist + 1;
                        if cycle < min_girth { min_girth = cycle; }
                        continue;
                    }

                    let nbr_slot = match self.node_slot_by_id(nbr_id) {
                        Some(sl) => sl,
                        None     => continue,
                    };

                    if dist[nbr_slot] == u32::MAX && cur_dist + 1 < min_girth {
                        dist[nbr_slot] = cur_dist + 1;
                        if q_tail < MAX_NODES {
                            queue[q_tail] = nbr_slot;
                            q_tail += 1;
                        }
                    }
                }
            }
        }

        let is_acyclic = min_girth == u32::MAX;
        (min_girth, is_acyclic, node_count)
    }

    /// V2.70: Wiener index — sum of all pairwise directed shortest-path distances.
    ///
    /// W(G) = Σ_{u≠v, path exists} d(u,v)  (directed, unweighted BFS).
    ///
    /// Returns (wiener_index, reachable_pairs, node_count).
    ///   wiener_index    = total sum of finite pairwise distances
    ///   reachable_pairs = count of ordered (u,v) pairs with u≠v and d(u,v)<∞
    ///   node_count      = live nodes
    pub fn graph_wiener_inner(&self) -> (u64, usize, usize) {
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        let mut wiener_index: u64 = 0;
        let mut reachable_pairs: usize = 0;

        for si in 0..node_count {
            let s = node_slots[si];
            if self.nodes[s].is_none() { continue; }

            let mut dist = [u32::MAX; MAX_NODES];
            dist[s] = 0;

            let mut queue = [0usize; MAX_NODES];
            let mut q_head = 0usize;
            let mut q_tail = 0usize;
            queue[q_tail] = s;
            q_tail += 1;

            while q_head < q_tail {
                let cur = queue[q_head];
                q_head += 1;
                let cur_dist = dist[cur];

                let cur_id = match self.nodes[cur] {
                    Some(r) => r.spec.node_id,
                    None    => continue,
                };

                for ei in 0..MAX_EDGES {
                    let edge = match self.edges[ei] { Some(e) => e, None => continue };
                    if edge.spec.from_node != cur_id { continue; }

                    let nbr_slot = match self.node_slot_by_id(edge.spec.to_node) {
                        Some(sl) => sl,
                        None     => continue,
                    };
                    if dist[nbr_slot] == u32::MAX {
                        dist[nbr_slot] = cur_dist + 1;
                        if q_tail < MAX_NODES {
                            queue[q_tail] = nbr_slot;
                            q_tail += 1;
                        }
                    }
                }
            }

            for ti in 0..node_count {
                let t = node_slots[ti];
                if t == s { continue; }
                if dist[t] != u32::MAX {
                    wiener_index += dist[t] as u64;
                    reachable_pairs += 1;
                }
            }
        }

        (wiener_index, reachable_pairs, node_count)
    }

    /// V2.59: Graph density = E / (N*(N-1)) for a directed graph.
    /// Returns (density_ppm, node_count, edge_count) where density_ppm is
    /// the density expressed in parts-per-million (multiply by 1e-6 for 0..1).
    /// Returns (0, n, e) for graphs with fewer than 2 nodes (density undefined).
    pub fn graph_density_inner(&self) -> (u32, usize, usize) {
        let n = self.nodes.iter().filter(|s| s.is_some()).count();
        let e = self.edges.iter().filter(|s| s.is_some()).count();
        if n < 2 {
            return (0, n, e);
        }
        let max_edges = (n as u64) * (n as u64 - 1); // directed: N*(N-1)
        let density_ppm = ((e as u64 * 1_000_000) / max_edges).min(1_000_000) as u32;
        (density_ppm, n, e)
    }

    /// V2.36: Transitive reachability — all nodes reachable from `from` via
    /// directed edges, excluding `from` itself.
    ///
    /// Uses iterative DFS with a visited bitmap.  Returns `(out, len)` where
    /// `out[0..len]` is the reachable set sorted ascending by VectorAddress.
    /// Returns `(out, 0)` when `from` is not registered or no outbound edges
    /// lead to unvisited nodes.
    ///
    /// Complexity: O(V + E), no_std safe, stack arrays only.
    /// Analogous to `systemctl list-dependencies --all`, `cargo tree -p`,
    /// or `ldd --recursive`.
    pub fn graph_reachable_inner<const N: usize>(
        &self,
        from: VectorAddress,
    ) -> ([VectorAddress; N], usize) {
        let mut out = [VectorAddress::new(0, 0, 0, 0); N];

        let from_slot = match self.node_slot_by_vec(from) {
            Some(s) => s,
            None => return (out, 0),
        };

        let mut visited = [false; MAX_NODES];
        visited[from_slot] = true;

        // Iterative DFS stack — stores node slots.
        let mut stack = [0usize; MAX_NODES];
        let mut stack_top = 0usize;
        stack[stack_top] = from_slot;
        stack_top += 1;

        // Collect reachable slots (excluding `from_slot`).
        let mut reach_slots = [0usize; MAX_NODES];
        let mut reach_len = 0usize;

        while stack_top > 0 {
            stack_top -= 1;
            let cur_slot = stack[stack_top];

            let cur_id = match self.nodes[cur_slot] {
                Some(r) => r.spec.node_id,
                None => continue,
            };

            // Enumerate outbound edges.
            for ei in 0..MAX_EDGES {
                let edge = match self.edges[ei] { Some(e) => e, None => continue };
                if edge.spec.from_node != cur_id { continue; }
                let nbr_slot = match self.node_slot_by_id(edge.spec.to_node) {
                    Some(s) => s,
                    None => continue,
                };
                if nbr_slot == cur_slot { continue; } // skip self-loops
                if visited[nbr_slot] { continue; }
                visited[nbr_slot] = true;
                if reach_len < MAX_NODES {
                    reach_slots[reach_len] = nbr_slot;
                    reach_len += 1;
                }
                if stack_top < MAX_NODES {
                    stack[stack_top] = nbr_slot;
                    stack_top += 1;
                }
            }
        }

        // Sort reach_slots by vector address (ascending).
        // Insertion sort — N ≤ 128, good enough.
        for i in 1..reach_len {
            let key = reach_slots[i];
            let key_vec = self.nodes[key].map(|r| r.vector).unwrap_or(VectorAddress::new(0, 0, 0, 0));
            let mut j = i;
            while j > 0 {
                let prev = reach_slots[j - 1];
                let prev_vec = self.nodes[prev].map(|r| r.vector).unwrap_or(VectorAddress::new(0, 0, 0, 0));
                if prev_vec.as_u64() <= key_vec.as_u64() { break; }
                reach_slots[j] = reach_slots[j - 1];
                j -= 1;
            }
            reach_slots[j] = key;
        }

        // Pack into output, capped at N.
        let copy_len = reach_len.min(N);
        for i in 0..copy_len {
            let slot = reach_slots[i];
            out[i] = self.nodes[slot].map(|r| r.vector).unwrap_or(VectorAddress::new(0, 0, 0, 0));
        }
        (out, copy_len)
    }

    /// V2.37: Bipartite-check via BFS 2-coloring on the undirected projection
    /// of the live directed graph.
    ///
    /// A graph is bipartite iff it can be 2-coloured (set A / set B) such that
    /// no two adjacent nodes share a colour.  Equivalently, a graph is bipartite
    /// iff it contains no odd-length cycle.  The check is done on the undirected
    /// projection — every directed edge is treated as undirected.
    ///
    /// Returns `(vecs, colors, total, is_bipartite)`:
    /// - `vecs[0..total]`   — live node vectors (in slot order).
    /// - `colors[0..total]` — 0 = set A, 1 = set B (valid only when is_bipartite).
    /// - `total`            — number of live nodes packed into the output arrays.
    /// - `is_bipartite`     — true iff the graph admits a valid 2-colouring.
    ///
    /// Algorithm: BFS 2-colouring.  O(V+E), no_std safe, fixed-size stack arrays.
    /// OS analogy: `bipartite_check` in graph libraries, or testing whether a
    /// dependency graph can be cleanly split into two non-conflicting sets.
    pub fn graph_bipartite_inner<const N: usize>(
        &self,
    ) -> ([VectorAddress; N], [u8; N], usize, bool) {
        const UNCOLORED: u8 = u8::MAX;

        let mut out_vecs   = [VectorAddress::new(0, 0, 0, 0); N];
        let mut out_colors = [0u8; N];

        // Compact list of live node slots.
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        // Per-slot colour: UNCOLORED | 0 (set A) | 1 (set B).
        let mut slot_colors = [UNCOLORED; MAX_NODES];

        // BFS queue holds node slots.
        let mut queue = [0usize; MAX_NODES];

        let mut is_bipartite = true;

        for ki in 0..node_count {
            let start_slot = node_slots[ki];
            if slot_colors[start_slot] != UNCOLORED {
                continue; // already coloured by a previous BFS component
            }

            // Seed BFS with colour 0.
            slot_colors[start_slot] = 0;
            queue[0] = start_slot;
            let mut q_head = 0usize;
            let mut q_tail = 1usize;

            while q_head < q_tail {
                let cur_slot  = queue[q_head];
                q_head += 1;
                let cur_color = slot_colors[cur_slot];
                let next_color = 1 - cur_color; // flip: 0↔1

                let cur_id = match self.nodes[cur_slot] {
                    Some(r) => r.spec.node_id,
                    None    => continue,
                };

                // Scan all edges; treat every edge as undirected.
                for ei in 0..MAX_EDGES {
                    let edge = match self.edges[ei] { Some(e) => e, None => continue };

                    // Resolve the neighbour: either forward or reverse direction.
                    let nbr_id = if edge.spec.from_node == cur_id {
                        edge.spec.to_node
                    } else if edge.spec.to_node == cur_id {
                        edge.spec.from_node
                    } else {
                        continue
                    };

                    let nbr_slot = match self.node_slot_by_id(nbr_id) {
                        Some(s) => s,
                        None    => continue,
                    };
                    if nbr_slot == cur_slot { continue; } // ignore self-loops

                    if slot_colors[nbr_slot] == UNCOLORED {
                        slot_colors[nbr_slot] = next_color;
                        if q_tail < MAX_NODES {
                            queue[q_tail] = nbr_slot;
                            q_tail += 1;
                        }
                    } else if slot_colors[nbr_slot] == cur_color {
                        // Same colour on both endpoints → odd cycle → not bipartite.
                        is_bipartite = false;
                        // Continue colouring so every node gets a slot assignment
                        // (useful for diagnostics even when not bipartite).
                    }
                }
            }
        }

        // Pack output (slot order — same as graph_scc layout).
        let copy_len = node_count.min(N);
        for i in 0..copy_len {
            let slot = node_slots[i];
            out_vecs[i] = self.nodes[slot]
                .map(|r| r.vector)
                .unwrap_or(VectorAddress::new(0, 0, 0, 0));
            out_colors[i] = if slot_colors[slot] == UNCOLORED {
                0
            } else {
                slot_colors[slot]
            };
        }

        (out_vecs, out_colors, copy_len, is_bipartite)
    }

    /// V2.38: In/out degree census — count directed edges incident on each live node.
    ///
    /// For every live node:
    ///   out_degree = number of edges where `from_node == node_id`
    ///   in_degree  = number of edges where `to_node  == node_id`
    ///   total      = out_degree + in_degree
    ///
    /// Output arrays are sorted by descending total degree so hubs appear first.
    /// Self-loops count once toward both in-degree and out-degree.
    ///
    /// Returns `(vecs, out_degrees, in_degrees, total)`:
    ///   vecs[0..total]        — live node vectors, descending total-degree order.
    ///   out_degrees[0..total] — directed out-degree per node.
    ///   in_degrees[0..total]  — directed in-degree per node.
    ///   total                 — number of live nodes packed into the output arrays.
    ///
    /// Algorithm: O(V × E) census — acceptable for V ≤ 128, E ≤ 512.
    /// OS analogy: `ip -s link show` / `ss -s` — per-node TX/RX packet statistics.
    pub fn graph_degree_inner<const N: usize>(
        &self,
    ) -> ([VectorAddress; N], [u16; N], [u16; N], usize) {
        let mut out_vecs    = [VectorAddress::new(0, 0, 0, 0); N];
        let mut out_degrees = [0u16; N];
        let mut in_degrees  = [0u16; N];

        // Compact live-node slot list.
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        // Per-slot degree accumulators.
        let mut slot_out = [0u16; MAX_NODES];
        let mut slot_in  = [0u16; MAX_NODES];

        // Census: scan all edges once, resolving both endpoints.
        for ei in 0..MAX_EDGES {
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            if let Some(from_slot) = self.node_slot_by_id(edge.spec.from_node) {
                slot_out[from_slot] = slot_out[from_slot].saturating_add(1);
            }
            if let Some(to_slot) = self.node_slot_by_id(edge.spec.to_node) {
                slot_in[to_slot] = slot_in[to_slot].saturating_add(1);
            }
        }

        // Sort node_slots by descending total degree (insertion sort — N ≤ 128).
        for i in 1..node_count {
            let key_slot  = node_slots[i];
            let key_total = (slot_out[key_slot] as u32) + (slot_in[key_slot] as u32);
            let mut j = i;
            while j > 0 {
                let prev_slot  = node_slots[j - 1];
                let prev_total = (slot_out[prev_slot] as u32) + (slot_in[prev_slot] as u32);
                if prev_total >= key_total { break; }
                node_slots[j] = node_slots[j - 1];
                j -= 1;
            }
            node_slots[j] = key_slot;
        }

        // Pack into output arrays, capped at N.
        let copy_len = node_count.min(N);
        for i in 0..copy_len {
            let slot = node_slots[i];
            out_vecs[i]    = self.nodes[slot].map(|r| r.vector).unwrap_or(VectorAddress::new(0, 0, 0, 0));
            out_degrees[i] = slot_out[slot];
            in_degrees[i]  = slot_in[slot];
        }

        (out_vecs, out_degrees, in_degrees, copy_len)
    }

    /// V2.39: Betweenness centrality via Brandes' algorithm (directed, unweighted).
    ///
    /// For each live node v, computes the raw betweenness centrality:
    ///   BC[v] = Σ_{s≠v≠t} σ(s,t,v) / σ(s,t)
    /// where σ(s,t) = number of shortest paths from s to t, and
    ///       σ(s,t,v) = number of those paths passing through v.
    ///
    /// Implementation uses fixed-point scaling (SCALE = 1_000_000) internally so
    /// that fractional path ratios are preserved during accumulation.  The output
    /// `bc[i]` is the truncated integer part of BC[v] (i.e., raw_scaled / SCALE).
    ///
    /// Returns `(vecs, bc, total)`:
    ///   vecs[0..total] — live node vectors, descending betweenness order.
    ///   bc[0..total]   — truncated betweenness score per node.
    ///   total          — number of live nodes packed into the output arrays.
    ///
    /// Algorithm: Brandes 2001, O(V × E) for unweighted directed graphs.
    /// Fixed-point accumulation avoids floating-point in no_std context.
    /// OS analogy: `traceroute` hop popularity stats — which kernel service node
    /// sits on the most inter-node communication paths?
    pub fn graph_centrality_inner<const N: usize>(&self) -> ([VectorAddress; N], [u32; N], usize) {
        const SCALE: u64 = 1_000_000;

        // Compact list of live node slots.
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        // Scaled betweenness accumulator per slot.
        let mut bc_scaled = [0u64; MAX_NODES];

        // ── Brandes' algorithm — one BFS per source ──────────────────────────
        for si in 0..node_count {
            let s = node_slots[si];
            let s_id = match self.nodes[s] {
                Some(r) => r.spec.node_id,
                None    => continue,
            };
            let _ = s_id; // s_id used implicitly via BFS below

            // BFS data structures (stack arrays, slot-indexed).
            let mut dist    = [u32::MAX; MAX_NODES]; // shortest-path distance from s
            let mut sigma   = [0u64;     MAX_NODES]; // # shortest paths from s to v
            let mut queue   = [0usize;   MAX_NODES]; // BFS queue (slot indices)
            let mut bfs_ord = [0usize;   MAX_NODES]; // BFS traversal order for back-prop

            dist[s]  = 0;
            sigma[s] = 1;
            queue[0] = s;
            let mut q_head  = 0usize;
            let mut q_tail  = 1usize;
            let mut bfs_len = 0usize;

            // ── Forward BFS phase ────────────────────────────────────────────
            while q_head < q_tail {
                let v = queue[q_head];
                q_head += 1;

                if bfs_len < MAX_NODES {
                    bfs_ord[bfs_len] = v;
                    bfs_len += 1;
                }

                let v_id = match self.nodes[v] {
                    Some(r) => r.spec.node_id,
                    None    => continue,
                };

                for ei in 0..MAX_EDGES {
                    let edge = match self.edges[ei] {
                        Some(e) => e,
                        None    => continue,
                    };
                    if edge.spec.from_node != v_id { continue; }

                    let w = match self.node_slot_by_id(edge.spec.to_node) {
                        Some(slot) => slot,
                        None       => continue,
                    };

                    // Discover w for the first time.
                    if dist[w] == u32::MAX {
                        dist[w] = dist[v].saturating_add(1);
                        if q_tail < MAX_NODES {
                            queue[q_tail] = w;
                            q_tail += 1;
                        }
                    }
                    // w is on a shortest path from s through v.
                    if dist[w] == dist[v].saturating_add(1) {
                        sigma[w] = sigma[w].saturating_add(sigma[v]);
                    }
                }
            }

            // ── Back-propagation phase (reverse BFS order) ───────────────────
            // delta[v] accumulates the pair-dependency of v, scaled by SCALE.
            let mut delta = [0u64; MAX_NODES];

            for bi in (0..bfs_len).rev() {
                let w = bfs_ord[bi];
                if w == s || sigma[w] == 0 { continue; }

                let w_id = match self.nodes[w] {
                    Some(r) => r.spec.node_id,
                    None    => continue,
                };

                // Sum contributions from all in-neighbors v of w that are
                // predecessors in the shortest-path DAG (dist[w] == dist[v]+1).
                for ei in 0..MAX_EDGES {
                    let edge = match self.edges[ei] {
                        Some(e) => e,
                        None    => continue,
                    };
                    if edge.spec.to_node != w_id { continue; }

                    let v = match self.node_slot_by_id(edge.spec.from_node) {
                        Some(slot) => slot,
                        None       => continue,
                    };
                    if dist[v] == u32::MAX { continue; }
                    if dist[w] != dist[v].saturating_add(1) { continue; }
                    if sigma[w] == 0 { continue; }

                    // δ[v] += σ[v] × (SCALE + δ[w]) / σ[w]  (multiply before divide)
                    let contribution = sigma[v]
                        .saturating_mul(SCALE.saturating_add(delta[w]))
                        / sigma[w];
                    delta[v] = delta[v].saturating_add(contribution);
                }

                // Accumulate into betweenness for w (≠ source s).
                bc_scaled[w] = bc_scaled[w].saturating_add(delta[w]);
            }
        }

        // ── Sort node_slots by descending betweenness (insertion sort) ────────
        let mut sorted = node_slots;
        for i in 1..node_count {
            let key_slot = sorted[i];
            let key_bc   = bc_scaled[key_slot];
            let mut j    = i;
            while j > 0 && bc_scaled[sorted[j - 1]] < key_bc {
                sorted[j] = sorted[j - 1];
                j -= 1;
            }
            sorted[j] = key_slot;
        }

        // ── Pack output arrays (cap at N) ────────────────────────────────────
        let mut out_vecs = [VectorAddress::new(0, 0, 0, 0); N];
        let mut out_bc   = [0u32; N];
        let copy_len     = node_count.min(N);
        for i in 0..copy_len {
            let slot       = sorted[i];
            out_vecs[i]    = self.nodes[slot].map(|r| r.vector).unwrap_or(VectorAddress::new(0, 0, 0, 0));
            out_bc[i]      = (bc_scaled[slot] / SCALE) as u32;
        }

        (out_vecs, out_bc, copy_len)
    }

    /// V2.40: Closeness centrality for each live node (directed, outgoing BFS).
    ///
    /// For a directed graph, the outgoing closeness centrality of node v is:
    ///   CC[v] = r_v / Σ_{u reachable from v, u≠v} d(v,u)
    /// where r_v is the number of nodes reachable from v (excluding v itself)
    /// and d(v,u) is the shortest-path distance from v to u via directed edges.
    ///
    /// Disconnected nodes (r_v = 0) get CC[v] = 0.
    /// Fixed-point scaling (SCALE = 1_000_000) avoids floating-point arithmetic.
    /// Output `cc[i]` = (r_v * SCALE) / Σ d(v,u), integer-truncated.
    ///
    /// Returns `(vecs, cc, total)`:
    ///   vecs[0..total] — live node vectors, descending closeness order.
    ///   cc[0..total]   — closeness score × SCALE per node.
    ///   total          — number of live nodes packed into the output arrays.
    ///
    /// Algorithm: one BFS per source node, O(V × (V+E)).
    /// OS analogy: `ping` round-trip times — which kernel service node can reach
    /// all others in the fewest directed hops on average?
    pub fn graph_closeness_inner<const N: usize>(&self) -> ([VectorAddress; N], [u32; N], usize) {
        const SCALE: u64 = 1_000_000;

        // Compact list of live node slots.
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        // Per-slot closeness accumulator (scaled).
        let mut cc_scaled = [0u64; MAX_NODES];

        // One BFS per source node following outgoing edges.
        for si in 0..node_count {
            let s = node_slots[si];
            let s_id = match self.nodes[s] {
                Some(r) => r.spec.node_id,
                None    => continue,
            };

            let mut dist  = [u32::MAX; MAX_NODES];
            let mut queue = [0usize;   MAX_NODES];

            dist[s]  = 0;
            queue[0] = s;
            let mut q_head = 0usize;
            let mut q_tail = 1usize;

            while q_head < q_tail {
                let v = queue[q_head];
                q_head += 1;

                let v_id = match self.nodes[v] {
                    Some(r) => r.spec.node_id,
                    None    => continue,
                };
                let _ = s_id; // used via BFS below

                for ei in 0..MAX_EDGES {
                    let edge = match self.edges[ei] {
                        Some(e) => e,
                        None    => continue,
                    };
                    if edge.spec.from_node != v_id { continue; }

                    let w = match self.node_slot_by_id(edge.spec.to_node) {
                        Some(slot) => slot,
                        None       => continue,
                    };
                    if dist[w] == u32::MAX {
                        dist[w] = dist[v].saturating_add(1);
                        if q_tail < MAX_NODES {
                            queue[q_tail] = w;
                            q_tail += 1;
                        }
                    }
                }
            }

            // Sum distances from s to all reachable nodes (excluding s itself).
            let mut dist_sum = 0u64;
            let mut reachable_count = 0u64;
            for ti in 0..node_count {
                let t = node_slots[ti];
                if t == s { continue; }
                if dist[t] != u32::MAX {
                    dist_sum = dist_sum.saturating_add(dist[t] as u64);
                    reachable_count += 1;
                }
            }

            // CC[s] = reachable_count * SCALE / dist_sum  (0 if isolated).
            cc_scaled[s] = if dist_sum == 0 {
                0
            } else {
                reachable_count.saturating_mul(SCALE) / dist_sum
            };
        }

        // Sort node_slots by descending closeness (insertion sort — N ≤ 128).
        let mut sorted = node_slots;
        for i in 1..node_count {
            let key_slot = sorted[i];
            let key_cc   = cc_scaled[key_slot];
            let mut j    = i;
            while j > 0 && cc_scaled[sorted[j - 1]] < key_cc {
                sorted[j] = sorted[j - 1];
                j -= 1;
            }
            sorted[j] = key_slot;
        }

        // Pack output arrays (cap at N).
        let mut out_vecs = [VectorAddress::new(0, 0, 0, 0); N];
        let mut out_cc   = [0u32; N];
        let copy_len     = node_count.min(N);
        for i in 0..copy_len {
            let slot    = sorted[i];
            out_vecs[i] = self.nodes[slot].map(|r| r.vector).unwrap_or(VectorAddress::new(0, 0, 0, 0));
            out_cc[i]   = (cc_scaled[slot]).min(u32::MAX as u64) as u32;
        }

        (out_vecs, out_cc, copy_len)
    }

    /// V2.71: Harmonic centrality for all live nodes.
    ///
    /// HC[v] = Σ_{u≠v, d(v,u)<∞} 1_000_000/d(v,u)
    ///
    /// Unlike closeness centrality, harmonic centrality handles disconnected
    /// graphs naturally — unreachable pairs contribute 0 to the sum.
    /// Returns sorted descending by HC.  Algorithm: one BFS per source, O(V × (V+E)).
    pub fn graph_harmonic_inner<const N: usize>(&self) -> ([VectorAddress; N], [u32; N], usize) {
        const SCALE: u64 = 1_000_000;

        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        let mut hc = [0u64; MAX_NODES];

        for si in 0..node_count {
            let s = node_slots[si];
            let s_id = match self.nodes[s] {
                Some(r) => r.spec.node_id,
                None    => continue,
            };

            let mut dist  = [u32::MAX; MAX_NODES];
            let mut queue = [0usize;   MAX_NODES];

            dist[s]  = 0;
            queue[0] = s;
            let mut q_head = 0usize;
            let mut q_tail = 1usize;

            while q_head < q_tail {
                let v = queue[q_head];
                q_head += 1;

                let v_id = match self.nodes[v] {
                    Some(r) => r.spec.node_id,
                    None    => continue,
                };
                let _ = s_id;

                for ei in 0..MAX_EDGES {
                    let edge = match self.edges[ei] {
                        Some(e) => e,
                        None    => continue,
                    };
                    if edge.spec.from_node != v_id { continue; }

                    let w = match self.node_slot_by_id(edge.spec.to_node) {
                        Some(slot) => slot,
                        None       => continue,
                    };
                    if dist[w] == u32::MAX {
                        dist[w] = dist[v].saturating_add(1);
                        if q_tail < MAX_NODES {
                            queue[q_tail] = w;
                            q_tail += 1;
                        }
                    }
                }
            }

            // HC[s] += 1_000_000/d(s,u) for each reachable u ≠ s (d ≥ 1, no div-by-zero).
            for ti in 0..node_count {
                let t = node_slots[ti];
                if t == s { continue; }
                if dist[t] != u32::MAX {
                    hc[s] = hc[s].saturating_add(SCALE / dist[t] as u64);
                }
            }
        }

        // Sort descending by harmonic centrality (insertion sort, N ≤ 128).
        let mut sorted = node_slots;
        for i in 1..node_count {
            let key_slot = sorted[i];
            let key_hc   = hc[key_slot];
            let mut j    = i;
            while j > 0 && hc[sorted[j - 1]] < key_hc {
                sorted[j] = sorted[j - 1];
                j -= 1;
            }
            sorted[j] = key_slot;
        }

        let mut out_vecs = [VectorAddress::new(0, 0, 0, 0); N];
        let mut out_hc   = [0u32; N];
        let copy_len     = node_count.min(N);
        for i in 0..copy_len {
            let slot    = sorted[i];
            out_vecs[i] = self.nodes[slot].map(|r| r.vector).unwrap_or(VectorAddress::new(0, 0, 0, 0));
            out_hc[i]   = (hc[slot]).min(u32::MAX as u64) as u32;
        }

        (out_vecs, out_hc, copy_len)
    }

    /// V2.72: Graph peripheral nodes — nodes whose eccentricity equals the diameter.
    ///
    /// A peripheral node is one that lies farthest from some other node in the graph;
    /// formally, ecc[v] = diameter.  The set of peripheral nodes is the "boundary" of
    /// the graph — the structural opposite of the centre.
    ///
    /// Returns `(vecs, ecc, peripheral_count, node_count, diameter)`:
    ///   vecs[0..peripheral_count]  — peripheral node vectors (sorted ascending by address)
    ///   ecc[0..peripheral_count]   — eccentricity values (all equal to diameter)
    ///   peripheral_count           — number of peripheral nodes (capped at N)
    ///   node_count                 — total number of live nodes
    ///   diameter                   — max eccentricity (0 if all isolated)
    ///
    /// Edge cases:
    ///   • All-isolated graph → diameter=0, peripheral_count=0.
    ///   • All nodes identical ecc → radius == diameter, every node is both centre and peripheral.
    ///   • Disconnected graph: ecc uses reachable-only BFS; isolated component sinks have ecc=0,
    ///     so they never qualify as peripheral unless diameter happens to be 0 (which requires
    ///     all nodes to be isolated, handled above).
    ///
    /// Algorithm: one BFS per source node, O(V × (V+E)).
    /// OS analogy: `traceroute` max-hop nodes — which kernel services lie at the extreme
    /// boundary of the reachable graph?
    pub fn graph_peripheral_inner<const N: usize>(
        &self,
    ) -> ([VectorAddress; N], [u32; N], usize, usize, u32) {
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        let mut ecc = [0u32; MAX_NODES];

        for si in 0..node_count {
            let s = node_slots[si];
            let s_id = match self.nodes[s] {
                Some(r) => r.spec.node_id,
                None    => continue,
            };
            let _ = s_id;

            let mut dist  = [u32::MAX; MAX_NODES];
            let mut queue = [0usize;   MAX_NODES];

            dist[s]  = 0;
            queue[0] = s;
            let mut q_head = 0usize;
            let mut q_tail = 1usize;

            while q_head < q_tail {
                let v = queue[q_head];
                q_head += 1;

                let v_id = match self.nodes[v] {
                    Some(r) => r.spec.node_id,
                    None    => continue,
                };

                for ei in 0..MAX_EDGES {
                    let edge = match self.edges[ei] {
                        Some(e) => e,
                        None    => continue,
                    };
                    if edge.spec.from_node != v_id { continue; }

                    let w = match self.node_slot_by_id(edge.spec.to_node) {
                        Some(slot) => slot,
                        None       => continue,
                    };
                    if dist[w] == u32::MAX {
                        dist[w] = dist[v].saturating_add(1);
                        if q_tail < MAX_NODES {
                            queue[q_tail] = w;
                            q_tail += 1;
                        }
                    }
                }
            }

            let mut max_d = 0u32;
            for ti in 0..node_count {
                let t = node_slots[ti];
                if t == s { continue; }
                if dist[t] != u32::MAX && dist[t] > max_d {
                    max_d = dist[t];
                }
            }
            ecc[s] = max_d;
        }

        // Diameter = max eccentricity across all nodes.
        let mut diameter: u32 = 0;
        for si in 0..node_count {
            let s = node_slots[si];
            if ecc[s] > diameter { diameter = ecc[s]; }
        }

        // Collect peripheral nodes: ecc[v] == diameter (diameter must be > 0).
        let mut periph_slots = [0usize; MAX_NODES];
        let mut periph_count = 0usize;
        for si in 0..node_count {
            let s = node_slots[si];
            if diameter > 0 && ecc[s] == diameter {
                periph_slots[periph_count] = s;
                periph_count += 1;
            }
        }

        // Insertion-sort peripheral nodes ascending by VectorAddress (via as_u64()).
        for i in 1..periph_count {
            let key = periph_slots[i];
            let key_addr = self.nodes[key]
                .map(|r| r.vector.as_u64())
                .unwrap_or(0);
            let mut j = i;
            while j > 0 {
                let prev = periph_slots[j - 1];
                let prev_addr = self.nodes[prev]
                    .map(|r| r.vector.as_u64())
                    .unwrap_or(0);
                if prev_addr <= key_addr { break; }
                periph_slots[j] = periph_slots[j - 1];
                j -= 1;
            }
            periph_slots[j] = key;
        }

        // Pack output arrays (cap at N).
        let mut out_vecs = [VectorAddress::new(0, 0, 0, 0); N];
        let mut out_ecc  = [0u32; N];
        let copy_len     = periph_count.min(N);
        for i in 0..copy_len {
            let slot    = periph_slots[i];
            out_vecs[i] = self.nodes[slot]
                .map(|r| r.vector)
                .unwrap_or(VectorAddress::new(0, 0, 0, 0));
            out_ecc[i]  = ecc[slot];
        }

        (out_vecs, out_ecc, copy_len, node_count, diameter)
    }

    /// V2.73: Graph center nodes — nodes whose eccentricity equals the graph radius.
    ///
    /// The centre of a graph is the set of nodes with minimum eccentricity.
    /// Formally, v is a centre node iff ecc[v] == radius,
    /// where radius = min_{u: ecc[u] > 0} ecc[u].
    ///
    /// This is the structural complement of peripheral nodes (ecc == diameter).
    /// Centre nodes lie closest (in worst-case terms) to all reachable peers —
    /// the OS analogy is `sched_setaffinity` NUMA-optimal nodes, or the kernel
    /// service with the tightest worst-case latency bound to all reachable nodes.
    ///
    /// Returns `(vecs, ecc, center_count, node_count, radius)`:
    ///   vecs[0..center_count]  — centre node vectors (sorted ascending by address)
    ///   ecc[0..center_count]   — eccentricity values (all equal to radius)
    ///   center_count           — number of centre nodes (capped at N)
    ///   node_count             — total number of live nodes
    ///   radius                 — min nonzero eccentricity (0 if all isolated)
    ///
    /// Edge cases:
    ///   • All-isolated graph → radius=0, center_count=0.
    ///   • radius == diameter → every node is simultaneously centre and peripheral.
    ///   • Sinks (ecc=0) never qualify as centre (ecc=0 < any positive radius).
    ///
    /// Algorithm: one BFS per source node, O(V × (V+E)).
    pub fn graph_center_inner<const N: usize>(
        &self,
    ) -> ([VectorAddress; N], [u32; N], usize, usize, u32) {
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        let mut ecc = [0u32; MAX_NODES];

        for si in 0..node_count {
            let s = node_slots[si];
            let s_id = match self.nodes[s] {
                Some(r) => r.spec.node_id,
                None    => continue,
            };
            let _ = s_id;

            let mut dist  = [u32::MAX; MAX_NODES];
            let mut queue = [0usize;   MAX_NODES];

            dist[s]  = 0;
            queue[0] = s;
            let mut q_head = 0usize;
            let mut q_tail = 1usize;

            while q_head < q_tail {
                let v = queue[q_head];
                q_head += 1;

                let v_id = match self.nodes[v] {
                    Some(r) => r.spec.node_id,
                    None    => continue,
                };

                for ei in 0..MAX_EDGES {
                    let edge = match self.edges[ei] {
                        Some(e) => e,
                        None    => continue,
                    };
                    if edge.spec.from_node != v_id { continue; }

                    let w = match self.node_slot_by_id(edge.spec.to_node) {
                        Some(slot) => slot,
                        None       => continue,
                    };
                    if dist[w] == u32::MAX {
                        dist[w] = dist[v].saturating_add(1);
                        if q_tail < MAX_NODES {
                            queue[q_tail] = w;
                            q_tail += 1;
                        }
                    }
                }
            }

            let mut max_d = 0u32;
            for ti in 0..node_count {
                let t = node_slots[ti];
                if t == s { continue; }
                if dist[t] != u32::MAX && dist[t] > max_d {
                    max_d = dist[t];
                }
            }
            ecc[s] = max_d;
        }

        // Radius = min nonzero eccentricity (u32::MAX sentinel → 0 if all isolated).
        let mut radius: u32 = u32::MAX;
        for si in 0..node_count {
            let s = node_slots[si];
            if ecc[s] > 0 && ecc[s] < radius { radius = ecc[s]; }
        }
        if radius == u32::MAX { radius = 0; }

        // Collect centre nodes: ecc[v] == radius (radius must be > 0).
        let mut center_slots = [0usize; MAX_NODES];
        let mut center_count = 0usize;
        for si in 0..node_count {
            let s = node_slots[si];
            if radius > 0 && ecc[s] == radius {
                center_slots[center_count] = s;
                center_count += 1;
            }
        }

        // Insertion-sort centre nodes ascending by VectorAddress (via as_u64()).
        for i in 1..center_count {
            let key = center_slots[i];
            let key_addr = self.nodes[key]
                .map(|r| r.vector.as_u64())
                .unwrap_or(0);
            let mut j = i;
            while j > 0 {
                let prev = center_slots[j - 1];
                let prev_addr = self.nodes[prev]
                    .map(|r| r.vector.as_u64())
                    .unwrap_or(0);
                if prev_addr <= key_addr { break; }
                center_slots[j] = center_slots[j - 1];
                j -= 1;
            }
            center_slots[j] = key;
        }

        // Pack output arrays (cap at N).
        let mut out_vecs = [VectorAddress::new(0, 0, 0, 0); N];
        let mut out_ecc  = [0u32; N];
        let copy_len     = center_count.min(N);
        for i in 0..copy_len {
            let slot    = center_slots[i];
            out_vecs[i] = self.nodes[slot]
                .map(|r| r.vector)
                .unwrap_or(VectorAddress::new(0, 0, 0, 0));
            out_ecc[i]  = ecc[slot];
        }

        (out_vecs, out_ecc, copy_len, node_count, radius)
    }

    /// V2.74: Global graph efficiency.
    ///
    /// E(G) = 1/(n*(n-1)) * Σ_{i≠j, d(i,j)<∞} 1/d(i,j)
    ///
    /// Quantifies how efficiently a network exchanges information on average,
    /// treating disconnected pairs as contributing 0 (infinite distance).
    /// Returns (efficiency_ppm, pairs_max, node_count):
    ///   efficiency_ppm = E(G) * 1_000_000  (0..=1_000_000)
    ///   pairs_max      = n*(n-1)  — the normalizer (0 when n < 2)
    ///   node_count     = live nodes
    /// Complete directed graph (all d=1) → E=1.0 (ppm=1_000_000).
    /// Disconnected graph (no edges)     → E=0.0 (ppm=0).
    /// Algorithm: one BFS per source node, O(V × (V+E)).
    pub fn graph_global_efficiency_inner(&self) -> (u64, usize, usize) {
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        if node_count < 2 {
            return (0, 0, node_count);
        }

        const SCALE: u64 = 1_000_000;
        let mut sum_recip: u64 = 0;

        for si in 0..node_count {
            let s = node_slots[si];
            let s_id = match self.nodes[s] {
                Some(r) => r.spec.node_id,
                None    => continue,
            };
            let _ = s_id;

            let mut dist  = [u32::MAX; MAX_NODES];
            let mut queue = [0usize;   MAX_NODES];
            dist[s]  = 0;
            queue[0] = s;
            let mut q_head = 0usize;
            let mut q_tail = 1usize;

            while q_head < q_tail {
                let v = queue[q_head];
                q_head += 1;

                let v_id = match self.nodes[v] {
                    Some(r) => r.spec.node_id,
                    None    => continue,
                };

                for ei in 0..MAX_EDGES {
                    let edge = match self.edges[ei] {
                        Some(e) => e,
                        None    => continue,
                    };
                    if edge.spec.from_node != v_id { continue; }

                    let w = match self.node_slot_by_id(edge.spec.to_node) {
                        Some(slot) => slot,
                        None       => continue,
                    };
                    if dist[w] == u32::MAX {
                        dist[w] = dist[v].saturating_add(1);
                        if q_tail < MAX_NODES {
                            queue[q_tail] = w;
                            q_tail += 1;
                        }
                    }
                }
            }

            for ti in 0..node_count {
                let t = node_slots[ti];
                if t == s { continue; }
                if dist[t] != u32::MAX && dist[t] > 0 {
                    sum_recip = sum_recip.saturating_add(SCALE / dist[t] as u64);
                }
            }
        }

        let pairs_max = node_count * (node_count - 1);
        let efficiency_ppm = sum_recip / pairs_max as u64;
        (efficiency_ppm, pairs_max, node_count)
    }

    /// V2.75: Graph average clustering coefficient (true Watts-Strogatz per-node average).
    ///
    /// Distinct from graph_clustering (V2.61) and graph_transitivity (V2.63), both of which
    /// compute the same global ratio total_triangles/total_triplets (weighted by degree).
    /// This function computes the unweighted per-node average:
    ///   CC(v) = triangles_v / C(k_v, 2)   where k_v = undirected degree
    ///   avg_CC = (1/n) × Σ CC(v)           nodes with k_v < 2 contribute 0
    ///
    /// Returns (avg_ppm, nodes_computed, node_count).
    ///   avg_ppm       = avg_CC × 1_000_000  (0..=1_000_000)
    ///   nodes_computed = nodes with k ≥ 2 that contributed a non-zero CC(v)
    ///   node_count    = total alive nodes (denominator of average)
    pub fn graph_avg_clustering_inner(&self) -> (u32, usize, usize) {
        let n = self.nodes.iter().filter(|s| s.is_some()).count();
        if n == 0 {
            return (0, 0, 0);
        }

        let mut sum_cc_ppm: u64 = 0;
        let mut nodes_computed = 0usize;

        for slot in 0..MAX_NODES {
            let record = match self.nodes[slot] {
                Some(ref r) => r,
                None => continue,
            };
            let vid = record.spec.node_id;

            // Collect undirected neighbors (deduplicated, no self-loops).
            let mut neighbors = [NodeId::ZERO; MAX_NODES];
            let mut nb = 0usize;
            for edge in self.edges.iter().flatten() {
                let other = if edge.spec.from_node == vid {
                    edge.spec.to_node
                } else if edge.spec.to_node == vid {
                    edge.spec.from_node
                } else {
                    continue;
                };
                if other == vid { continue; }
                if !neighbors[..nb].contains(&other) {
                    neighbors[nb] = other;
                    nb += 1;
                    if nb >= MAX_NODES { break; }
                }
            }

            if nb < 2 { continue; }

            let k = nb as u64;
            let triplets = k * (k - 1) / 2;

            // Count undirected edges among neighbor pairs (one per unordered pair).
            let mut triangles: u64 = 0;
            for i in 0..nb {
                for j in (i + 1)..nb {
                    let b = neighbors[i];
                    let c = neighbors[j];
                    let connected = self.edges.iter().flatten().any(|e| {
                        (e.spec.from_node == b && e.spec.to_node == c)
                            || (e.spec.from_node == c && e.spec.to_node == b)
                    });
                    if connected {
                        triangles += 1;
                    }
                }
            }

            sum_cc_ppm += (triangles * 1_000_000) / triplets;
            nodes_computed += 1;
        }

        // Divide by ALL alive nodes (not just nodes_computed) for true WS average.
        let avg_ppm = (sum_cc_ppm / n as u64).min(1_000_000) as u32;
        (avg_ppm, nodes_computed, n)
    }

    /// V2.76: Graph local efficiency (Latora–Marchiori 2001).
    ///
    /// E_loc(G) = (1/n) × Σ_v E(G_v)
    ///
    /// where G_v is the subgraph induced by the **undirected** neighbours of v
    /// (v itself excluded), and E(G_v) is the directed global efficiency of G_v:
    ///
    ///   E(G_v) = Σ_{i≠j ∈ N(v)} 1/d_{G_v}(i,j)  /  (|N(v)| × (|N(v)|−1))
    ///
    /// d_{G_v}(i,j) is the directed BFS distance from i to j using only edges
    /// whose both endpoints are neighbours of v.  Unreachable pairs contribute 0.
    ///
    /// Nodes with undirected degree < 2 contribute E(G_v) = 0 (no pairs in subgraph).
    ///
    /// Returns (eloc_ppm, nodes_computed, node_count):
    ///   eloc_ppm      = E_loc × 1_000_000
    ///   nodes_computed = nodes with undirected degree ≥ 2
    ///   node_count    = total alive nodes (denominator)
    pub fn graph_local_efficiency_inner(&self) -> (u32, usize, usize) {
        let n = self.nodes.iter().filter(|s| s.is_some()).count();
        if n == 0 {
            return (0, 0, 0);
        }

        const SCALE: u64 = 1_000_000;
        let mut sum_loc_ppm: u64 = 0;
        let mut nodes_computed = 0usize;

        for slot in 0..MAX_NODES {
            let record = match self.nodes[slot] {
                Some(ref r) => r,
                None => continue,
            };
            let vid = record.spec.node_id;

            // Collect undirected neighbors (deduplicated, no self-loops).
            let mut neighbors = [NodeId::ZERO; MAX_NODES];
            let mut nb = 0usize;
            for edge in self.edges.iter().flatten() {
                let other = if edge.spec.from_node == vid {
                    edge.spec.to_node
                } else if edge.spec.to_node == vid {
                    edge.spec.from_node
                } else {
                    continue;
                };
                if other == vid { continue; }
                if !neighbors[..nb].contains(&other) {
                    neighbors[nb] = other;
                    nb += 1;
                    if nb >= MAX_NODES { break; }
                }
            }

            if nb < 2 { continue; }
            nodes_computed += 1;

            // Compute E(G_v): directed global efficiency of the subgraph on neighbors[0..nb].
            // dist[ni] is the BFS distance from the current source to neighbors[ni].
            let pairs_max = (nb * (nb - 1)) as u64;
            let mut sum_recip: u64 = 0;

            for si in 0..nb {
                let mut dist = [u32::MAX; MAX_NODES];
                let mut queue = [0usize; MAX_NODES];
                dist[si] = 0;
                queue[0] = si;
                let mut q_head = 0usize;
                let mut q_tail = 1usize;

                while q_head < q_tail {
                    let vi = queue[q_head];
                    q_head += 1;
                    let v_id = neighbors[vi];

                    // Follow directed edges from v_id, restricted to nodes in neighbors[0..nb].
                    for edge in self.edges.iter().flatten() {
                        if edge.spec.from_node != v_id { continue; }
                        let w_id = edge.spec.to_node;
                        // Linear scan for w_id in the neighbor set.
                        let mut wi_opt = None;
                        for ni in 0..nb {
                            if neighbors[ni] == w_id {
                                wi_opt = Some(ni);
                                break;
                            }
                        }
                        let wi = match wi_opt {
                            Some(i) => i,
                            None => continue,
                        };
                        if dist[wi] == u32::MAX {
                            dist[wi] = dist[vi].saturating_add(1);
                            if q_tail < MAX_NODES {
                                queue[q_tail] = wi;
                                q_tail += 1;
                            }
                        }
                    }
                }

                // Accumulate 1/d for all reachable targets.
                for ti in 0..nb {
                    if ti == si { continue; }
                    if dist[ti] != u32::MAX && dist[ti] > 0 {
                        sum_recip = sum_recip.saturating_add(SCALE / dist[ti] as u64);
                    }
                }
            }

            // E(G_v) = sum_recip / (nb * (nb-1))
            let ev_ppm = sum_recip / pairs_max;
            sum_loc_ppm = sum_loc_ppm.saturating_add(ev_ppm);
        }

        // E_loc = (1/n) × Σ E(G_v)
        let eloc_ppm = (sum_loc_ppm / n as u64).min(1_000_000) as u32;
        (eloc_ppm, nodes_computed, n)
    }

    /// V2.77: Graph small-world coefficient σ (Humphries–Gurney 2008).
    ///
    /// σ = (CC / CC_rand) / (L / L_rand)
    ///
    /// where:
    ///   CC       = average clustering coefficient (per-node Watts-Strogatz, V2.75)
    ///   CC_rand  ≈ 2·m / (n·(n−1))  — undirected density (E-R random graph baseline)
    ///   L        = average directed path length = Wiener / reachable_pairs
    ///   L_rand   ≈ ln(n) / ln(⟨k⟩)  — E-R baseline, ⟨k⟩ = 2·m/n (integer)
    ///
    /// All arithmetic is integer / fixed-point (no_std safe). ln values use a
    /// compile-time table for x ∈ 1..=128 (covers all possible n and ⟨k⟩ in
    /// this runtime with MAX_NODES=128).
    ///
    /// Returns `(sigma_ppm, cc_ppm, l_ppm, l_rand_ppm, node_count, m_undir)`:
    ///   sigma_ppm   = σ × 1_000_000  (0 if σ cannot be computed)
    ///   cc_ppm      = CC × 1_000_000
    ///   l_ppm       = L × 1_000_000  (0 if no directed paths exist)
    ///   l_rand_ppm  = L_rand × 1_000_000 (0 if ⟨k⟩ < 2)
    ///   node_count  = total alive nodes
    ///   m_undir     = deduplicated undirected edge count
    ///
    /// σ > 1: small-world structure (high local clustering, short paths)
    /// σ ≈ 1: Erdős–Rényi random-graph-like
    /// σ = 0: insufficient connectivity to compute the coefficient
    pub fn graph_small_world_inner(&self) -> (u32, u32, u64, u64, usize, usize) {
        // ln(x) × 1_000_000, truncated, for x in 1..=128.  Index 0 unused.
        const LN_TABLE: [u32; 129] = [
            0,
            0,         693_147, 1_098_612, 1_386_294, 1_609_437,
            1_791_759, 1_945_910, 2_079_441, 2_197_224, 2_302_585,
            2_397_895, 2_484_906, 2_564_949, 2_639_057, 2_708_050,
            2_772_588, 2_833_213, 2_890_371, 2_944_438, 2_995_732,
            3_044_522, 3_091_042, 3_135_494, 3_178_053, 3_218_875,
            3_258_096, 3_295_836, 3_332_204, 3_367_295, 3_401_197,
            3_433_987, 3_465_735, 3_496_508, 3_526_360, 3_555_348,
            3_583_518, 3_610_917, 3_637_586, 3_663_562, 3_688_879,
            3_713_572, 3_737_669, 3_761_200, 3_784_189, 3_806_662,
            3_828_641, 3_850_147, 3_871_201, 3_891_820, 3_912_023,
            3_931_826, 3_951_244, 3_970_292, 3_988_984, 4_007_333,
            4_025_351, 4_043_051, 4_060_443, 4_077_537, 4_094_344,
            4_110_874, 4_127_134, 4_143_134, 4_158_883, 4_174_387,
            4_189_654, 4_204_692, 4_219_507, 4_234_107, 4_248_494,
            4_262_679, 4_276_666, 4_290_459, 4_304_064, 4_317_488,
            4_330_733, 4_343_805, 4_356_708, 4_369_447, 4_382_026,
            4_394_449, 4_406_719, 4_418_841, 4_430_817, 4_442_651,
            4_454_347, 4_465_908, 4_477_337, 4_488_636, 4_499_810,
            4_510_860, 4_521_789, 4_532_599, 4_543_294, 4_553_877,
            4_564_348, 4_574_711, 4_584_967, 4_595_119, 4_605_170,
            4_615_121, 4_624_972, 4_634_728, 4_644_391, 4_653_960,
            4_663_439, 4_672_829, 4_682_131, 4_691_348, 4_700_480,
            4_709_530, 4_718_498, 4_727_388, 4_736_198, 4_744_932,
            4_753_590, 4_762_174, 4_770_685, 4_779_123, 4_787_491,
            4_795_791, 4_804_021, 4_812_184, 4_820_281, 4_828_313,
            4_836_281, 4_844_187, 4_852_030,
        ];

        let n = self.nodes.iter().filter(|s| s.is_some()).count();
        if n < 2 {
            let (cc_ppm, _, _) = self.graph_avg_clustering_inner();
            return (0, cc_ppm, 0, 0, n, 0);
        }

        // Deduplicate directed edges → undirected edge set.
        let mut seen_from = [NodeId::ZERO; MAX_EDGES];
        let mut seen_to   = [NodeId::ZERO; MAX_EDGES];
        let mut m_undir   = 0usize;
        for edge in self.edges.iter().flatten() {
            let u = edge.spec.from_node;
            let v = edge.spec.to_node;
            if u == v { continue; }
            let already = (0..m_undir).any(|j| seen_from[j] == v && seen_to[j] == u);
            if !already && m_undir < MAX_EDGES {
                seen_from[m_undir] = u;
                seen_to[m_undir]   = v;
                m_undir += 1;
            }
        }

        // Average clustering coefficient (CC).
        let (cc_ppm, _, _) = self.graph_avg_clustering_inner();

        // Average directed path length (L) from Wiener index.
        let (wiener, reachable_pairs, _) = self.graph_wiener_inner();
        let l_ppm: u64 = if reachable_pairs > 0 {
            (wiener * 1_000_000) / reachable_pairs as u64
        } else {
            0
        };

        if l_ppm == 0 {
            return (0, cc_ppm, 0, 0, n, m_undir);
        }

        // CC_rand ≈ 2·m / (n·(n−1))  [undirected density, E-R baseline].
        let cc_rand_ppm: u32 = if n >= 2 {
            ((m_undir as u64 * 2 * 1_000_000) / (n as u64 * (n as u64 - 1))) as u32
        } else {
            0
        };
        if cc_rand_ppm == 0 {
            return (0, cc_ppm, l_ppm, 0, n, m_undir);
        }

        // Average degree ⟨k⟩ = 2·m / n (integer truncation).
        let avg_k = (2 * m_undir) / n;
        if avg_k < 2 || avg_k >= LN_TABLE.len() {
            return (0, cc_ppm, l_ppm, 0, n, m_undir);
        }

        // L_rand ≈ ln(n) / ln(⟨k⟩)  [E-R random-graph baseline].
        let ln_n = LN_TABLE[n.min(128)] as u64;
        let ln_k = LN_TABLE[avg_k] as u64;
        if ln_k == 0 {
            return (0, cc_ppm, l_ppm, 0, n, m_undir);
        }
        let l_rand_ppm: u64 = (ln_n * 1_000_000) / ln_k;

        // σ = (CC/CC_rand) / (L/L_rand) = (cc × l_rand × 1e6) / (cc_rand × l)
        let numer = (cc_ppm as u128) * (l_rand_ppm as u128) * 1_000_000u128;
        let denom = (cc_rand_ppm as u128) * (l_ppm as u128);
        let sigma_ppm = if denom == 0 {
            0u32
        } else {
            (numer / denom).min(u32::MAX as u128) as u32
        };

        (sigma_ppm, cc_ppm, l_ppm, l_rand_ppm, n, m_undir)
    }

    /// V2.78: Degree heterogeneity index κ = ⟨k²⟩/⟨k⟩ for scale-free detection.
    ///
    /// Undirected degree k_v = |distinct undirected neighbours of v| (self-loops excluded).
    ///
    /// Returns `(kappa_ppm, max_degree, avg_degree_ppm, node_count, m_undir)`.
    /// - kappa_ppm     = ⟨k²⟩ × 1_000_000 / ⟨k⟩  (0 when no edges)
    /// - max_degree    = maximum undirected degree (k_max)
    /// - avg_degree_ppm = ⟨k⟩ × 1_000_000         (sum_k × 1_000_000 / n)
    /// - node_count    = number of alive nodes
    /// - m_undir       = deduplicated undirected edge count
    ///
    /// Scale-free heuristic: κ >> ⟨k⟩  ↔  kappa_ppm >> avg_degree_ppm.
    ///   kappa_ppm > 3 × avg_degree_ppm  →  "likely scale-free"
    ///   kappa_ppm > 2 × avg_degree_ppm  →  "heterogeneous"
    ///   otherwise                        →  "homogeneous (regular/random-like)"
    pub fn graph_scale_free_inner(&self) -> (u32, u32, u32, usize, usize) {
        // Count alive nodes.
        let n = self.nodes.iter().filter(|s| s.is_some()).count();
        if n == 0 {
            return (0, 0, 0, 0, 0);
        }

        // Compute undirected degree for each alive node.
        let mut deg = [0u32; MAX_NODES];
        let mut slot_ids = [NodeId::ZERO; MAX_NODES];
        let mut n_counted = 0usize;
        for slot in 0..MAX_NODES {
            if let Some(ref r) = self.nodes[slot] {
                slot_ids[slot] = r.spec.node_id;
                n_counted += 1;
            }
        }
        let _ = n_counted;

        for slot in 0..MAX_NODES {
            if self.nodes[slot].is_none() { continue; }
            let vid = slot_ids[slot];
            let mut neighbors = [NodeId::ZERO; MAX_NODES];
            let mut nb = 0usize;
            for edge in self.edges.iter().flatten() {
                let other = if edge.spec.from_node == vid {
                    edge.spec.to_node
                } else if edge.spec.to_node == vid {
                    edge.spec.from_node
                } else {
                    continue;
                };
                if other == vid { continue; }
                if !neighbors[..nb].contains(&other) {
                    neighbors[nb] = other;
                    nb += 1;
                    if nb >= MAX_NODES { break; }
                }
            }
            deg[slot] = nb as u32;
        }

        // Aggregate: sum_k, sum_k2, max_k.
        let mut sum_k:  u64 = 0;
        let mut sum_k2: u64 = 0;
        let mut max_k:  u32 = 0;
        for slot in 0..MAX_NODES {
            if self.nodes[slot].is_none() { continue; }
            let k = deg[slot] as u64;
            sum_k  += k;
            sum_k2 += k * k;
            if deg[slot] > max_k { max_k = deg[slot]; }
        }

        // Deduplicated undirected edge count (mirrors graph_small_world_inner).
        let mut seen_from = [NodeId::ZERO; MAX_EDGES];
        let mut seen_to   = [NodeId::ZERO; MAX_EDGES];
        let mut m_undir = 0usize;
        for edge in self.edges.iter().flatten() {
            let u = edge.spec.from_node;
            let v = edge.spec.to_node;
            if u == v { continue; }
            let already = (0..m_undir).any(|j| seen_from[j] == v && seen_to[j] == u);
            if !already && m_undir < MAX_EDGES {
                seen_from[m_undir] = u;
                seen_to[m_undir]   = v;
                m_undir += 1;
            }
        }

        // kappa_ppm = ⟨k²⟩ × 1_000_000 / ⟨k⟩ = sum_k2 × 1_000_000 / sum_k.
        let kappa_ppm: u32 = if sum_k == 0 {
            0
        } else {
            (sum_k2 * 1_000_000 / sum_k).min(u32::MAX as u64) as u32
        };

        // avg_degree_ppm = sum_k × 1_000_000 / n.
        let avg_degree_ppm: u32 = if n == 0 {
            0
        } else {
            (sum_k * 1_000_000 / n as u64).min(u32::MAX as u64) as u32
        };

        (kappa_ppm, max_k, avg_degree_ppm, n, m_undir)
    }

    /// V2.80: Power-law exponent MLE estimator (Clauset–Newman–Shalizi 2009, eq. 3.1).
    ///
    /// γ̂ = 1 + n_fit × [Σ_{i: k_i ≥ 1} ln(k_i)]^{-1}
    ///
    /// Undirected degree k_i is computed per-node (same deduplication as V2.78).
    /// k_min = 1: isolated nodes (k=0) are excluded from the fit.
    ///
    /// Integer arithmetic via the shared LN_TABLE[1..=128] (ln(k) × 1_000_000).
    ///   sum_ln_ppm = Σ LN_TABLE[k_i]  for k_i ≥ 1
    ///   gamma_ppm  = 1_000_000 + n_fit × 10^12 / sum_ln_ppm
    ///              = 0 if sum_ln_ppm == 0 (all non-isolated nodes have k=1; MLE undefined)
    ///
    /// Returns `(gamma_ppm, n_fit, node_count)`:
    /// - gamma_ppm   — γ̂ × 1_000_000  (0 = undefined)
    /// - n_fit       — nodes included in the fit (k ≥ 1)
    /// - node_count  — total alive nodes
    pub fn graph_power_law_inner(&self) -> (u32, usize, usize) {
        const LN_TABLE: [u32; 129] = [
            0,
            0,         693_147, 1_098_612, 1_386_294, 1_609_437,
            1_791_759, 1_945_910, 2_079_441, 2_197_224, 2_302_585,
            2_397_895, 2_484_906, 2_564_949, 2_639_057, 2_708_050,
            2_772_588, 2_833_213, 2_890_371, 2_944_438, 2_995_732,
            3_044_522, 3_091_042, 3_135_494, 3_178_053, 3_218_875,
            3_258_096, 3_295_836, 3_332_204, 3_367_295, 3_401_197,
            3_433_987, 3_465_735, 3_496_508, 3_526_360, 3_555_348,
            3_583_518, 3_610_917, 3_637_586, 3_663_562, 3_688_879,
            3_713_572, 3_737_669, 3_761_200, 3_784_189, 3_806_662,
            3_828_641, 3_850_147, 3_871_201, 3_891_820, 3_912_023,
            3_931_826, 3_951_244, 3_970_292, 3_988_984, 4_007_333,
            4_025_351, 4_043_051, 4_060_443, 4_077_537, 4_094_344,
            4_110_874, 4_127_134, 4_143_134, 4_158_883, 4_174_387,
            4_189_654, 4_204_692, 4_219_507, 4_234_107, 4_248_494,
            4_262_679, 4_276_666, 4_290_459, 4_304_064, 4_317_488,
            4_330_733, 4_343_805, 4_356_708, 4_369_447, 4_382_026,
            4_394_449, 4_406_719, 4_418_841, 4_430_817, 4_442_651,
            4_454_347, 4_465_908, 4_477_337, 4_488_636, 4_499_810,
            4_510_860, 4_521_789, 4_532_599, 4_543_294, 4_553_877,
            4_564_348, 4_574_711, 4_584_967, 4_595_119, 4_605_170,
            4_615_121, 4_624_972, 4_634_728, 4_644_391, 4_653_960,
            4_663_439, 4_672_829, 4_682_131, 4_691_348, 4_700_480,
            4_709_530, 4_718_498, 4_727_388, 4_736_198, 4_744_932,
            4_753_590, 4_762_174, 4_770_685, 4_779_123, 4_787_491,
            4_795_791, 4_804_021, 4_812_184, 4_820_281, 4_828_313,
            4_836_281, 4_844_187, 4_852_030,
        ];

        let n = self.nodes.iter().filter(|s| s.is_some()).count();
        if n == 0 {
            return (0, 0, 0);
        }

        // Compute undirected degree for each alive node slot (same as graph_scale_free_inner).
        let mut deg = [0u32; MAX_NODES];
        let mut slot_ids = [NodeId::ZERO; MAX_NODES];
        for slot in 0..MAX_NODES {
            if let Some(ref r) = self.nodes[slot] {
                slot_ids[slot] = r.spec.node_id;
            }
        }
        for slot in 0..MAX_NODES {
            if self.nodes[slot].is_none() { continue; }
            let vid = slot_ids[slot];
            let mut neighbors = [NodeId::ZERO; MAX_NODES];
            let mut nb = 0usize;
            for edge in self.edges.iter().flatten() {
                let other = if edge.spec.from_node == vid {
                    edge.spec.to_node
                } else if edge.spec.to_node == vid {
                    edge.spec.from_node
                } else {
                    continue;
                };
                if other == vid { continue; }
                if !neighbors[..nb].contains(&other) {
                    neighbors[nb] = other;
                    nb += 1;
                    if nb >= MAX_NODES { break; }
                }
            }
            deg[slot] = nb as u32;
        }

        // MLE: accumulate Σ ln(k_i) for k_i ≥ 1; count n_fit.
        let mut sum_ln_ppm: u64 = 0;
        let mut n_fit: usize = 0;
        for slot in 0..MAX_NODES {
            if self.nodes[slot].is_none() { continue; }
            let k = deg[slot] as usize;
            if k == 0 { continue; }
            let k_capped = k.min(128);
            sum_ln_ppm += LN_TABLE[k_capped] as u64;
            n_fit += 1;
        }

        if sum_ln_ppm == 0 {
            // All non-isolated nodes have k=1: ln(1)=0, MLE is undefined.
            return (0, n_fit, n);
        }

        // gamma_ppm = 1_000_000 + n_fit × 10^12 / sum_ln_ppm.
        let numer: u64 = (n_fit as u64).saturating_mul(1_000_000_000_000);
        let gamma_ppm = 1_000_000u64 + numer / sum_ln_ppm;

        (gamma_ppm.min(u32::MAX as u64) as u32, n_fit, n)
    }

    /// V2.83: Capture all topology metrics in one RUNTIME lock hold.
    ///
    /// Used by `graph_snapshot_save` and `graph_snapshot_compare`.
    /// Calling all inner methods here avoids repeated lock acquisitions and
    /// ensures the metrics are consistent with one another (same graph epoch).
    pub fn graph_snapshot_inner(&self) -> MetricSnapshot {
        let (density_ppm, node_count, edge_count) = self.graph_density_inner();
        let (trans_ppm, _, _, _)                   = self.graph_transitivity_inner();
        let (avgcc_ppm, _, _)                       = self.graph_avg_clustering_inner();
        let (geff_ppm, _, _)                        = self.graph_global_efficiency_inner();
        let (leff_ppm, _, _)                        = self.graph_local_efficiency_inner();
        let (sigma_ppm, _, _, _, _, _)              = self.graph_small_world_inner();
        let (kappa_ppm, _, _, _, _)                 = self.graph_scale_free_inner();
        let (gamma_ppm, _, _)                       = self.graph_power_law_inner();
        MetricSnapshot {
            valid: true,
            epoch: self.graph_epoch,
            node_count,
            edge_count,
            density_ppm,
            trans_ppm,
            avgcc_ppm,
            geff_ppm,
            leff_ppm,
            sigma_ppm,
            kappa_ppm,
            gamma_ppm,
        }
    }

    /// V2.41: Graph eccentricity — max shortest-path distance from each node.
    ///
    /// ecc[v] = max d(v, u) over all u reachable from v via directed edges (u ≠ v).
    /// Isolated nodes (no reachable neighbours) → ecc[v] = 0.
    ///
    /// Derived scalars:
    ///   radius   = min ecc[v] for v with ecc[v] > 0  (0 if all isolated)
    ///   diameter = max ecc[v]                          (0 if all isolated)
    ///
    /// Output sorted ascending by eccentricity; centre nodes (ecc == radius) appear
    /// first; isolated nodes (ecc = 0) sort last via a u32::MAX sentinel.
    ///
    /// Algorithm: one BFS per source node, O(V × (V+E)).
    /// OS analogy: `traceroute` worst-case hop count — which kernel node has the
    /// tightest guaranteed latency to all reachable peers?
    pub fn graph_eccentricity_inner<const N: usize>(
        &self,
    ) -> ([VectorAddress; N], [u32; N], usize, u32, u32) {
        // Compact list of live node slots.
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        // Per-slot eccentricity.
        let mut ecc = [0u32; MAX_NODES];

        // One BFS per source node following outgoing directed edges.
        for si in 0..node_count {
            let s = node_slots[si];
            let s_id = match self.nodes[s] {
                Some(r) => r.spec.node_id,
                None    => continue,
            };
            let _ = s_id; // presence check; BFS uses per-step v_id

            let mut dist  = [u32::MAX; MAX_NODES];
            let mut queue = [0usize;   MAX_NODES];

            dist[s]  = 0;
            queue[0] = s;
            let mut q_head = 0usize;
            let mut q_tail = 1usize;

            while q_head < q_tail {
                let v = queue[q_head];
                q_head += 1;

                let v_id = match self.nodes[v] {
                    Some(r) => r.spec.node_id,
                    None    => continue,
                };

                for ei in 0..MAX_EDGES {
                    let edge = match self.edges[ei] {
                        Some(e) => e,
                        None    => continue,
                    };
                    if edge.spec.from_node != v_id { continue; }

                    let w = match self.node_slot_by_id(edge.spec.to_node) {
                        Some(slot) => slot,
                        None       => continue,
                    };
                    if dist[w] == u32::MAX {
                        dist[w] = dist[v].saturating_add(1);
                        if q_tail < MAX_NODES {
                            queue[q_tail] = w;
                            q_tail += 1;
                        }
                    }
                }
            }

            // ecc[s] = max dist to any reachable node (excl. s itself).
            let mut max_d = 0u32;
            for ti in 0..node_count {
                let t = node_slots[ti];
                if t == s { continue; }
                if dist[t] != u32::MAX && dist[t] > max_d {
                    max_d = dist[t];
                }
            }
            ecc[s] = max_d; // 0 ⟺ isolated (no reachable non-self nodes)
        }

        // Compute radius (min ecc > 0) and diameter (max ecc > 0).
        let mut radius: u32   = u32::MAX;
        let mut diameter: u32 = 0;
        for si in 0..node_count {
            let s = node_slots[si];
            if ecc[s] > 0 {
                if ecc[s] < radius   { radius   = ecc[s]; }
                if ecc[s] > diameter { diameter = ecc[s]; }
            }
        }
        if radius == u32::MAX { radius = 0; } // all nodes isolated

        // Insertion-sort ascending; isolated (ecc=0) use sentinel u32::MAX so they sort last.
        let sort_key = |slot: usize| -> u32 {
            if ecc[slot] > 0 { ecc[slot] } else { u32::MAX }
        };
        let mut sorted = node_slots;
        for i in 1..node_count {
            let key_slot = sorted[i];
            let key_val  = sort_key(key_slot);
            let mut j    = i;
            while j > 0 && sort_key(sorted[j - 1]) > key_val {
                sorted[j] = sorted[j - 1];
                j -= 1;
            }
            sorted[j] = key_slot;
        }

        // Pack output arrays (cap at N).
        let mut out_vecs = [VectorAddress::new(0, 0, 0, 0); N];
        let mut out_ecc  = [0u32; N];
        let copy_len     = node_count.min(N);
        for i in 0..copy_len {
            let slot    = sorted[i];
            out_vecs[i] = self.nodes[slot]
                .map(|r| r.vector)
                .unwrap_or(VectorAddress::new(0, 0, 0, 0));
            out_ecc[i] = ecc[slot];
        }

        (out_vecs, out_ecc, copy_len, radius, diameter)
    }

    /// V2.42: Incoming Katz centrality — counts all directed walks ending at each node.
    ///
    /// KC[v] = Σ_{k=1}^{∞} α^k × (number of directed walks of length k ending at v)
    /// where α = 1/ALPHA_DEN = 1/8.
    ///
    /// Iterative fixed-point (20 steps, no_std, integer arithmetic):
    ///   x^(0)[v]   = 0
    ///   x^(t+1)[v] = Σ_{u: u→v edges} (SCALE + x^(t)[u]) / ALPHA_DEN
    ///
    /// Convergence: guaranteed for max_in_degree < ALPHA_DEN (= 8).
    /// For higher in-degree, values saturate at u64::MAX (cast to u32::MAX) but
    /// relative ordering among those nodes remains meaningful.
    ///
    /// Score interpretation (×10⁻⁶):
    ///   0          → leaf   (no walks reach this node)
    ///   0 < s ≤ 1M → relay  (receives limited walk-influence)
    ///   s > 1M     → hub    (receives heavy walk-influence)
    ///
    /// Output sorted descending by Katz score.
    /// OS analogy: `netstat -s` hop weight — which kernel service receives the
    /// most signal traffic summed across all walk lengths?
    pub fn graph_katz_inner<const N: usize>(snap: &GraphTopologySnapshot) -> ([VectorAddress; N], [u32; N], usize) {
        const SCALE:     u64   = 1_000_000;
        const ALPHA_DEN: u64   = 8;
        const K_ITERS:   usize = 20;

        let node_slots = snap.node_slots;
        let node_count = snap.node_count;

        // Double-buffer: x0 = current iteration, x1 = scratch for next.
        let mut x0 = [0u64; MAX_NODES];
        let mut x1 = [0u64; MAX_NODES];

        for _iter in 0..K_ITERS {
            for si in 0..node_count { x1[node_slots[si]] = 0; }

            for vi in 0..node_count {
                let v    = node_slots[vi];
                let v_id = snap.slot_id[v];

                for ei in 0..MAX_EDGES {
                    if !snap.edge_live[ei] { continue; }
                    if snap.edge_to[ei] != v_id { continue; }
                    let u = match snap.node_slot_by_id(snap.edge_from[ei]) {
                        Some(slot) => slot, None => continue,
                    };
                    let contrib = SCALE.saturating_add(x0[u]) / ALPHA_DEN;
                    x1[v] = x1[v].saturating_add(contrib);
                }
            }

            for si in 0..node_count { x0[node_slots[si]] = x1[node_slots[si]]; }
        }

        let mut sorted = node_slots;
        for i in 1..node_count {
            let key_slot = sorted[i];
            let key_val  = x0[key_slot];
            let mut j    = i;
            while j > 0 && x0[sorted[j - 1]] < key_val {
                sorted[j] = sorted[j - 1];
                j -= 1;
            }
            sorted[j] = key_slot;
        }

        let mut out_vecs = [VectorAddress::new(0, 0, 0, 0); N];
        let mut out_katz = [0u32; N];
        let copy_len     = node_count.min(N);
        for i in 0..copy_len {
            let slot    = sorted[i];
            out_vecs[i] = snap.slot_vec[slot];
            out_katz[i] = x0[slot].min(u32::MAX as u64) as u32;
        }

        (out_vecs, out_katz, copy_len)
    }

    /// V2.43: PageRank centrality (random-walk stationary distribution).
    ///
    /// Classical PageRank with damping factor d = 0.85:
    ///
    ///   PR[v] = (1-d) × SCALE + d × Σ_{u→v, outdeg(u)>0} PR[u] / outdeg(u)
    ///
    /// Dangling nodes (out-degree = 0) absorb their rank (do not redistribute it)
    /// — they are treated as "signal drains": they receive walk-mass but never
    /// forward it.  This is the correct GOS semantic: a node that emits no edges
    /// is a terminal consumer, not a relay.
    ///
    /// SCALE = 1_000_000.  Initial rank = SCALE per node.  20 iterations.
    /// Output is sorted descending (highest PageRank first).
    pub fn graph_pagerank_inner<const N: usize>(snap: &GraphTopologySnapshot) -> ([VectorAddress; N], [u32; N], usize) {
        const SCALE:    u64   = 1_000_000;
        const DAMP_NUM: u64   = 85;
        const DAMP_DEN: u64   = 100;
        const TELE:     u64   = SCALE * (DAMP_DEN - DAMP_NUM) / DAMP_DEN;
        const PR_ITERS: usize = 20;

        let node_slots = snap.node_slots;
        let node_count = snap.node_count;

        if node_count == 0 {
            return ([VectorAddress::new(0, 0, 0, 0); N], [0u32; N], 0);
        }

        let mut out_deg = [0u32; MAX_NODES];
        for ei in 0..MAX_EDGES {
            if !snap.edge_live[ei] { continue; }
            if let Some(u) = snap.node_slot_by_id(snap.edge_from[ei]) {
                out_deg[u] = out_deg[u].saturating_add(1);
            }
        }

        let mut pr0 = [0u64; MAX_NODES];
        let mut pr1 = [0u64; MAX_NODES];
        for si in 0..node_count { pr0[node_slots[si]] = SCALE; }

        for _iter in 0..PR_ITERS {
            for si in 0..node_count { pr1[node_slots[si]] = TELE; }

            for vi in 0..node_count {
                let v    = node_slots[vi];
                let v_id = snap.slot_id[v];

                for ei in 0..MAX_EDGES {
                    if !snap.edge_live[ei] { continue; }
                    if snap.edge_to[ei] != v_id { continue; }
                    let u = match snap.node_slot_by_id(snap.edge_from[ei]) {
                        Some(slot) => slot, None => continue,
                    };
                    let od = out_deg[u] as u64;
                    if od == 0 { continue; }
                    let contrib = pr0[u].saturating_mul(DAMP_NUM) / (od * DAMP_DEN);
                    pr1[v] = pr1[v].saturating_add(contrib);
                }
            }

            for si in 0..node_count { pr0[node_slots[si]] = pr1[node_slots[si]]; }
        }

        let mut sorted = node_slots;
        for i in 1..node_count {
            let key_slot = sorted[i];
            let key_val  = pr0[key_slot];
            let mut j    = i;
            while j > 0 && pr0[sorted[j - 1]] < key_val {
                sorted[j] = sorted[j - 1];
                j -= 1;
            }
            sorted[j] = key_slot;
        }

        let mut out_vecs = [VectorAddress::new(0, 0, 0, 0); N];
        let mut out_pr   = [0u32; N];
        let copy_len     = node_count.min(N);
        for i in 0..copy_len {
            let slot    = sorted[i];
            out_vecs[i] = snap.slot_vec[slot];
            out_pr[i]   = pr0[slot].min(u32::MAX as u64) as u32;
        }

        (out_vecs, out_pr, copy_len)
    }

    /// V2.44: HITS (Hyperlink-Induced Topic Search) hub and authority scores.
    ///
    /// Kleinberg's HITS algorithm produces two complementary scores per node:
    ///   hub[v]       = how well v points to high-authority nodes
    ///   authority[v] = how well v is pointed to by high-hub nodes
    ///
    /// Update rules (applied simultaneously each iteration):
    ///   new_a[v] = Σ_{u→v}  h[u]    (authority = sum of in-neighbor hub scores)
    ///   new_h[v] = Σ_{v→w}  a[w]    (hub = sum of out-neighbor authority scores)
    ///
    /// Normalization after each step: scores scaled so max = SCALE = 1_000_000.
    /// Dangling nodes (no in-edges): authority → 0; (no out-edges): hub → 0.
    /// 20 fixed-point iterations — convergence verified by harness tests.
    ///
    /// Returns `(vecs, hub, auth, total)` sorted descending by authority score.
    pub fn graph_hits_inner<const N: usize>(snap: &GraphTopologySnapshot) -> ([VectorAddress; N], [u32; N], [u32; N], usize) {
        const SCALE: u64   = 1_000_000;
        const ITERS: usize = 20;

        let node_slots = snap.node_slots;
        let node_count = snap.node_count;

        if node_count == 0 {
            return ([VectorAddress::new(0, 0, 0, 0); N], [0u32; N], [0u32; N], 0);
        }

        let mut hub  = [0u64; MAX_NODES];
        let mut auth = [0u64; MAX_NODES];
        for si in 0..node_count {
            hub[node_slots[si]]  = SCALE;
            auth[node_slots[si]] = SCALE;
        }

        let mut new_hub  = [0u64; MAX_NODES];
        let mut new_auth = [0u64; MAX_NODES];

        for _iter in 0..ITERS {
            for si in 0..node_count {
                new_hub[node_slots[si]]  = 0;
                new_auth[node_slots[si]] = 0;
            }

            // new_a[v] = Σ_{u→v} h[u]
            for vi in 0..node_count {
                let v    = node_slots[vi];
                let v_id = snap.slot_id[v];
                for ei in 0..MAX_EDGES {
                    if !snap.edge_live[ei] { continue; }
                    if snap.edge_to[ei] != v_id { continue; }
                    let u = match snap.node_slot_by_id(snap.edge_from[ei]) {
                        Some(s) => s, None => continue,
                    };
                    new_auth[v] = new_auth[v].saturating_add(hub[u]);
                }
            }

            // new_h[v] = Σ_{v→w} a[w]
            for vi in 0..node_count {
                let v    = node_slots[vi];
                let v_id = snap.slot_id[v];
                for ei in 0..MAX_EDGES {
                    if !snap.edge_live[ei] { continue; }
                    if snap.edge_from[ei] != v_id { continue; }
                    let w = match snap.node_slot_by_id(snap.edge_to[ei]) {
                        Some(s) => s, None => continue,
                    };
                    new_hub[v] = new_hub[v].saturating_add(auth[w]);
                }
            }

            let max_auth = { let mut m = 0u64; for si in 0..node_count { let v = node_slots[si]; if new_auth[v] > m { m = new_auth[v]; } } m };
            let max_hub  = { let mut m = 0u64; for si in 0..node_count { let v = node_slots[si]; if new_hub[v]  > m { m = new_hub[v];  } } m };

            for si in 0..node_count {
                let v = node_slots[si];
                auth[v] = if max_auth > 0 { new_auth[v].saturating_mul(SCALE) / max_auth } else { 0 };
                hub[v]  = if max_hub  > 0 { new_hub[v].saturating_mul(SCALE)  / max_hub  } else { 0 };
            }
        }

        let mut sorted = node_slots;
        for i in 1..node_count {
            let key_slot = sorted[i];
            let key_auth = auth[key_slot];
            let mut j    = i;
            while j > 0 && auth[sorted[j - 1]] < key_auth {
                sorted[j] = sorted[j - 1];
                j -= 1;
            }
            sorted[j] = key_slot;
        }

        let mut out_vecs = [VectorAddress::new(0, 0, 0, 0); N];
        let mut out_hub  = [0u32; N];
        let mut out_auth = [0u32; N];
        let copy_len     = node_count.min(N);
        for i in 0..copy_len {
            let slot    = sorted[i];
            out_vecs[i] = snap.slot_vec[slot];
            out_auth[i] = auth[slot].min(u32::MAX as u64) as u32;
            out_hub[i]  = hub[slot].min(u32::MAX as u64) as u32;
        }

        (out_vecs, out_hub, out_auth, copy_len)
    }

    /// V2.45: Label Propagation Algorithm (LPA) for community detection.
    ///
    /// Treats directed edges as undirected (combines in-edges and out-edges)
    /// so that the strongly connected kernel sub-systems form natural clusters.
    ///
    /// Algorithm (asynchronous, 20 iterations):
    ///   1. Initialize: each node is in its own community (label = slot index).
    ///   2. Each iteration: every node immediately adopts the most-frequent label
    ///      seen among all its neighbors (both in- and out-neighbors); later nodes
    ///      in the same round already see updated labels (asynchronous update).
    ///      Tie-break: smallest label value (deterministic, avoids oscillation).
    ///   3. After 20 iterations the labels are relabelled 0, 1, 2... sorted by
    ///      community size descending (largest community gets id=0).
    ///
    /// Returns `(vecs, community_ids, node_count, community_count)`.
    /// Output sorted by community_id ascending, then by slot ascending within
    /// each community, so that all members of the same community are contiguous.
    ///
    /// Community roles (by size relative to largest):
    ///   major-community — the largest community
    ///   minor-community — smaller but multi-node community
    ///   isolated        — single-node community (no undirected neighbors)
    pub fn graph_community_inner<const N: usize>(
        snap: &GraphTopologySnapshot,
    ) -> ([VectorAddress; N], [u8; N], usize, usize) {
        const ITERS: usize = 20;

        let node_slots = snap.node_slots;
        let node_count = snap.node_count;

        if node_count == 0 {
            return ([VectorAddress::new(0, 0, 0, 0); N], [0u8; N], 0, 0);
        }

        // Initialize: label[slot] = slot (each node its own community).
        let mut label = [0u8; MAX_NODES];
        for si in 0..node_count {
            label[node_slots[si]] = node_slots[si] as u8;
        }

        // Asynchronous LPA: update each node's label immediately so that later
        // nodes in the same round see already-updated labels.  This avoids the
        // classic synchronous-LPA oscillation on bipartite and chain topologies
        // (where synchronous LPA cycles between two complementary colorings
        // forever instead of converging to one community).
        for _iter in 0..ITERS {
            for si in 0..node_count {
                let v    = node_slots[si];
                let v_id = snap.slot_id[v];

                // Frequency table: freq[label] = how many neighbors carry that label.
                let mut freq = [0u8; MAX_NODES];
                for ei in 0..MAX_EDGES {
                    if !snap.edge_live[ei] { continue; }
                    let nb_id = if snap.edge_from[ei] == v_id {
                        snap.edge_to[ei]
                    } else if snap.edge_to[ei] == v_id {
                        snap.edge_from[ei]
                    } else {
                        continue;
                    };
                    if let Some(nb) = snap.node_slot_by_id(nb_id) {
                        let l = label[nb] as usize;
                        if l < MAX_NODES { freq[l] = freq[l].saturating_add(1); }
                    }
                }

                // Adopt the label with the highest frequency; tie-break: smallest.
                let mut best_l    = MAX_NODES; // sentinel
                let mut best_freq = 0u8;
                for l in 0..MAX_NODES {
                    if freq[l] == 0 { continue; }
                    if freq[l] > best_freq
                        || (freq[l] == best_freq && (best_l >= MAX_NODES || l < best_l))
                    {
                        best_freq = freq[l];
                        best_l    = l;
                    }
                }
                // Immediate update (asynchronous): later nodes in this round
                // already see v's new label, enabling chain convergence in one pass.
                if best_l < MAX_NODES {
                    label[v] = best_l as u8;
                }
            }
        }

        // Count per-community sizes.
        let mut comm_size = [0u8; MAX_NODES];
        for si in 0..node_count {
            let l = label[node_slots[si]] as usize;
            if l < MAX_NODES { comm_size[l] = comm_size[l].saturating_add(1); }
        }

        // Collect non-empty communities and sort by size desc, then by label asc.
        let mut comm_order = [0usize; MAX_NODES];
        let mut comm_count = 0usize;
        for l in 0..MAX_NODES {
            if comm_size[l] > 0 {
                comm_order[comm_count] = l;
                comm_count += 1;
            }
        }
        for i in 1..comm_count {
            let key_l = comm_order[i];
            let key_s = comm_size[key_l];
            let mut j = i;
            while j > 0 {
                let p   = comm_order[j - 1];
                let p_s = comm_size[p];
                if p_s > key_s || (p_s == key_s && p < key_l) { break; }
                comm_order[j] = p;
                j -= 1;
            }
            comm_order[j] = key_l;
        }

        // Build label → new community_id mapping.
        let mut lbl_to_comm = [0u8; MAX_NODES];
        for ci in 0..comm_count {
            lbl_to_comm[comm_order[ci]] = ci as u8;
        }

        // Sort nodes by (community_id asc, slot asc) for grouped output.
        let mut sorted = node_slots;
        for i in 1..node_count {
            let ks = sorted[i];
            let kc = lbl_to_comm[label[ks] as usize] as usize;
            let mut j = i;
            while j > 0 {
                let ps = sorted[j - 1];
                let pc = lbl_to_comm[label[ps] as usize] as usize;
                if pc < kc || (pc == kc && ps < ks) { break; }
                sorted[j] = sorted[j - 1];
                j -= 1;
            }
            sorted[j] = ks;
        }

        let mut out_vecs = [VectorAddress::new(0, 0, 0, 0); N];
        let mut out_comm = [0u8; N];
        let copy_len     = node_count.min(N);
        for i in 0..copy_len {
            let slot    = sorted[i];
            out_vecs[i] = snap.slot_vec[slot];
            out_comm[i] = lbl_to_comm[label[slot] as usize];
        }

        (out_vecs, out_comm, copy_len, comm_count)
    }

    /// V2.46: BFS spanning forest over the undirected projection of the live graph.
    ///
    /// Treats every directed edge as undirected (combines in-edges and out-edges)
    /// so the forest covers all live nodes regardless of edge direction.
    ///
    /// Algorithm (BFS spanning forest):
    ///   1. Iterate over live nodes in ascending slot order.
    ///   2. For each unvisited node start a new BFS tree (it becomes the root).
    ///   3. At each BFS step visit all undirected neighbors; record parent and depth.
    ///   4. Accumulate output in BFS visit order (root first, then level 1, etc.)
    ///      across all trees.
    ///
    /// Returns `(vecs, parents, depths, node_count, tree_count)`:
    ///   vecs[0..node_count]    — node vectors in BFS order
    ///   parents[0..node_count] — parent vector per node (same as vecs[i] for roots)
    ///   depths[0..node_count]  — BFS depth (0 = root)
    ///   node_count             — total live nodes packed into the arrays
    ///   tree_count             — number of BFS trees (= undirected connected components)
    ///
    /// O(V+E); no_std safe; fixed-size stack arrays only.
    pub fn graph_spanning_inner<const N: usize>(
        snap: &GraphTopologySnapshot,
    ) -> ([VectorAddress; N], [VectorAddress; N], [u8; N], usize, usize) {
        const ZERO_VEC: VectorAddress = VectorAddress::new(0, 0, 0, 0);

        let node_count = snap.node_count;

        if node_count == 0 {
            return ([ZERO_VEC; N], [ZERO_VEC; N], [0u8; N], 0, 0);
        }

        // Per-slot BFS state.
        let mut visited     = [false; MAX_NODES];
        let mut parent_slot = [0usize; MAX_NODES]; // self = root
        let mut depth_arr   = [0u8;    MAX_NODES];

        // Output slots in BFS visit order across all trees.
        let mut out_slots  = [0usize; MAX_NODES];
        let mut out_len    = 0usize;
        let mut tree_count = 0usize;

        // BFS queue — slots only.
        let mut queue = [0usize; MAX_NODES];

        // Visit each live node in ascending slot order; unvisited nodes become roots.
        for si in 0..node_count {
            let root = snap.node_slots[si];
            if visited[root] { continue; }

            tree_count          += 1;
            visited[root]        = true;
            parent_slot[root]    = root; // root is its own parent
            depth_arr[root]      = 0;

            // Reset and seed queue for this tree.
            let mut q_head = 0usize;
            let mut q_tail = 0usize;
            queue[q_tail] = root;
            q_tail += 1;

            while q_head < q_tail {
                let cur      = queue[q_head];
                q_head += 1;

                if out_len < MAX_NODES {
                    out_slots[out_len] = cur;
                    out_len += 1;
                }

                let cur_id    = snap.slot_id[cur];
                let cur_depth = depth_arr[cur];

                // Enumerate undirected neighbors (out-edges + in-edges).
                for ei in 0..MAX_EDGES {
                    if !snap.edge_live[ei] { continue; }
                    let nb_id = if snap.edge_from[ei] == cur_id {
                        snap.edge_to[ei]
                    } else if snap.edge_to[ei] == cur_id {
                        snap.edge_from[ei]
                    } else {
                        continue;
                    };

                    let nb = match snap.node_slot_by_id(nb_id) {
                        Some(s) => s,
                        None    => continue,
                    };
                    if nb == cur    { continue; } // skip self-loops
                    if visited[nb]  { continue; }

                    visited[nb]     = true;
                    parent_slot[nb] = cur;
                    depth_arr[nb]   = cur_depth.saturating_add(1);

                    if q_tail < MAX_NODES {
                        queue[q_tail] = nb;
                        q_tail += 1;
                    }
                }
            }
        }

        let mut out_vecs    = [ZERO_VEC; N];
        let mut out_parents = [ZERO_VEC; N];
        let mut out_depths  = [0u8; N];
        let copy_len = out_len.min(N);

        for i in 0..copy_len {
            let slot      = out_slots[i];
            out_vecs[i]    = snap.slot_vec[slot];
            out_parents[i] = snap.slot_vec[parent_slot[slot]];
            out_depths[i]  = depth_arr[slot];
        }

        (out_vecs, out_parents, out_depths, copy_len, tree_count)
    }

    /// V2.47: Welsh-Powell greedy graph coloring.
    ///
    /// Assigns each node a non-negative integer color such that no two adjacent
    /// nodes (connected by any directed edge, treated as undirected) share a color.
    /// Uses the Welsh-Powell heuristic: process nodes in descending total-degree
    /// order, then greedily assign the smallest available color.
    ///
    /// Returns `(vecs, colors, node_count, chromatic_number)`:
    /// - `vecs[0..node_count]`   — node vectors in descending total-degree order.
    /// - `colors[0..node_count]` — color assignment (0-based integer).
    /// - `node_count`            — total live nodes packed into the arrays.
    /// - `chromatic_number`      — number of distinct colors used (max color + 1).
    ///
    /// An isolated node receives color 0.  The chromatic number is a greedy
    /// upper bound on the true chromatic number (optimal only for some classes).
    ///
    /// OS analogy: colors = CPU affinity / scheduling domains — nodes sharing a
    /// domain would conflict, so coloring finds conflict-free domain partitions.
    pub fn graph_color_inner<const N: usize>(
        snap: &GraphTopologySnapshot,
    ) -> ([VectorAddress; N], [u8; N], [u8; N], usize, u8) {
        const ZERO_VEC: VectorAddress = VectorAddress::new(0, 0, 0, 0);
        const NO_COLOR: u8 = u8::MAX;

        let n = snap.node_count;
        if n == 0 {
            return ([ZERO_VEC; N], [0u8; N], [0u8; N], 0, 0);
        }

        // Step 1 — compute total (undirected) degree for each slot.
        let mut degree = [0usize; MAX_NODES];
        for ei in 0..MAX_EDGES {
            if !snap.edge_live[ei] { continue; }
            // Find the slot index for from / to node ids.
            if let Some(from_s) = snap.node_slot_by_id(snap.edge_from[ei]) {
                if degree[from_s] < usize::MAX { degree[from_s] += 1; }
            }
            if let Some(to_s) = snap.node_slot_by_id(snap.edge_to[ei]) {
                if snap.edge_from[ei] != snap.edge_to[ei] {
                    // avoid double-counting self-loops
                    if degree[to_s] < usize::MAX { degree[to_s] += 1; }
                }
            }
        }

        // Step 2 — build order array: slots sorted by descending degree (stable).
        let mut order = [0usize; MAX_NODES];
        for (i, si) in order.iter_mut().enumerate().take(n) {
            *si = snap.node_slots[i];
        }
        // Insertion sort (n ≤ 128, so O(n²) is fine).
        for i in 1..n {
            let key = order[i];
            let mut j = i;
            while j > 0 && degree[order[j - 1]] < degree[key] {
                order[j] = order[j - 1];
                j -= 1;
            }
            order[j] = key;
        }

        // Step 3 — greedy coloring in sorted order.
        let mut color_slot = [NO_COLOR; MAX_NODES];
        let mut max_color  = 0u8;

        // Scratch buffer: for each candidate color, is it forbidden at this node?
        let mut forbidden = [false; 256];

        for oi in 0..n {
            let cur = order[oi];
            let cur_id = snap.slot_id[cur];

            // Mark colors used by undirected neighbors that are already colored.
            // Reset forbidden to all-false first (only mark what we need).
            let mut max_forbidden = 0usize;
            for ei in 0..MAX_EDGES {
                if !snap.edge_live[ei] { continue; }
                let nb_id = if snap.edge_from[ei] == cur_id {
                    snap.edge_to[ei]
                } else if snap.edge_to[ei] == cur_id {
                    snap.edge_from[ei]
                } else {
                    continue;
                };
                if nb_id == cur_id { continue; } // self-loop
                if let Some(nb_s) = snap.node_slot_by_id(nb_id) {
                    let c = color_slot[nb_s];
                    if c != NO_COLOR {
                        let ci = c as usize;
                        forbidden[ci] = true;
                        if ci + 1 > max_forbidden { max_forbidden = ci + 1; }
                    }
                }
            }

            // Pick smallest non-forbidden color.
            let assigned = (0..=255u8)
                .find(|&c| !forbidden[c as usize])
                .unwrap_or(0);
            color_slot[cur] = assigned;
            if assigned > max_color { max_color = assigned; }

            // Clear forbidden flags we set (avoid memset of 256 bytes each iter).
            for ci in 0..max_forbidden {
                forbidden[ci] = false;
            }
        }

        let chromatic = if n == 0 { 0u8 } else { max_color + 1 };

        // Step 4 — pack output in sorted order.
        let copy_len = n.min(N);
        let mut out_vecs    = [ZERO_VEC; N];
        let mut out_colors  = [0u8; N];
        let mut out_degrees = [0u8; N];
        for i in 0..copy_len {
            let slot        = order[i];
            out_vecs[i]     = snap.slot_vec[slot];
            out_colors[i]   = color_slot[slot];
            out_degrees[i]  = degree[slot].min(u8::MAX as usize) as u8;
        }

        (out_vecs, out_colors, out_degrees, copy_len, chromatic)
    }

    /// V2.48: Prim's algorithm — Minimum Spanning Forest over the undirected
    /// projection of the live kernel graph.
    ///
    /// Each directed edge is treated as undirected with weight `edge.spec.weight`
    /// (default 1.0 for edges registered without an explicit weight).
    /// Disconnected components each get their own MST root (spanning forest).
    ///
    /// Returns `(vecs, parents, weights, node_count, total_mst_w)`:
    /// - `vecs[0..node_count]`    — nodes in Prim visit order.
    /// - `parents[0..node_count]` — parent vector (self for roots).
    /// - `weights[0..node_count]` — edge weight to parent × 1000 as u32 (0 for roots).
    /// - `node_count`             — total live nodes.
    /// - `total_mst_w`            — sum of all MST edge weights × 1000 as u32.
    ///
    /// OS analogy: MST = minimum-cost signal routing backbone — the set of edges
    /// that keeps all kernel sub-systems connected at the lowest total bandwidth cost.
    pub fn graph_mst_inner<const N: usize>(
        snap: &GraphTopologySnapshot,
    ) -> ([VectorAddress; N], [VectorAddress; N], [u32; N], usize, u32) {
        const ZERO_VEC: VectorAddress = VectorAddress::new(0, 0, 0, 0);
        const INF:      f32           = f32::MAX;

        let n = snap.node_count;
        if n == 0 {
            return ([ZERO_VEC; N], [ZERO_VEC; N], [0u32; N], 0, 0);
        }

        // Prim's: key[s] = minimum edge weight connecting slot s to the MST.
        let mut in_mst      = [false;    MAX_NODES];
        let mut key         = [INF;      MAX_NODES];
        let mut parent_slot = [usize::MAX; MAX_NODES];

        // Output in visit order.
        let mut out_slots  = [0usize; MAX_NODES];
        let mut out_key    = [0.0f32; MAX_NODES];
        let mut emit_count = 0usize;

        let mut remaining = n;

        while remaining > 0 {
            // Find an unvisited node with the minimum key (could be INF = new component root).
            let mut u = usize::MAX;
            let mut u_key = INF;
            for si in 0..n {
                let s = snap.node_slots[si];
                if !in_mst[s] && key[s] <= u_key {
                    // Prefer nodes with smaller slot index to break ties deterministically.
                    if key[s] < u_key || (key[s] == u_key && (u == usize::MAX || s < u)) {
                        u = s;
                        u_key = key[s];
                    }
                }
            }
            if u == usize::MAX { break; }

            // If this node has no parent yet, it is a component root — initialize its key.
            if parent_slot[u] == usize::MAX {
                parent_slot[u] = u; // root: parent = self
                key[u] = 0.0;
                u_key  = 0.0;
            }

            in_mst[u] = true;
            if emit_count < N {
                out_slots[emit_count] = u;
                out_key[emit_count]   = u_key;
                emit_count += 1;
            }
            remaining -= 1;

            // Relax neighbors of u (undirected projection).
            let u_id = snap.slot_id[u];
            for ei in 0..MAX_EDGES {
                if !snap.edge_live[ei] { continue; }
                // Determine if edge connects u to some neighbor v (undirected).
                let nb_id = if snap.edge_from[ei] == u_id {
                    snap.edge_to[ei]
                } else if snap.edge_to[ei] == u_id {
                    snap.edge_from[ei]
                } else {
                    continue;
                };
                if nb_id == u_id { continue; } // skip self-loops
                let v = match snap.node_slot_by_id(nb_id) {
                    Some(s) => s,
                    None    => continue,
                };
                if in_mst[v] { continue; }
                let w = snap.edge_weight[ei];
                if w < key[v] {
                    key[v]         = w;
                    parent_slot[v] = u;
                }
            }
        }

        // Build output arrays.
        let copy_len = emit_count.min(N);
        let mut out_vecs    = [ZERO_VEC; N];
        let mut out_parents = [ZERO_VEC; N];
        let mut out_weights = [0u32; N];
        let mut total_w_f   = 0.0f32;

        for i in 0..copy_len {
            let s = out_slots[i];
            out_vecs[i] = snap.slot_vec[s];
            let ps = parent_slot[s];
            out_parents[i] = if ps == usize::MAX { snap.slot_vec[s] } else { snap.slot_vec[ps] };
            let w = out_key[i];
            let w_u32 = if w >= INF { 0 } else { (w * 1000.0) as u32 };
            out_weights[i] = w_u32;
            if i > 0 {
                // Only add edge weights (roots contribute 0).
                total_w_f += w;
            }
        }

        let total_mst_w = if total_w_f >= INF { 0 } else { (total_w_f * 1000.0) as u32 };
        (out_vecs, out_parents, out_weights, copy_len, total_mst_w)
    }

    /// V2.50: Maximum network flow via Edmonds-Karp (BFS Ford-Fulkerson).
    ///
    /// Computes the maximum flow from `source` to `sink` over the **directed**
    /// kernel graph, treating `edge_weight` as edge capacity.  Uses BFS to
    /// find shortest augmenting paths in the residual graph (Edmonds-Karp,
    /// O(V × E²)).
    ///
    /// Returns `(vecs, out_flow, in_flow, node_count, max_flow)`:
    /// - `vecs[0..node_count]`      — all live nodes; source first, sink second.
    /// - `out_flow[0..node_count]`  — per-node total outgoing flow × 1000.
    /// - `in_flow[0..node_count]`   — per-node total incoming flow × 1000.
    /// - `node_count`               — total live nodes.
    /// - `max_flow`                 — maximum flow × 1000 as u32.
    ///
    /// Returns max_flow=0 when source or sink are not found, or source==sink.
    ///
    /// OS analogy: `tc -s qdisc show` bandwidth accounting — the maximum
    /// throughput between two kernel sub-systems given edge capacity limits.
    pub fn graph_flow_inner<const N: usize>(
        snap: &GraphTopologySnapshot,
        source: VectorAddress,
        sink:   VectorAddress,
    ) -> ([VectorAddress; N], [u32; N], [u32; N], usize, u32) {
        const ZERO_VEC: VectorAddress = VectorAddress::new(0, 0, 0, 0);

        let n = snap.node_count;
        if n == 0 {
            return ([ZERO_VEC; N], [0u32; N], [0u32; N], 0, 0);
        }

        // Find source slot.
        let src_slot = {
            let mut found = usize::MAX;
            for si in 0..n {
                let s = snap.node_slots[si];
                if snap.slot_vec[s] == source { found = s; break; }
            }
            found
        };
        // Find sink slot.
        let snk_slot = {
            let mut found = usize::MAX;
            for si in 0..n {
                let s = snap.node_slots[si];
                if snap.slot_vec[s] == sink { found = s; break; }
            }
            found
        };

        let copy_len = n.min(N);

        // Degenerate: missing or identical endpoints → zero flow.
        if src_slot == usize::MAX || snk_slot == usize::MAX || src_slot == snk_slot {
            let mut out_vecs = [ZERO_VEC; N];
            for si in 0..copy_len {
                out_vecs[si] = snap.slot_vec[snap.node_slots[si]];
            }
            return (out_vecs, [0u32; N], [0u32; N], copy_len, 0);
        }

        // Edmonds-Karp: BFS augmenting paths in the residual graph.
        // flow[ei] = current flow on forward edge ei (initially 0).
        let mut edge_flow = [0.0f32; MAX_EDGES];
        let mut total_flow = 0.0f32;

        loop {
            // BFS from src_slot to snk_slot through residual capacity.
            let mut pred      = [usize::MAX; MAX_NODES]; // predecessor node slot
            let mut pred_edge = [usize::MAX; MAX_NODES]; // edge index used
            let mut pred_fwd  = [false;      MAX_NODES]; // true=forward, false=backward
            let mut visited   = [false;      MAX_NODES];
            let mut queue     = [0usize;     MAX_NODES];
            let mut q_head    = 0usize;
            let mut q_tail    = 0usize;

            visited[src_slot] = true;
            queue[q_tail] = src_slot;
            q_tail += 1;

            'bfs: while q_head < q_tail {
                let u    = queue[q_head];
                q_head  += 1;
                let u_id = snap.slot_id[u];

                // Forward edges: residual = capacity - flow.
                for ei in 0..MAX_EDGES {
                    if !snap.edge_live[ei] { continue; }
                    if snap.edge_from[ei] != u_id { continue; }
                    let residual = snap.edge_weight[ei] - edge_flow[ei];
                    if residual <= 1e-9 { continue; }
                    let v_id = snap.edge_to[ei];
                    let v = match snap.node_slot_by_id(v_id) { Some(s) => s, None => continue };
                    if visited[v] { continue; }
                    visited[v]   = true;
                    pred[v]      = u;
                    pred_edge[v] = ei;
                    pred_fwd[v]  = true;
                    if v == snk_slot { break 'bfs; }
                    if q_tail < MAX_NODES { queue[q_tail] = v; q_tail += 1; }
                }

                // Backward edges: residual = existing flow (cancel it).
                for ei in 0..MAX_EDGES {
                    if !snap.edge_live[ei] { continue; }
                    if snap.edge_to[ei] != u_id { continue; }
                    if edge_flow[ei] <= 1e-9 { continue; }
                    let v_id = snap.edge_from[ei];
                    let v = match snap.node_slot_by_id(v_id) { Some(s) => s, None => continue };
                    if visited[v] { continue; }
                    visited[v]   = true;
                    pred[v]      = u;
                    pred_edge[v] = ei;
                    pred_fwd[v]  = false;
                    if v == snk_slot { break 'bfs; }
                    if q_tail < MAX_NODES { queue[q_tail] = v; q_tail += 1; }
                }
            }

            if !visited[snk_slot] { break; } // No augmenting path — max-flow reached.

            // Find bottleneck: minimum residual capacity along the path.
            let mut bottleneck = f32::MAX;
            let mut cur = snk_slot;
            while cur != src_slot {
                let ei  = pred_edge[cur];
                let fwd = pred_fwd[cur];
                let res = if fwd {
                    snap.edge_weight[ei] - edge_flow[ei]
                } else {
                    edge_flow[ei]
                };
                if res < bottleneck { bottleneck = res; }
                cur = pred[cur];
            }

            if bottleneck <= 1e-9 { break; }

            // Augment flow along the path.
            total_flow += bottleneck;
            cur = snk_slot;
            while cur != src_slot {
                let ei  = pred_edge[cur];
                let fwd = pred_fwd[cur];
                if fwd { edge_flow[ei] += bottleneck; } else { edge_flow[ei] -= bottleneck; }
                cur = pred[cur];
            }
        }

        // Tally per-node inflow and outflow from the final flow assignment.
        let mut node_out = [0.0f32; MAX_NODES];
        let mut node_in  = [0.0f32; MAX_NODES];
        for ei in 0..MAX_EDGES {
            if !snap.edge_live[ei] { continue; }
            let f = edge_flow[ei];
            if f <= 1e-9 { continue; }
            let from_id = snap.edge_from[ei];
            let to_id   = snap.edge_to[ei];
            if let Some(fs) = snap.node_slot_by_id(from_id) { node_out[fs] += f; }
            if let Some(ts) = snap.node_slot_by_id(to_id)   { node_in[ts]  += f; }
        }

        // Pack output: source first, sink second, remaining in slot order.
        let mut out_vecs = [ZERO_VEC; N];
        let mut out_out  = [0u32; N];
        let mut out_in   = [0u32; N];
        let mut idx = 0usize;

        if idx < copy_len {
            out_vecs[idx] = snap.slot_vec[src_slot];
            out_out[idx]  = (node_out[src_slot] * 1000.0) as u32;
            out_in[idx]   = (node_in[src_slot]  * 1000.0) as u32;
            idx += 1;
        }
        if idx < copy_len {
            out_vecs[idx] = snap.slot_vec[snk_slot];
            out_out[idx]  = (node_out[snk_slot] * 1000.0) as u32;
            out_in[idx]   = (node_in[snk_slot]  * 1000.0) as u32;
            idx += 1;
        }
        for si in 0..n {
            if idx >= copy_len { break; }
            let s = snap.node_slots[si];
            if s == src_slot || s == snk_slot { continue; }
            out_vecs[idx] = snap.slot_vec[s];
            out_out[idx]  = (node_out[s] * 1000.0) as u32;
            out_in[idx]   = (node_in[s]  * 1000.0) as u32;
            idx += 1;
        }

        let max_flow_u32 = (total_flow * 1000.0) as u32;
        (out_vecs, out_out, out_in, copy_len, max_flow_u32)
    }

    /// V2.52: Random walk simulation over the live kernel graph.
    ///
    /// Performs `steps` random walk steps starting from a random live node.
    /// At each step the walker samples an outgoing edge proportional to its
    /// weight (uniform if all weights are zero) and moves to the target node.
    /// Dead-end nodes (no live outgoing edges) cause a teleport to a uniformly
    /// random live node (analogous to PageRank's damping restart).
    ///
    /// Returns `(vecs, visits, node_count, actual_steps, stuck_steps)`:
    /// - `vecs[0..node_count]`   — nodes sorted by visit count descending.
    /// - `visits[0..node_count]` — raw visit count for each node.
    /// - `node_count`            — total live nodes.
    /// - `actual_steps`          — steps that traversed an edge.
    /// - `stuck_steps`           — steps that hit a dead end and teleported.
    ///
    /// `sum(visits) == 1 + actual_steps + stuck_steps == 1 + steps`
    /// for any non-empty graph with steps > 0.
    pub fn graph_sim_inner<const N: usize>(
        snap: &GraphTopologySnapshot,
        steps: u32,
        seed:  u32,
    ) -> ([VectorAddress; N], [u32; N], usize, u32, u32) {
        const ZERO_VEC: VectorAddress = VectorAddress::new(0, 0, 0, 0);

        let n = snap.node_count;
        if n == 0 || steps == 0 {
            return ([ZERO_VEC; N], [0u32; N], n, 0, 0);
        }

        // xorshift32 PRNG — never zero.
        let mut rng: u32 = if seed == 0 { 0xDEAD_BEEF } else { seed };
        macro_rules! next_rng {
            () => {{
                rng ^= rng << 13;
                rng ^= rng >> 17;
                rng ^= rng << 5;
                rng
            }};
        }

        let mut raw_visits = [0u32; MAX_NODES];

        // Start at a random live node.
        let start_idx  = (next_rng!() as usize) % n;
        let mut cur_slot = snap.node_slots[start_idx];
        raw_visits[cur_slot] = raw_visits[cur_slot].saturating_add(1);

        let mut actual_steps = 0u32;
        let mut stuck_steps  = 0u32;

        for _ in 0..steps {
            let cur_id = snap.slot_id[cur_slot];

            // Collect outgoing edges (to live nodes only) and sum weights.
            let mut out_idxs  = [0usize; MAX_EDGES];
            let mut out_count = 0usize;
            let mut total_w   = 0u32;

            for ei in 0..MAX_EDGES {
                if !snap.edge_live[ei]           { continue; }
                if snap.edge_from[ei] != cur_id  { continue; }
                if snap.node_slot_by_id(snap.edge_to[ei]).is_none() { continue; }
                out_idxs[out_count] = ei;
                let w = (snap.edge_weight[ei] * 1000.0) as u32;
                total_w = total_w.saturating_add(if w == 0 { 1 } else { w });
                out_count += 1;
            }

            if out_count == 0 {
                // Dead end — teleport to a random live node.
                stuck_steps += 1;
                let restart_idx = (next_rng!() as usize) % n;
                cur_slot = snap.node_slots[restart_idx];
                raw_visits[cur_slot] = raw_visits[cur_slot].saturating_add(1);
                continue;
            }

            // Sample an edge proportional to weight.
            let pick   = next_rng!() % total_w;
            let mut cumulative = 0u32;
            let mut chosen_ei  = out_idxs[0];
            for k in 0..out_count {
                let ei = out_idxs[k];
                let w  = (snap.edge_weight[ei] * 1000.0) as u32;
                cumulative += if w == 0 { 1 } else { w };
                if cumulative > pick {
                    chosen_ei = ei;
                    break;
                }
            }

            if let Some(next_slot) = snap.node_slot_by_id(snap.edge_to[chosen_ei]) {
                cur_slot = next_slot;
                raw_visits[cur_slot] = raw_visits[cur_slot].saturating_add(1);
                actual_steps += 1;
            } else {
                stuck_steps += 1;
            }
        }

        // Pack output sorted by visits descending (insertion sort — N ≤ 128).
        let copy_len       = n.min(N);
        let mut out_vecs   = [ZERO_VEC; N];
        let mut out_visits = [0u32; N];

        for i in 0..copy_len {
            let s = snap.node_slots[i];
            out_vecs[i]   = snap.slot_vec[s];
            out_visits[i] = raw_visits[s];
        }
        for i in 1..copy_len {
            let mut j = i;
            while j > 0 && out_visits[j - 1] < out_visits[j] {
                out_vecs.swap(j - 1, j);
                out_visits.swap(j - 1, j);
                j -= 1;
            }
        }

        (out_vecs, out_visits, n, actual_steps, stuck_steps)
    }

    /// V2.53: Weighted betweenness centrality via all-pairs Dijkstra (Brandes).
    ///
    /// Like `graph_centrality` (V2.39, unweighted BFS Brandes) but uses
    /// `edge.spec.weight` to find minimum-weight paths via Dijkstra:
    ///   WBC[v] = Σ_{s≠v≠t} σ_w(s,t,v) / σ_w(s,t)
    /// where σ_w(s,t) counts shortest-weight directed paths from s to t.
    ///
    /// Diverges from unweighted betweenness when indirect low-weight paths are
    /// shorter by weight than direct high-weight edges.  Uniform-weight graphs
    /// give identical results to `graph_centrality`.
    ///
    /// Algorithm: O(V² × (V+E)) — one O(V²) Dijkstra per source, no heap.
    /// Output sorted descending; wbc[i] = raw_scaled / 1_000_000.
    pub fn graph_between_inner<const N: usize>(&self) -> ([VectorAddress; N], [u32; N], usize) {
        const SCALE: u64 = 1_000_000;
        const EPS:   f32 = 1e-6;

        // Compact list of live node slots.
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        // Per-slot weighted betweenness accumulator.
        let mut bc_scaled = [0u64; MAX_NODES];

        // ── Brandes + Dijkstra — one pass per source ─────────────────────────
        for si in 0..node_count {
            let s = node_slots[si];

            // Dijkstra state.
            let mut dist    = [f32::MAX; MAX_NODES];
            let mut sigma   = [0u64;     MAX_NODES];
            let mut visited = [false;    MAX_NODES];
            let mut stk     = [0usize;   MAX_NODES]; // extraction order (non-decr dist)
            let mut stk_len = 0usize;

            dist[s]  = 0.0;
            sigma[s] = 1;

            for _ in 0..node_count {
                // Pick unvisited node with minimum distance (O(V²) Dijkstra).
                let mut u     = usize::MAX;
                let mut u_dst = f32::MAX;
                for ni in 0..node_count {
                    let sl = node_slots[ni];
                    if !visited[sl] && dist[sl] < u_dst {
                        u     = sl;
                        u_dst = dist[sl];
                    }
                }
                if u == usize::MAX || u_dst >= f32::MAX { break; }
                visited[u] = true;

                // Record extraction order for back-propagation.
                if stk_len < MAX_NODES {
                    stk[stk_len] = u;
                    stk_len += 1;
                }

                let u_id = match self.nodes[u] {
                    Some(r) => r.spec.node_id,
                    None    => continue,
                };

                // Relax directed out-edges from u.
                for ei in 0..MAX_EDGES {
                    let edge = match self.edges[ei] {
                        Some(e) => e,
                        None    => continue,
                    };
                    if edge.spec.from_node != u_id { continue; }
                    let v = match self.node_slot_by_id(edge.spec.to_node) {
                        Some(sl) => sl,
                        None     => continue,
                    };
                    if v == u { continue; } // skip self-loops
                    let w  = edge.spec.weight.max(0.0);
                    let nd = u_dst + w;
                    if nd < dist[v] - EPS {
                        // Strictly shorter: replace path count.
                        dist[v]  = nd;
                        sigma[v] = sigma[u];
                    } else if (nd - dist[v]).abs() <= EPS && dist[v] < f32::MAX {
                        // Equal-weight path: accumulate path count.
                        sigma[v] = sigma[v].saturating_add(sigma[u]);
                    }
                }
            }

            // ── Back-propagation (reverse extraction order) ───────────────────
            let mut delta = [0u64; MAX_NODES];
            for bi in (0..stk_len).rev() {
                let w = stk[bi];
                if w == s || sigma[w] == 0 { continue; }

                let w_id = match self.nodes[w] {
                    Some(r) => r.spec.node_id,
                    None    => continue,
                };

                // Find in-edges of w; v is a predecessor iff dist[v]+weight ≈ dist[w].
                for ei in 0..MAX_EDGES {
                    let edge = match self.edges[ei] {
                        Some(e) => e,
                        None    => continue,
                    };
                    if edge.spec.to_node != w_id { continue; }
                    let v = match self.node_slot_by_id(edge.spec.from_node) {
                        Some(sl) => sl,
                        None     => continue,
                    };
                    if sigma[v] == 0 { continue; }
                    if dist[v] >= f32::MAX { continue; }
                    let ew = edge.spec.weight.max(0.0);
                    if (dist[v] + ew - dist[w]).abs() > EPS { continue; }

                    // δ[v] += σ[v] × (SCALE + δ[w]) / σ[w]
                    let contribution = sigma[v]
                        .saturating_mul(SCALE.saturating_add(delta[w]))
                        / sigma[w];
                    delta[v] = delta[v].saturating_add(contribution);
                }

                bc_scaled[w] = bc_scaled[w].saturating_add(delta[w]);
            }
        }

        // ── Sort node_slots by descending WBC (insertion sort) ────────────────
        let mut sorted = node_slots;
        for i in 1..node_count {
            let key_slot = sorted[i];
            let key_bc   = bc_scaled[key_slot];
            let mut j    = i;
            while j > 0 && bc_scaled[sorted[j - 1]] < key_bc {
                sorted[j] = sorted[j - 1];
                j -= 1;
            }
            sorted[j] = key_slot;
        }

        // ── Pack output ───────────────────────────────────────────────────────
        let copy_len = node_count.min(N);
        let mut out_vecs = [VectorAddress::new(0, 0, 0, 0); N];
        let mut out_bc   = [0u32; N];
        for i in 0..copy_len {
            let slot    = sorted[i];
            out_vecs[i] = self.nodes[slot].map(|r| r.vector).unwrap_or(VectorAddress::new(0, 0, 0, 0));
            out_bc[i]   = (bc_scaled[slot] / SCALE) as u32;
        }
        (out_vecs, out_bc, copy_len)
    }

    /// V2.54: Attractor set detection over the **directed** kernel graph.
    ///
    /// An **attractor** (bottom SCC / sink SCC) is a strongly-connected component
    /// from which no directed edge leaves to any node outside that component.
    /// Once control/signal flow enters an attractor it can never escape.
    ///
    /// Every finite directed graph has at least one attractor SCC.
    /// Isolated nodes and self-loop-only nodes are trivial attractor SCCs.
    ///
    /// Node roles (stored in `roles[i]`, returned u8):
    ///   0 = **attractor** — member of a bottom SCC; no condensation out-edges.
    ///   1 = **drain**     — not in a bottom SCC but has a direct condensation
    ///                        edge to at least one attractor SCC.
    ///   2 = **transient** — has outgoing condensation edges, but none lead
    ///                        directly to an attractor SCC (must traverse one or
    ///                        more drain SCCs to reach stability).
    ///
    /// Output is packed in role order (0 then 1 then 2); within each tier
    /// nodes appear in stable slot order.
    ///
    /// Returns `(vecs, roles, total, attractor_count)`:
    /// - `vecs[0..total]`  — all live node vectors in role-sorted order.
    /// - `roles[0..total]` — role (0/1/2) for each node.
    /// - `total`           — number of live nodes.
    /// - `attractor_count` — number of nodes with role=0 (in bottom SCCs).
    ///
    /// Algorithm: Kosaraju two-pass DFS for SCC (O(V+E)), then two edge-scan
    /// passes to classify SCCs in the condensation DAG.  O(V+E) total.
    pub fn graph_attractor_inner<const N: usize>(&self) -> ([VectorAddress; N], [u8; N], usize, usize) {
        const UNSET: u16 = u16::MAX;
        const ZERO_VEC: VectorAddress = VectorAddress::new(0, 0, 0, 0);

        // Compact list of live node slots.
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        if node_count == 0 {
            return ([ZERO_VEC; N], [0u8; N], 0, 0);
        }

        // ── Phase 1: forward DFS → finish-order stack ─────────────────────────
        let mut visited:      [bool;          MAX_NODES] = [false; MAX_NODES];
        let mut finish_stack: [usize;         MAX_NODES] = [0;     MAX_NODES];
        let mut finish_len = 0usize;
        let mut dfs_stack:  [(usize, usize);  MAX_NODES] = [(0, 0); MAX_NODES];

        for ki in 0..node_count {
            let start_slot = node_slots[ki];
            if visited[start_slot] { continue; }
            visited[start_slot] = true;
            dfs_stack[0] = (start_slot, 0);
            let mut stack_top = 1usize;

            while stack_top > 0 {
                let fi = stack_top - 1;
                let (cur_slot, scan_start) = dfs_stack[fi];
                let cur_id = match self.nodes[cur_slot] {
                    Some(r) => r.spec.node_id,
                    None    => { stack_top -= 1; continue; }
                };
                let mut pushed = false;
                let mut ei = scan_start;
                while ei < MAX_EDGES {
                    let edge = match self.edges[ei] { Some(e) => e, None => { ei += 1; continue; } };
                    if edge.spec.from_node != cur_id { ei += 1; continue; }
                    dfs_stack[fi].1 = ei + 1;
                    let nbr_slot = match self.node_slot_by_id(edge.spec.to_node) {
                        Some(s) => s, None => { ei += 1; continue; }
                    };
                    if nbr_slot == cur_slot { ei += 1; continue; } // self-loop
                    if !visited[nbr_slot] {
                        visited[nbr_slot] = true;
                        dfs_stack[stack_top] = (nbr_slot, 0);
                        stack_top += 1;
                        pushed = true;
                        break;
                    }
                    ei += 1;
                }
                if !pushed {
                    if finish_len < MAX_NODES { finish_stack[finish_len] = cur_slot; finish_len += 1; }
                    stack_top -= 1;
                }
            }
        }

        // ── Phase 2: transposed DFS in reverse finish order → SCC IDs ─────────
        let mut scc_id: [u16; MAX_NODES] = [UNSET; MAX_NODES];
        let mut scc_count = 0usize;

        for fi in (0..finish_len).rev() {
            let start_slot = finish_stack[fi];
            if scc_id[start_slot] != UNSET { continue; }
            let comp = scc_count as u16;
            scc_id[start_slot] = comp;
            dfs_stack[0] = (start_slot, 0);
            let mut stack_top = 1usize;

            while stack_top > 0 {
                let frame = stack_top - 1;
                let (cur_slot, scan_start) = dfs_stack[frame];
                let cur_id = match self.nodes[cur_slot] {
                    Some(r) => r.spec.node_id,
                    None    => { stack_top -= 1; continue; }
                };
                let mut pushed = false;
                let mut ei = scan_start;
                while ei < MAX_EDGES {
                    let edge = match self.edges[ei] { Some(e) => e, None => { ei += 1; continue; } };
                    if edge.spec.to_node != cur_id { ei += 1; continue; } // transposed
                    dfs_stack[frame].1 = ei + 1;
                    let nbr_slot = match self.node_slot_by_id(edge.spec.from_node) {
                        Some(s) => s, None => { ei += 1; continue; }
                    };
                    if nbr_slot == cur_slot { ei += 1; continue; }
                    if scc_id[nbr_slot] == UNSET {
                        scc_id[nbr_slot] = comp;
                        dfs_stack[stack_top] = (nbr_slot, 0);
                        stack_top += 1;
                        pushed = true;
                        break;
                    }
                    ei += 1;
                }
                if !pushed { stack_top -= 1; }
            }
            scc_count += 1;
        }

        // ── Phase 3a: scan condensation — find SCCs with outgoing edges ────────
        // scc_has_out[c] = true iff SCC c has a condensation edge to another SCC.
        let mut scc_has_out    = [false; MAX_NODES];
        // scc_adj_attract[c] = true iff SCC c has a direct condensation edge
        // to an attractor SCC (role=1 means drain).
        let mut scc_adj_attract = [false; MAX_NODES];

        for ei in 0..MAX_EDGES {
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            let from_slot = match self.node_slot_by_id(edge.spec.from_node) { Some(s) => s, None => continue };
            let to_slot   = match self.node_slot_by_id(edge.spec.to_node)   { Some(s) => s, None => continue };
            if from_slot == to_slot { continue; } // self-loop: no condensation edge
            let sf = scc_id[from_slot];
            let st = scc_id[to_slot];
            if sf == UNSET || st == UNSET || sf == st { continue; }
            scc_has_out[sf as usize] = true;
        }

        // ── Phase 3b: scan condensation — find drains ─────────────────────────
        for ei in 0..MAX_EDGES {
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            let from_slot = match self.node_slot_by_id(edge.spec.from_node) { Some(s) => s, None => continue };
            let to_slot   = match self.node_slot_by_id(edge.spec.to_node)   { Some(s) => s, None => continue };
            if from_slot == to_slot { continue; }
            let sf = scc_id[from_slot];
            let st = scc_id[to_slot];
            if sf == UNSET || st == UNSET || sf == st { continue; }
            // If the destination SCC is an attractor (no outgoing condensation edges)
            // then the source SCC is a direct drain.
            if !scc_has_out[st as usize] {
                scc_adj_attract[sf as usize] = true;
            }
        }

        // ── Phase 4: pack output in role order (0 → 1 → 2) ───────────────────
        let mut out_vecs  = [ZERO_VEC; N];
        let mut out_roles = [0u8; N];
        let mut out_len   = 0usize;
        let mut attractor_count = 0usize;

        for role in 0u8..3 {
            for ki in 0..node_count {
                let slot = node_slots[ki];
                let sc = scc_id[slot];
                if sc == UNSET { continue; }
                let sci = sc as usize;
                let node_role: u8 = if !scc_has_out[sci] {
                    0 // attractor
                } else if scc_adj_attract[sci] {
                    1 // drain
                } else {
                    2 // transient
                };
                if node_role != role { continue; }
                if out_len < N {
                    out_vecs[out_len]  = self.nodes[slot]
                        .map(|r| r.vector)
                        .unwrap_or(ZERO_VEC);
                    out_roles[out_len] = node_role;
                    out_len += 1;
                    if node_role == 0 { attractor_count += 1; }
                }
            }
        }

        (out_vecs, out_roles, out_len, attractor_count)
    }

    /// V2.49: Dijkstra single-source shortest-path tree over the **directed**
    /// kernel graph from a given source node.
    ///
    /// Uses edge directions as-is (unlike MST/spanning which treat edges as
    /// undirected).  Edge weights come from `edge.spec.weight` (default 1.0).
    /// Nodes unreachable from the source receive distance `u32::MAX`.
    ///
    /// Returns `(vecs, parents, distances, node_count)`:
    /// - `vecs[0..node_count]`     — all live nodes; source is first.
    /// - `parents[0..node_count]`  — parent in SPT (self for source, ZERO_VEC for unreachable).
    /// - `distances[0..node_count]`— distance × 1000 as u32 (u32::MAX = unreachable).
    /// - `node_count`              — total live nodes.
    ///
    /// If `source` does not match any live node, returns all nodes with
    /// distance u32::MAX and ZERO_VEC parents (no shortest-path tree).
    ///
    /// OS analogy: `ip route show table` with metrics — the minimum-latency
    /// directed path from a source kernel sub-system to all reachable peers.
    pub fn graph_shortest_inner<const N: usize>(
        snap: &GraphTopologySnapshot,
        source: VectorAddress,
    ) -> ([VectorAddress; N], [VectorAddress; N], [u32; N], usize) {
        const ZERO_VEC: VectorAddress = VectorAddress::new(0, 0, 0, 0);
        const INF: f32 = f32::MAX;

        let n = snap.node_count;
        if n == 0 {
            return ([ZERO_VEC; N], [ZERO_VEC; N], [u32::MAX; N], 0);
        }

        // Find source slot.
        let src_slot = {
            let mut found = usize::MAX;
            for si in 0..n {
                let s = snap.node_slots[si];
                if snap.slot_vec[s] == source {
                    found = s;
                    break;
                }
            }
            found
        };

        // Dijkstra state: directed relaxation (only follow out-edges from u).
        let mut visited = [false; MAX_NODES];
        let mut dist    = [INF;   MAX_NODES];
        let mut parent  = [usize::MAX; MAX_NODES];

        if src_slot != usize::MAX {
            dist[src_slot]   = 0.0;
            parent[src_slot] = src_slot;
        }

        for _ in 0..n {
            // Pick unvisited node with minimum distance.
            let mut u = usize::MAX;
            let mut u_dist = INF;
            for si in 0..n {
                let s = snap.node_slots[si];
                if !visited[s] && dist[s] < u_dist {
                    u      = s;
                    u_dist = dist[s];
                }
            }
            if u == usize::MAX || u_dist >= INF { break; } // remaining unreachable
            visited[u] = true;

            // Relax directed out-edges from u only.
            let u_id = snap.slot_id[u];
            for ei in 0..MAX_EDGES {
                if !snap.edge_live[ei] { continue; }
                if snap.edge_from[ei] != u_id { continue; }
                let nb_id = snap.edge_to[ei];
                if nb_id == u_id { continue; } // self-loop
                let v = match snap.node_slot_by_id(nb_id) {
                    Some(s) => s,
                    None    => continue,
                };
                if visited[v] { continue; }
                let w = snap.edge_weight[ei];
                let new_d = u_dist + w;
                if new_d < dist[v] {
                    dist[v]   = new_d;
                    parent[v] = u;
                }
            }
        }

        // Pack output: source first, then all other live nodes in slot order.
        let copy_len = n.min(N);
        let mut out_vecs    = [ZERO_VEC; N];
        let mut out_parents = [ZERO_VEC; N];
        let mut out_dists   = [u32::MAX; N];

        let mut idx = 0usize;
        // Source goes first if found.
        if src_slot != usize::MAX && idx < copy_len {
            out_vecs[idx]    = snap.slot_vec[src_slot];
            out_parents[idx] = snap.slot_vec[src_slot];
            out_dists[idx]   = 0;
            idx += 1;
        }
        for si in 0..n {
            if idx >= copy_len { break; }
            let s = snap.node_slots[si];
            if s == src_slot { continue; }
            out_vecs[idx] = snap.slot_vec[s];
            if parent[s] != usize::MAX {
                out_parents[idx] = snap.slot_vec[parent[s]];
            }
            out_dists[idx] = if dist[s] >= INF {
                u32::MAX
            } else {
                (dist[s] * 1000.0) as u32
            };
            idx += 1;
        }

        (out_vecs, out_parents, out_dists, copy_len)
    }

    /// V2.33: Topological sort via Kahn's BFS algorithm (in-degree queue).
    ///
    /// Returns `(order, length, is_dag)`:
    ///   - `order[0..length]` is the topological ordering of live nodes.
    ///   - `is_dag` is `true` when the sort covers all nodes (no cycles).
    ///   - When `is_dag` is `false` (`length < node_count`) cycles prevent a
    ///     complete ordering; the partial prefix covers the nodes that CAN be
    ///     sorted before the cyclic component is encountered.
    ///
    /// Self-loops are excluded from the in-degree computation so they do not
    /// stall the queue — their host node is still emitted in dependency order.
    /// O(V+E), no_std safe, fixed stack arrays only.
    pub fn graph_toposort_inner<const N: usize>(&self) -> ([VectorAddress; N], usize, bool) {
        // Collect live node slots into a compact list.
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        // Compute in-degree for each slot (excluding self-loops).
        let mut in_degree = [0u16; MAX_NODES];
        for ei in 0..MAX_EDGES {
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            let from_slot = match self.node_slot_by_id(edge.spec.from_node) { Some(s) => s, None => continue };
            let to_slot   = match self.node_slot_by_id(edge.spec.to_node)   { Some(s) => s, None => continue };
            if from_slot != to_slot {
                in_degree[to_slot] = in_degree[to_slot].saturating_add(1);
            }
        }

        // Seed the BFS queue with all in-degree-0 nodes.
        let mut queue   = [0usize; MAX_NODES];
        let mut q_head  = 0usize;
        let mut q_tail  = 0usize;
        for k in 0..node_count {
            let s = node_slots[k];
            if in_degree[s] == 0 {
                queue[q_tail] = s;
                q_tail += 1;
            }
        }

        // BFS — emit each zero-in-degree node and decrement its successors.
        let mut out     = [VectorAddress::new(0, 0, 0, 0); N];
        let mut out_len = 0usize;

        while q_head < q_tail {
            let cur_slot = queue[q_head];
            q_head += 1;

            if out_len < N {
                out[out_len] = self.nodes[cur_slot]
                    .map(|r| r.vector)
                    .unwrap_or(VectorAddress::new(0, 0, 0, 0));
                out_len += 1;
            }

            let cur_node_id = match self.nodes[cur_slot] { Some(r) => r.spec.node_id, None => continue };

            for ei in 0..MAX_EDGES {
                let edge = match self.edges[ei] { Some(e) => e, None => continue };
                if edge.spec.from_node != cur_node_id { continue; }
                let nbr_slot = match self.node_slot_by_id(edge.spec.to_node) { Some(s) => s, None => continue };
                if nbr_slot == cur_slot { continue; } // skip self-loops
                if in_degree[nbr_slot] > 0 {
                    in_degree[nbr_slot] -= 1;
                    if in_degree[nbr_slot] == 0 {
                        if q_tail < MAX_NODES {
                            queue[q_tail] = nbr_slot;
                            q_tail += 1;
                        }
                    }
                }
            }
        }

        let is_dag = out_len == node_count;
        (out, out_len, is_dag)
    }

    /// V2.34: Strongly Connected Components via Kosaraju's two-pass DFS.
    ///
    /// Returns `(nodes, labels, total, scc_count)`:
    ///   - `nodes[0..total]` — all live nodes packed in SCC order (SCC 0 first,
    ///     then SCC 1, …).
    ///   - `labels[0..total]` — SCC index for the corresponding node (monotone
    ///     non-decreasing, so label boundaries mark component splits).
    ///   - `total` — number of live nodes.
    ///   - `scc_count` — number of distinct strongly-connected components.
    ///
    /// An SCC with > 1 node is a true cycle in the directed graph.  An SCC with
    /// exactly 1 node is either isolated or connected only via DAG edges.
    /// When `scc_count == total` the graph has no directed cycles (it is a DAG).
    ///
    /// Self-loops do not merge an SCC with another — a single node with a
    /// self-loop forms its own SCC of size 1.
    ///
    /// O(V+E), no_std safe, fixed stack arrays only.  N must be ≥ total live
    /// nodes for complete output; results are silently truncated otherwise.
    pub fn graph_scc_inner<const N: usize>(&self) -> ([VectorAddress; N], [u8; N], usize, usize) {
        const UNSET: u16 = u16::MAX;

        // Compact list of live node slots.
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        // ── Phase 1: forward DFS → finish-order stack ─────────────────────────
        let mut visited      = [false; MAX_NODES];
        let mut finish_stack = [0usize; MAX_NODES]; // slots in finish order (earliest first)
        let mut finish_len   = 0usize;

        // Explicit DFS stack: (slot, next_edge_index_to_scan)
        let mut dfs_stack: [(usize, usize); MAX_NODES] = [(0, 0); MAX_NODES];

        for ki in 0..node_count {
            let start_slot = node_slots[ki];
            if visited[start_slot] { continue; }

            visited[start_slot] = true;
            dfs_stack[0] = (start_slot, 0);
            let mut stack_top = 1usize;

            while stack_top > 0 {
                let fi = stack_top - 1;
                let (cur_slot, scan_start) = dfs_stack[fi];

                let cur_id = match self.nodes[cur_slot] {
                    Some(r) => r.spec.node_id,
                    None => { stack_top -= 1; continue; }
                };

                let mut pushed = false;
                let mut ei = scan_start;
                while ei < MAX_EDGES {
                    let edge = match self.edges[ei] { Some(e) => e, None => { ei += 1; continue; } };
                    if edge.spec.from_node != cur_id { ei += 1; continue; }

                    dfs_stack[fi].1 = ei + 1; // save resume point

                    let nbr_slot = match self.node_slot_by_id(edge.spec.to_node) {
                        Some(s) => s, None => { ei += 1; continue; }
                    };
                    if nbr_slot == cur_slot { ei += 1; continue; } // skip self-loops

                    if !visited[nbr_slot] {
                        visited[nbr_slot] = true;
                        dfs_stack[stack_top] = (nbr_slot, 0);
                        stack_top += 1;
                        pushed = true;
                        break;
                    }
                    ei += 1;
                }

                if !pushed {
                    if finish_len < MAX_NODES { finish_stack[finish_len] = cur_slot; finish_len += 1; }
                    stack_top -= 1;
                }
            }
        }

        // ── Phase 2: transposed DFS in reverse finish order → assign SCC IDs ──
        let mut scc_id:    [u16; MAX_NODES] = [UNSET; MAX_NODES];
        let mut scc_count: usize            = 0;

        for fi in (0..finish_len).rev() {
            let start_slot = finish_stack[fi];
            if scc_id[start_slot] != UNSET { continue; }

            let comp = scc_count as u16;
            scc_id[start_slot] = comp;
            dfs_stack[0] = (start_slot, 0);
            let mut stack_top = 1usize;

            while stack_top > 0 {
                let frame = stack_top - 1;
                let (cur_slot, scan_start) = dfs_stack[frame];

                let cur_id = match self.nodes[cur_slot] {
                    Some(r) => r.spec.node_id,
                    None => { stack_top -= 1; continue; }
                };

                let mut pushed = false;
                let mut ei = scan_start;
                while ei < MAX_EDGES {
                    // Transposed graph: follow edges WHERE to_node == cur_id → move to from_node.
                    let edge = match self.edges[ei] { Some(e) => e, None => { ei += 1; continue; } };
                    if edge.spec.to_node != cur_id { ei += 1; continue; }

                    dfs_stack[frame].1 = ei + 1;

                    let nbr_slot = match self.node_slot_by_id(edge.spec.from_node) {
                        Some(s) => s, None => { ei += 1; continue; }
                    };
                    if nbr_slot == cur_slot { ei += 1; continue; } // skip self-loops

                    if scc_id[nbr_slot] == UNSET {
                        scc_id[nbr_slot] = comp;
                        dfs_stack[stack_top] = (nbr_slot, 0);
                        stack_top += 1;
                        pushed = true;
                        break;
                    }
                    ei += 1;
                }

                if !pushed { stack_top -= 1; }
            }

            scc_count += 1;
        }

        // ── Phase 3: pack output grouped by SCC ID (0, 1, 2, …) ──────────────
        let mut out_nodes  = [VectorAddress::new(0, 0, 0, 0); N];
        let mut out_labels = [0u8; N];
        let mut out_len    = 0usize;

        for scc_idx in 0..scc_count {
            for ki in 0..node_count {
                let slot = node_slots[ki];
                if scc_id[slot] as usize != scc_idx { continue; }
                if out_len < N {
                    out_nodes[out_len]  = self.nodes[slot]
                        .map(|r| r.vector)
                        .unwrap_or(VectorAddress::new(0, 0, 0, 0));
                    out_labels[out_len] = scc_idx.min(254) as u8;
                    out_len += 1;
                }
            }
        }

        (out_nodes, out_labels, out_len, scc_count)
    }

    /// V2.35: Condensation DAG of the live node graph.
    ///
    /// Runs the same Kosaraju two-pass DFS as `graph_scc_inner`, then scans
    /// all live edges to record which SCC pairs have at least one crossing edge.
    /// Returns the same `(nodes, labels, total, scc_count)` view as SCC, plus:
    /// - `adj[i]` — u128 bitmask: bit `j` set → condensation edge SCC i→SCC j.
    /// - `cond_edges` — number of distinct condensation edges.
    ///
    /// The condensation is always a DAG (by definition of SCC).
    pub fn graph_condensation_inner<const N: usize>(
        &self,
    ) -> ([VectorAddress; N], [u8; N], usize, usize, [u128; 128], usize) {
        const UNSET: u16 = u16::MAX;

        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        // Phase 1: forward DFS → finish-order stack (same as graph_scc_inner).
        let mut visited      = [false; MAX_NODES];
        let mut finish_stack = [0usize; MAX_NODES];
        let mut finish_len   = 0usize;
        let mut dfs_stack: [(usize, usize); MAX_NODES] = [(0, 0); MAX_NODES];

        for ki in 0..node_count {
            let start_slot = node_slots[ki];
            if visited[start_slot] { continue; }
            visited[start_slot] = true;
            dfs_stack[0] = (start_slot, 0);
            let mut stack_top = 1usize;
            while stack_top > 0 {
                let fi = stack_top - 1;
                let (cur_slot, scan_start) = dfs_stack[fi];
                let cur_id = match self.nodes[cur_slot] {
                    Some(r) => r.spec.node_id,
                    None => { stack_top -= 1; continue; }
                };
                let mut pushed = false;
                let mut ei = scan_start;
                while ei < MAX_EDGES {
                    let edge = match self.edges[ei] { Some(e) => e, None => { ei += 1; continue; } };
                    if edge.spec.from_node != cur_id { ei += 1; continue; }
                    dfs_stack[fi].1 = ei + 1;
                    let nbr_slot = match self.node_slot_by_id(edge.spec.to_node) {
                        Some(s) => s, None => { ei += 1; continue; }
                    };
                    if nbr_slot == cur_slot { ei += 1; continue; }
                    if !visited[nbr_slot] {
                        visited[nbr_slot] = true;
                        dfs_stack[stack_top] = (nbr_slot, 0);
                        stack_top += 1;
                        pushed = true;
                        break;
                    }
                    ei += 1;
                }
                if !pushed {
                    if finish_len < MAX_NODES { finish_stack[finish_len] = cur_slot; finish_len += 1; }
                    stack_top -= 1;
                }
            }
        }

        // Phase 2: transposed DFS in reverse finish order → assign SCC IDs.
        let mut scc_id: [u16; MAX_NODES] = [UNSET; MAX_NODES];
        let mut scc_count: usize = 0;

        for fi in (0..finish_len).rev() {
            let start_slot = finish_stack[fi];
            if scc_id[start_slot] != UNSET { continue; }
            let comp = scc_count as u16;
            scc_id[start_slot] = comp;
            dfs_stack[0] = (start_slot, 0);
            let mut stack_top = 1usize;
            while stack_top > 0 {
                let frame = stack_top - 1;
                let (cur_slot, scan_start) = dfs_stack[frame];
                let cur_id = match self.nodes[cur_slot] {
                    Some(r) => r.spec.node_id,
                    None => { stack_top -= 1; continue; }
                };
                let mut pushed = false;
                let mut ei = scan_start;
                while ei < MAX_EDGES {
                    let edge = match self.edges[ei] { Some(e) => e, None => { ei += 1; continue; } };
                    if edge.spec.to_node != cur_id { ei += 1; continue; }
                    dfs_stack[frame].1 = ei + 1;
                    let nbr_slot = match self.node_slot_by_id(edge.spec.from_node) {
                        Some(s) => s, None => { ei += 1; continue; }
                    };
                    if nbr_slot == cur_slot { ei += 1; continue; }
                    if scc_id[nbr_slot] == UNSET {
                        scc_id[nbr_slot] = comp;
                        dfs_stack[stack_top] = (nbr_slot, 0);
                        stack_top += 1;
                        pushed = true;
                        break;
                    }
                    ei += 1;
                }
                if !pushed { stack_top -= 1; }
            }
            scc_count += 1;
        }

        // Phase 3: condensation adjacency — one bit per (from_scc, to_scc) pair.
        let mut adj = [0u128; 128];
        let mut cond_edges = 0usize;

        for ei in 0..MAX_EDGES {
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            let from_slot = match self.node_slot_by_id(edge.spec.from_node) { Some(s) => s, None => continue };
            let to_slot   = match self.node_slot_by_id(edge.spec.to_node)   { Some(s) => s, None => continue };
            if from_slot == to_slot { continue; } // skip self-loops
            let fs = scc_id[from_slot];
            let ts = scc_id[to_slot];
            if fs == UNSET || ts == UNSET || fs == ts { continue; } // intra-SCC or unassigned
            let (fi, ti) = (fs as usize, ts as usize);
            if fi < 128 && ti < 128 {
                let bit = 1u128 << ti;
                if adj[fi] & bit == 0 {
                    adj[fi] |= bit;
                    cond_edges += 1;
                }
            }
        }

        // Phase 4: pack output grouped by SCC ID (same as graph_scc_inner).
        let mut out_nodes  = [VectorAddress::new(0, 0, 0, 0); N];
        let mut out_labels = [0u8; N];
        let mut out_len    = 0usize;

        for scc_idx in 0..scc_count {
            for ki in 0..node_count {
                let slot = node_slots[ki];
                if scc_id[slot] as usize != scc_idx { continue; }
                if out_len < N {
                    out_nodes[out_len]  = self.nodes[slot]
                        .map(|r| r.vector)
                        .unwrap_or(VectorAddress::new(0, 0, 0, 0));
                    out_labels[out_len] = scc_idx.min(254) as u8;
                    out_len += 1;
                }
            }
        }

        (out_nodes, out_labels, out_len, scc_count, adj, cond_edges)
    }

    /// V2.84: Link prediction metrics for node pair (u, v).
    ///
    /// Four classical scores predict whether a missing edge u→v is likely to form:
    ///   CN  = |N(u) ∩ N(v)|                           (common neighbours count)
    ///   Jaccard = CN / |N(u) ∪ N(v)| × 1_000_000     (normalised overlap, ppm)
    ///   AA  = Σ_{w∈CN} 1_000_000/ln(deg(w)) × 1_000_000 (Adamic-Adar, ppm; skips deg≤1)
    ///   RA  = Σ_{w∈CN} 1_000_000/deg(w)               (Resource Allocation, ppm)
    ///
    /// Neighbourhood N(u) is undirected: w∈N(u) if edge u→w or w→u exists.
    /// u and v are excluded from each other's neighbourhoods.
    /// Degenerate (u == v) → all zeros.
    ///
    /// Returns (cn, jaccard_ppm, aa_ppm, ra_ppm, node_count).
    pub fn graph_link_predict_inner(
        &self,
        u: VectorAddress,
        v: VectorAddress,
    ) -> (usize, u32, u32, u32, usize) {
        // LN_TABLE[k] = floor(ln(k) × 1_000_000), k ∈ [0..128].
        // LN_TABLE[0] = 0; LN_TABLE[1] = 0 (ln(1)=0 → skip in AA).
        const LN_TABLE: [u32; 129] = [
            0,
            0,         693_147, 1_098_612, 1_386_294, 1_609_437,
            1_791_759, 1_945_910, 2_079_441, 2_197_224, 2_302_585,
            2_397_895, 2_484_906, 2_564_949, 2_639_057, 2_708_050,
            2_772_588, 2_833_213, 2_890_371, 2_944_438, 2_995_732,
            3_044_522, 3_091_042, 3_135_494, 3_178_053, 3_218_875,
            3_258_096, 3_295_836, 3_332_204, 3_367_295, 3_401_197,
            3_433_987, 3_465_735, 3_496_508, 3_526_360, 3_555_348,
            3_583_518, 3_610_917, 3_637_586, 3_663_562, 3_688_879,
            3_713_572, 3_737_669, 3_761_200, 3_784_189, 3_806_662,
            3_828_641, 3_850_147, 3_871_201, 3_891_820, 3_912_023,
            3_931_826, 3_951_244, 3_970_292, 3_988_984, 4_007_333,
            4_025_351, 4_043_051, 4_060_443, 4_077_537, 4_094_344,
            4_110_874, 4_127_134, 4_143_134, 4_158_883, 4_174_387,
            4_189_654, 4_204_692, 4_219_507, 4_234_107, 4_248_494,
            4_262_679, 4_276_666, 4_290_459, 4_304_064, 4_317_488,
            4_330_733, 4_343_805, 4_356_708, 4_369_447, 4_382_026,
            4_394_449, 4_406_719, 4_418_841, 4_430_817, 4_442_651,
            4_454_347, 4_465_908, 4_477_337, 4_488_636, 4_499_810,
            4_510_860, 4_521_789, 4_532_599, 4_543_294, 4_553_877,
            4_564_348, 4_574_711, 4_584_967, 4_595_119, 4_605_170,
            4_615_121, 4_624_972, 4_634_728, 4_644_391, 4_653_960,
            4_663_439, 4_672_829, 4_682_131, 4_691_348, 4_700_480,
            4_709_530, 4_718_498, 4_727_388, 4_736_198, 4_744_932,
            4_753_590, 4_762_174, 4_770_685, 4_779_123, 4_787_491,
            4_795_791, 4_804_021, 4_812_184, 4_820_281, 4_828_313,
            4_836_281, 4_844_187, 4_852_030,
        ];

        // Count live nodes.
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_count += 1;
            }
        }

        // Resolve slots; return zeros for unknown vectors.
        let u_slot = match self.node_slot_by_vec(u) { Some(s) => s, None => return (0, 0, 0, 0, node_count) };
        let v_slot = match self.node_slot_by_vec(v) { Some(s) => s, None => return (0, 0, 0, 0, node_count) };
        if u_slot == v_slot { return (0, 0, 0, 0, node_count); }

        // Build undirected neighbour bit-vectors (MAX_NODES=128 → 2 × u64).
        let mut nbr_u = [0u64; 2];
        let mut nbr_v = [0u64; 2];
        // Per-slot total undirected degree (self-loops count once).
        let mut deg = [0u32; MAX_NODES];

        for ei in 0..MAX_EDGES {
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            let fs = match self.node_slot_by_id(edge.spec.from_node) { Some(s) => s, None => continue };
            let ts = match self.node_slot_by_id(edge.spec.to_node)   { Some(s) => s, None => continue };

            // Undirected neighbourhood membership.
            if fs == u_slot && ts != u_slot { nbr_u[ts / 64] |= 1u64 << (ts % 64); }
            if ts == u_slot && fs != u_slot { nbr_u[fs / 64] |= 1u64 << (fs % 64); }
            if fs == v_slot && ts != v_slot { nbr_v[ts / 64] |= 1u64 << (ts % 64); }
            if ts == v_slot && fs != v_slot { nbr_v[fs / 64] |= 1u64 << (fs % 64); }

            // Degree: self-loops count once; other edges count for both endpoints.
            if fs == ts {
                deg[fs] = deg[fs].saturating_add(1);
            } else {
                deg[fs] = deg[fs].saturating_add(1);
                deg[ts] = deg[ts].saturating_add(1);
            }
        }

        // Exclude u and v themselves from each other's neighbourhood sets.
        nbr_u[u_slot / 64] &= !(1u64 << (u_slot % 64));
        nbr_u[v_slot / 64] &= !(1u64 << (v_slot % 64));
        nbr_v[u_slot / 64] &= !(1u64 << (u_slot % 64));
        nbr_v[v_slot / 64] &= !(1u64 << (v_slot % 64));

        // CN = |intersection|; |union| for Jaccard denominator.
        let inter0 = nbr_u[0] & nbr_v[0];
        let inter1 = nbr_u[1] & nbr_v[1];
        let union0 = nbr_u[0] | nbr_v[0];
        let union1 = nbr_u[1] | nbr_v[1];

        let cn = (inter0.count_ones() + inter1.count_ones()) as usize;
        let un = (union0.count_ones() + union1.count_ones()) as usize;

        let jaccard_ppm: u32 = if un == 0 {
            0
        } else {
            ((cn as u64 * 1_000_000) / un as u64) as u32
        };

        // AA and RA: iterate over common-neighbour slots via bit-scan.
        let mut aa_acc: u64 = 0;
        let mut ra_acc: u64 = 0;

        for word in 0..2usize {
            let mut bits = if word == 0 { inter0 } else { inter1 };
            while bits != 0 {
                let bit  = bits.trailing_zeros() as usize;
                let slot = word * 64 + bit;
                bits    &= bits - 1; // clear lowest set bit

                let d   = deg[slot].min(128) as usize;
                let ln_d = LN_TABLE[d] as u64;
                // AA: 1/ln(d) × 1e6; LN_TABLE[d] is ln(d)×1e6 so term = 1e12/LN_TABLE[d].
                if ln_d > 0 {
                    aa_acc = aa_acc.saturating_add(1_000_000_000_000u64 / ln_d);
                }
                // RA: 1/deg(w) × 1e6.
                if d > 0 {
                    ra_acc = ra_acc.saturating_add(1_000_000u64 / d as u64);
                }
            }
        }

        let aa_ppm = aa_acc.min(u32::MAX as u64) as u32;
        let ra_ppm = ra_acc.min(u32::MAX as u64) as u32;

        (cn, jaccard_ppm, aa_ppm, ra_ppm, node_count)
    }

    /// V2.85: Articulation point detection on the undirected projection.
    ///
    /// Returns `(art_vecs, art_count, node_count)`:
    /// - `art_vecs[0..art_count]` — cut-vertex vectors sorted ascending by as_u64().
    /// - `art_count`              — number of articulation points found.
    /// - `node_count`             — total live node count.
    ///
    /// Algorithm: iterative Tarjan (disc/low-link DFS), O(V+E).
    pub fn graph_articulation_inner<const N: usize>(&self) -> ([VectorAddress; N], usize, usize) {
        let mut out_vecs = [VectorAddress::new(0, 0, 0, 0); N];

        // Collect live node slots.
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        const UNVISITED: u32 = u32::MAX;
        const NO_PAR: usize  = MAX_NODES;

        // Per-slot DFS state.
        let mut disc        = [UNVISITED; MAX_NODES]; // discovery time
        let mut low         = [0u32;      MAX_NODES]; // low-link value
        let mut par         = [NO_PAR;    MAX_NODES]; // DFS parent slot
        let mut dfs_children= [0u8;       MAX_NODES]; // DFS-tree child count (for root check)
        let mut is_ap       = [false;     MAX_NODES]; // articulation point flag

        let mut timer = 0u32;

        // Iterative DFS stack: (slot, edge_scan_start).
        let mut dfs_stack: [(usize, usize); MAX_NODES] = [(0, 0); MAX_NODES];

        for ki in 0..node_count {
            let start_slot = node_slots[ki];
            if disc[start_slot] != UNVISITED { continue; }

            disc[start_slot] = timer;
            low[start_slot]  = timer;
            timer           += 1;
            dfs_stack[0]     = (start_slot, 0);
            let mut st_top   = 1usize;

            while st_top > 0 {
                let fi = st_top - 1;
                let (cur_slot, scan_ei) = dfs_stack[fi];
                let cur_id = match self.nodes[cur_slot] {
                    Some(r) => r.spec.node_id,
                    None    => { st_top -= 1; continue; }
                };

                let mut found = false;
                let mut ei    = scan_ei;

                while ei < MAX_EDGES {
                    let edge = match self.edges[ei] { Some(e) => e, None => { ei += 1; continue; } };

                    // Treat edge as undirected: take whichever endpoint is the neighbour.
                    let nbr_id = if edge.spec.from_node == cur_id {
                        edge.spec.to_node
                    } else if edge.spec.to_node == cur_id {
                        edge.spec.from_node
                    } else {
                        ei += 1; continue;
                    };

                    let nbr_slot = match self.node_slot_by_id(nbr_id) {
                        Some(s) => s,
                        None    => { ei += 1; continue; }
                    };
                    if nbr_slot == cur_slot { ei += 1; continue; } // self-loop

                    if disc[nbr_slot] == UNVISITED {
                        // Tree edge: push child.
                        disc[nbr_slot]      = timer;
                        low[nbr_slot]       = timer;
                        timer              += 1;
                        par[nbr_slot]       = cur_slot;
                        dfs_children[cur_slot] = dfs_children[cur_slot].saturating_add(1);
                        dfs_stack[fi].1     = ei + 1; // resume after this edge
                        dfs_stack[st_top]   = (nbr_slot, 0);
                        st_top             += 1;
                        found               = true;
                        break;
                    } else if nbr_slot != par[cur_slot] {
                        // Back edge: update low.
                        if disc[nbr_slot] < low[cur_slot] {
                            low[cur_slot] = disc[nbr_slot];
                        }
                    }
                    ei += 1;
                }

                if !found {
                    // Pop: propagate low to parent and check AP condition.
                    st_top -= 1;
                    let p = par[cur_slot];
                    if p != NO_PAR {
                        if low[cur_slot] < low[p] {
                            low[p] = low[cur_slot];
                        }
                        // Non-root AP: low[child] >= disc[parent].
                        if low[cur_slot] >= disc[p] && par[p] != NO_PAR {
                            is_ap[p] = true;
                        }
                    }
                }
            }

            // Root AP: root of a DFS tree with ≥ 2 tree children.
            if dfs_children[start_slot] >= 2 {
                is_ap[start_slot] = true;
            }
        }

        // Collect and sort articulation points by as_u64() ascending.
        let mut art_count = 0usize;
        for ki in 0..node_count {
            let slot = node_slots[ki];
            if is_ap[slot] {
                if let Some(r) = self.nodes[slot] {
                    if art_count < N {
                        out_vecs[art_count] = r.vector;
                        art_count += 1;
                    }
                }
            }
        }
        // Insertion sort ascending by as_u64().
        for i in 1..art_count {
            let mut j = i;
            while j > 0 && out_vecs[j - 1].as_u64() > out_vecs[j].as_u64() {
                out_vecs.swap(j - 1, j);
                j -= 1;
            }
        }

        (out_vecs, art_count, node_count)
    }

    /// V2.86: Iterative Tarjan disc/low-link DFS — bridge (cut-edge) detection.
    ///
    /// Returns (from_vecs, to_vecs, bridge_count, node_count).
    /// A bridge is an edge whose removal increases the number of connected
    /// components.  Bridge condition: low[child] > disc[parent] (strictly >).
    ///
    /// Parent tracking by edge-index (not parent-slot) so that two anti-parallel
    /// directed edges A→B + B→A are treated as one undirected path, not a bridge.
    pub fn graph_bridges_inner<const N: usize>(
        &self,
    ) -> ([VectorAddress; N], [VectorAddress; N], usize, usize) {
        let mut from_vecs = [VectorAddress::new(0, 0, 0, 0); N];
        let mut to_vecs   = [VectorAddress::new(0, 0, 0, 0); N];

        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        const UNVISITED:  u32   = u32::MAX;
        const NO_PAR_EI:  usize = MAX_EDGES;  // sentinel: no parent edge

        let mut disc     = [UNVISITED; MAX_NODES];
        let mut low      = [0u32;      MAX_NODES];
        let mut par_ei   = [NO_PAR_EI; MAX_NODES]; // edge-index we arrived from
        let mut par_slot = [MAX_NODES;  MAX_NODES]; // parent node slot (for emit)

        let mut timer        = 0u32;
        let mut bridge_count = 0usize;

        let mut dfs_stack: [(usize, usize); MAX_NODES] = [(0, 0); MAX_NODES];

        for ki in 0..node_count {
            let start_slot = node_slots[ki];
            if disc[start_slot] != UNVISITED { continue; }

            disc[start_slot] = timer;
            low[start_slot]  = timer;
            timer           += 1;
            dfs_stack[0]     = (start_slot, 0);
            let mut st_top   = 1usize;

            while st_top > 0 {
                let fi = st_top - 1;
                let (cur_slot, scan_ei) = dfs_stack[fi];
                let cur_id = match self.nodes[cur_slot] {
                    Some(r) => r.spec.node_id,
                    None    => { st_top -= 1; continue; }
                };

                let mut found = false;
                let mut ei    = scan_ei;

                while ei < MAX_EDGES {
                    let edge = match self.edges[ei] {
                        Some(e) => e,
                        None    => { ei += 1; continue; }
                    };

                    let nbr_id = if edge.spec.from_node == cur_id {
                        edge.spec.to_node
                    } else if edge.spec.to_node == cur_id {
                        edge.spec.from_node
                    } else {
                        ei += 1; continue;
                    };

                    let nbr_slot = match self.node_slot_by_id(nbr_id) {
                        Some(s) => s,
                        None    => { ei += 1; continue; }
                    };
                    if nbr_slot == cur_slot { ei += 1; continue; } // self-loop

                    // Skip exactly the edge we arrived on (by index, not slot).
                    if ei == par_ei[cur_slot] { ei += 1; continue; }

                    if disc[nbr_slot] == UNVISITED {
                        disc[nbr_slot]     = timer;
                        low[nbr_slot]      = timer;
                        timer             += 1;
                        par_ei[nbr_slot]   = ei;
                        par_slot[nbr_slot] = cur_slot;
                        dfs_stack[fi].1    = ei + 1;
                        dfs_stack[st_top]  = (nbr_slot, 0);
                        st_top            += 1;
                        found              = true;
                        break;
                    } else {
                        if disc[nbr_slot] < low[cur_slot] {
                            low[cur_slot] = disc[nbr_slot];
                        }
                    }
                    ei += 1;
                }

                if !found {
                    st_top -= 1;
                    let p = par_slot[cur_slot];
                    if p != MAX_NODES {
                        if low[cur_slot] < low[p] {
                            low[p] = low[cur_slot];
                        }
                        // Bridge: low[child] > disc[parent] (strictly >)
                        if low[cur_slot] > disc[p] && bridge_count < N {
                            if let (Some(pr), Some(cr)) =
                                (self.nodes[p], self.nodes[cur_slot])
                            {
                                let a = pr.vector;
                                let b = cr.vector;
                                if a.as_u64() <= b.as_u64() {
                                    from_vecs[bridge_count] = a;
                                    to_vecs[bridge_count]   = b;
                                } else {
                                    from_vecs[bridge_count] = b;
                                    to_vecs[bridge_count]   = a;
                                }
                                bridge_count += 1;
                            }
                        }
                    }
                }
            }
        }

        // Insertion sort by (from.as_u64(), to.as_u64()).
        for i in 1..bridge_count {
            let mut j = i;
            while j > 0 {
                let a = (from_vecs[j - 1].as_u64(), to_vecs[j - 1].as_u64());
                let b = (from_vecs[j].as_u64(),     to_vecs[j].as_u64());
                if a > b {
                    from_vecs.swap(j - 1, j);
                    to_vecs.swap(j - 1, j);
                    j -= 1;
                } else {
                    break;
                }
            }
        }

        (from_vecs, to_vecs, bridge_count, node_count)
    }

    /// V2.87: Eulerian path/circuit detection (directed graph).
    ///
    /// Returns `(has_circuit, has_path, start_vec, end_vec, node_count)`:
    /// - `has_circuit` — Eulerian circuit exists: all edges traversable in a
    ///   closed walk.  Conditions: weakly connected + every node balanced
    ///   (in_degree == out_degree).
    /// - `has_path`    — Eulerian path (non-circuit) exists: exactly one node
    ///   with out-in=1 (start), exactly one with in-out=1 (end), all others
    ///   balanced, and weakly connected.  Mutually exclusive with has_circuit.
    /// - `start_vec`   — start node vector for path; zero when has_circuit or
    ///   neither.
    /// - `end_vec`     — end node vector for path; zero when has_circuit or
    ///   neither.
    /// - `node_count`  — total live nodes.
    ///
    /// Isolated nodes (no edges) are excluded from connectivity and degree
    /// checks (they contribute nothing to any traversal).
    /// Vacuous case (no edges): has_circuit=true (empty walk).
    ///
    /// Algorithm: one edge scan for degrees, one undirected BFS for weak
    /// connectivity.  O(V+E).
    pub fn graph_eulerian_inner(
        &self,
    ) -> (bool, bool, VectorAddress, VectorAddress, usize) {
        let zero = VectorAddress::new(0, 0, 0, 0);

        // Compact live nodes.
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        // Degree census: directed in/out per slot.
        let mut out_deg = [0u16; MAX_NODES];
        let mut in_deg  = [0u16; MAX_NODES];
        for ei in 0..MAX_EDGES {
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            if let Some(fs) = self.node_slot_by_id(edge.spec.from_node) {
                out_deg[fs] = out_deg[fs].saturating_add(1);
            }
            if let Some(ts) = self.node_slot_by_id(edge.spec.to_node) {
                in_deg[ts] = in_deg[ts].saturating_add(1);
            }
        }

        // Collect active (non-isolated) nodes.
        let mut active_slots = [0usize; MAX_NODES];
        let mut active_count = 0usize;
        for ki in 0..node_count {
            let s = node_slots[ki];
            if out_deg[s] > 0 || in_deg[s] > 0 {
                active_slots[active_count] = s;
                active_count += 1;
            }
        }

        // Vacuous case: no edges → trivial Eulerian circuit (empty walk).
        if active_count == 0 {
            return (true, false, zero, zero, node_count);
        }

        // Degree-balance check.
        let mut start_slot    = MAX_NODES;
        let mut end_slot      = MAX_NODES;
        let mut imbalanced    = 0usize;
        let mut path_possible = true;

        for ki in 0..active_count {
            let s    = active_slots[ki];
            let diff = (out_deg[s] as i32) - (in_deg[s] as i32);
            match diff {
                0 => {}          // balanced — ok for circuit or path
                1 => {           // potential start of path
                    if start_slot == MAX_NODES { start_slot = s; } else { path_possible = false; }
                    imbalanced += 1;
                }
                -1 => {          // potential end of path
                    if end_slot == MAX_NODES { end_slot = s; } else { path_possible = false; }
                    imbalanced += 1;
                }
                _ => {           // |diff| >= 2 → neither
                    path_possible = false;
                    imbalanced   += 1;
                }
            }
        }

        let circuit_degree_ok = imbalanced == 0;
        let path_degree_ok    = path_possible
            && imbalanced == 2
            && start_slot != MAX_NODES
            && end_slot   != MAX_NODES;

        if !circuit_degree_ok && !path_degree_ok {
            return (false, false, zero, zero, node_count);
        }

        // Weak-connectivity check: undirected BFS from first active node.
        let mut visited   = [false; MAX_NODES];
        let mut bfs_queue = [0usize; MAX_NODES];
        let mut bfs_head  = 0usize;
        let mut bfs_tail  = 0usize;

        let root = active_slots[0];
        visited[root]        = true;
        bfs_queue[bfs_tail]  = root;
        bfs_tail            += 1;

        while bfs_head < bfs_tail {
            let cur_slot = bfs_queue[bfs_head]; bfs_head += 1;
            let cur_id   = match self.nodes[cur_slot] { Some(r) => r.spec.node_id, None => continue };
            for ei in 0..MAX_EDGES {
                let edge = match self.edges[ei] { Some(e) => e, None => continue };
                let nbr_id = if edge.spec.from_node == cur_id {
                    edge.spec.to_node
                } else if edge.spec.to_node == cur_id {
                    edge.spec.from_node
                } else {
                    continue
                };
                let nbr_slot = match self.node_slot_by_id(nbr_id) { Some(s) => s, None => continue };
                if nbr_slot == cur_slot || visited[nbr_slot] { continue; }
                visited[nbr_slot] = true;
                if bfs_tail < MAX_NODES {
                    bfs_queue[bfs_tail] = nbr_slot;
                    bfs_tail           += 1;
                }
            }
        }

        for ki in 0..active_count {
            if !visited[active_slots[ki]] {
                return (false, false, zero, zero, node_count);
            }
        }

        // Connectivity confirmed.
        if circuit_degree_ok {
            return (true, false, zero, zero, node_count);
        }

        let start_vec = self.nodes[start_slot].map(|r| r.vector).unwrap_or(zero);
        let end_vec   = self.nodes[end_slot].map(|r| r.vector).unwrap_or(zero);
        (false, true, start_vec, end_vec, node_count)
    }

    /// V2.88: Longest path (critical path) in a DAG — Kahn BFS + distance DP.
    ///
    /// Returns `(path_hops, is_dag, start_vec, end_vec, node_count)`:
    ///   - `path_hops`  — hop count of the longest directed path (0 when no edges,
    ///                    or when the graph has a directed cycle).
    ///   - `is_dag`     — true iff the directed graph is acyclic (no directed cycles).
    ///                    Self-loops count as cycles (is_dag = false).
    ///   - `start_vec`  — source end of a longest path (zero when no path or cycle).
    ///   - `end_vec`    — sink end of a longest path (zero when no path or cycle).
    ///   - `node_count` — total live nodes.
    ///
    /// Algorithm: Kahn's BFS topological sort with a simultaneous max-distance DP.
    /// O(V + E), no_std safe, fixed stack arrays only.
    ///
    /// Tie-breaking: when multiple paths share the same maximum length, the node
    /// with the smallest slot index is chosen as the end node (deterministic).
    ///
    /// OS analogy: critical path in a kernel boot-dependency graph — the minimum
    /// serial depth that any parallel initialisation must still traverse.
    /// Equivalent to `systemd-analyze critical-chain` for graph-native subsystems.
    pub fn graph_dag_longest_inner(
        &self,
    ) -> (u32, bool, VectorAddress, VectorAddress, usize) {
        let zero = VectorAddress::new(0, 0, 0, 0);

        // Compact live nodes.
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        if node_count == 0 {
            return (0, true, zero, zero, 0);
        }

        // Compute in-degrees.  Self-loops (fs==ts) count here so Kahn's BFS
        // can never drain them — a self-loop node stays stuck at in_deg≥1 and
        // is never emitted, causing processed<node_count → is_dag=false.
        let mut in_deg = [0u16; MAX_NODES];
        for ei in 0..MAX_EDGES {
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            let fs = match self.node_slot_by_id(edge.spec.from_node) { Some(s) => s, None => continue };
            let ts = match self.node_slot_by_id(edge.spec.to_node)   { Some(s) => s, None => continue };
            let _ = fs; // self-loops: fs==ts is intentional
            in_deg[ts] = in_deg[ts].saturating_add(1);
        }

        // Distance and predecessor arrays.
        let mut dist = [0u32; MAX_NODES];  // max hops from any source
        let mut pred = [MAX_NODES; MAX_NODES]; // predecessor slot for path reconstruction

        // Kahn's BFS queue: seed with all in-degree-0 nodes.
        let mut queue  = [0usize; MAX_NODES];
        let mut q_head = 0usize;
        let mut q_tail = 0usize;
        for ki in 0..node_count {
            let s = node_slots[ki];
            if in_deg[s] == 0 {
                queue[q_tail] = s;
                q_tail += 1;
            }
        }

        let mut processed = 0usize;

        while q_head < q_tail {
            let cur_slot = queue[q_head];
            q_head += 1;
            processed += 1;

            let cur_id = match self.nodes[cur_slot] { Some(r) => r.spec.node_id, None => continue };

            // Relax all outgoing edges.
            for ei in 0..MAX_EDGES {
                let edge = match self.edges[ei] { Some(e) => e, None => continue };
                if edge.spec.from_node != cur_id { continue; }
                let nbr_slot = match self.node_slot_by_id(edge.spec.to_node) { Some(s) => s, None => continue };
                if nbr_slot == cur_slot { continue; } // skip self-loops

                let new_dist = dist[cur_slot].saturating_add(1);
                if new_dist > dist[nbr_slot] {
                    dist[nbr_slot] = new_dist;
                    pred[nbr_slot] = cur_slot;
                }

                if in_deg[nbr_slot] > 0 {
                    in_deg[nbr_slot] -= 1;
                    if in_deg[nbr_slot] == 0 && q_tail < MAX_NODES {
                        queue[q_tail] = nbr_slot;
                        q_tail += 1;
                    }
                }
            }
        }

        // If not all nodes processed → cycle exists.
        let is_dag = processed == node_count;
        if !is_dag {
            return (0, false, zero, zero, node_count);
        }

        // Find node with maximum distance (tie-break: smallest slot index).
        let mut max_dist  = 0u32;
        let mut end_slot  = MAX_NODES;
        for ki in 0..node_count {
            let s = node_slots[ki];
            if dist[s] > max_dist {
                max_dist = dist[s];
                end_slot = s;
            }
        }

        // No edges at all → path_hops = 0.
        if max_dist == 0 || end_slot == MAX_NODES {
            return (0, true, zero, zero, node_count);
        }

        // Trace predecessor chain back to the path source.
        let mut cur = end_slot;
        loop {
            let p = pred[cur];
            if p >= MAX_NODES { break; } // cur is the source (no predecessor)
            cur = p;
        }
        let start_slot = cur;

        let start_vec = self.nodes[start_slot].map(|r| r.vector).unwrap_or(zero);
        let end_vec   = self.nodes[end_slot].map(|r| r.vector).unwrap_or(zero);
        (max_dist, true, start_vec, end_vec, node_count)
    }

    /// V2.90: DAG transitive reach — ancestor and descendant counts for each node.
    ///
    /// For every live node v in a DAG:
    ///   - `anc[v]`  = number of nodes that can reach v   (transitive predecessors)
    ///   - `desc[v]` = number of nodes reachable from v   (transitive successors)
    ///
    /// Returns `(vecs, anc_counts, desc_counts, node_count, is_dag)`:
    ///   - `vecs[0..node_count]`       — live node vectors, sorted descending by desc_count.
    ///   - `anc_counts[0..node_count]` — ancestor count per node.
    ///   - `desc_counts[0..node_count]`— descendant count per node.
    ///   - `node_count`                — total live nodes.
    ///   - `is_dag`                    — false iff the graph contains a directed cycle.
    ///
    /// Algorithm: Kahn BFS topological sort → bitset propagation in two passes.
    ///   Pass 1 (reverse topo): desc bitsets propagated from sinks to sources.
    ///   Pass 2 (forward topo): anc bitsets propagated from sources to sinks.
    ///   Each pass is O(V*(V+E)/64); total O(V*(V+E)/64), no_std safe.
    ///
    /// Bitset encoding: one u128 per node (MAX_NODES=128 fits exactly in 128 bits).
    /// Self-loops count toward in-degree, preventing Kahn drain → is_dag=false.
    ///
    /// OS analogy: `systemctl list-dependencies --reverse <unit>` counts how many
    /// transitive dependents a service has (desc); its transitive dependencies (anc).
    pub fn graph_dag_reach_inner<const N: usize>(&self) -> ([VectorAddress; N], [u32; N], [u32; N], usize, bool) {
        let zero = VectorAddress::new(0, 0, 0, 0);
        let mut out_vecs = [zero; N];
        let mut out_anc  = [0u32; N];
        let mut out_desc = [0u32; N];

        // Compact live nodes.
        let mut node_slots  = [0usize; MAX_NODES];
        let mut node_count  = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        if node_count == 0 {
            return (out_vecs, out_anc, out_desc, 0, true);
        }

        // Map slot → rank (index within node_slots) for bitset indexing.
        let mut slot_to_rank = [usize::MAX; MAX_NODES];
        for ki in 0..node_count {
            slot_to_rank[node_slots[ki]] = ki;
        }

        // In-degrees: self-loops included so Kahn BFS can't drain them → cycle detected.
        let mut in_deg = [0u16; MAX_NODES];
        for ei in 0..MAX_EDGES {
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            let ts = match self.node_slot_by_id(edge.spec.to_node) { Some(s) => s, None => continue };
            in_deg[ts] = in_deg[ts].saturating_add(1);
        }

        // Kahn BFS → topological order in `topo_order`.
        let mut topo_order = [0usize; MAX_NODES];
        let mut queue      = [0usize; MAX_NODES];
        let mut q_head     = 0usize;
        let mut q_tail     = 0usize;
        let mut topo_len   = 0usize;

        for ki in 0..node_count {
            let s = node_slots[ki];
            if in_deg[s] == 0 {
                queue[q_tail] = s;
                q_tail += 1;
            }
        }

        while q_head < q_tail {
            let cur_slot = queue[q_head];
            q_head += 1;
            topo_order[topo_len] = cur_slot;
            topo_len += 1;

            let cur_id = match self.nodes[cur_slot] { Some(r) => r.spec.node_id, None => continue };
            for ei in 0..MAX_EDGES {
                let edge = match self.edges[ei] { Some(e) => e, None => continue };
                if edge.spec.from_node != cur_id { continue; }
                let nbr_slot = match self.node_slot_by_id(edge.spec.to_node) { Some(s) => s, None => continue };
                if nbr_slot == cur_slot { continue; } // self-loops already accounted in in_deg
                if in_deg[nbr_slot] > 0 {
                    in_deg[nbr_slot] -= 1;
                    if in_deg[nbr_slot] == 0 && q_tail < MAX_NODES {
                        queue[q_tail] = nbr_slot;
                        q_tail += 1;
                    }
                }
            }
        }

        let is_dag = topo_len == node_count;
        if !is_dag {
            return (out_vecs, out_anc, out_desc, node_count, false);
        }

        // Bitset propagation.
        // reach_from[slot]: u128 bitset where bit k=1 means rank-k node is reachable FROM slot.
        // reach_to[slot]:   u128 bitset where bit k=1 means rank-k node can reach slot.
        let mut reach_from = [0u128; MAX_NODES];
        let mut reach_to   = [0u128; MAX_NODES];

        // Pass 1 — reverse topological order: propagate descendant bitsets (sinks → sources).
        // When we process cur_slot, all its successors are already processed (they appeared
        // later in topological order, hence earlier in reverse).
        let mut ki = topo_len;
        while ki > 0 {
            ki -= 1;
            let cur_slot = topo_order[ki];
            let cur_id   = match self.nodes[cur_slot] { Some(r) => r.spec.node_id, None => continue };
            for ei in 0..MAX_EDGES {
                let edge = match self.edges[ei] { Some(e) => e, None => continue };
                if edge.spec.from_node != cur_id { continue; }
                let nbr_slot = match self.node_slot_by_id(edge.spec.to_node) { Some(s) => s, None => continue };
                if nbr_slot == cur_slot { continue; }
                let rank_nbr = slot_to_rank[nbr_slot];
                if rank_nbr >= MAX_NODES { continue; }
                // cur_slot can reach nbr_slot and everything nbr_slot can reach.
                reach_from[cur_slot] |= (1u128 << rank_nbr) | reach_from[nbr_slot];
            }
        }

        // Pass 2 — forward topological order: propagate ancestor bitsets (sources → sinks).
        // When we process cur_slot, all its predecessors' reach_to are already finalised.
        for ki in 0..topo_len {
            let cur_slot = topo_order[ki];
            let cur_id   = match self.nodes[cur_slot] { Some(r) => r.spec.node_id, None => continue };
            let rank_cur = slot_to_rank[cur_slot];
            if rank_cur >= MAX_NODES { continue; }
            for ei in 0..MAX_EDGES {
                let edge = match self.edges[ei] { Some(e) => e, None => continue };
                if edge.spec.from_node != cur_id { continue; }
                let nbr_slot = match self.node_slot_by_id(edge.spec.to_node) { Some(s) => s, None => continue };
                if nbr_slot == cur_slot { continue; }
                // cur_slot is a direct ancestor of nbr_slot; all of cur_slot's ancestors too.
                reach_to[nbr_slot] |= (1u128 << rank_cur) | reach_to[cur_slot];
            }
        }

        // Build output: sort by descending desc_count; ties broken by ascending as_u64().
        let mut order = [0usize; MAX_NODES];
        for ki in 0..node_count { order[ki] = node_slots[ki]; }
        for i in 1..node_count {
            let mut j = i;
            while j > 0 {
                let a = order[j - 1];
                let b = order[j];
                let da = reach_from[a].count_ones();
                let db = reach_from[b].count_ones();
                let va = self.nodes[a].map(|r| r.vector.as_u64()).unwrap_or(0);
                let vb = self.nodes[b].map(|r| r.vector.as_u64()).unwrap_or(0);
                if da < db || (da == db && va > vb) {
                    order.swap(j, j - 1);
                    j -= 1;
                } else { break; }
            }
        }

        let n_out = node_count.min(N);
        for i in 0..n_out {
            let s = order[i];
            out_vecs[i] = self.nodes[s].map(|r| r.vector).unwrap_or(zero);
            out_anc[i]  = reach_to[s].count_ones();
            out_desc[i] = reach_from[s].count_ones();
        }

        (out_vecs, out_anc, out_desc, node_count, true)
    }

    pub fn graph_dag_layers_inner<const N: usize>(&self) -> ([VectorAddress; N], [u32; N], usize, u32, bool) {
        let zero = VectorAddress::new(0, 0, 0, 0);
        let mut out_vecs   = [zero; N];
        let mut out_layers = [0u32; N];

        // Compact live nodes.
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        if node_count == 0 {
            return (out_vecs, out_layers, 0, 0, true);
        }

        // Compute in-degrees.  Self-loops count → those nodes never reach in_deg=0
        // in Kahn's BFS, so if processed < node_count after BFS → is_dag = false.
        let mut in_deg = [0u16; MAX_NODES];
        for ei in 0..MAX_EDGES {
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            let ts = match self.node_slot_by_id(edge.spec.to_node) { Some(s) => s, None => continue };
            in_deg[ts] = in_deg[ts].saturating_add(1);
        }

        // layer[slot] = BFS layer from all in-degree-0 sources simultaneously.
        let mut layer = [0u32; MAX_NODES];
        // u32::MAX means the node was never reached (cycle member).
        for ki in 0..node_count { layer[node_slots[ki]] = u32::MAX; }

        // Kahn's BFS: seed all in-degree-0 nodes at layer 0.
        let mut queue  = [0usize; MAX_NODES];
        let mut q_head = 0usize;
        let mut q_tail = 0usize;
        for ki in 0..node_count {
            let s = node_slots[ki];
            if in_deg[s] == 0 {
                layer[s] = 0;
                queue[q_tail] = s;
                q_tail += 1;
            }
        }

        let mut processed = 0usize;
        let mut max_layer = 0u32;

        while q_head < q_tail {
            let cur_slot = queue[q_head];
            q_head += 1;
            processed += 1;
            let cur_id    = match self.nodes[cur_slot] { Some(r) => r.spec.node_id, None => continue };
            let cur_layer = layer[cur_slot];

            for ei in 0..MAX_EDGES {
                let edge = match self.edges[ei] { Some(e) => e, None => continue };
                if edge.spec.from_node != cur_id { continue; }
                let nbr_slot = match self.node_slot_by_id(edge.spec.to_node) { Some(s) => s, None => continue };
                if nbr_slot == cur_slot { continue; } // skip self-loops in relaxation

                if in_deg[nbr_slot] > 0 {
                    in_deg[nbr_slot] -= 1;
                    // Propagate max layer: nbr_layer = max(nbr_layer, cur_layer + 1).
                    let new_layer = cur_layer.saturating_add(1);
                    if layer[nbr_slot] == u32::MAX || new_layer > layer[nbr_slot] {
                        layer[nbr_slot] = new_layer;
                    }
                    if in_deg[nbr_slot] == 0 && q_tail < MAX_NODES {
                        if layer[nbr_slot] > max_layer { max_layer = layer[nbr_slot]; }
                        queue[q_tail] = nbr_slot;
                        q_tail += 1;
                    }
                }
            }
        }

        // Cycle check.
        let is_dag = processed == node_count;
        if !is_dag {
            return (out_vecs, out_layers, node_count, 0, false);
        }

        // Sort by ascending layer (then by as_u64() within a layer) for stable output.
        let mut order = [0usize; MAX_NODES];
        for ki in 0..node_count { order[ki] = node_slots[ki]; }
        for i in 1..node_count {
            let mut j = i;
            while j > 0 {
                let a = order[j - 1];
                let b = order[j];
                let la = layer[a];
                let lb = layer[b];
                let va = self.nodes[a].map(|r| r.vector.as_u64()).unwrap_or(0);
                let vb = self.nodes[b].map(|r| r.vector.as_u64()).unwrap_or(0);
                if la > lb || (la == lb && va > vb) {
                    order.swap(j, j - 1);
                    j -= 1;
                } else { break; }
            }
        }

        let n_out = node_count.min(N);
        for i in 0..n_out {
            let s = order[i];
            out_vecs[i]   = self.nodes[s].map(|r| r.vector).unwrap_or(zero);
            out_layers[i] = layer[s];
        }

        let layer_count = max_layer.saturating_add(1); // 0-indexed → count
        (out_vecs, out_layers, node_count, layer_count, true)
    }

    /// V2.90: Cooper, Harvey & Kennedy 2001 simple iterative dominator algorithm.
    /// Computes the immediate dominator (idom) of every node reachable from `start`.
    /// Node D dominates node N when every directed path from `start` to N passes
    /// through D.  The immediate dominator is the closest such D ≠ N.
    ///
    /// Returns `(vecs, idoms, node_count, reachable_count)`:
    ///   - `vecs[0..reachable_count]`  — reachable nodes in RPO order.
    ///   - `idoms[0..reachable_count]` — immediate dominator vector per node.
    ///   - For `start`: `idoms[i] == vecs[i]` (start dominates itself).
    ///   - `node_count`      — total live nodes.
    ///   - `reachable_count` — nodes reachable from `start` (including start).
    pub fn graph_domtree_inner<const N: usize>(
        &self,
        start: VectorAddress,
    ) -> ([VectorAddress; N], [VectorAddress; N], usize, usize) {
        const UNDEF: usize = usize::MAX;
        let zero = VectorAddress::new(0, 0, 0, 0);
        let mut out_vecs  = [zero; N];
        let mut out_idoms = [zero; N];

        // Compact live nodes.
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() { node_count += 1; }
        }
        if node_count == 0 {
            return (out_vecs, out_idoms, 0, 0);
        }

        let start_slot = match self.node_slot_by_vec(start) {
            Some(s) => s,
            None => return (out_vecs, out_idoms, node_count, 0),
        };

        // --- Step 1: iterative DFS post-order → reverse = RPO. ---
        let mut rpo_slots = [0usize; MAX_NODES]; // rpo_slots[rpo_i] = slot
        let mut rpo_num   = [UNDEF;  MAX_NODES]; // rpo_num[slot]    = rpo_i

        let mut stk_slot   = [0usize; MAX_NODES];
        let mut stk_cursor = [0usize; MAX_NODES]; // next edge-array index to check
        let mut stk_depth  = 1usize;
        let mut visited    = [false; MAX_NODES];
        let mut post_buf   = [0usize; MAX_NODES]; // post-order sequence
        let mut post_count = 0usize;

        stk_slot[0]         = start_slot;
        stk_cursor[0]       = 0;
        visited[start_slot] = true;

        'dfs: while stk_depth > 0 {
            let cur    = stk_slot[stk_depth - 1];
            let cur_id = match self.nodes[cur] {
                Some(r) => r.spec.node_id,
                None    => { stk_depth -= 1; continue; }
            };
            let mut ei = stk_cursor[stk_depth - 1];
            while ei < MAX_EDGES {
                let edge = match self.edges[ei] { Some(e) => e, None => { ei += 1; continue; } };
                if edge.spec.from_node == cur_id {
                    let nbr = match self.node_slot_by_id(edge.spec.to_node) {
                        Some(s) => s,
                        None    => { ei += 1; continue; }
                    };
                    if nbr != cur && !visited[nbr] {
                        stk_cursor[stk_depth - 1] = ei + 1;
                        visited[nbr]              = true;
                        stk_slot[stk_depth]       = nbr;
                        stk_cursor[stk_depth]     = 0;
                        stk_depth                += 1;
                        continue 'dfs;
                    }
                }
                ei += 1;
            }
            // All successors visited — emit in post-order then pop.
            if post_count < MAX_NODES {
                post_buf[post_count] = cur;
                post_count          += 1;
            }
            stk_depth -= 1;
        }

        // Reverse post-order.
        let rpo_count = post_count;
        for i in 0..rpo_count {
            let s       = post_buf[rpo_count - 1 - i];
            rpo_slots[i] = s;
            rpo_num[s]   = i;
        }

        // --- Step 2: idom initialisation. ---
        let mut idom = [UNDEF; MAX_NODES]; // idom[slot] = immediate-dominator slot
        idom[start_slot] = start_slot;

        // --- Step 3: iterate until convergence (Cooper et al. 2001). ---
        let mut changed = true;
        while changed {
            changed = false;
            for rpo_i in 1..rpo_count { // skip start (position 0)
                let b    = rpo_slots[rpo_i];
                let b_id = match self.nodes[b] { Some(r) => r.spec.node_id, None => continue };
                let mut new_idom = UNDEF;

                for ei in 0..MAX_EDGES {
                    let edge = match self.edges[ei] { Some(e) => e, None => continue };
                    if edge.spec.to_node != b_id { continue; }
                    let p = match self.node_slot_by_id(edge.spec.from_node) { Some(s) => s, None => continue };
                    if p == b { continue; }          // skip self-loops
                    if idom[p] == UNDEF { continue; } // predecessor not yet processed

                    if new_idom == UNDEF {
                        new_idom = p;
                    } else {
                        // Lattice join: walk up dominator chains to find LCA.
                        let mut a  = p;
                        let mut bb = new_idom;
                        let mut guard = 0usize;
                        while a != bb && guard < MAX_NODES * 2 {
                            while a != UNDEF && bb != UNDEF && rpo_num[a] != UNDEF && rpo_num[bb] != UNDEF && rpo_num[a] > rpo_num[bb] {
                                a = idom[a];
                            }
                            if a == UNDEF { break; }
                            while a != UNDEF && bb != UNDEF && rpo_num[a] != UNDEF && rpo_num[bb] != UNDEF && rpo_num[bb] > rpo_num[a] {
                                bb = idom[bb];
                            }
                            if bb == UNDEF { break; }
                            guard += 1;
                        }
                        if a != UNDEF && bb != UNDEF && a == bb {
                            new_idom = a;
                        }
                    }
                }

                if new_idom != UNDEF && idom[b] != new_idom {
                    idom[b] = new_idom;
                    changed  = true;
                }
            }
        }

        // --- Step 4: pack results in RPO order. ---
        let reachable_count = (0..rpo_count).filter(|&i| idom[rpo_slots[i]] != UNDEF).count();
        let n_out = reachable_count.min(N);
        let mut out_i = 0usize;
        for rpo_i in 0..rpo_count {
            if out_i >= n_out { break; }
            let s = rpo_slots[rpo_i];
            if idom[s] == UNDEF { continue; }
            out_vecs[out_i]  = self.nodes[s].map(|r| r.vector).unwrap_or(zero);
            let id_s = idom[s];
            out_idoms[out_i] = self.nodes[id_s].map(|r| r.vector).unwrap_or(zero);
            out_i += 1;
        }

        (out_vecs, out_idoms, node_count, reachable_count)
    }

    /// V2.91: Directed back-edges (feedback arc set) via iterative DFS 3-coloring.
    ///
    /// Returns (from_vecs, to_vecs, arc_count, node_count).
    /// Each entry is one directed edge (from → to) whose presence creates a cycle.
    /// Removing these arcs leaves the graph acyclic (a DAG).
    ///
    /// Algorithm: iterative DFS with UNVISITED/IN_STACK/DONE coloring, O(V+E).
    /// A back-edge is any directed edge (u→v) where v is currently on the DFS
    /// stack (color = IN_STACK / "gray").  Self-loops (u→u) are included: they
    /// are trivially cyclic and are caught by the same IN_STACK check.
    /// Cross/forward edges (v = DONE) are not feedback arcs and are skipped.
    ///
    /// The result is a valid FAS (not necessarily minimum — the min-FAS problem
    /// is NP-hard in general).  DFS-based FAS is the standard O(V+E) approximation.
    /// Output sorted ascending by (from.as_u64(), to.as_u64()) for determinism.
    pub fn graph_feedback_arc_inner<const N: usize>(
        &self,
    ) -> ([VectorAddress; N], [VectorAddress; N], usize, usize) {
        let zero = VectorAddress::new(0, 0, 0, 0);
        let mut from_vecs = [zero; N];
        let mut to_vecs   = [zero; N];

        // Compact live nodes.
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        // 3-colour DFS: UNVISITED → IN_STACK (gray) → DONE (black).
        const UNVISITED: u8 = 0;
        const IN_STACK:  u8 = 1;
        const DONE:      u8 = 2;

        let mut color     = [UNVISITED; MAX_NODES];
        let mut arc_count = 0usize;

        // Iterative DFS stack: (slot, next_edge_index_to_scan).
        let mut dfs_stack: [(usize, usize); MAX_NODES] = [(0, 0); MAX_NODES];

        for ki in 0..node_count {
            let start_slot = node_slots[ki];
            if color[start_slot] != UNVISITED { continue; }

            color[start_slot] = IN_STACK;
            dfs_stack[0] = (start_slot, 0);
            let mut st_top = 1usize;

            while st_top > 0 {
                let fi = st_top - 1;
                let (cur_slot, scan_ei) = dfs_stack[fi];
                let cur_id = match self.nodes[cur_slot] {
                    Some(r) => r.spec.node_id,
                    None    => { color[cur_slot] = DONE; st_top -= 1; continue; }
                };

                let mut found_child = false;
                let mut ei          = scan_ei;

                while ei < MAX_EDGES {
                    let edge = match self.edges[ei] { Some(e) => e, None => { ei += 1; continue; } };
                    if edge.spec.from_node != cur_id { ei += 1; continue; }

                    let nbr_slot = match self.node_slot_by_id(edge.spec.to_node) {
                        Some(s) => s,
                        None    => { ei += 1; continue; }
                    };

                    // Self-loops (nbr_slot == cur_slot): cur_slot is IN_STACK, so they
                    // naturally fall into the IN_STACK arm below and are recorded as arcs.

                    match color[nbr_slot] {
                        UNVISITED => {
                            // Tree edge: push neighbour and resume cur after this edge.
                            color[nbr_slot]   = IN_STACK;
                            dfs_stack[fi].1   = ei + 1;
                            dfs_stack[st_top] = (nbr_slot, 0);
                            st_top           += 1;
                            found_child       = true;
                            break;
                        }
                        IN_STACK => {
                            // Back-edge: directed cycle detected — record as feedback arc.
                            if arc_count < N {
                                if let (Some(rf), Some(rt)) = (
                                    self.nodes[cur_slot],
                                    self.nodes[nbr_slot],
                                ) {
                                    from_vecs[arc_count] = rf.vector;
                                    to_vecs[arc_count]   = rt.vector;
                                    arc_count           += 1;
                                }
                            }
                        }
                        _ => {} // DONE: forward/cross edge — not a back-edge.
                    }
                    ei += 1;
                }

                if !found_child {
                    color[cur_slot] = DONE;
                    st_top -= 1;
                }
            }
        }

        // Sort ascending by (from.as_u64(), to.as_u64()) for determinism.
        for i in 1..arc_count {
            let mut j = i;
            while j > 0
                && (from_vecs[j - 1].as_u64(), to_vecs[j - 1].as_u64())
                   > (from_vecs[j].as_u64(), to_vecs[j].as_u64())
            {
                from_vecs.swap(j - 1, j);
                to_vecs.swap(j - 1, j);
                j -= 1;
            }
        }

        (from_vecs, to_vecs, arc_count, node_count)
    }

    /// V2.92: Maximum bipartite matching — Kuhn's iterative DFS augmenting paths, O(V·E).
    ///
    /// Returns `(left_vecs, right_vecs, match_count, is_bipartite, node_count)`:
    /// - `left_vecs[0..match_count]`  — matched side-A (color 0) nodes.
    /// - `right_vecs[0..match_count]` — matched side-B (color 1) nodes.
    /// - `match_count`                — maximum matching size; 0 if not bipartite.
    /// - `is_bipartite`               — false if an odd-length cycle was detected.
    /// - `node_count`                 — total live nodes.
    ///
    /// Algorithm: BFS 2-colouring to build bipartition, then for each free
    /// side-A node an iterative DFS finds an augmenting alternating path and
    /// updates the matching in-place.  Vertex-disjoint augmenting paths are
    /// guaranteed by the `visited_b` mask reset between free-node attempts.
    pub fn graph_bipartite_match_inner<const N: usize>(
        &self,
    ) -> ([VectorAddress; N], [VectorAddress; N], usize, bool, usize) {
        const NIL: usize = usize::MAX;

        let zero = VectorAddress::new(0, 0, 0, 0);
        let mut left_vecs  = [zero; N];
        let mut right_vecs = [zero; N];

        // Compact live node slots.
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        // ── Step 1: BFS 2-colouring (undirected) ────────────────────────────
        const UNCOLORED: u8 = u8::MAX;
        let mut slot_color = [UNCOLORED; MAX_NODES];
        let mut is_bipartite = true;
        {
            let mut q  = [0usize; MAX_NODES];
            let mut qh = 0usize;
            let mut qt = 0usize;

            'outer: for ki in 0..node_count {
                let start = node_slots[ki];
                if slot_color[start] != UNCOLORED { continue; }

                slot_color[start] = 0;
                q[qt] = start;
                qt += 1;

                while qh < qt {
                    let cur = q[qh];
                    qh += 1;
                    let cur_color  = slot_color[cur];
                    let next_color = 1 - cur_color;
                    let cur_id = match self.nodes[cur] { Some(r) => r.spec.node_id, None => continue };

                    for ei in 0..MAX_EDGES {
                        let edge = match self.edges[ei] { Some(e) => e, None => continue };
                        let nbr_id = if edge.spec.from_node == cur_id {
                            edge.spec.to_node
                        } else if edge.spec.to_node == cur_id {
                            edge.spec.from_node
                        } else {
                            continue
                        };
                        let nbr = match self.node_slot_by_id(nbr_id) { Some(s) => s, None => continue };
                        if nbr == cur { continue; } // self-loop
                        if slot_color[nbr] == UNCOLORED {
                            slot_color[nbr] = next_color;
                            if qt < MAX_NODES { q[qt] = nbr; qt += 1; }
                        } else if slot_color[nbr] == cur_color {
                            is_bipartite = false;
                            break 'outer;
                        }
                    }
                }
            }
        }

        if !is_bipartite {
            return (left_vecs, right_vecs, 0, false, node_count);
        }

        // ── Step 2: Kuhn's augmenting-path matching ──────────────────────────
        // match_a[slot] = matched B-slot for A-nodes (color 0); NIL if free.
        // match_b[slot] = matched A-slot for B-nodes (color 1); NIL if free.
        let mut match_a = [NIL; MAX_NODES];
        let mut match_b = [NIL; MAX_NODES];
        let mut match_count = 0usize;

        for ki in 0..node_count {
            let start_a = node_slots[ki];
            if slot_color[start_a] != 0 { continue; }  // only side-A nodes
            if match_a[start_a] != NIL  { continue; }  // already matched

            // visited_b[b]: true once this B-node has been explored in this DFS.
            let mut visited_b = [false; MAX_NODES];

            // Iterative DFS stack: (a_slot, edge_scan_start).
            let mut dfs_stk:  [(usize, usize); MAX_NODES] = [(0, 0); MAX_NODES];
            // chosen_b[level]: the B-slot chosen at this DFS level (to reconstruct path).
            let mut chosen_b: [usize; MAX_NODES] = [NIL; MAX_NODES];
            let mut st_top = 1usize;
            dfs_stk[0] = (start_a, 0);
            let mut augmented = false;

            'dfs: while st_top > 0 {
                let lvl = st_top - 1;
                let (a_slot, mut ei) = dfs_stk[lvl];
                let a_id = match self.nodes[a_slot] {
                    Some(r) => r.spec.node_id,
                    None    => { st_top -= 1; continue; }
                };

                let mut found_next = false;

                while ei < MAX_EDGES {
                    let edge = match self.edges[ei] { Some(e) => e, None => { ei += 1; continue; } };
                    let nbr_id = if edge.spec.from_node == a_id {
                        edge.spec.to_node
                    } else if edge.spec.to_node == a_id {
                        edge.spec.from_node
                    } else {
                        ei += 1; continue;
                    };
                    let b_slot = match self.node_slot_by_id(nbr_id) { Some(s) => s, None => { ei += 1; continue; } };
                    if b_slot == a_slot       { ei += 1; continue; } // self-loop
                    if slot_color[b_slot] != 1 { ei += 1; continue; } // only B-nodes
                    if visited_b[b_slot]      { ei += 1; continue; } // already tried
                    visited_b[b_slot] = true;
                    ei += 1;

                    if match_b[b_slot] == NIL {
                        // Free B-node: augment path from level 0 up to lvl.
                        chosen_b[lvl] = b_slot;
                        let mut cur_b  = b_slot;
                        let mut cur_lv = lvl;
                        loop {
                            let cur_a = dfs_stk[cur_lv].0;
                            match_a[cur_a] = cur_b;
                            match_b[cur_b] = cur_a;
                            if cur_lv == 0 { break; }
                            cur_lv -= 1;
                            cur_b = chosen_b[cur_lv];
                        }
                        augmented = true;
                        match_count += 1;
                        break 'dfs;
                    } else {
                        // Matched B-node: push its matched A-node onto DFS stack.
                        let next_a = match_b[b_slot];
                        chosen_b[lvl]     = b_slot;
                        dfs_stk[lvl].1    = ei; // save scan position for backtrack
                        if st_top < MAX_NODES {
                            dfs_stk[st_top] = (next_a, 0);
                            st_top += 1;
                        }
                        found_next = true;
                        break;
                    }
                }

                if !found_next && !augmented {
                    // No viable path through this A-node: backtrack.
                    st_top -= 1;
                }
            }
            let _ = augmented; // suppress unused warning
        }

        // ── Step 3: collect matched pairs (sorted by left vec for determinism) ─
        let mut out_count = 0usize;
        for ki in 0..node_count {
            let a_slot = node_slots[ki];
            if slot_color[a_slot] != 0 { continue; }
            let b_slot = match_a[a_slot];
            if b_slot == NIL { continue; }
            if out_count < N {
                if let (Some(a_rec), Some(b_rec)) = (self.nodes[a_slot], self.nodes[b_slot]) {
                    left_vecs[out_count]  = a_rec.vector;
                    right_vecs[out_count] = b_rec.vector;
                    out_count += 1;
                }
            }
        }

        (left_vecs, right_vecs, match_count, true, node_count)
    }

    /// V2.93: 2-edge-connected components (2ECCs) of the live kernel graph.
    ///
    /// Two nodes u, v are in the same 2ECC iff there exist ≥2 edge-disjoint
    /// paths between them (i.e., no single edge removal can disconnect them).
    /// Every vertex belongs to exactly one 2ECC; bridges are the inter-component
    /// boundary edges.
    ///
    /// Returns `(vecs, comp_ids, node_count, comp_count)`:
    ///   - `vecs[0..node_count]`     — live nodes sorted by (comp_id, as_u64()).
    ///   - `comp_ids[0..node_count]` — 0-indexed 2ECC ID for each node.
    ///   - `node_count`              — total live nodes.
    ///   - `comp_count`              — number of distinct 2ECCs.
    ///
    /// Algorithm: Phase 1 — Tarjan low-link bridge detection on the undirected
    /// projection, O(V+E).  Phase 2 — BFS ignoring bridge edges to label each
    /// connected component, O(V+E).  Total O(V+E), no_std safe.
    ///
    /// Self-loops are ignored (they can never be bridges and don't affect
    /// 2ECC membership).  A single isolated node forms its own singleton 2ECC.
    ///
    /// OS analogy: groups of kernel subsystems where any single IPC link can
    /// fail without partitioning the group — analogous to bonded network
    /// interfaces or redundant bus paths in a fault-tolerant system fabric.
    pub fn graph_2ecc_inner<const N: usize>(&self) -> ([VectorAddress; N], [u8; N], usize, usize) {
        let zero = VectorAddress::new(0, 0, 0, 0);
        let mut vecs     = [zero; N];
        let mut comp_ids = [0u8;  N];

        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        if node_count == 0 {
            return (vecs, comp_ids, 0, 0);
        }

        // ── Phase 1: Tarjan bridge-finding (undirected projection) ──────────
        const UNVISITED: u32   = u32::MAX;
        const NO_PAR_EI: usize = MAX_EDGES;

        let mut disc      = [UNVISITED; MAX_NODES];
        let mut low       = [0u32;      MAX_NODES];
        let mut par_ei    = [NO_PAR_EI; MAX_NODES]; // edge we arrived on
        let mut par_slot  = [MAX_NODES;  MAX_NODES]; // parent node slot
        let mut is_bridge = [false;     MAX_EDGES];  // edge-index → bridge?

        let mut timer = 0u32;
        let mut dfs_stack: [(usize, usize); MAX_NODES] = [(0, 0); MAX_NODES];

        for ki in 0..node_count {
            let start_slot = node_slots[ki];
            if disc[start_slot] != UNVISITED { continue; }

            disc[start_slot] = timer;
            low[start_slot]  = timer;
            timer           += 1;
            dfs_stack[0]     = (start_slot, 0);
            let mut st_top   = 1usize;

            while st_top > 0 {
                let fi = st_top - 1;
                let (cur_slot, scan_ei) = dfs_stack[fi];
                let cur_id = match self.nodes[cur_slot] {
                    Some(r) => r.spec.node_id,
                    None    => { st_top -= 1; continue; }
                };

                let mut found = false;
                let mut ei    = scan_ei;

                while ei < MAX_EDGES {
                    let edge = match self.edges[ei] {
                        Some(e) => e,
                        None    => { ei += 1; continue; }
                    };

                    let nbr_id = if edge.spec.from_node == cur_id {
                        edge.spec.to_node
                    } else if edge.spec.to_node == cur_id {
                        edge.spec.from_node
                    } else {
                        ei += 1; continue;
                    };

                    let nbr_slot = match self.node_slot_by_id(nbr_id) {
                        Some(s) => s,
                        None    => { ei += 1; continue; }
                    };
                    if nbr_slot == cur_slot { ei += 1; continue; } // self-loop
                    if ei == par_ei[cur_slot] { ei += 1; continue; } // parent edge

                    if disc[nbr_slot] == UNVISITED {
                        disc[nbr_slot]     = timer;
                        low[nbr_slot]      = timer;
                        timer             += 1;
                        par_ei[nbr_slot]   = ei;
                        par_slot[nbr_slot] = cur_slot;
                        dfs_stack[fi].1    = ei + 1;
                        dfs_stack[st_top]  = (nbr_slot, 0);
                        st_top            += 1;
                        found              = true;
                        break;
                    } else {
                        if disc[nbr_slot] < low[cur_slot] {
                            low[cur_slot] = disc[nbr_slot];
                        }
                        ei += 1;
                    }
                }

                if !found {
                    st_top -= 1;
                    let p = par_slot[cur_slot];
                    if p != MAX_NODES {
                        if low[cur_slot] < low[p] {
                            low[p] = low[cur_slot];
                        }
                        // Bridge: low[child] > disc[parent] (strictly >)
                        if low[cur_slot] > disc[p] {
                            let ei_b = par_ei[cur_slot];
                            if ei_b < MAX_EDGES {
                                is_bridge[ei_b] = true;
                            }
                        }
                    }
                }
            }
        }

        // ── Phase 2: BFS on non-bridge undirected edges ─────────────────────
        let mut comp_slot: [u8; MAX_NODES]    = [u8::MAX; MAX_NODES];
        let mut bfs_queue: [usize; MAX_NODES] = [0;       MAX_NODES];
        let mut comp_count = 0usize;

        for ki in 0..node_count {
            let start_slot = node_slots[ki];
            if comp_slot[start_slot] != u8::MAX { continue; }

            let cid = comp_count.min(254) as u8;
            comp_count += 1;
            comp_slot[start_slot] = cid;

            bfs_queue[0] = start_slot;
            let mut bfs_head = 0usize;
            let mut bfs_tail = 1usize;

            while bfs_head < bfs_tail {
                let cur_slot = bfs_queue[bfs_head];
                bfs_head += 1;

                let cur_id = match self.nodes[cur_slot] {
                    Some(r) => r.spec.node_id,
                    None    => continue,
                };

                for ei in 0..MAX_EDGES {
                    if is_bridge[ei] { continue; }
                    let edge = match self.edges[ei] {
                        Some(e) => e,
                        None    => continue,
                    };

                    let nbr_id = if edge.spec.from_node == cur_id {
                        edge.spec.to_node
                    } else if edge.spec.to_node == cur_id {
                        edge.spec.from_node
                    } else {
                        continue;
                    };

                    let nbr_slot = match self.node_slot_by_id(nbr_id) {
                        Some(s) => s,
                        None    => continue,
                    };
                    if nbr_slot == cur_slot { continue; } // self-loop

                    if comp_slot[nbr_slot] == u8::MAX {
                        comp_slot[nbr_slot] = cid;
                        if bfs_tail < MAX_NODES {
                            bfs_queue[bfs_tail] = nbr_slot;
                            bfs_tail += 1;
                        }
                    }
                }
            }
        }

        // ── Phase 3: build output sorted by (comp_id, vecs.as_u64()) ────────
        let out_count = node_count.min(N);
        for ki in 0..out_count {
            let slot = node_slots[ki];
            if let Some(node) = self.nodes[slot] {
                vecs[ki]     = node.vector;
                comp_ids[ki] = comp_slot[slot];
            }
        }

        for i in 1..out_count {
            let mut j = i;
            while j > 0 {
                let a = (comp_ids[j - 1], vecs[j - 1].as_u64());
                let b = (comp_ids[j],     vecs[j].as_u64());
                if a > b {
                    comp_ids.swap(j - 1, j);
                    vecs.swap(j - 1, j);
                    j -= 1;
                } else {
                    break;
                }
            }
        }

        (vecs, comp_ids, node_count, comp_count)
    }

    /// V2.94: k-truss decomposition (edge-peeling, Wang & Cheng 2012 simplified).
    ///
    /// Assigns each live node a "trussness" = max k such that the node has an
    /// incident edge in the k-truss.  The k-truss is the maximal subgraph where
    /// every edge participates in ≥ k−2 triangles **within** the subgraph.
    ///
    /// Strictly finer than k-core: every k-truss ⊆ (k−1)-core.
    /// Isolated nodes (no edges) → trussness = 0.
    /// Any edge (no triangles) → trussness = 2.
    /// Triangle edge → trussness ≥ 3 (≥ 1 triangle).
    ///
    /// Algorithm:
    ///   1. Build undirected deduped edge list.
    ///   2. For each edge (u,v) compute support = |N(u) ∩ N(v)| (triangle count).
    ///   3. For k = 3, 4, …: iteratively remove active edges with support < k−2,
    ///      decrementing support of surviving edges that shared a triangle.
    ///   4. Edges that survive all rounds get trussness = k_final.
    ///      Edges removed at round k get trussness = k−1.
    ///   5. Node trussness = max trussness of incident edges.
    ///
    /// Returns (vecs, trussness, node_count, max_trussness):
    ///   vecs[0..n]      — nodes sorted trussness-descending, then as_u64 ascending
    ///   trussness[0..n] — per-node trussness (0 = isolated)
    ///   node_count      — total live nodes
    ///   max_trussness   — graph truss number
    pub fn graph_truss_inner<const N: usize>(&self) -> ([VectorAddress; N], [u8; N], usize, u8) {
        const ZERO: VectorAddress = VectorAddress::new(0, 0, 0, 0);

        // Collect live node slots.
        let mut node_slots = [0usize; MAX_NODES];
        let mut nc = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[nc] = i;
                nc += 1;
            }
        }
        if nc == 0 {
            return ([ZERO; N], [0u8; N], 0, 0);
        }

        // Build undirected edge list: eu[i] = lower slot, ev[i] = higher slot.
        let mut eu = [0u8; MAX_EDGES];
        let mut ev = [0u8; MAX_EDGES];
        let mut ec = 0usize;

        'edge_scan: for i in 0..MAX_EDGES {
            let edge = match self.edges[i] {
                Some(e) => e,
                None => continue,
            };
            let us = match self.node_slot_by_id(edge.spec.from_node) {
                Some(s) => s,
                None => continue,
            };
            let vs = match self.node_slot_by_id(edge.spec.to_node) {
                Some(s) => s,
                None => continue,
            };
            if us == vs { continue; } // self-loop
            let (a, b) = if us < vs {
                (us as u8, vs as u8)
            } else {
                (vs as u8, us as u8)
            };
            // Dedup: skip if already added.
            for k in 0..ec {
                if eu[k] == a && ev[k] == b { continue 'edge_scan; }
            }
            if ec < MAX_EDGES {
                eu[ec] = a;
                ev[ec] = b;
                ec += 1;
            }
        }

        // Compute initial triangle support: support[ei] = |N(a) ∩ N(b)|.
        let mut sup    = [0u8; MAX_EDGES];
        let mut active = [true; MAX_EDGES];

        for ei in 0..ec {
            let a = eu[ei] as usize;
            let b = ev[ei] as usize;
            let mut cnt = 0u8;
            // For each edge ej incident to a (other than ei), get other endpoint w.
            for ej in 0..ec {
                if ej == ei { continue; }
                let x = eu[ej] as usize;
                let y = ev[ej] as usize;
                let w = if x == a { y } else if y == a { x } else { continue };
                if w == b { continue; }
                // Check if (b, w) is also in the edge list.
                for ek in 0..ec {
                    if ek == ei { continue; }
                    let px = eu[ek] as usize;
                    let py = ev[ek] as usize;
                    if (px == b && py == w) || (px == w && py == b) {
                        cnt = cnt.saturating_add(1);
                        break;
                    }
                }
            }
            sup[ei] = cnt;
        }

        // Truss peeling.
        let mut edge_truss = [2u8; MAX_EDGES]; // baseline: every edge is in 2-truss

        let mut k = 3u32;
        loop {
            let thresh = (k - 2) as u8;
            // Cascade: remove all active edges with support < thresh.
            let mut any_removed = true;
            while any_removed {
                any_removed = false;
                for ei in 0..ec {
                    if !active[ei] { continue; }
                    if sup[ei] >= thresh { continue; }

                    active[ei] = false;
                    edge_truss[ei] = (k - 1) as u8;
                    any_removed = true;

                    // Decrement support of edges sharing a triangle with (a, b).
                    let a = eu[ei] as usize;
                    let b = ev[ei] as usize;
                    for ej in 0..ec {
                        if !active[ej] { continue; }
                        let x = eu[ej] as usize;
                        let y = ev[ej] as usize;
                        let w = if x == a { y } else if y == a { x } else { continue };
                        if w == b { continue; }
                        // (a, w) is edge ej; find active edge (b, w).
                        for bwk in 0..ec {
                            if !active[bwk] { continue; }
                            let px = eu[bwk] as usize;
                            let py = ev[bwk] as usize;
                            if (px == b && py == w) || (px == w && py == b) {
                                if sup[ej]  > 0 { sup[ej]  -= 1; }
                                if sup[bwk] > 0 { sup[bwk] -= 1; }
                                break;
                            }
                        }
                    }
                }
            }
            // All remaining active edges have support >= thresh → they are in k-truss.
            let has_active = {
                let mut found = false;
                for i in 0..ec { if active[i] { found = true; break; } }
                found
            };
            if !has_active { break; }
            if k >= 254 { break; }
            // Mark remaining edges with current k (may be updated later).
            for ei in 0..ec {
                if active[ei] { edge_truss[ei] = k as u8; }
            }
            k += 1;
        }

        // Per-node trussness = max over incident edge trussness values.
        let mut node_truss = [0u8; MAX_NODES];
        for ei in 0..ec {
            let t = edge_truss[ei];
            let a = eu[ei] as usize;
            let b = ev[ei] as usize;
            if t > node_truss[a] { node_truss[a] = t; }
            if t > node_truss[b] { node_truss[b] = t; }
        }

        // Sort: trussness descending, then as_u64 ascending (stable tie-break).
        let mut sorted = node_slots;
        for i in 1..nc {
            let s = sorted[i];
            let t = node_truss[s];
            let v = self.nodes[s].map(|r| r.vector.as_u64()).unwrap_or(u64::MAX);
            let mut j = i;
            while j > 0 {
                let ps = sorted[j - 1];
                let pt = node_truss[ps];
                let pv = self.nodes[ps].map(|r| r.vector.as_u64()).unwrap_or(u64::MAX);
                if pt < t || (pt == t && pv > v) {
                    sorted[j] = sorted[j - 1];
                    j -= 1;
                } else {
                    break;
                }
            }
            sorted[j] = s;
        }

        let copy_len = nc.min(N);
        let mut out_vecs  = [ZERO; N];
        let mut out_truss = [0u8; N];
        for i in 0..copy_len {
            let slot = sorted[i];
            out_vecs[i]  = self.nodes[slot].map(|r| r.vector).unwrap_or(ZERO);
            out_truss[i] = node_truss[slot];
        }
        let max_truss = if copy_len > 0 { out_truss[0] } else { 0 };
        (out_vecs, out_truss, nc, max_truss)
    }

    /// V2.95: Maximum clique — iterative Bron-Kerbosch with Tomita pivot.
    ///
    /// Returns `(clique_vecs, clique_size, clique_count, node_count)`:
    ///   - `clique_vecs[0..clique_size]` — a representative maximum clique,
    ///     sorted ascending by VectorAddress.
    ///   - `clique_size`  — ω(G), the clique number (0 if no nodes).
    ///   - `clique_count` — number of distinct maximum-size cliques found.
    ///   - `node_count`   — total live nodes.
    ///
    /// Undirected projection: both A→B and B→A are treated as edge A–B.
    /// Self-loops are excluded.  Invariant: clique_size ≥ max_kcore (every
    /// k-clique is a (k-1)-core) and clique_size ≥ max_truss − 1.
    pub fn graph_clique_inner<const N: usize>(&self) -> ([VectorAddress; N], usize, usize, usize) {
        const ZERO: VectorAddress = VectorAddress::new(0, 0, 0, 0);
        // Practical BK depth bound: ω(G) ≤ 128; in practice ≤ 30 for most graphs.
        const BK_MAX: usize = 128;

        // ── 1. Collect live node slots ───────────────────────────────────────
        let mut node_slots = [0usize; MAX_NODES];
        let mut nc = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[nc] = i;
                nc += 1;
            }
        }
        if nc == 0 {
            return ([ZERO; N], 0, 0, 0);
        }

        // ── 2. Build index→slot mapping and undirected adjacency bitsets ─────
        let mut slot_to_idx = [u8::MAX; MAX_NODES];
        for (idx, &s) in node_slots[..nc].iter().enumerate() {
            slot_to_idx[s] = idx as u8;
        }
        // adj[i] = bitmask of undirected neighbours of node-index i
        let mut adj = [0u128; MAX_NODES];
        for i in 0..MAX_EDGES {
            let edge = match self.edges[i] {
                Some(e) => e,
                None    => continue,
            };
            let us = match self.node_slot_by_id(edge.spec.from_node) {
                Some(s) => s,
                None    => continue,
            };
            let vs = match self.node_slot_by_id(edge.spec.to_node) {
                Some(s) => s,
                None    => continue,
            };
            if us == vs { continue; } // self-loop
            let ui = slot_to_idx[us];
            let vi = slot_to_idx[vs];
            if ui == u8::MAX || vi == u8::MAX { continue; }
            let ui = ui as usize;
            let vi = vi as usize;
            adj[ui] |= 1u128 << vi;
            adj[vi] |= 1u128 << ui;
        }

        // ── 3. Iterative Bron-Kerbosch with Tomita pivot ─────────────────────
        // Frame stores state for one recursive BK call level.
        #[derive(Copy, Clone)]
        struct BkFrame {
            r:           u128, // current partial clique (bitmask of node indices)
            p:           u128, // remaining candidates
            x:           u128, // excluded (already processed at this level or above)
            to_try:      u128, // P \ N(pivot) — subset of P still to branch on
            came_from_v: u8,   // node index that created this frame; 0xFF = root
        }

        // Tomita pivot: u from P∪X maximising |P ∩ N(u)|.
        fn choose_pivot(p_x: u128, p: u128, adj: &[u128; MAX_NODES]) -> usize {
            let mut best     = p_x.trailing_zeros() as usize;
            let mut best_cnt = 0u32;
            let mut mask = p_x;
            while mask != 0 {
                let u   = mask.trailing_zeros() as usize;
                mask   &= mask.wrapping_sub(1);
                let cnt = (p & adj[u]).count_ones();
                if cnt > best_cnt {
                    best_cnt = cnt;
                    best     = u;
                }
            }
            best
        }

        let all_p: u128 = if nc >= 128 { u128::MAX } else { (1u128 << nc) - 1 };
        let pivot0   = choose_pivot(all_p, all_p, &adj);
        let to_try0  = all_p & !adj[pivot0];

        let zero_frame = BkFrame { r: 0, p: 0, x: 0, to_try: 0, came_from_v: 0xFF };
        let mut stk    = [zero_frame; BK_MAX];
        stk[0] = BkFrame { r: 0, p: all_p, x: 0, to_try: to_try0, came_from_v: 0xFF };
        let mut depth  = 1usize;

        let mut best_r       = 0u128;
        let mut best_size    = 0usize;
        let mut clique_count = 0usize;

        while depth > 0 {
            let fi = depth - 1;

            // P empty → maximal clique iff X empty; always pop.
            if stk[fi].p == 0 {
                if stk[fi].x == 0 {
                    let size = stk[fi].r.count_ones() as usize;
                    if size > best_size {
                        best_size    = size;
                        best_r       = stk[fi].r;
                        clique_count = 1;
                    } else if size == best_size && size > 0 {
                        clique_count = clique_count.saturating_add(1);
                    }
                }
                depth -= 1;
                if depth > 0 && stk[fi].came_from_v != 0xFF {
                    let v   = stk[fi].came_from_v as usize;
                    let pfi = depth - 1;
                    stk[pfi].p &= !(1u128 << v);
                    stk[pfi].x |=   1u128 << v;
                }
                continue;
            }

            // to_try empty → all necessary branches at this level exhausted; pop.
            if stk[fi].to_try == 0 {
                depth -= 1;
                if depth > 0 && stk[fi].came_from_v != 0xFF {
                    let v   = stk[fi].came_from_v as usize;
                    let pfi = depth - 1;
                    stk[pfi].p &= !(1u128 << v);
                    stk[pfi].x |=   1u128 << v;
                }
                continue;
            }

            // Pick the lowest-index vertex from to_try and branch on it.
            let v = stk[fi].to_try.trailing_zeros() as usize;
            stk[fi].to_try &= !(1u128 << v);

            let new_r  = stk[fi].r | (1u128 << v);
            let new_p  = stk[fi].p & adj[v];
            let new_x  = stk[fi].x & adj[v];
            let new_to_try = if new_p == 0 {
                0
            } else {
                let new_px     = new_p | new_x;
                let cpivot     = choose_pivot(new_px, new_p, &adj);
                new_p & !adj[cpivot]
            };

            if depth < BK_MAX {
                stk[depth] = BkFrame {
                    r:           new_r,
                    p:           new_p,
                    x:           new_x,
                    to_try:      new_to_try,
                    came_from_v: v as u8,
                };
                depth += 1;
            }
            // depth overflow: skip this branch (safety cap; ω ≤ 128 always)
        }

        // ── 4. Reconstruct and sort clique VectorAddresses ───────────────────
        let mut clique_raw = [ZERO; MAX_NODES];
        let mut raw_n      = 0usize;
        let mut mask       = best_r;
        while mask != 0 && raw_n < MAX_NODES {
            let idx    = mask.trailing_zeros() as usize;
            mask      &= mask.wrapping_sub(1);
            let slot   = node_slots[idx];
            clique_raw[raw_n] = self.nodes[slot].map(|r| r.vector).unwrap_or(ZERO);
            raw_n += 1;
        }
        // Insertion sort ascending by VectorAddress.as_u64()
        for i in 1..raw_n {
            let key   = clique_raw[i];
            let key_u = key.as_u64();
            let mut j = i;
            while j > 0 && clique_raw[j - 1].as_u64() > key_u {
                clique_raw[j] = clique_raw[j - 1];
                j -= 1;
            }
            clique_raw[j] = key;
        }
        let mut out_vecs = [ZERO; N];
        let copy_len     = raw_n.min(N);
        for i in 0..copy_len {
            out_vecs[i] = clique_raw[i];
        }

        (out_vecs, best_size, clique_count, nc)
    }

    pub fn graph_independent_set_inner<const N: usize>(&self) -> ([VectorAddress; N], usize, usize, usize) {
        const ZERO: VectorAddress = VectorAddress::new(0, 0, 0, 0);
        const BK_MAX: usize = 128;

        // ── 1. Collect live node slots ───────────────────────────────────────
        let mut node_slots = [0usize; MAX_NODES];
        let mut nc = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[nc] = i;
                nc += 1;
            }
        }
        if nc == 0 {
            return ([ZERO; N], 0, 0, 0);
        }

        // ── 2. Build index→slot mapping and undirected adjacency bitsets ─────
        let mut slot_to_idx = [u8::MAX; MAX_NODES];
        for (idx, &s) in node_slots[..nc].iter().enumerate() {
            slot_to_idx[s] = idx as u8;
        }
        let mut adj = [0u128; MAX_NODES];
        for i in 0..MAX_EDGES {
            let edge = match self.edges[i] {
                Some(e) => e,
                None    => continue,
            };
            let us = match self.node_slot_by_id(edge.spec.from_node) {
                Some(s) => s,
                None    => continue,
            };
            let vs = match self.node_slot_by_id(edge.spec.to_node) {
                Some(s) => s,
                None    => continue,
            };
            if us == vs { continue; }
            let ui = slot_to_idx[us];
            let vi = slot_to_idx[vs];
            if ui == u8::MAX || vi == u8::MAX { continue; }
            let ui = ui as usize;
            let vi = vi as usize;
            adj[ui] |= 1u128 << vi;
            adj[vi] |= 1u128 << ui;
        }

        // ── 3. Build complement adjacency ────────────────────────────────────
        // comp[i] = all_nodes except i itself and its original-graph neighbours.
        // Max IS in G = max clique in complement graph G̅.
        let all_nodes: u128 = if nc >= 128 { u128::MAX } else { (1u128 << nc) - 1 };
        let mut comp = [0u128; MAX_NODES];
        for i in 0..nc {
            comp[i] = all_nodes & !adj[i] & !(1u128 << i);
        }

        // ── 4. Iterative Bron-Kerbosch with Tomita pivot on G̅ ───────────────
        #[derive(Copy, Clone)]
        struct BkFrame {
            r:           u128,
            p:           u128,
            x:           u128,
            to_try:      u128,
            came_from_v: u8,
        }

        fn choose_pivot_comp(p_x: u128, p: u128, comp: &[u128; MAX_NODES]) -> usize {
            let mut best     = p_x.trailing_zeros() as usize;
            let mut best_cnt = 0u32;
            let mut mask = p_x;
            while mask != 0 {
                let u   = mask.trailing_zeros() as usize;
                mask   &= mask.wrapping_sub(1);
                let cnt = (p & comp[u]).count_ones();
                if cnt > best_cnt {
                    best_cnt = cnt;
                    best     = u;
                }
            }
            best
        }

        let pivot0  = choose_pivot_comp(all_nodes, all_nodes, &comp);
        let to_try0 = all_nodes & !comp[pivot0];

        let zero_frame = BkFrame { r: 0, p: 0, x: 0, to_try: 0, came_from_v: 0xFF };
        let mut stk    = [zero_frame; BK_MAX];
        stk[0] = BkFrame { r: 0, p: all_nodes, x: 0, to_try: to_try0, came_from_v: 0xFF };
        let mut depth  = 1usize;

        let mut best_r   = 0u128;
        let mut best_size = 0usize;
        let mut is_count  = 0usize;

        while depth > 0 {
            let fi = depth - 1;

            if stk[fi].p == 0 {
                if stk[fi].x == 0 {
                    let size = stk[fi].r.count_ones() as usize;
                    if size > best_size {
                        best_size = size;
                        best_r    = stk[fi].r;
                        is_count  = 1;
                    } else if size == best_size && size > 0 {
                        is_count = is_count.saturating_add(1);
                    }
                }
                depth -= 1;
                if depth > 0 && stk[fi].came_from_v != 0xFF {
                    let v   = stk[fi].came_from_v as usize;
                    let pfi = depth - 1;
                    stk[pfi].p &= !(1u128 << v);
                    stk[pfi].x |=   1u128 << v;
                }
                continue;
            }

            if stk[fi].to_try == 0 {
                depth -= 1;
                if depth > 0 && stk[fi].came_from_v != 0xFF {
                    let v   = stk[fi].came_from_v as usize;
                    let pfi = depth - 1;
                    stk[pfi].p &= !(1u128 << v);
                    stk[pfi].x |=   1u128 << v;
                }
                continue;
            }

            let v = stk[fi].to_try.trailing_zeros() as usize;
            stk[fi].to_try &= !(1u128 << v);

            let new_r  = stk[fi].r | (1u128 << v);
            let new_p  = stk[fi].p & comp[v];
            let new_x  = stk[fi].x & comp[v];
            let new_to_try = if new_p == 0 {
                0
            } else {
                let new_px = new_p | new_x;
                let cpivot = choose_pivot_comp(new_px, new_p, &comp);
                new_p & !comp[cpivot]
            };

            if depth < BK_MAX {
                stk[depth] = BkFrame {
                    r:           new_r,
                    p:           new_p,
                    x:           new_x,
                    to_try:      new_to_try,
                    came_from_v: v as u8,
                };
                depth += 1;
            }
        }

        // ── 5. Reconstruct and sort IS VectorAddresses ───────────────────────
        let mut is_raw = [ZERO; MAX_NODES];
        let mut raw_n  = 0usize;
        let mut mask   = best_r;
        while mask != 0 && raw_n < MAX_NODES {
            let idx   = mask.trailing_zeros() as usize;
            mask     &= mask.wrapping_sub(1);
            let slot  = node_slots[idx];
            is_raw[raw_n] = self.nodes[slot].map(|r| r.vector).unwrap_or(ZERO);
            raw_n += 1;
        }
        for i in 1..raw_n {
            let key   = is_raw[i];
            let key_u = key.as_u64();
            let mut j = i;
            while j > 0 && is_raw[j - 1].as_u64() > key_u {
                is_raw[j] = is_raw[j - 1];
                j -= 1;
            }
            is_raw[j] = key;
        }
        let mut out_vecs = [ZERO; N];
        let copy_len     = raw_n.min(N);
        for i in 0..copy_len {
            out_vecs[i] = is_raw[i];
        }

        (out_vecs, best_size, is_count, nc)
    }

    /// V2.97: Minimum vertex cover of the live kernel graph.
    ///
    /// Returns `(cover_vecs, cover_size, is_exact, node_count)`:
    /// - `cover_vecs[0..cover_size]` — cover vertices sorted ascending by as_u64().
    /// - `cover_size`                — |min vertex cover|; exact for bipartite, ≤2× opt for general.
    /// - `is_exact`                  — true iff graph is bipartite (König gives exact min cover).
    /// - `node_count`                — total live nodes.
    ///
    /// Bipartite: BFS 2-colouring + Kuhn's max matching + König construction:
    ///   T = (A \ Z_A) ∪ Z_B  where Z is alternating-path reachability from unmatched A-nodes.
    ///   |T| = |max matching| = τ(G) exactly.  Gallai: α(G) + τ(G) = node_count.
    ///
    /// General (non-bipartite): greedy maximal matching — add both endpoints of each
    /// uncovered edge; result is a valid cover with cover_size ≤ 2 × τ(G).
    pub fn graph_vertex_cover_inner<const N: usize>(
        &self,
    ) -> ([VectorAddress; N], usize, bool, usize) {
        const NIL: usize = usize::MAX;
        let zero = VectorAddress::new(0, 0, 0, 0);
        let mut cover_vecs = [zero; N];

        // ── 1. Compact live node slots ───────────────────────────────────────
        let mut node_slots  = [0usize; MAX_NODES];
        let mut node_count  = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }
        if node_count == 0 {
            return (cover_vecs, 0, true, 0);
        }

        // ── 2. BFS 2-colouring (undirected) ─────────────────────────────────
        const UNCOLORED: u8 = u8::MAX;
        let mut slot_color  = [UNCOLORED; MAX_NODES];
        let mut is_bipartite = true;
        {
            let mut q  = [0usize; MAX_NODES];
            let mut qh = 0usize;
            let mut qt = 0usize;

            'outer: for ki in 0..node_count {
                let start = node_slots[ki];
                if slot_color[start] != UNCOLORED { continue; }
                slot_color[start] = 0;
                q[qt] = start; qt += 1;
                while qh < qt {
                    let cur        = q[qh]; qh += 1;
                    let cur_color  = slot_color[cur];
                    let next_color = 1 - cur_color;
                    let cur_id = match self.nodes[cur] {
                        Some(r) => r.spec.node_id,
                        None    => continue,
                    };
                    for ei in 0..MAX_EDGES {
                        let edge = match self.edges[ei] { Some(e) => e, None => continue };
                        let nbr_id = if edge.spec.from_node == cur_id {
                            edge.spec.to_node
                        } else if edge.spec.to_node == cur_id {
                            edge.spec.from_node
                        } else {
                            continue
                        };
                        let nbr = match self.node_slot_by_id(nbr_id) {
                            Some(s) => s,
                            None    => continue,
                        };
                        if nbr == cur { continue; } // self-loop
                        if slot_color[nbr] == UNCOLORED {
                            slot_color[nbr] = next_color;
                            if qt < MAX_NODES { q[qt] = nbr; qt += 1; }
                        } else if slot_color[nbr] == cur_color {
                            is_bipartite = false;
                            break 'outer;
                        }
                    }
                }
            }
        }

        if is_bipartite {
            // ── 3. Kuhn's augmenting-path matching (identical to bipartite_match_inner) ──
            let mut match_a = [NIL; MAX_NODES]; // A-slot → matched B-slot
            let mut match_b = [NIL; MAX_NODES]; // B-slot → matched A-slot

            for ki in 0..node_count {
                let start_a = node_slots[ki];
                if slot_color[start_a] != 0 { continue; } // only A-side (color 0)
                if match_a[start_a] != NIL  { continue; } // already matched

                let mut visited_b = [false; MAX_NODES];
                let mut dfs_stk:  [(usize, usize); MAX_NODES] = [(0, 0); MAX_NODES];
                let mut chosen_b: [usize; MAX_NODES] = [NIL; MAX_NODES];
                let mut st_top    = 1usize;
                dfs_stk[0]        = (start_a, 0);
                let mut augmented = false;

                'dfs: while st_top > 0 {
                    let lvl             = st_top - 1;
                    let (a_slot, mut ei) = dfs_stk[lvl];
                    let a_id = match self.nodes[a_slot] {
                        Some(r) => r.spec.node_id,
                        None    => { st_top -= 1; continue; }
                    };
                    let mut found_next = false;
                    while ei < MAX_EDGES {
                        let edge = match self.edges[ei] {
                            Some(e) => e,
                            None    => { ei += 1; continue; }
                        };
                        let nbr_id = if edge.spec.from_node == a_id {
                            edge.spec.to_node
                        } else if edge.spec.to_node == a_id {
                            edge.spec.from_node
                        } else {
                            ei += 1; continue;
                        };
                        let b_slot = match self.node_slot_by_id(nbr_id) {
                            Some(s) => s,
                            None    => { ei += 1; continue; }
                        };
                        if b_slot == a_slot        { ei += 1; continue; } // self-loop
                        if slot_color[b_slot] != 1 { ei += 1; continue; } // only B-side
                        if visited_b[b_slot]       { ei += 1; continue; }
                        visited_b[b_slot] = true;
                        ei += 1;
                        if match_b[b_slot] == NIL {
                            // Free B-node: augment from level lvl back to 0.
                            chosen_b[lvl] = b_slot;
                            let mut cur_b  = b_slot;
                            let mut cur_lv = lvl;
                            loop {
                                let cur_a = dfs_stk[cur_lv].0;
                                match_a[cur_a] = cur_b;
                                match_b[cur_b] = cur_a;
                                if cur_lv == 0 { break; }
                                cur_lv -= 1;
                                cur_b   = chosen_b[cur_lv];
                            }
                            augmented = true;
                            break 'dfs;
                        } else {
                            let next_a      = match_b[b_slot];
                            chosen_b[lvl]   = b_slot;
                            dfs_stk[lvl].1  = ei;
                            if st_top < MAX_NODES {
                                dfs_stk[st_top] = (next_a, 0);
                                st_top += 1;
                            }
                            found_next = true;
                            break;
                        }
                    }
                    if !found_next && !augmented { st_top -= 1; }
                }
                let _ = augmented;
            }

            // ── 4. König's construction: alternating-path BFS from unmatched A-nodes ──
            // Z = nodes reachable by alternating paths:
            //   A-side → follow unmatched edges to B (b != match_a[a])
            //   B-side → follow matched edge back to A (a = match_b[b])
            // Cover = (A \ Z_A) ∪ Z_B
            let mut in_z = [false; MAX_NODES];
            let mut q    = [0usize; MAX_NODES];
            let mut qh   = 0usize;
            let mut qt   = 0usize;

            for ki in 0..node_count {
                let s = node_slots[ki];
                if slot_color[s] == 0 && match_a[s] == NIL {
                    in_z[s] = true;
                    q[qt] = s; qt += 1;
                }
            }
            while qh < qt {
                let cur    = q[qh]; qh += 1;
                let cur_id = match self.nodes[cur] { Some(r) => r.spec.node_id, None => continue };
                if slot_color[cur] == 0 {
                    // A-node in Z: follow unmatched edges to B-side.
                    for ei in 0..MAX_EDGES {
                        let edge = match self.edges[ei] { Some(e) => e, None => continue };
                        let nbr_id = if edge.spec.from_node == cur_id {
                            edge.spec.to_node
                        } else if edge.spec.to_node == cur_id {
                            edge.spec.from_node
                        } else {
                            continue
                        };
                        let b = match self.node_slot_by_id(nbr_id) { Some(s) => s, None => continue };
                        if b == cur { continue; }              // self-loop
                        if slot_color[b] != 1 { continue; }   // only B-side
                        if match_a[cur] == b { continue; }     // skip the matched edge
                        if !in_z[b] {
                            in_z[b] = true;
                            if qt < MAX_NODES { q[qt] = b; qt += 1; }
                        }
                    }
                } else {
                    // B-node in Z: follow matched edge to A-side.
                    let a = match_b[cur];
                    if a != NIL && !in_z[a] {
                        in_z[a] = true;
                        if qt < MAX_NODES { q[qt] = a; qt += 1; }
                    }
                }
            }

            // Build cover = (A not in Z) + (B in Z), sorted by as_u64().
            let mut cover_slots = [0usize; MAX_NODES];
            let mut n_cover     = 0usize;
            for ki in 0..node_count {
                let s = node_slots[ki];
                let in_cover = if slot_color[s] == 0 { !in_z[s] } else { in_z[s] };
                if in_cover { cover_slots[n_cover] = s; n_cover += 1; }
            }
            for i in 1..n_cover {
                let mut j = i;
                while j > 0 {
                    let sj  = cover_slots[j];
                    let sjm = cover_slots[j - 1];
                    let vj  = self.nodes[sj] .map(|r| r.vector.as_u64()).unwrap_or(0);
                    let vjm = self.nodes[sjm].map(|r| r.vector.as_u64()).unwrap_or(0);
                    if vj < vjm { cover_slots.swap(j, j - 1); j -= 1; } else { break; }
                }
            }
            let cover_size = n_cover.min(N);
            for i in 0..cover_size {
                cover_vecs[i] = self.nodes[cover_slots[i]].map(|r| r.vector).unwrap_or(zero);
            }
            (cover_vecs, cover_size, true, node_count)
        } else {
            // ── 3. 2-approximation: greedy maximal matching ──────────────────
            // For each edge (u,v) with neither endpoint covered, cover both.
            let mut covered     = [false; MAX_NODES];
            for ei in 0..MAX_EDGES {
                let edge = match self.edges[ei] { Some(e) => e, None => continue };
                if edge.spec.from_node == edge.spec.to_node { continue; } // self-loop
                let us = match self.node_slot_by_id(edge.spec.from_node) { Some(s) => s, None => continue };
                let vs = match self.node_slot_by_id(edge.spec.to_node)   { Some(s) => s, None => continue };
                if covered[us] || covered[vs] { continue; }
                covered[us] = true;
                covered[vs] = true;
            }

            let mut cover_slots = [0usize; MAX_NODES];
            let mut n_cover     = 0usize;
            for ki in 0..node_count {
                let s = node_slots[ki];
                if covered[s] { cover_slots[n_cover] = s; n_cover += 1; }
            }
            for i in 1..n_cover {
                let mut j = i;
                while j > 0 {
                    let sj  = cover_slots[j];
                    let sjm = cover_slots[j - 1];
                    let vj  = self.nodes[sj] .map(|r| r.vector.as_u64()).unwrap_or(0);
                    let vjm = self.nodes[sjm].map(|r| r.vector.as_u64()).unwrap_or(0);
                    if vj < vjm { cover_slots.swap(j, j - 1); j -= 1; } else { break; }
                }
            }
            let cover_size = n_cover.min(N);
            for i in 0..cover_size {
                cover_vecs[i] = self.nodes[cover_slots[i]].map(|r| r.vector).unwrap_or(zero);
            }
            (cover_vecs, cover_size, false, node_count)
        }
    }

    // V2.98 — minimum dominating set (greedy ln(Δ)+1 approximation)
    //
    // A dominating set D ⊆ V satisfies: every v ∉ D has at least one neighbour in D.
    // Equivalently: V = D ∪ N(D).  γ(G) denotes the minimum size.
    //
    // Algorithm: greedy — at each step select the node that dominates the most
    // currently-undominated vertices (including itself), then remove all newly-
    // dominated nodes from the undominated set.  Achieves ≤ H(Δ)+1 ≈ ln(Δ)+1
    // approximation ratio (where Δ = max degree).
    //
    // Bitmask representation: each compact-index ci has a u128 `dominated[ci]`
    // encoding the set {ci} ∪ undirected-neighbours of ci.  At most 128 nodes.
    //
    // Special cases:
    //   - Isolated nodes have no neighbour; only they can dominate themselves,
    //     so they are always forced into D by the greedy.
    //   - Complete K_n: any single node dominates all → γ=1.
    //   - Star K_{1,k}: centre dominates all → γ=1.
    //   - Path P_n: γ = ⌈n/3⌉ (greedy achieves the optimum for paths).
    //
    // Returns (dom_vecs, dom_size, node_count).
    //   dom_vecs[0..dom_size] = dominating set nodes, sorted ascending by as_u64().
    pub fn graph_dominating_set_inner<const N: usize>(
        &self,
    ) -> ([VectorAddress; N], usize, usize) {
        let zero = VectorAddress::new(0, 0, 0, 0);
        let mut dom_vecs = [zero; N];

        // 1. Compact live node slots.
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }
        if node_count == 0 {
            return (dom_vecs, 0, 0);
        }

        // 2. Map slot → compact index for bitmask operations.
        let mut slot_to_ci = [usize::MAX; MAX_NODES];
        for ci in 0..node_count {
            slot_to_ci[node_slots[ci]] = ci;
        }

        // 3. Build dominated[ci] = {ci} ∪ undirected-neighbours (bitmask over CIs).
        let mut dominated = [0u128; 128];
        for ci in 0..node_count {
            dominated[ci] |= 1u128 << ci; // every node dominates itself
        }
        for ei in 0..MAX_EDGES {
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            if edge.spec.from_node == edge.spec.to_node { continue; } // self-loop
            let fs = match self.node_slot_by_id(edge.spec.from_node) { Some(s) => s, None => continue };
            let ts = match self.node_slot_by_id(edge.spec.to_node)   { Some(s) => s, None => continue };
            let fci = slot_to_ci[fs];
            let tci = slot_to_ci[ts];
            if fci == usize::MAX || tci == usize::MAX { continue; }
            // Undirected: each endpoint dominates the other.
            dominated[fci] |= 1u128 << tci;
            dominated[tci] |= 1u128 << fci;
        }

        // 4. Greedy selection — always pick the node that covers the most undominated CIs.
        let all_mask: u128 = if node_count >= 128 { u128::MAX } else { (1u128 << node_count) - 1 };
        let mut undominated: u128 = all_mask;
        let mut in_domset = [false; 128];
        let mut dom_size  = 0usize;

        while undominated != 0 && dom_size < node_count {
            let mut best_ci    = 0usize;
            let mut best_count = 0u32;
            for ci in 0..node_count {
                if in_domset[ci] { continue; }
                let coverage = (dominated[ci] & undominated).count_ones();
                if coverage > best_count {
                    best_count = coverage;
                    best_ci    = ci;
                }
            }
            in_domset[best_ci] = true;
            undominated &= !dominated[best_ci];
            dom_size += 1;
        }

        // 5. Collect result, sort ascending by vector.as_u64().
        let mut sort_buf = [(0u64, zero); 128];
        let mut sort_n   = 0usize;
        for ci in 0..node_count {
            if in_domset[ci] {
                let slot = node_slots[ci];
                let vec  = self.nodes[slot].map(|r| r.vector).unwrap_or(zero);
                sort_buf[sort_n] = (vec.as_u64(), vec);
                sort_n += 1;
            }
        }
        for i in 1..sort_n {
            let key = sort_buf[i];
            let mut j = i;
            while j > 0 && sort_buf[j - 1].0 > key.0 {
                sort_buf[j] = sort_buf[j - 1];
                j -= 1;
            }
            sort_buf[j] = key;
        }
        let out_n = sort_n.min(N);
        for i in 0..out_n {
            dom_vecs[i] = sort_buf[i].1;
        }

        (dom_vecs, dom_size, node_count)
    }

    /// V2.99: Minimum path cover (MPC) of a DAG — Kahn BFS + bipartite
    /// expansion (Kuhn matching, u128 bitmasks), O(V·E).
    ///
    /// Returns `(path_vecs, path_ids, path_count, is_dag, node_count)`:
    ///   - `path_vecs[0..node_count]` — all live nodes in path-then-topo order.
    ///   - `path_ids[0..node_count]`  — 0-indexed path ID per node.
    ///   - `path_count`               — n − ν(B(G)) paths (König / Dilworth).
    ///   - `is_dag`                   — false if directed cycle detected.
    ///   - `node_count`               — total live nodes.
    ///
    /// If not a DAG, returns (_, _, 0, false, node_count).
    pub fn graph_min_path_cover_inner<const N: usize>(
        &self,
    ) -> ([VectorAddress; N], [u8; N], usize, bool, usize) {
        const NIL: usize = usize::MAX;
        let zero = VectorAddress::new(0, 0, 0, 0);
        let mut out_vecs    = [zero; N];
        let mut out_path_id = [0u8; N];

        // 1. Compact live nodes.
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }
        if node_count == 0 {
            return (out_vecs, out_path_id, 0, true, 0);
        }
        let nc = node_count;

        // slot → compact index
        let mut slot_to_ci = [NIL; MAX_NODES];
        for ci in 0..nc { slot_to_ci[node_slots[ci]] = ci; }

        // 2. Kahn's BFS — verify is_dag, record topological order.
        //    Self-loops keep in_deg > 0, so Kahn never drains them → is_dag=false.
        let mut in_deg = [0u16; MAX_NODES];
        for ei in 0..MAX_EDGES {
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            let ts = match self.node_slot_by_id(edge.spec.to_node) { Some(s) => s, None => continue };
            in_deg[ts] = in_deg[ts].saturating_add(1);
        }
        let mut topo_order = [0usize; MAX_NODES];
        let mut queue  = [0usize; MAX_NODES];
        let mut q_head = 0usize;
        let mut q_tail = 0usize;
        for ci in 0..nc {
            let s = node_slots[ci];
            if in_deg[s] == 0 { queue[q_tail] = s; q_tail += 1; }
        }
        let mut processed = 0usize;
        while q_head < q_tail {
            let cur_slot = queue[q_head]; q_head += 1;
            topo_order[processed] = cur_slot; processed += 1;
            let cur_id = match self.nodes[cur_slot] { Some(r) => r.spec.node_id, None => continue };
            for ei in 0..MAX_EDGES {
                let edge = match self.edges[ei] { Some(e) => e, None => continue };
                if edge.spec.from_node != cur_id { continue; }
                if edge.spec.from_node == edge.spec.to_node { continue; }
                let nbr_slot = match self.node_slot_by_id(edge.spec.to_node) { Some(s) => s, None => continue };
                if in_deg[nbr_slot] > 0 {
                    in_deg[nbr_slot] -= 1;
                    if in_deg[nbr_slot] == 0 && q_tail < MAX_NODES {
                        queue[q_tail] = nbr_slot; q_tail += 1;
                    }
                }
            }
        }
        if processed != nc {
            return (out_vecs, out_path_id, 0, false, nc);
        }

        // 3. Build bipartite expansion B(G) as bitmask adjacency.
        //    right_adj[u_ci] = bitmask of right-side CIs v where (u,v) ∈ G.
        let mut right_adj = [0u128; MAX_NODES];
        for ei in 0..MAX_EDGES {
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            if edge.spec.from_node == edge.spec.to_node { continue; }
            let fs = match self.node_slot_by_id(edge.spec.from_node) { Some(s) => s, None => continue };
            let ts = match self.node_slot_by_id(edge.spec.to_node)   { Some(s) => s, None => continue };
            let fci = slot_to_ci[fs]; let tci = slot_to_ci[ts];
            if fci == NIL || tci == NIL { continue; }
            right_adj[fci] |= 1u128 << tci;
        }

        // 4. Kuhn's augmenting-path matching on B(G).
        //    match_l[ci] = right_ci paired with left_ci; NIL = free.
        //    match_r[ci] = left_ci paired with right_ci; NIL = free.
        let mut match_l = [NIL; MAX_NODES];
        let mut match_r = [NIL; MAX_NODES];
        let mut match_count = 0usize;

        for ti in 0..nc {
            let start_ci = slot_to_ci[topo_order[ti]];
            if start_ci == NIL           { continue; }
            if match_l[start_ci] != NIL { continue; } // already matched

            let mut visited_r = 0u128; // right nodes visited in this DFS
            let mut dfs_lci:  [usize; MAX_NODES] = [NIL; MAX_NODES];
            let mut dfs_rem:  [u128;  128]        = [0;   128];
            let mut chosen_r: [usize; MAX_NODES]  = [NIL; MAX_NODES];
            let mut st_top = 1usize;
            dfs_lci[0] = start_ci;
            dfs_rem[0] = right_adj[start_ci];
            let mut augmented = false;

            'dfs: while st_top > 0 {
                let lvl = st_top - 1;
                let _l_ci = dfs_lci[lvl];
                let avail = dfs_rem[lvl] & !visited_r;
                if avail == 0 { st_top -= 1; continue; } // backtrack

                let r_ci = avail.trailing_zeros() as usize;
                dfs_rem[lvl]  &= !(1u128 << r_ci);
                visited_r     |=   1u128 << r_ci;

                if match_r[r_ci] == NIL {
                    // Free right node — augment path bottom-up.
                    chosen_r[lvl] = r_ci;
                    let (mut cur_r, mut cur_lv) = (r_ci, lvl);
                    loop {
                        let cur_l = dfs_lci[cur_lv];
                        match_l[cur_l] = cur_r; match_r[cur_r] = cur_l;
                        if cur_lv == 0 { break; }
                        cur_lv -= 1; cur_r = chosen_r[cur_lv];
                    }
                    augmented = true; match_count += 1;
                    break 'dfs;
                } else {
                    // Matched right — push its left partner for continuation.
                    let next_l = match_r[r_ci];
                    chosen_r[lvl] = r_ci;
                    if st_top < MAX_NODES {
                        dfs_lci[st_top] = next_l;
                        dfs_rem[st_top] = right_adj[next_l];
                        st_top += 1;
                    }
                }
            }
            let _ = augmented;
        }

        // 5. path_count = n − match_count  (König / Dilworth theorem).
        let path_count = nc - match_count;

        // 6. Reconstruct paths by following match_l[] successor chains.
        //    Path start = a node whose right-side copy is unmatched (match_r[ci] == NIL).
        //    Enumerate starts in topological order → natural top-down path IDs.
        let mut out_count      = 0usize;
        let mut path_id_ctr    = 0u8;
        for ti in 0..nc {
            let ci = slot_to_ci[topo_order[ti]];
            if ci == NIL          { continue; }
            if match_r[ci] != NIL { continue; } // has a predecessor — not a start

            let pid = path_id_ctr;
            if path_id_ctr < u8::MAX { path_id_ctr += 1; }
            let mut cur_ci = ci;
            while cur_ci != NIL && out_count < N {
                let slot = node_slots[cur_ci];
                out_vecs[out_count]    = self.nodes[slot].map(|r| r.vector).unwrap_or(zero);
                out_path_id[out_count] = pid;
                out_count += 1;
                cur_ci = match_l[cur_ci];
            }
        }

        (out_vecs, out_path_id, path_count, true, nc)
    }

    /// V3.00: Minimum spanning arborescence (Chu-Liu / Edmonds 1967), O(V·E).
    ///
    /// Finds the minimum total-weight directed spanning tree rooted at `root`:
    /// every non-root live node is reachable from `root` via a unique directed
    /// path in the tree, and the total arborescence weight is minimised.
    ///
    /// Algorithm: iterative cycle-contraction (Chu-Liu 1965 / Edmonds 1967):
    ///   1. Select minimum-weight incoming edge for every non-root super-node.
    ///   2. If no directed cycle in the selection: it IS the MSA.
    ///   3. Contract one cycle into a new super-node; adjust incoming-edge
    ///      weights (subtract cycle-edge cost each external edge displaces).
    ///   Repeat until no cycle.  Tentative parents are recorded at every round
    ///   and overwritten at the break-point when a cycle is expanded.
    ///
    /// Returns `(vecs, parents, weights, node_count, total_w, is_connected)`:
    ///   `vecs[0..nc]`    — all live nodes, root first.
    ///   `parents[0..nc]` — parent in arborescence (self=root; zero=unreachable).
    ///   `weights[0..nc]` — edge weight×1000 to parent (0 for root).
    ///   `node_count`     — total live nodes.
    ///   `total_w`        — Σ arborescence edge weights × 1000.
    ///   `is_connected`   — true iff a spanning arborescence exists from `root`.
    pub fn graph_arborescence_inner<const N: usize>(
        &self,
        root: VectorAddress,
    ) -> ([VectorAddress; N], [VectorAddress; N], [u32; N], usize, u32, bool) {
        const NIL: usize  = usize::MAX;
        const INF: f32    = 1.0e30_f32;
        // Super-node space: originals 0..nc + contracted nc..2*nc.
        const MAX_SG: usize = 256; // ≥ 2 × MAX_NODES
        let zero = VectorAddress::new(0, 0, 0, 0);
        let mut out_vecs    = [zero; N];
        let mut out_parents = [zero; N];
        let mut out_weights = [0u32; N];

        // ── 1. Compact live nodes ──────────────────────────────────────────────
        let mut node_slots = [0usize; MAX_NODES];
        let mut slot_to_ci = [NIL;    MAX_NODES];
        let mut nc = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                slot_to_ci[i] = nc;
                node_slots[nc] = i;
                nc += 1;
            }
        }
        let node_count = nc;
        if nc == 0 {
            return (out_vecs, out_parents, out_weights, 0, 0, true);
        }

        let root_slot = self.node_slot_by_vec(root).unwrap_or(node_slots[0]);
        let root_ci   = slot_to_ci[root_slot];

        let node_vec = |ci: usize| -> VectorAddress {
            self.nodes[node_slots[ci]].map(|r| r.vector).unwrap_or(zero)
        };

        if nc == 1 {
            out_vecs[0]    = node_vec(root_ci);
            out_parents[0] = node_vec(root_ci);
            return (out_vecs, out_parents, out_weights, 1, 0, true);
        }

        // ── 2. Build directed edge list in compact-CI space ────────────────────
        let mut ec     = 0usize;
        let mut e_from = [0u8;    MAX_EDGES];
        let mut e_to   = [0u8;    MAX_EDGES];
        let mut e_wt   = [0.0f32; MAX_EDGES]; // original weight
        let mut e_adj  = [0.0f32; MAX_EDGES]; // accumulated adjustment

        for ei in 0..MAX_EDGES {
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            if edge.spec.from_node == edge.spec.to_node { continue; }
            let fs  = match self.node_slot_by_id(edge.spec.from_node) { Some(s) => s, None => continue };
            let ts  = match self.node_slot_by_id(edge.spec.to_node)   { Some(s) => s, None => continue };
            let fci = slot_to_ci[fs];
            let tci = slot_to_ci[ts];
            if fci == NIL || tci == NIL { continue; }
            if ec < MAX_EDGES {
                e_from[ec] = fci as u8;
                e_to[ec]   = tci as u8;
                e_wt[ec]   = edge.spec.weight.max(0.0);
                ec += 1;
            }
        }

        // ── 3. Chu-Liu / Edmonds iterative contraction ─────────────────────────
        // group[ci] = current super-node ID.  IDs 0..nc = original; nc.. = contracted.
        let mut group = [0usize; MAX_NODES];
        for ci in 0..nc { group[ci] = ci; }
        let mut num_sg = nc;

        // sel_parent[ci] = parent original CI  (tentative, overwritten at break-point).
        // sel_wt[ci]     = ORIGINAL weight of the chosen incoming edge.
        let mut sel_parent = [NIL;    MAX_NODES];
        let mut sel_wt     = [0.0f32; MAX_NODES];

        let mut in_wt     = [INF;   MAX_SG];
        let mut in_ei     = [NIL;   MAX_SG];
        let mut in_sg_src = [NIL;   MAX_SG];
        let mut color     = [0u8;   MAX_SG]; // 0=white 1=gray 2=black
        let mut is_cyc    = [false; MAX_SG];

        let mut is_connected = true;

        'rounds: for _round in 0..nc {
            let root_sg = group[root_ci];

            for sg in 0..num_sg {
                in_wt[sg]     = INF;
                in_ei[sg]     = NIL;
                in_sg_src[sg] = NIL;
                color[sg]     = 0;
            }

            // Step A: min incoming edge per non-root super-node.
            for ei in 0..ec {
                let f_sg = group[e_from[ei] as usize];
                let t_sg = group[e_to[ei]   as usize];
                if f_sg == t_sg    { continue; }
                if t_sg == root_sg { continue; }
                let eff_w = e_wt[ei] + e_adj[ei];
                if eff_w < in_wt[t_sg]
                    || (eff_w == in_wt[t_sg] && in_ei[t_sg] != NIL && ei < in_ei[t_sg])
                {
                    in_wt[t_sg]     = eff_w;
                    in_ei[t_sg]     = ei;
                    in_sg_src[t_sg] = f_sg;
                }
            }

            // Collect active non-root super-nodes; record tentative parents.
            let mut active_sgs = [0usize; MAX_SG];
            let mut active_n   = 0usize;
            let mut sg_seen    = [false; MAX_SG];

            for ci in 0..nc {
                let sg = group[ci];
                if sg == root_sg { continue; }
                if !sg_seen[sg] {
                    sg_seen[sg] = true;
                    if in_ei[sg] == NIL { is_connected = false; break 'rounds; }
                    active_sgs[active_n] = sg;
                    active_n += 1;
                    let ei_sel = in_ei[sg];
                    sel_parent[e_to[ei_sel] as usize]  = e_from[ei_sel] as usize;
                    sel_wt[e_to[ei_sel] as usize]      = e_wt[ei_sel];
                }
            }

            if active_n == 0 { break 'rounds; }

            // Step B: cycle detection via DFS coloring.
            let mut cycle_sg = NIL;
            'detect: for i in 0..active_n {
                let start = active_sgs[i];
                if color[start] != 0 { continue; }
                let mut cur    = start;
                let mut path   = [0usize; MAX_SG];
                let mut path_n = 0usize;
                loop {
                    if cur == root_sg || in_sg_src[cur] == NIL {
                        for j in 0..path_n { color[path[j]] = 2; }
                        break;
                    }
                    if color[cur] == 2 { for j in 0..path_n { color[path[j]] = 2; } break; }
                    if color[cur] == 1 { cycle_sg = cur; break 'detect; }
                    color[cur] = 1;
                    path[path_n] = cur;
                    path_n += 1;
                    cur = in_sg_src[cur];
                }
            }

            if cycle_sg == NIL { break 'rounds; }

            // Step C: trace full cycle.
            for sg in 0..num_sg { is_cyc[sg] = false; }
            { let mut cur = cycle_sg; loop { is_cyc[cur] = true; cur = in_sg_src[cur]; if cur == cycle_sg { break; } } }

            // Step D: adjust incoming-edge weights before remapping.
            for ei in 0..ec {
                let t_sg = group[e_to[ei]   as usize];
                let f_sg = group[e_from[ei] as usize];
                if is_cyc[t_sg] && !is_cyc[f_sg] { e_adj[ei] -= in_wt[t_sg]; }
            }

            // Step E: remap cycle CIs to new super-node.
            let new_sg = num_sg; num_sg += 1;
            for ci in 0..nc { if is_cyc[group[ci]] { group[ci] = new_sg; } }
        }

        // ── 4. Build output ────────────────────────────────────────────────────
        if !is_connected {
            let out_n = nc.min(N);
            if out_n > 0 { out_vecs[0] = node_vec(root_ci); out_parents[0] = node_vec(root_ci); }
            let mut idx = 1usize;
            for ci in 0..nc {
                if ci == root_ci { continue; }
                if idx >= out_n { break; }
                out_vecs[idx] = node_vec(ci);
                idx += 1;
            }
            return (out_vecs, out_parents, out_weights, node_count, 0, false);
        }

        out_vecs[0]    = node_vec(root_ci);
        out_parents[0] = node_vec(root_ci);
        let mut idx    = 1usize;
        let mut total_f = 0.0f32;
        for ci in 0..nc {
            if ci == root_ci { continue; }
            if idx >= N { break; }
            out_vecs[idx] = node_vec(ci);
            let par_ci = sel_parent[ci];
            if par_ci < nc {
                out_parents[idx] = node_vec(par_ci);
                let w = sel_wt[ci];
                out_weights[idx] = (w * 1000.0) as u32;
                total_f += w;
            }
            idx += 1;
        }

        let total_u32 = (total_f * 1000.0).min(u32::MAX as f32) as u32;
        (out_vecs, out_parents, out_weights, node_count, total_u32, true)
    }

    /// V3.01: Feedback vertex set (FVS) — greedy Kahn-based algorithm.
    ///
    /// Returns `(fvs_vecs, fvs_size, node_count)`:
    /// - `fvs_vecs[0..fvs_size]`: nodes whose removal makes the graph acyclic,
    ///   sorted ascending by `VectorAddress.as_u64()`.
    /// - `fvs_size`: number of nodes in the FVS (greedy upper bound on min-FVS).
    /// - `node_count`: total live nodes in the graph.
    ///
    /// Algorithm: iterative Kahn BFS.  Each round:
    ///   (A) compute in-degree and out-degree for live nodes (self-loops counted);
    ///   (B) build undirected adj bitmask excluding self-loops;
    ///   (C) Kahn BFS: drain in-degree-0 nodes, decrement successors;
    ///   (D) if all drained → acyclic, done;
    ///   (E) else pick undrained node with max `in_deg × out_deg` → FVS, remove.
    ///
    /// Self-loops: always yield in_deg ≥ 1; Kahn never drains them → picked first.
    /// Acyclicity guarantee: removing the returned FVS nodes leaves a DAG.
    pub fn graph_fvs_inner<const N: usize>(
        &self,
    ) -> ([VectorAddress; N], usize, usize) {
        const ZERO_VEC: VectorAddress = VectorAddress::new(0, 0, 0, 0);
        const NIL: usize = usize::MAX;
        let mut out_vecs = [ZERO_VEC; N];

        // ── 1. Compact live nodes ──────────────────────────────────────────
        let mut node_slots = [0usize; MAX_NODES];
        let mut slot_to_ci = [NIL;    MAX_NODES];
        let mut nc = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                slot_to_ci[i] = nc;
                node_slots[nc] = i;
                nc += 1;
            }
        }
        let node_count = nc;
        if nc == 0 {
            return (out_vecs, 0, 0);
        }

        // ── 2. Greedy FVS loop ─────────────────────────────────────────────
        let mut live     = [true; MAX_NODES]; // live[ci]: not yet in FVS
        let mut fvs_cis  = [0u8;  MAX_NODES]; // FVS compact-indices
        let mut fvs_size = 0usize;

        loop {
            // Count live nodes.
            let mut live_count = 0usize;
            for ci in 0..nc {
                if live[ci] { live_count += 1; }
            }
            if live_count == 0 { break; }

            // Build in-degree, out-degree, and adj bitmask for live nodes.
            // Self-loops count toward in-/out-degree but NOT toward adj.
            let mut in_deg  = [0u32;  MAX_NODES];
            let mut out_deg = [0u32;  MAX_NODES];
            let mut adj     = [0u128; MAX_NODES];

            for ei in 0..MAX_EDGES {
                let edge = match self.edges[ei] { Some(e) => e, None => continue };
                let fs = match self.node_slot_by_id(edge.spec.from_node) { Some(s) => s, None => continue };
                let ts = match self.node_slot_by_id(edge.spec.to_node)   { Some(s) => s, None => continue };
                let fci = slot_to_ci[fs];
                let tci = slot_to_ci[ts];
                if fci == NIL || tci == NIL { continue; }
                if !live[fci] || !live[tci]  { continue; }
                in_deg[tci]  = in_deg[tci].saturating_add(1);
                out_deg[fci] = out_deg[fci].saturating_add(1);
                if fci != tci && tci < 128 {
                    adj[fci] |= 1u128 << tci;
                }
            }

            // Kahn BFS: drain zero-in-degree nodes.
            let mut queue    = [0u8;   MAX_NODES];
            let mut q_head   = 0usize;
            let mut q_tail   = 0usize;
            let mut in_queue = [false; MAX_NODES];
            let mut processed = 0usize;

            for ci in 0..nc {
                if live[ci] && in_deg[ci] == 0 {
                    in_queue[ci] = true;
                    queue[q_tail] = ci as u8;
                    q_tail += 1;
                }
            }

            while q_head < q_tail {
                let ci = queue[q_head] as usize;
                q_head += 1;
                processed += 1;
                let mut nbrs = adj[ci];
                while nbrs != 0 {
                    let tci = nbrs.trailing_zeros() as usize;
                    nbrs &= nbrs - 1;
                    if in_deg[tci] > 0 { in_deg[tci] -= 1; }
                    if in_deg[tci] == 0 && !in_queue[tci] {
                        in_queue[tci] = true;
                        queue[q_tail] = tci as u8;
                        q_tail += 1;
                    }
                }
            }

            if processed == live_count { break; } // acyclic — done

            // Find undrained node with max in_deg × out_deg score.
            let mut best_ci    = NIL;
            let mut best_score = 0u64;
            for ci in 0..nc {
                if live[ci] && !in_queue[ci] {
                    let score = in_deg[ci] as u64 * out_deg[ci] as u64;
                    if best_ci == NIL || score > best_score {
                        best_score = score;
                        best_ci    = ci;
                    }
                }
            }
            if best_ci == NIL { break; } // safety exit

            if fvs_size < MAX_NODES {
                fvs_cis[fvs_size] = best_ci as u8;
                fvs_size += 1;
            }
            live[best_ci] = false;
        }

        // ── 3. Sort FVS by VectorAddress.as_u64() ascending ───────────────
        let copy_len = fvs_size.min(N);
        let mut tmp = [ZERO_VEC; MAX_NODES];
        for i in 0..fvs_size {
            let ci   = fvs_cis[i] as usize;
            let slot = node_slots[ci];
            tmp[i] = self.nodes[slot].map(|r| r.vector).unwrap_or(ZERO_VEC);
        }
        for i in 1..fvs_size {
            let key = tmp[i];
            let mut j = i;
            while j > 0 && tmp[j - 1].as_u64() > key.as_u64() {
                tmp[j] = tmp[j - 1];
                j -= 1;
            }
            tmp[j] = key;
        }
        for i in 0..copy_len {
            out_vecs[i] = tmp[i];
        }

        (out_vecs, fvs_size, node_count)
    }

    /// V3.02: Global minimum cut — Stoer-Wagner 1997.
    ///
    /// Returns `(vecs, sides, node_count, min_cut, side_b_size)`:
    /// - `vecs[0..node_count]` — all live nodes; side-A (sides==0) first, side-B (sides==1) after.
    /// - `sides[0..node_count]` — partition assignment: 0=side A, 1=side B.
    /// - `node_count` — total live nodes.
    /// - `min_cut` — minimum undirected edge cut (= edge connectivity κ'(G)).
    /// - `side_b_size` — count of nodes on side B.
    ///
    /// Uses the undirected projection: A→B and B→A count as one edge.
    /// Disconnected graphs return `min_cut = 0`.
    pub fn graph_min_cut_inner<const N: usize>(
        &self,
    ) -> ([VectorAddress; N], [u8; N], usize, u32, usize) {
        const ZERO_VEC: VectorAddress = VectorAddress::new(0, 0, 0, 0);
        const NIL: usize = usize::MAX;
        let mut out_vecs  = [ZERO_VEC; N];
        let mut out_sides = [0u8; N];

        // ── 1. Compact live nodes ──────────────────────────────────────────
        let mut node_slots = [0usize; MAX_NODES];
        let mut slot_to_ci = [NIL;    MAX_NODES];
        let mut nc = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                slot_to_ci[i] = nc;
                node_slots[nc] = i;
                nc += 1;
            }
        }
        let node_count = nc;
        if nc == 0 { return (out_vecs, out_sides, 0, 0, 0); }
        if nc == 1 {
            out_vecs[0]  = self.nodes[node_slots[0]].map(|r| r.vector).unwrap_or(ZERO_VEC);
            out_sides[0] = 0;
            return (out_vecs, out_sides, 1, 0, 0);
        }

        // ── 2. Build undirected edge list (each unordered pair once) ───────
        // Normalise: uf[i] < ut[i]; use seen_adj bitmask to dedup A↔B pairs.
        let mut uf       = [0u8;   MAX_EDGES];
        let mut ut       = [0u8;   MAX_EDGES];
        let mut uw       = [0u16;  MAX_EDGES]; // weight; starts at 1, accumulates after merges
        let mut ue_live  = [true;  MAX_EDGES];
        let mut ue_count = 0usize;
        // seen_adj[a] bit b = 1 iff undirected pair {a,b} already added (a < b)
        let mut seen_adj = [0u128; MAX_NODES];

        for ei in 0..MAX_EDGES {
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            if edge.spec.from_node == edge.spec.to_node { continue; }
            let fs  = match self.node_slot_by_id(edge.spec.from_node) { Some(s) => s, None => continue };
            let ts  = match self.node_slot_by_id(edge.spec.to_node)   { Some(s) => s, None => continue };
            let fci = slot_to_ci[fs];
            let tci = slot_to_ci[ts];
            if fci == NIL || tci == NIL { continue; }
            let (a, b) = if fci < tci { (fci, tci) } else { (tci, fci) };
            if b >= 128 { continue; }
            if (seen_adj[a] >> b) & 1 != 0 { continue; }
            seen_adj[a] |= 1u128 << b;
            if ue_count < MAX_EDGES {
                uf[ue_count]      = a as u8;
                ut[ue_count]      = b as u8;
                uw[ue_count]      = 1;
                ue_live[ue_count] = true;
                ue_count         += 1;
            }
        }

        // ── 3. Stoer-Wagner global min-cut phases ──────────────────────────
        // Each phase: maximum-adjacency ordering → cut-of-phase → merge s+t.
        let mut node_active = [false; MAX_NODES];
        for i in 0..nc { node_active[i] = true; }
        let mut active_count = nc;

        // group_mbrs[si]: u128 bitmask of original compact-indices in super-node si
        let mut group_mbrs = [0u128; MAX_NODES];
        for i in 0..nc { group_mbrs[i] = 1u128 << i; }

        let mut min_cut     = u32::MAX;
        let mut best_b_mask = 0u128;

        while active_count > 1 {
            // Maximum adjacency ordering
            let mut key   = [0u16; MAX_NODES];
            let mut in_a  = [false; MAX_NODES];
            let mut last_s = 0usize; // second-to-last added (valid after ≥2 steps)
            let mut last_t = 0usize; // last added

            for _step in 0..active_count {
                // Pick active non-A node with max key; smallest ci breaks ties.
                let mut best   = NIL;
                let mut best_k = 0u16;
                for si in 0..nc {
                    if node_active[si] && !in_a[si] {
                        if best == NIL || key[si] > best_k
                            || (key[si] == best_k && si < best)
                        {
                            best   = si;
                            best_k = key[si];
                        }
                    }
                }
                if best == NIL { break; }
                in_a[best] = true;
                last_s     = last_t;
                last_t     = best;
                // Update keys for active non-A nodes adjacent to best.
                for ei in 0..ue_count {
                    if !ue_live[ei] { continue; }
                    let a = uf[ei] as usize;
                    let b = ut[ei] as usize;
                    let w = uw[ei];
                    if a == best && node_active[b] && !in_a[b] {
                        key[b] = key[b].saturating_add(w);
                    } else if b == best && node_active[a] && !in_a[a] {
                        key[a] = key[a].saturating_add(w);
                    }
                }
            }

            // cut-of-phase = total weight of edges from last_t to the rest of V
            let cop = key[last_t] as u32;
            if cop < min_cut {
                min_cut     = cop;
                best_b_mask = group_mbrs[last_t];
            }

            // Merge last_t into last_s: redirect last_t endpoints → last_s,
            // kill self-loops, then deduplicate parallel edges by adding weights.
            for ei in 0..ue_count {
                if !ue_live[ei] { continue; }
                let a = uf[ei] as usize;
                let b = ut[ei] as usize;
                let na = if a == last_t { last_s } else { a };
                let nb = if b == last_t { last_s } else { b };
                if na == nb { ue_live[ei] = false; continue; } // self-loop
                let (na, nb) = if na < nb { (na, nb) } else { (nb, na) };
                uf[ei] = na as u8;
                ut[ei] = nb as u8;
            }
            for i in 0..ue_count {
                if !ue_live[i] { continue; }
                for j in (i + 1)..ue_count {
                    if !ue_live[j] { continue; }
                    if uf[i] == uf[j] && ut[i] == ut[j] {
                        uw[i] = uw[i].saturating_add(uw[j]);
                        ue_live[j] = false;
                    }
                }
            }
            group_mbrs[last_s] |= group_mbrs[last_t];
            node_active[last_t] = false;
            active_count       -= 1;
        }

        // u32::MAX means no phase ran (nc < 2, already handled above); treat as 0.
        if min_cut == u32::MAX { min_cut = 0; }

        // ── 4. Build output ────────────────────────────────────────────────
        // Collect side-A and side-B nodes separately, then insertion-sort each.
        let mut tmp_a = [ZERO_VEC; MAX_NODES];
        let mut tmp_b = [ZERO_VEC; MAX_NODES];
        let mut cnt_a = 0usize;
        let mut cnt_b = 0usize;

        for ci in 0..nc {
            let slot = node_slots[ci];
            let vec  = self.nodes[slot].map(|r| r.vector).unwrap_or(ZERO_VEC);
            if (best_b_mask >> ci) & 1 == 1 {
                if cnt_b < MAX_NODES { tmp_b[cnt_b] = vec; cnt_b += 1; }
            } else {
                if cnt_a < MAX_NODES { tmp_a[cnt_a] = vec; cnt_a += 1; }
            }
        }
        let side_b_size = cnt_b;

        // Sort side-A ascending by as_u64()
        for i in 1..cnt_a {
            let k = tmp_a[i]; let mut j = i;
            while j > 0 && tmp_a[j - 1].as_u64() > k.as_u64() {
                tmp_a[j] = tmp_a[j - 1]; j -= 1;
            }
            tmp_a[j] = k;
        }
        // Sort side-B ascending by as_u64()
        for i in 1..cnt_b {
            let k = tmp_b[i]; let mut j = i;
            while j > 0 && tmp_b[j - 1].as_u64() > k.as_u64() {
                tmp_b[j] = tmp_b[j - 1]; j -= 1;
            }
            tmp_b[j] = k;
        }

        // Pack: side-A then side-B into out_vecs / out_sides
        let copy_len = nc.min(N);
        let mut out_i = 0usize;
        for i in 0..cnt_a {
            if out_i >= copy_len { break; }
            out_vecs[out_i]  = tmp_a[i];
            out_sides[out_i] = 0;
            out_i += 1;
        }
        for i in 0..cnt_b {
            if out_i >= copy_len { break; }
            out_vecs[out_i]  = tmp_b[i];
            out_sides[out_i] = 1;
            out_i += 1;
        }

        (out_vecs, out_sides, node_count, min_cut, side_b_size)
    }

    /// V3.03: Hamiltonian path/circuit detection — iterative backtracking DFS.
    ///
    /// Returns `(path_vecs, path_len, has_circuit, has_path, node_count)`:
    /// - `path_vecs[0..path_len]` — the found Hamiltonian path or circuit nodes in order.
    /// - `path_len` — equals `node_count` if a Ham. path was found; 0 if none found.
    /// - `has_circuit` — true iff a directed Hamiltonian circuit was found (path_len > 0).
    /// - `has_path` — true iff a directed Hamiltonian path was found (has_circuit ⇒ has_path).
    /// - `node_count` — total live nodes.
    ///
    /// Directed graph: edge A→B does NOT imply B→A. Self-loops excluded.
    /// Single node: trivially has_circuit=true, has_path=true.
    ///
    /// Uses iterative DFS with u128 visited bitmask + dead-end pruning.
    /// Step limit: 5 000 000 (avoids hanging; sparse OS graphs terminate well below this).
    pub fn graph_hamiltonian_inner<const N: usize>(
        &self,
    ) -> ([VectorAddress; N], usize, bool, bool, usize) {
        const ZERO_VEC: VectorAddress = VectorAddress::new(0, 0, 0, 0);
        const NIL: usize = usize::MAX;
        let mut out_vecs = [ZERO_VEC; N];

        // ── 1. Compact live nodes ──────────────────────────────────────────
        let mut node_slots = [0usize; MAX_NODES];
        let mut slot_to_ci = [NIL;    MAX_NODES];
        let mut nc = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                slot_to_ci[i] = nc;
                node_slots[nc] = i;
                nc += 1;
            }
        }
        let node_count = nc;
        if nc == 0 { return (out_vecs, 0, false, false, 0); }
        if nc == 1 {
            let v0 = self.nodes[node_slots[0]].map(|r| r.vector).unwrap_or(ZERO_VEC);
            out_vecs[0] = v0;
            return (out_vecs, 1, true, true, 1);
        }

        // ── 2. Build directed adjacency bitmasks ───────────────────────────
        let mut adj = [0u128; MAX_NODES];
        for ei in 0..MAX_EDGES {
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            if edge.spec.from_node == edge.spec.to_node { continue; }
            let fs = match self.node_slot_by_id(edge.spec.from_node) { Some(s) => s, None => continue };
            let ts = match self.node_slot_by_id(edge.spec.to_node)   { Some(s) => s, None => continue };
            let fci = slot_to_ci[fs];
            let tci = slot_to_ci[ts];
            if fci == NIL || tci == NIL { continue; }
            if tci < 128 { adj[fci] |= 1u128 << tci; }
        }

        // all_mask: bitmask of compact indices 0..nc
        let all_mask: u128 = if nc >= 128 { u128::MAX } else { (1u128 << nc) - 1 };

        // ── 3. Iterative backtracking DFS ──────────────────────────────────
        // Invariant: path[0..depth] are placed; visited = bitmask of placed nodes.
        // cand[d] = remaining successors of path[d] not yet tried for position d+1.

        let mut path      = [0u8;   MAX_NODES];
        let mut cand      = [0u128; MAX_NODES];
        let mut has_circuit = false;
        let mut has_path    = false;
        let mut best_path   = [0u8;  MAX_NODES];

        let mut steps: u64 = 0;
        const STEP_LIMIT: u64 = 5_000_000;

        'start_loop: for start_ci in 0..nc {
            if has_circuit { break; }

            let mut depth    = 1usize;
            let mut visited  = 1u128 << start_ci;
            path[0]  = start_ci as u8;
            cand[0]  = adj[start_ci] & !visited;

            'inner: loop {
                steps += 1;
                if steps > STEP_LIMIT { break 'start_loop; }

                if depth == nc {
                    // All nc nodes placed — Hamiltonian path found.
                    if !has_path {
                        has_path = true;
                        best_path[..nc].copy_from_slice(&path[..nc]);
                    }
                    // Check for circuit: last node has an edge back to start.
                    let last_ci = path[nc - 1] as usize;
                    if (adj[last_ci] >> start_ci) & 1 != 0 {
                        has_circuit = true;
                        best_path[..nc].copy_from_slice(&path[..nc]);
                        break 'start_loop;
                    }
                    // Not a circuit; backtrack to try other path endings.
                    depth  -= 1;
                    visited &= !(1u128 << path[depth]);
                    continue 'inner;
                }

                let d = depth - 1; // cand[d] = candidates extending from path[d]
                if cand[d] == 0 {
                    // No more candidates here; backtrack.
                    if depth == 1 { break 'inner; }
                    depth  -= 1;
                    visited &= !(1u128 << path[depth]);
                } else {
                    // Pick and remove the next candidate.
                    let v     = cand[d].trailing_zeros() as usize;
                    cand[d]  &= cand[d] - 1;

                    // Dead-end pruning: if ≥2 unvisited nodes (after pushing v)
                    // have no successors within the remaining unvisited set, we
                    // cannot route through all of them (at most one can be last).
                    let next_visited    = visited | (1u128 << v);
                    let unvisited_after = all_mask & !next_visited;
                    let remaining       = nc.saturating_sub(depth + 1);
                    let prune = if remaining > 1 {
                        let mut dead_ends = 0usize;
                        let mut um = unvisited_after;
                        let mut found_prune = false;
                        while um != 0 {
                            let w = um.trailing_zeros() as usize;
                            um &= um - 1;
                            if adj[w] & unvisited_after == 0 {
                                dead_ends += 1;
                                if dead_ends > 1 { found_prune = true; break; }
                            }
                        }
                        found_prune
                    } else {
                        false
                    };
                    if prune { continue 'inner; }

                    // Extend path with v.
                    path[depth]  = v as u8;
                    visited      = next_visited;
                    cand[depth]  = adj[v] & !visited;
                    depth       += 1;
                }
            }
        }

        // ── 4. Build output ────────────────────────────────────────────────
        if !has_path {
            return (out_vecs, 0, false, false, node_count);
        }
        let copy_len = nc.min(N);
        for i in 0..copy_len {
            let ci   = best_path[i] as usize;
            let slot = node_slots[ci];
            out_vecs[i] = self.nodes[slot].map(|r| r.vector).unwrap_or(ZERO_VEC);
        }
        (out_vecs, nc, has_circuit, true, node_count)
    }

    /// V3.04: Chordal graph recognition — LexBFS + PEO verification.
    ///
    /// A graph is chordal iff every cycle of length ≥ 4 has a chord.
    /// Returns `(peo_vecs, is_chordal, node_count)`.
    pub fn graph_chordal_inner<const N: usize>(&self) -> ([VectorAddress; N], bool, usize) {
        const ZERO_VEC: VectorAddress = VectorAddress::new(0, 0, 0, 0);
        const NIL: usize = usize::MAX;
        let mut out_vecs = [ZERO_VEC; N];

        // ── 1. Compact live nodes ─────────────────────────────────────────
        let mut node_slots = [0usize; MAX_NODES];
        let mut slot_to_ci = [NIL;    MAX_NODES];
        let mut nc = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                slot_to_ci[i] = nc;
                node_slots[nc] = i;
                nc += 1;
            }
        }
        if nc == 0 { return (out_vecs, true, 0); }
        if nc <= 2 {
            let copy_len = nc.min(N);
            for i in 0..copy_len {
                out_vecs[i] = self.nodes[node_slots[i]].map(|r| r.vector).unwrap_or(ZERO_VEC);
            }
            return (out_vecs, true, nc);
        }

        // ── 2. Build undirected adjacency bitmasks (by compact index) ─────
        // A→B and B→A both contribute the undirected edge {A,B}.
        let mut adj = [0u128; MAX_NODES];
        for ei in 0..MAX_EDGES {
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            if edge.spec.from_node == edge.spec.to_node { continue; }
            let fs = match self.node_slot_by_id(edge.spec.from_node) { Some(s) => s, None => continue };
            let ts = match self.node_slot_by_id(edge.spec.to_node)   { Some(s) => s, None => continue };
            let fci = slot_to_ci[fs];
            let tci = slot_to_ci[ts];
            if fci == NIL || tci == NIL || fci >= 128 || tci >= 128 { continue; }
            adj[fci] |= 1u128 << tci;
            adj[tci] |= 1u128 << fci;
        }

        // ── 3. LexBFS — compute Perfect Elimination Ordering ──────────────
        // label[ci] = bitmask of PEO positions of already-numbered neighbours.
        // At each step, pick unnumbered node with lex-max label (= max u128).
        let mut label    = [0u128; MAX_NODES];
        let mut numbered = [false; MAX_NODES];
        let mut peo      = [NIL;   MAX_NODES]; // peo[pos] = ci
        let mut pos_of   = [NIL;   MAX_NODES]; // pos_of[ci] = PEO position

        for pos in 0..nc {
            // Pick unnumbered ci with maximum label.
            let mut best_ci    = NIL;
            let mut best_label = 0u128;
            for ci in 0..nc {
                if !numbered[ci] && (best_ci == NIL || label[ci] > best_label) {
                    best_ci    = ci;
                    best_label = label[ci];
                }
            }
            if best_ci == NIL { break; }

            numbered[best_ci] = true;
            peo[pos]          = best_ci;
            pos_of[best_ci]   = pos;

            // Mark this position in each unnumbered neighbour's label.
            let mut nbr_mask = adj[best_ci];
            while nbr_mask != 0 {
                let nci   = nbr_mask.trailing_zeros() as usize;
                nbr_mask &= !(1u128 << nci);
                if nci < nc && !numbered[nci] && pos < 128 {
                    label[nci] |= 1u128 << pos;
                }
            }
        }

        // ── 4. PEO verification (Fulkerson & Gross 1965) ──────────────────
        // For each node v = peo[pos], let N+(v) = neighbours numbered BEFORE v
        // (i.e., pos_of[u] < pos).  N+(v) is a clique iff N+(v)\{w} ⊆ adj[w],
        // where w is the member of N+(v) with the LARGEST pos_of (the most
        // recently numbered among v's earlier neighbours).
        let mut is_chordal = true;
        'peo_check: for pos in 0..nc {
            let vci = peo[pos];
            if vci == NIL { continue; }

            // Collect N+(v) = earlier-numbered neighbours.
            let mut nplus = 0u128;
            let mut nbr   = adj[vci];
            while nbr != 0 {
                let uci  = nbr.trailing_zeros() as usize;
                nbr     &= !(1u128 << uci);
                let u_pos = pos_of[uci];
                if u_pos != NIL && u_pos < pos {
                    nplus |= 1u128 << uci;
                }
            }

            if nplus.count_ones() < 2 { continue; } // trivially a clique

            // Find w: node in N+(v) with the LARGEST pos_of (most recently numbered).
            let mut w_ci  = NIL;
            let mut w_pos = 0usize;
            let mut tmp   = nplus;
            while tmp != 0 {
                let uci  = tmp.trailing_zeros() as usize;
                tmp     &= !(1u128 << uci);
                let u_pos = pos_of[uci];
                if w_ci == NIL || u_pos > w_pos {
                    w_ci  = uci;
                    w_pos = u_pos;
                }
            }

            // N+(v) \ {w} must all be adjacent to w.
            if w_ci < 128 {
                let rest = nplus & !(1u128 << w_ci);
                if rest & adj[w_ci] != rest {
                    is_chordal = false;
                    break 'peo_check;
                }
            }
        }

        // ── 5. Build output in PEO order ──────────────────────────────────
        let copy_len = nc.min(N);
        for i in 0..copy_len {
            let ci = peo[i];
            if ci == NIL { continue; }
            let slot = node_slots[ci];
            out_vecs[i] = self.nodes[slot].map(|r| r.vector).unwrap_or(ZERO_VEC);
        }
        (out_vecs, is_chordal, nc)
    }

    /// V3.05: Biconnected components — iterative Tarjan edge-stack BCC.
    ///
    /// Returns `(vecs, bcc_ids, node_count, bcc_count)`:
    ///   - `vecs[0..node_count]`    — live nodes sorted (bcc_id asc, vec asc).
    ///   - `bcc_ids[0..node_count]` — BCC index (0-based) for each node.
    ///     Nodes in exactly one BCC carry their BCC index.
    ///     Nodes in 2+ BCCs (articulation points) carry 255.
    ///     Isolated nodes each get their own singleton BCC.
    ///   - `node_count`  — total live nodes.
    ///   - `bcc_count`   — total biconnected components (edge-BCCs + isolated-singletons).
    pub fn graph_bcc_inner<const N: usize>(&self) -> ([VectorAddress; N], [u8; N], usize, usize) {
        const ZERO_VEC:   VectorAddress = VectorAddress::new(0, 0, 0, 0);
        const NIL:        usize         = usize::MAX;
        const UNVISITED:  u32           = u32::MAX;

        let mut out_vecs = [ZERO_VEC; N];
        let mut out_ids  = [0u8; N];

        // ── 1. Compact live nodes ─────────────────────────────────────────
        let mut node_slots = [0usize; MAX_NODES]; // ci → slot
        let mut slot_to_ci = [NIL;    MAX_NODES]; // slot → ci
        let mut nc = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                slot_to_ci[i]  = nc;
                node_slots[nc] = i;
                nc            += 1;
            }
        }
        if nc == 0 { return (out_vecs, out_ids, 0, 0); }

        // ── 2. DFS state (per compact index) ─────────────────────────────
        let mut disc  = [UNVISITED; MAX_NODES]; // discovery time
        let mut low   = [0u32;      MAX_NODES]; // low-link value
        let mut par   = [NIL;       MAX_NODES]; // parent ci (NIL = root)

        // BCC membership:
        //   bcc_primary[ci] = first BCC id assigned to ci (255 = none yet)
        //   bcc_mult[ci]    = ci belongs to 2+ BCCs (is an articulation point)
        let mut bcc_primary = [255u8; MAX_NODES];
        let mut bcc_mult    = [false; MAX_NODES];

        // ── 3. Edge stack: (ci_u, ci_v) as u8 pairs ──────────────────────
        // Each undirected edge pushed at most once (tree edges when child discovered,
        // back edges when disc[nbr] < disc[cur]).
        let mut edge_stk: [(u8, u8); MAX_EDGES] = [(0, 0); MAX_EDGES];
        let mut esp = 0usize;

        // ── 4. DFS stack: (ci, next_edge_scan_index) ─────────────────────
        let mut dfs_stk: [(usize, usize); MAX_NODES] = [(0, 0); MAX_NODES];

        let mut timer     = 0u32;
        let mut bcc_count = 0usize;

        for start_ci in 0..nc {
            if disc[start_ci] != UNVISITED { continue; }

            let esp_before   = esp; // safety anchor for root's pop-cleanup
            disc[start_ci]   = timer;
            low[start_ci]    = timer;
            timer           += 1;
            dfs_stk[0]       = (start_ci, 0);
            let mut st_top   = 1;

            'dfs: while st_top > 0 {
                let fi          = st_top - 1;
                let (cur_ci, scan_ei) = dfs_stk[fi];
                let cur_slot    = node_slots[cur_ci];
                let cur_id      = match self.nodes[cur_slot] {
                    Some(r) => r.spec.node_id,
                    None    => { st_top -= 1; continue 'dfs; }
                };

                let mut found = false;
                let mut ei    = scan_ei;

                while ei < MAX_EDGES {
                    let edge = match self.edges[ei] {
                        Some(e) => e,
                        None    => { ei += 1; continue; }
                    };

                    // Undirected projection: take the other endpoint.
                    let nbr_id = if edge.spec.from_node == cur_id {
                        edge.spec.to_node
                    } else if edge.spec.to_node == cur_id {
                        edge.spec.from_node
                    } else {
                        ei += 1; continue;
                    };

                    let nbr_slot = match self.node_slot_by_id(nbr_id) {
                        Some(s) => s,
                        None    => { ei += 1; continue; }
                    };
                    if nbr_slot == cur_slot { ei += 1; continue; } // self-loop

                    let nbr_ci = slot_to_ci[nbr_slot];
                    if nbr_ci == NIL { ei += 1; continue; }

                    if disc[nbr_ci] == UNVISITED {
                        // Tree edge: push to edge stack, recurse into child.
                        disc[nbr_ci]    = timer;
                        low[nbr_ci]     = timer;
                        timer          += 1;
                        par[nbr_ci]     = cur_ci;

                        if esp < MAX_EDGES {
                            edge_stk[esp] = (cur_ci as u8, nbr_ci as u8);
                            esp          += 1;
                        }

                        dfs_stk[fi].1   = ei + 1; // resume after this edge on return
                        dfs_stk[st_top] = (nbr_ci, 0);
                        st_top         += 1;
                        found           = true;
                        break;

                    } else if nbr_ci != par[cur_ci] {
                        // Back edge to an already-visited non-parent: update low.
                        if disc[nbr_ci] < low[cur_ci] {
                            low[cur_ci] = disc[nbr_ci];
                        }
                        // Push only if nbr is an ancestor (disc[nbr] < disc[cur]).
                        // This ensures each undirected back-edge is pushed exactly once —
                        // the reverse scan from the ancestor's side has disc[cur] > disc[anc]
                        // so it fails this guard.
                        if disc[nbr_ci] < disc[cur_ci] && esp < MAX_EDGES {
                            edge_stk[esp] = (cur_ci as u8, nbr_ci as u8);
                            esp          += 1;
                        }
                    }
                    ei += 1;
                }

                if !found {
                    st_top -= 1;
                    let p = par[cur_ci];

                    if p < nc {
                        // Non-root: propagate low, then check BCC boundary.
                        if low[cur_ci] < low[p] {
                            low[p] = low[cur_ci];
                        }
                        // BCC condition: low[cur] >= disc[par] means no back-edge
                        // from cur's subtree can reach strictly above par — par is
                        // the BCC boundary (an articulation point, or root).
                        if low[cur_ci] >= disc[p] && bcc_count < 254 {
                            let bid = bcc_count as u8;
                            bcc_count += 1;
                            // Pop edges until the tree edge (p → cur_ci) is popped.
                            while esp > 0 {
                                esp -= 1;
                                let (ea, eb) = edge_stk[esp];
                                let ea = ea as usize;
                                let eb = eb as usize;
                                // Mark ea in this BCC.
                                if bcc_primary[ea] == 255 {
                                    bcc_primary[ea] = bid;
                                } else if bcc_primary[ea] != bid {
                                    bcc_mult[ea] = true;
                                }
                                // Mark eb in this BCC.
                                if bcc_primary[eb] == 255 {
                                    bcc_primary[eb] = bid;
                                } else if bcc_primary[eb] != bid {
                                    bcc_mult[eb] = true;
                                }
                                // Stop after popping the boundary tree edge.
                                if (ea == p && eb == cur_ci) || (eb == p && ea == cur_ci) {
                                    break;
                                }
                            }
                        }
                    } else {
                        // Root popped: safety-net — pop any leftover edges as a BCC.
                        // Normally the root's edges are fully consumed by the child
                        // pops above, but isolated-root components leave nothing here.
                        if esp > esp_before && bcc_count < 254 {
                            let bid = bcc_count as u8;
                            bcc_count += 1;
                            while esp > esp_before {
                                esp -= 1;
                                let (ea, eb) = edge_stk[esp];
                                let ea = ea as usize;
                                let eb = eb as usize;
                                if bcc_primary[ea] == 255 { bcc_primary[ea] = bid; } else if bcc_primary[ea] != bid { bcc_mult[ea] = true; }
                                if bcc_primary[eb] == 255 { bcc_primary[eb] = bid; } else if bcc_primary[eb] != bid { bcc_mult[eb] = true; }
                            }
                        }
                    }
                }
            }
        }

        // ── 5. Isolated nodes → each gets its own singleton BCC ───────────
        for ci in 0..nc {
            if bcc_primary[ci] == 255 && bcc_count < 254 {
                bcc_primary[ci]  = bcc_count as u8;
                bcc_count       += 1;
            }
        }

        // ── 6. Build output arrays ────────────────────────────────────────
        let out_n = nc.min(N);
        for ci in 0..out_n {
            let slot = node_slots[ci];
            if let Some(r) = self.nodes[slot] {
                out_vecs[ci] = r.vector;
                out_ids[ci]  = if bcc_mult[ci] { 255 } else { bcc_primary[ci] };
            }
        }

        // Insertion sort: primary key = bcc_id asc, secondary = vec.as_u64() asc.
        // AP nodes (bcc_id=255) naturally sort last.
        for i in 1..out_n {
            let mut j = i;
            while j > 0 {
                let ka = (out_ids[j - 1] as u64, out_vecs[j - 1].as_u64());
                let kb = (out_ids[j]     as u64, out_vecs[j].as_u64());
                if ka > kb {
                    out_vecs.swap(j - 1, j);
                    out_ids.swap(j - 1, j);
                    j -= 1;
                } else {
                    break;
                }
            }
        }

        (out_vecs, out_ids, out_n, bcc_count)
    }

    // V3.06: Edge Betweenness Centrality — Brandes (2001).
    // For each directed non-self-loop edge, computes the number of shortest
    // paths (over all ordered source-target pairs) that traverse that edge.
    // Uses the same Dijkstra + back-propagation pass as graph_between_inner
    // but accumulates contribution on edges rather than nodes.
    //
    // Returns (from_vecs, to_vecs, scores, edge_count) sorted descending by
    // score.  Score = raw betweenness (unit: 1 path-pair count).  Edges with
    // equal score are further sorted by (from.as_u64(), to.as_u64()) ascending
    // for deterministic output.
    pub fn graph_betweenness_edge_inner<const N: usize>(
        &self,
    ) -> ([VectorAddress; N], [VectorAddress; N], [u32; N], usize) {
        const SCALE: u64 = 1_000_000;
        const EPS:   f32 = 1e-6;

        // Compact list of live node slots.
        let mut node_slots = [0usize; MAX_NODES];
        let mut node_count = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                node_slots[node_count] = i;
                node_count += 1;
            }
        }

        // Live non-self-loop edge slots.
        let mut edge_slots = [0usize; MAX_EDGES];
        let mut edge_count = 0usize;
        for i in 0..MAX_EDGES {
            if let Some(e) = self.edges[i] {
                if e.spec.from_node != e.spec.to_node {
                    edge_slots[edge_count] = i;
                    edge_count += 1;
                }
            }
        }

        // Per-edge betweenness accumulator (indexed by edge slot).
        let mut edge_bet = [0u64; MAX_EDGES];

        // Brandes + Dijkstra — one pass per source.
        for si in 0..node_count {
            let s = node_slots[si];

            let mut dist    = [f32::MAX; MAX_NODES];
            let mut sigma   = [0u64;     MAX_NODES];
            let mut visited = [false;    MAX_NODES];
            let mut stk     = [0usize;   MAX_NODES];
            let mut stk_len = 0usize;

            dist[s]  = 0.0;
            sigma[s] = 1;

            for _ in 0..node_count {
                let mut u     = usize::MAX;
                let mut u_dst = f32::MAX;
                for ni in 0..node_count {
                    let sl = node_slots[ni];
                    if !visited[sl] && dist[sl] < u_dst {
                        u     = sl;
                        u_dst = dist[sl];
                    }
                }
                if u == usize::MAX || u_dst >= f32::MAX { break; }
                visited[u] = true;

                if stk_len < MAX_NODES {
                    stk[stk_len] = u;
                    stk_len += 1;
                }

                let u_id = match self.nodes[u] {
                    Some(r) => r.spec.node_id,
                    None    => continue,
                };

                for ei in 0..MAX_EDGES {
                    let edge = match self.edges[ei] {
                        Some(e) => e,
                        None    => continue,
                    };
                    if edge.spec.from_node != u_id { continue; }
                    let v = match self.node_slot_by_id(edge.spec.to_node) {
                        Some(sl) => sl,
                        None     => continue,
                    };
                    if v == u { continue; }
                    let w  = edge.spec.weight.max(0.0);
                    let nd = u_dst + w;
                    if nd < dist[v] - EPS {
                        dist[v]  = nd;
                        sigma[v] = sigma[u];
                    } else if (nd - dist[v]).abs() <= EPS && dist[v] < f32::MAX {
                        sigma[v] = sigma[v].saturating_add(sigma[u]);
                    }
                }
            }

            // Back-propagation: accumulate delta and edge betweenness.
            let mut delta = [0u64; MAX_NODES];
            for bi in (0..stk_len).rev() {
                let w = stk[bi];
                if w == s || sigma[w] == 0 { continue; }

                let w_id = match self.nodes[w] {
                    Some(r) => r.spec.node_id,
                    None    => continue,
                };

                for ei in 0..MAX_EDGES {
                    let edge = match self.edges[ei] {
                        Some(e) => e,
                        None    => continue,
                    };
                    if edge.spec.to_node != w_id { continue; }
                    let v = match self.node_slot_by_id(edge.spec.from_node) {
                        Some(sl) => sl,
                        None     => continue,
                    };
                    if sigma[v] == 0 { continue; }
                    if dist[v] >= f32::MAX { continue; }
                    let ew = edge.spec.weight.max(0.0);
                    if (dist[v] + ew - dist[w]).abs() > EPS { continue; }

                    // Contribution to v's delta AND to edge (v→w) betweenness.
                    let contribution = sigma[v]
                        .saturating_mul(SCALE.saturating_add(delta[w]))
                        / sigma[w];
                    delta[v]      = delta[v].saturating_add(contribution);
                    edge_bet[ei]  = edge_bet[ei].saturating_add(contribution);
                }
            }
        }

        // Sort edge_slots by descending edge_bet, then (from_u64, to_u64) asc.
        let mut sorted_e = edge_slots;
        for i in 1..edge_count {
            let key_ei  = sorted_e[i];
            let key_bet = edge_bet[key_ei];
            let key_from = self.edges[key_ei]
                .and_then(|e| self.node_slot_by_id(e.spec.from_node))
                .and_then(|sl| self.nodes[sl])
                .map(|r| r.vector.as_u64())
                .unwrap_or(u64::MAX);
            let key_to = self.edges[key_ei]
                .and_then(|e| self.node_slot_by_id(e.spec.to_node))
                .and_then(|sl| self.nodes[sl])
                .map(|r| r.vector.as_u64())
                .unwrap_or(u64::MAX);
            let mut j = i;
            loop {
                if j == 0 { break; }
                let cmp_ei  = sorted_e[j - 1];
                let cmp_bet = edge_bet[cmp_ei];
                let cmp_from = self.edges[cmp_ei]
                    .and_then(|e| self.node_slot_by_id(e.spec.from_node))
                    .and_then(|sl| self.nodes[sl])
                    .map(|r| r.vector.as_u64())
                    .unwrap_or(u64::MAX);
                let cmp_to = self.edges[cmp_ei]
                    .and_then(|e| self.node_slot_by_id(e.spec.to_node))
                    .and_then(|sl| self.nodes[sl])
                    .map(|r| r.vector.as_u64())
                    .unwrap_or(u64::MAX);
                // Descending bet, then ascending (from, to).
                let should_swap = cmp_bet < key_bet
                    || (cmp_bet == key_bet && (cmp_from, cmp_to) > (key_from, key_to));
                if !should_swap { break; }
                sorted_e[j] = sorted_e[j - 1];
                j -= 1;
            }
            sorted_e[j] = key_ei;
        }

        // Pack output arrays.
        let copy_len = edge_count.min(N);
        let mut out_from  = [VectorAddress::new(0, 0, 0, 0); N];
        let mut out_to    = [VectorAddress::new(0, 0, 0, 0); N];
        let mut out_score = [0u32; N];
        for i in 0..copy_len {
            let ei = sorted_e[i];
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            out_from[i] = self.node_slot_by_id(edge.spec.from_node)
                .and_then(|sl| self.nodes[sl])
                .map(|r| r.vector)
                .unwrap_or(VectorAddress::new(0, 0, 0, 0));
            out_to[i] = self.node_slot_by_id(edge.spec.to_node)
                .and_then(|sl| self.nodes[sl])
                .map(|r| r.vector)
                .unwrap_or(VectorAddress::new(0, 0, 0, 0));
            out_score[i] = (edge_bet[ei] / SCALE) as u32;
        }
        (out_from, out_to, out_score, copy_len)
    }

    // ── V3.07: Vertex Connectivity ────────────────────────────────────────────
    pub fn graph_vertex_connectivity_inner<const N: usize>(
        &self,
    ) -> ([VectorAddress; N], usize, u32, u32) {
        const ZERO_VEC: VectorAddress = VectorAddress::new(0, 0, 0, 0);
        const NIL:      usize         = usize::MAX;

        // ── 1. Compact live nodes ─────────────────────────────────────────────
        let mut node_slots = [0usize;  MAX_NODES]; // ci → slot
        let mut slot_to_ci = [NIL;     MAX_NODES]; // slot → ci
        let mut nc         = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                slot_to_ci[i]  = nc;
                node_slots[nc] = i;
                nc            += 1;
            }
        }
        let mut out_vecs = [ZERO_VEC; N];
        if nc == 0 { return (out_vecs, 0, 0, 0); }

        // ── 2. Build undirected adjacency bitmask (compact-index space) ───────
        let mut adj = [0u128; MAX_NODES];
        for ei in 0..MAX_EDGES {
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            let f_slot = match self.node_slot_by_id(edge.spec.from_node) { Some(s) => s, None => continue };
            let t_slot = match self.node_slot_by_id(edge.spec.to_node)   { Some(s) => s, None => continue };
            let f_ci   = slot_to_ci[f_slot];
            let t_ci   = slot_to_ci[t_slot];
            if f_ci == NIL || t_ci == NIL || f_ci == t_ci { continue; }
            adj[f_ci] |= 1u128 << t_ci;
            adj[t_ci] |= 1u128 << f_ci; // undirected projection
        }

        // ── 3. Minimum undirected degree ──────────────────────────────────────
        let all_mask = if nc >= 128 { u128::MAX } else { (1u128 << nc) - 1 };
        let mut min_deg = u32::MAX;
        let mut s_ci    = 0usize;
        for ci in 0..nc {
            let deg = (adj[ci] & all_mask).count_ones();
            if deg < min_deg { min_deg = deg; s_ci = ci; }
        }

        // Build sorted output (shared by all early-return paths)
        let copy_n = nc.min(N);
        for ci in 0..copy_n {
            out_vecs[ci] = self.nodes[node_slots[ci]].map(|r| r.vector).unwrap_or(ZERO_VEC);
        }
        for i in 0..copy_n {
            for j in (i + 1)..copy_n {
                if out_vecs[i].as_u64() > out_vecs[j].as_u64() { out_vecs.swap(i, j); }
            }
        }

        if nc == 1 { return (out_vecs, 1, 0, 0); }

        // ── 4. Connectivity check (BFS on undirected adjacency) ───────────────
        {
            let mut vis = [false; MAX_NODES];
            let mut q   = [0usize; MAX_NODES];
            let mut qh  = 0usize; let mut qt = 0usize;
            vis[0] = true; q[qt] = 0; qt += 1;
            while qh < qt {
                let u = q[qh]; qh += 1;
                let mut nbrs = adj[u] & all_mask;
                while nbrs != 0 {
                    let v = nbrs.trailing_zeros() as usize;
                    nbrs &= nbrs - 1;
                    if !vis[v] { vis[v] = true; q[qt] = v; qt += 1; }
                }
            }
            let mut connected = true;
            for ci in 0..nc { if !vis[ci] { connected = false; break; } }
            if !connected { return (out_vecs, copy_n, 0, min_deg); }
        }

        // ── 5. Complete-graph check: κ = n-1 ─────────────────────────────────
        let mut is_complete = true;
        for ci in 0..nc {
            if (adj[ci] & all_mask).count_ones() as usize != nc - 1 { is_complete = false; break; }
        }
        if is_complete { return (out_vecs, copy_n, (nc - 1) as u32, (nc - 1) as u32); }

        // ── 6. Even's algorithm: κ = min_{t ∉ N(s)} flow(s, t) ──────────────
        // Fix s = min-degree vertex (has at least one non-neighbour since not K_n).
        let s_adj  = adj[s_ci] & all_mask;
        let mut kappa = min_deg; // upper bound: κ ≤ δ

        for t_ci in 0..nc {
            if t_ci == s_ci { continue; }
            if (s_adj >> t_ci) & 1 != 0 { continue; } // adjacent: skip
            let f = vertex_conn_maxflow(&adj, nc, s_ci, t_ci);
            if f < kappa { kappa = f; }
            if kappa == 0 { break; }
        }

        (out_vecs, copy_n, kappa, min_deg)
    }

    // ── V3.08: Edge Colouring (Vizing 1964) ───────────────────────────────────
    pub fn graph_edge_color_inner<const N: usize>(
        &self,
    ) -> ([VectorAddress; N], [VectorAddress; N], [u8; N], usize, u8) {
        const ZERO_VEC: VectorAddress = VectorAddress::new(0, 0, 0, 0);
        const NIL: usize = usize::MAX;

        // 1. Compact node index: ci → slot and slot → ci.
        let mut node_slots = [0usize; MAX_NODES];
        let mut slot_to_ci = [NIL;    MAX_NODES];
        let mut nc         = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                slot_to_ci[i]  = nc;
                node_slots[nc] = i;
                nc            += 1;
            }
        }
        let _ = node_slots;

        let mut out_from   = [ZERO_VEC; N];
        let mut out_to     = [ZERO_VEC; N];
        let mut out_colors = [0u8;      N];

        if nc == 0 { return (out_from, out_to, out_colors, 0, 0); }

        // 2. Build undirected edge list (self-loops excluded; A–B deduplicated
        //    against B–A via seen_adj bitmask; canonical a < b by compact index).
        let mut eu       = [0u8;      MAX_EDGES]; // compact-index a (a < b)
        let mut ev       = [0u8;      MAX_EDGES]; // compact-index b
        let mut ef       = [ZERO_VEC; MAX_EDGES]; // VectorAddress for a
        let mut et       = [ZERO_VEC; MAX_EDGES]; // VectorAddress for b
        let mut seen_adj = [0u128;    MAX_NODES]; // bit b set in seen_adj[a] ↔ {a,b} seen
        let mut ec       = 0usize;

        for ei in 0..MAX_EDGES {
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            let f_sl = match self.node_slot_by_id(edge.spec.from_node) { Some(s) => s, None => continue };
            let t_sl = match self.node_slot_by_id(edge.spec.to_node)   { Some(s) => s, None => continue };
            let f_ci = slot_to_ci[f_sl];
            let t_ci = slot_to_ci[t_sl];
            if f_ci == NIL || t_ci == NIL || f_ci == t_ci { continue; }
            let (a, b)       = if f_ci < t_ci { (f_ci, t_ci) } else { (t_ci, f_ci) };
            let (a_sl, b_sl) = if f_ci < t_ci { (f_sl,  t_sl) } else { (t_sl,  f_sl) };
            if (seen_adj[a] >> b) & 1 != 0 { continue; }
            seen_adj[a] |= 1u128 << b;
            if ec >= MAX_EDGES { break; }
            eu[ec] = a as u8;
            ev[ec] = b as u8;
            ef[ec] = self.nodes[a_sl].map(|r| r.vector).unwrap_or(ZERO_VEC);
            et[ec] = self.nodes[b_sl].map(|r| r.vector).unwrap_or(ZERO_VEC);
            ec    += 1;
        }

        if ec == 0 { return (out_from, out_to, out_colors, 0, 0); }

        // 3. Greedy edge colouring.
        //    node_colors[ci]: bit k set ⟹ colour k already on an incident edge.
        //    trailing_ones(forbidden) = index of lowest 0 bit = lowest free colour.
        let mut node_colors = [0u128; MAX_NODES];
        let mut edge_color  = [0u8;   MAX_EDGES];
        let mut max_color   = 0u8;

        for i in 0..ec {
            let a         = eu[i] as usize;
            let b         = ev[i] as usize;
            let forbidden = node_colors[a] | node_colors[b];
            let color     = forbidden.trailing_ones() as u8;
            edge_color[i]  = color;
            node_colors[a] |= 1u128 << color;
            node_colors[b] |= 1u128 << color;
            if color > max_color { max_color = color; }
        }

        let chromatic_index = max_color + 1;

        // 4. Sort by (colour ASC, from.as_u64() ASC, to.as_u64() ASC) and pack.
        let mut order = [0usize; MAX_EDGES];
        for i in 0..ec { order[i] = i; }
        for i in 1..ec {
            let key = order[i];
            let mut j = i;
            while j > 0 {
                let p    = order[j - 1];
                let swap = if edge_color[key] != edge_color[p] {
                    edge_color[key] < edge_color[p]
                } else if ef[key].as_u64() != ef[p].as_u64() {
                    ef[key].as_u64() < ef[p].as_u64()
                } else {
                    et[key].as_u64() < et[p].as_u64()
                };
                if swap { order[j] = p; j -= 1; } else { break; }
            }
            order[j] = key;
        }

        let copy_len = ec.min(N);
        for i in 0..copy_len {
            let oi         = order[i];
            out_from[i]   = ef[oi];
            out_to[i]     = et[oi];
            out_colors[i] = edge_color[oi];
        }

        (out_from, out_to, out_colors, ec, chromatic_index)
    }

    /// V3.09: Spectral radius ρ(A) and algebraic connectivity λ₂(L) via power iteration.
    ///
    /// Returns `(spectral_radius_ppm, algebraic_connectivity_ppm, node_count)`:
    /// - `spectral_radius_ppm`         — ρ(A) × 1_000_000: largest eigenvalue of the
    ///   (undirected) adjacency matrix A.  For d-regular graphs ρ=d; K_n: ρ=n-1;
    ///   star K_{1,k}: ρ=√k.  Epidemic threshold: β < 1/ρ → cascade dies out.
    /// - `algebraic_connectivity_ppm`  — λ₂(L) × 1_000_000: second-smallest eigenvalue of
    ///   the Laplacian L = D−A.  λ₂=0 iff the graph is disconnected; larger λ₂ means
    ///   faster consensus / better fault tolerance.  Cheeger: h(G) ≥ λ₂/2.
    /// - `node_count`                  — live nodes (undirected projection).
    ///
    /// Algorithm: three-phase power iteration, 60/60/80 steps, O(m) per step.
    ///   Normalization uses the infinity-norm (max absolute value) to avoid
    ///   computing sqrt in no_std; the Rayleigh quotient gives the eigenvalue.
    ///   Phase 1: ρ(A) — iterate A·x with inf-norm normalize; Rayleigh quotient → ρ.
    ///   Phase 2: λₙ(L) — iterate L·x with mean-centering (deflates zero eigenspace).
    ///   Phase 3: λ₂(L) — iterate B·x, B=(λₙ+1)I−L, with mean-centering; converges
    ///            to B's next-dominant eigenvalue = (λₙ+1)−λ₂ ⇒ λ₂=(λₙ+1)−result.
    ///
    /// Special cases: empty/single node → (0, 0, n). Disconnected → λ₂=0.
    pub fn graph_spectral_inner(&self) -> (u32, u32, usize) {
        const NIL: usize = usize::MAX;

        // 1. Compact node index.
        let mut slot_to_ci = [NIL; MAX_NODES];
        let mut nc = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                slot_to_ci[i] = nc;
                nc += 1;
            }
        }
        if nc == 0 { return (0, 0, 0); }

        // 2. Undirected adjacency bitmasks + degree (self-loops excluded).
        let mut adj = [0u128; MAX_NODES];
        let mut deg = [0u32;  MAX_NODES];

        for ei in 0..MAX_EDGES {
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            let f_sl = match self.node_slot_by_id(edge.spec.from_node) { Some(s) => s, None => continue };
            let t_sl = match self.node_slot_by_id(edge.spec.to_node)   { Some(s) => s, None => continue };
            let f_ci = slot_to_ci[f_sl];
            let t_ci = slot_to_ci[t_sl];
            if f_ci == NIL || t_ci == NIL || f_ci == t_ci { continue; }
            if (adj[f_ci] >> t_ci) & 1 == 0 {
                adj[f_ci] |= 1u128 << t_ci;
                adj[t_ci] |= 1u128 << f_ci;
                deg[f_ci] += 1;
                deg[t_ci] += 1;
            }
        }

        // Advance bit cursor through a u128 bitmask.
        #[inline(always)]
        fn next_bit(bits: &mut u128) -> usize {
            let j = bits.trailing_zeros() as usize;
            *bits &= *bits - 1;
            j
        }

        // Inf-norm (max absolute value) over the active slice.
        #[inline(always)]
        fn inf_norm(v: &[f32], n: usize) -> f32 {
            let mut m = 0.0f32;
            for i in 0..n { let a = v[i].abs(); if a > m { m = a; } }
            m
        }

        // Rayleigh quotient R(x, w) = (x·w) / (x·x).
        #[inline(always)]
        fn rayleigh(x: &[f32], w: &[f32], n: usize) -> f32 {
            let mut xw = 0.0f32;
            let mut xx = 0.0f32;
            for i in 0..n { xw += x[i] * w[i]; xx += x[i] * x[i]; }
            if xx > 1e-20 { xw / xx } else { 0.0f32 }
        }

        // Phase 1 — ρ(A): iterate A² (two A-multiplications per step) to avoid
        // ±λ oscillation for graphs like P₃ (λ=±√2) or stars (λ=±√k).
        // Rayleigh quotient R(x, A²x) converges to ρ(A²) = ρ(A)².
        // ρ(A) is recovered via integer Newton-Raphson isqrt — no f32::sqrt needed.
        #[inline(always)]
        fn isqrt64(n: u64) -> u64 {
            if n == 0 { return 0; }
            let mut x = n;
            let mut y = (x + 1) / 2;
            while y < x { x = y; y = (x + n / x) / 2; }
            x
        }

        let mut x = [0.0f32; MAX_NODES];
        for i in 0..nc { x[i] = 1.0f32; }

        let mut rho_sq = 0.0f32;
        for _ in 0..60 {
            let mut w1 = [0.0f32; MAX_NODES];
            for i in 0..nc {
                let mut s = 0.0f32;
                let mut b = adj[i];
                while b != 0 { s += x[next_bit(&mut b)]; }
                w1[i] = s;
            }
            let mut w2 = [0.0f32; MAX_NODES];
            for i in 0..nc {
                let mut s = 0.0f32;
                let mut b = adj[i];
                while b != 0 { s += w1[next_bit(&mut b)]; }
                w2[i] = s;
            }
            rho_sq = rayleigh(&x, &w2, nc);
            let m = inf_norm(&w2, nc);
            if m < 1e-9 { break; }
            for i in 0..nc { x[i] = w2[i] / m; }
        }

        // Phase 2 — λₙ(L): iterate L·x, deflate zero eigenspace by mean-centering.
        // L·x[i] = deg[i]·x[i] − Σ_{j∈N(i)} x[j]
        let mut xl = [0.0f32; MAX_NODES];
        for i in 0..nc { xl[i] = if i & 1 == 0 { 1.0f32 } else { -1.0f32 }; }

        let mut lambda_max = 0.0f32;
        for _ in 0..60 {
            let mut w = [0.0f32; MAX_NODES];
            for i in 0..nc {
                let mut s = deg[i] as f32 * xl[i];
                let mut b = adj[i];
                while b != 0 { s -= xl[next_bit(&mut b)]; }
                w[i] = s;
            }
            let mean = {
                let mut r = 0.0f32;
                for i in 0..nc { r += w[i]; }
                r / nc as f32
            };
            for i in 0..nc { w[i] -= mean; }
            lambda_max = rayleigh(&xl, &w, nc);
            let m = inf_norm(&w, nc);
            if m < 1e-9 { break; }
            for i in 0..nc { xl[i] = w[i] / m; }
        }

        // λ₂ is only defined for graphs with ≥ 2 nodes.
        // For nc=1: the Laplacian has a single eigenvalue 0 — no λ₂ exists.
        if nc <= 1 {
            let rho_sq_u = (rho_sq.max(0.0f32) * 1_000_000.0f32) as u64;
            let rho_ppm  = isqrt64(rho_sq_u.saturating_mul(1_000_000u64)) as u32;
            return (rho_ppm, 0, nc);
        }

        // Phase 3 — λ₂(L): iterate B·x, B = μI − L, deflating all-ones direction.
        // B's eigenvalues = μ−λᵢ. The largest (= μ, from zero eigenspace of L) is
        // deflated via mean-centering; convergence then finds μ−λ₂.
        let mu = lambda_max + 1.0f32;

        // Init x2 half-positive / half-negative to avoid alignment with all-ones.
        let mut x2 = [0.0f32; MAX_NODES];
        for i in 0..nc { x2[i] = if i < (nc + 1) / 2 { 1.0f32 } else { -1.0f32 }; }
        {
            let mean = {
                let mut r = 0.0f32;
                for i in 0..nc { r += x2[i]; }
                r / nc as f32
            };
            for i in 0..nc { x2[i] -= mean; }
            let m = inf_norm(&x2, nc);
            if m > 1e-9 { for i in 0..nc { x2[i] /= m; } }
        }

        let mut mu_minus_lambda2 = mu;
        for _ in 0..80 {
            let mut w = [0.0f32; MAX_NODES];
            // B·x[i] = (μ − deg[i])·x[i] + Σ_{j∈N(i)} x[j]
            for i in 0..nc {
                let mut s = (mu - deg[i] as f32) * x2[i];
                let mut b = adj[i];
                while b != 0 { s += x2[next_bit(&mut b)]; }
                w[i] = s;
            }
            let mean = {
                let mut r = 0.0f32;
                for i in 0..nc { r += w[i]; }
                r / nc as f32
            };
            for i in 0..nc { w[i] -= mean; }
            mu_minus_lambda2 = rayleigh(&x2, &w, nc);
            let m = inf_norm(&w, nc);
            if m < 1e-9 { break; }
            for i in 0..nc { x2[i] = w[i] / m; }
        }

        let lambda2 = (mu - mu_minus_lambda2).max(0.0f32);

        let rho_sq_u    = (rho_sq.max(0.0f32) * 1_000_000.0f32) as u64;
        let rho_ppm     = isqrt64(rho_sq_u.saturating_mul(1_000_000u64)) as u32;
        let lambda2_ppm = (lambda2 * 1_000_000.0f32).min(u32::MAX as f32) as u32;

        (rho_ppm, lambda2_ppm, nc)
    }

    pub fn graph_entropy_inner(&self) -> (u32, u32, usize) {
        const LN_TABLE: [u32; 129] = [
            0,
            0,         693_147, 1_098_612, 1_386_294, 1_609_437,
            1_791_759, 1_945_910, 2_079_441, 2_197_224, 2_302_585,
            2_397_895, 2_484_906, 2_564_949, 2_639_057, 2_708_050,
            2_772_588, 2_833_213, 2_890_371, 2_944_438, 2_995_732,
            3_044_522, 3_091_042, 3_135_494, 3_178_053, 3_218_875,
            3_258_096, 3_295_836, 3_332_204, 3_367_295, 3_401_197,
            3_433_987, 3_465_735, 3_496_508, 3_526_360, 3_555_348,
            3_583_518, 3_610_917, 3_637_586, 3_663_562, 3_688_879,
            3_713_572, 3_737_669, 3_761_200, 3_784_189, 3_806_662,
            3_828_641, 3_850_147, 3_871_201, 3_891_820, 3_912_023,
            3_931_826, 3_951_244, 3_970_292, 3_988_984, 4_007_333,
            4_025_351, 4_043_051, 4_060_443, 4_077_537, 4_094_344,
            4_110_874, 4_127_134, 4_143_134, 4_158_883, 4_174_387,
            4_189_654, 4_204_692, 4_219_507, 4_234_107, 4_248_494,
            4_262_679, 4_276_666, 4_290_459, 4_304_064, 4_317_488,
            4_330_733, 4_343_805, 4_356_708, 4_369_447, 4_382_026,
            4_394_449, 4_406_719, 4_418_841, 4_430_817, 4_442_651,
            4_454_347, 4_465_908, 4_477_337, 4_488_636, 4_499_810,
            4_510_860, 4_521_789, 4_532_599, 4_543_294, 4_553_877,
            4_564_348, 4_574_711, 4_584_967, 4_595_119, 4_605_170,
            4_615_121, 4_624_972, 4_634_728, 4_644_391, 4_653_960,
            4_663_439, 4_672_829, 4_682_131, 4_691_348, 4_700_480,
            4_709_530, 4_718_498, 4_727_388, 4_736_198, 4_744_932,
            4_753_590, 4_762_174, 4_770_685, 4_779_123, 4_787_491,
            4_795_791, 4_804_021, 4_812_184, 4_820_281, 4_828_313,
            4_836_281, 4_844_187, 4_852_030,
        ];

        // 1. Compact node index.
        let mut slot_to_ci = [usize::MAX; MAX_NODES];
        let mut nc = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                slot_to_ci[i] = nc;
                nc += 1;
            }
        }
        if nc == 0 { return (0, 0, 0); }

        // 2. Undirected adjacency bitmasks (self-loops excluded, deduped).
        let mut adj = [0u128; MAX_NODES];
        for ei in 0..MAX_EDGES {
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            let f_sl = match self.node_slot_by_id(edge.spec.from_node) { Some(s) => s, None => continue };
            let t_sl = match self.node_slot_by_id(edge.spec.to_node)   { Some(s) => s, None => continue };
            let f_ci = slot_to_ci[f_sl];
            let t_ci = slot_to_ci[t_sl];
            if f_ci == usize::MAX || t_ci == usize::MAX || f_ci == t_ci { continue; }
            if (adj[f_ci] >> t_ci) & 1 == 0 {
                adj[f_ci] |= 1u128 << t_ci;
                adj[t_ci] |= 1u128 << f_ci;
            }
        }

        // 3. Degree histogram: deg_count[d] = # nodes with undirected degree d.
        let mut deg_count = [0u32; MAX_NODES];
        for ci in 0..nc {
            let d = adj[ci].count_ones() as usize;
            deg_count[d] += 1;
        }

        // 4. Shannon entropy H = -Σ p(d) ln p(d) = (1/n) Σ count[d] (ln n - ln count[d])
        //    entropy_scaled = Σ_{d:count>0} count[d] × (LN_TABLE[nc] - LN_TABLE[count[d]])
        //    entropy_ppm    = entropy_scaled / nc  ≈ H × 10^6  (nats × 10^6)
        let nc_ln = LN_TABLE[nc.min(128)];
        let mut entropy_scaled: u64 = 0;
        for d in 0..nc {
            let cnt = deg_count[d];
            if cnt == 0 { continue; }
            let cnt_u = (cnt as usize).min(128);
            entropy_scaled += cnt as u64 * (nc_ln - LN_TABLE[cnt_u]) as u64;
        }
        let entropy_ppm = (entropy_scaled / nc as u64) as u32;

        // 5. Normalized entropy H' = H / ln(n) ∈ [0, 1]; 1_000_000 = maximum diversity.
        //    H = 0 for regular graphs; H = ln(n) when all degrees distinct.
        let normalized_ppm = if nc > 1 && nc_ln > 0 {
            (entropy_ppm as u64 * 1_000_000 / nc_ln as u64) as u32
        } else {
            0
        };

        (entropy_ppm, normalized_ppm, nc)
    }

    /// V3.11: Zagreb indices M1/M2, Randić connectivity R, and Albertson irregularity I.
    ///
    /// M1(G) = Σ_v deg(v)²                              (Gutman & Trinajstić 1972)
    /// M2(G) = Σ_{uv∈E} deg(u)×deg(v)                  (second Zagreb index)
    /// R(G)  = Σ_{uv∈E} 1/√(deg(u)×deg(v)) × 10^6      (Randić 1975, integer ppm)
    /// I(G)  = Σ_{uv∈E} |deg(u)−deg(v)|                 (Albertson 1997)
    ///
    /// All arithmetic uses undirected edges (directed→undirected dedup, self-loops excluded).
    /// Randić is computed with six-digit precision: sqrt via Newton-Raphson on (p × 10^12).
    pub fn graph_zagreb_inner(&self) -> (u64, u64, u32, u32, usize, usize) {
        // 1. Compact node index.
        let mut slot_to_ci = [usize::MAX; MAX_NODES];
        let mut nc = 0usize;
        for i in 0..MAX_NODES {
            if self.nodes[i].is_some() {
                slot_to_ci[i] = nc;
                nc += 1;
            }
        }
        if nc == 0 { return (0, 0, 0, 0, 0, 0); }

        // 2. Undirected adjacency bitmasks (directed→undirected dedup, self-loops excluded).
        let mut adj = [0u128; MAX_NODES];
        for ei in 0..MAX_EDGES {
            let edge = match self.edges[ei] { Some(e) => e, None => continue };
            let f_sl = match self.node_slot_by_id(edge.spec.from_node) { Some(s) => s, None => continue };
            let t_sl = match self.node_slot_by_id(edge.spec.to_node)   { Some(s) => s, None => continue };
            let f_ci = slot_to_ci[f_sl];
            let t_ci = slot_to_ci[t_sl];
            if f_ci == usize::MAX || t_ci == usize::MAX || f_ci == t_ci { continue; }
            if (adj[f_ci] >> t_ci) & 1 == 0 {
                adj[f_ci] |= 1u128 << t_ci;
                adj[t_ci] |= 1u128 << f_ci;
            }
        }

        // 3. Undirected degree per compact-index node.
        let mut deg = [0u32; MAX_NODES];
        for ci in 0..nc {
            deg[ci] = adj[ci].count_ones();
        }

        // 4. M1 = Σ_v deg(v)²
        let mut m1: u64 = 0;
        for ci in 0..nc {
            m1 += (deg[ci] as u64) * (deg[ci] as u64);
        }

        // Newton-Raphson integer sqrt: returns floor(sqrt(p × 10^12)).
        // Gives six decimal digits of sqrt(p), enabling precise ppm Randić computation.
        fn isqrt_ppm(p: u64) -> u64 {
            if p == 0 { return 0; }
            let n = p.saturating_mul(1_000_000_000_000u64);
            let mut x = n;
            let mut y = (x + 1) / 2;
            while y < x { x = y; y = (x + n / x) / 2; }
            x
        }

        // 5. Scan undirected edges (a < b canonical): accumulate M2, R, I, edge_count.
        let mut m2:           u64 = 0;
        let mut randic_acc:   u64 = 0;
        let mut irregularity: u64 = 0;
        let mut edge_count:   usize = 0;

        for a in 0..nc {
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b <= a { continue; } // each undirected edge counted once (a < b)
                let da = deg[a] as u64;
                let db = deg[b] as u64;
                m2 += da * db;
                irregularity += if da > db { da - db } else { db - da };
                let s = isqrt_ppm(da * db); // floor(sqrt(da*db) × 10^6)
                if s > 0 { randic_acc += 1_000_000_000_000u64 / s; }
                edge_count += 1;
            }
        }

        let randic_ppm   = randic_acc.min(u32::MAX as u64) as u32;
        let irregularity = irregularity.min(u32::MAX as u64) as u32;
        (m1, m2, randic_ppm, irregularity, edge_count, nc)
    }

    /// V3.12: Sum-connectivity (SC), geometric-arithmetic (GA), and augmented Zagreb (AZI) indices.
    ///
    /// Returns `(sc_ppm, ga_ppm, azi_milli, edge_count, node_count)`:
    /// - `sc_ppm`    = SC × 10^6  where SC  = Σ_{uv∈E} 1/√(deg(u)+deg(v))         (Zhou 2009)
    /// - `ga_ppm`    = GA × 10^6  where GA  = Σ_{uv∈E} 2√(deg(u)·deg(v))/(deg(u)+deg(v)) (Vukičević 2009)
    /// - `azi_milli` = AZI × 1000 where AZI = Σ_{uv∈E,q>0} (deg(u)·deg(v)/(deg(u)+deg(v)−2))³
    ///                                                                                (Furtula 2010)
    /// All three use the same O(V+E) undirected edge scan with integer Newton-Raphson isqrt.
    /// Pendant-pendant edges (both deg=1, q=0) contribute 0 to AZI (undefined term skipped).
    pub fn graph_topo_indices_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }

        // 3. Undirected degree per compact-index node.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc {
            deg[ci] = adj[ci].count_ones() as u64;
        }

        // floor(√p × 10^6) via Newton-Raphson on p × 10^12 (same helper as graph_zagreb).
        fn isqrt_ppm(p: u64) -> u64 {
            if p == 0 { return 0; }
            let n = p.saturating_mul(1_000_000_000_000u64);
            let mut x = n;
            let mut y = (x + 1) / 2;
            while y < x { x = y; y = (x + n / x) / 2; }
            x
        }

        // 4. Scan undirected edges (a < b canonical): accumulate SC, GA, AZI.
        let mut sc_acc:     u64 = 0;
        let mut ga_acc:     u64 = 0;
        let mut azi_acc:    u64 = 0;
        let mut edge_count: usize = 0;

        for a in 0..nc {
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b <= a { continue; } // each undirected edge once (a < b)

                let da = deg[a];
                let db = deg[b];
                let p  = da * db; // product
                let s  = da + db; // sum

                // SC: floor(10^6 / √s) = floor(10^12 / isqrt_ppm(s))
                let sqrt_s = isqrt_ppm(s);
                if sqrt_s > 0 { sc_acc += 1_000_000_000_000u64 / sqrt_s; }

                // GA: floor(2√p / s × 10^6) = 2 × isqrt_ppm(p) / s
                ga_acc += 2 * isqrt_ppm(p) / s;

                // AZI: (p/q)³ × 1000; q = s−2. Skip pendant-pendant edges (q=0).
                let q = s.saturating_sub(2);
                if q > 0 {
                    azi_acc += (p * p * p) * 1_000 / (q * q * q);
                }

                edge_count += 1;
            }
        }

        (sc_acc, ga_acc, azi_acc, edge_count, nc)
    }

    /// V3.13: H + ABC + F degree-based topological indices.
    ///
    /// Returns (h_ppm, abc_ppm, f_index, edge_count, node_count).
    ///   h_ppm   = H × 10^6 where H   = Σ_{uv∈E} 2/(deg(u)+deg(v))          (Zhong 2012)
    ///   abc_ppm = ABC × 10^6 where ABC= Σ_{uv∈E} √((deg(u)+deg(v)−2)/(deg(u)·deg(v)))
    ///                                                                         (Estrada et al. 2008)
    ///   f_index = F(G) = Σ_v deg(v)³  (exact integer)                        (Furtula & Gutman 2015)
    ///
    /// H:   contribution = floor(2_000_000 / s)  where s = da+db  (error ≤ 1 ppm per edge)
    /// ABC: contribution = floor(√((s−2)×10^12 / p))  where p = da·db; 0 when s=2 (pendant-pendant)
    /// F:   exact; node scan of deg³.  Isolated nodes contribute 0.
    pub fn graph_topo_indices2_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }

        // 3. Undirected degree per compact-index node.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc {
            deg[ci] = adj[ci].count_ones() as u64;
        }

        // Integer floor-sqrt via Newton-Raphson.
        fn isqrt64(n: u64) -> u64 {
            if n == 0 { return 0; }
            let mut x = n;
            let mut y = (x + 1) / 2;
            while y < x { x = y; y = (x + n / x) / 2; }
            x
        }

        // 4. Scan undirected edges (a < b canonical): accumulate H and ABC.
        let mut h_acc:      u64 = 0;
        let mut abc_acc:    u64 = 0;
        let mut edge_count: usize = 0;

        for a in 0..nc {
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b <= a { continue; } // each undirected edge once (a < b)

                let da = deg[a];
                let db = deg[b];
                let p  = da * db; // product
                let s  = da + db; // sum

                // H: floor(2_000_000 / s)
                h_acc += 2_000_000 / s;

                // ABC: floor(√((s-2) × 10^12 / p)); 0 when s=2 (pendant-pendant)
                if s > 2 && p > 0 {
                    let numer = (s - 2).saturating_mul(1_000_000_000_000u64);
                    abc_acc += isqrt64(numer / p);
                }
                // s == 2 means da=db=1; (s-2)=0; ABC contribution = 0.

                edge_count += 1;
            }
        }

        // 5. F-index: node scan — Σ_v deg(v)³.
        let mut f_index: u64 = 0;
        for ci in 0..nc {
            let d = deg[ci];
            f_index += d * d * d;
        }

        (h_acc, abc_acc, f_index, edge_count, nc)
    }

    /// V3.14: SDD + ISI + Nirmala degree-based topological indices.
    ///
    /// Returns (sdd_ppm, isi_ppm, ni_ppm, edge_count, node_count).
    ///   sdd_ppm = SDD × 10^6 where SDD = Σ_{uv∈E} (da²+db²)/(da·db)  (Vasilyev 2014)
    ///   isi_ppm = ISI × 10^6 where ISI = Σ_{uv∈E} da·db/(da+db)       (Sedlar et al. 2011)
    ///   ni_ppm  = NI  × 10^6 where NI  = Σ_{uv∈E} √(da+db)            (Rather et al. 2021)
    ///
    /// SDD: contribution = floor((da²+db²) × 10^6 / (da·db))
    ///      SDD ≥ 2|E| by AM-GM (equality iff regular graph)
    /// ISI: contribution = floor(da·db × 10^6 / (da+db))
    ///      ISI = |E|·Δ/2 for any Δ-regular graph (exact)
    /// NI:  contribution = isqrt64((da+db) × 10^12)
    ///      NI = |E|·√(2Δ) for Δ-regular (exact when 2Δ is a perfect square)
    pub fn graph_topo_indices3_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }

        // 3. Undirected degree per compact-index node.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc {
            deg[ci] = adj[ci].count_ones() as u64;
        }

        // Integer floor-sqrt via Newton-Raphson.
        fn isqrt64(n: u64) -> u64 {
            if n == 0 { return 0; }
            let mut x = n;
            let mut y = (x + 1) / 2;
            while y < x { x = y; y = (x + n / x) / 2; }
            x
        }

        // 4. Scan undirected edges (a < b canonical): accumulate SDD, ISI, NI.
        let mut sdd_acc:    u64 = 0;
        let mut isi_acc:    u64 = 0;
        let mut ni_acc:     u64 = 0;
        let mut edge_count: usize = 0;

        for a in 0..nc {
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b <= a { continue; } // each undirected edge once (a < b)

                let da = deg[a];
                let db = deg[b];
                let p  = da * db; // product (> 0 since both in adj)
                let s  = da + db; // sum

                // SDD: floor((da²+db²) × 10^6 / (da·db))
                sdd_acc += (da * da + db * db) * 1_000_000 / p;

                // ISI: floor(da·db × 10^6 / (da+db))
                isi_acc += p * 1_000_000 / s;

                // NI: floor(√(s × 10^12)) = isqrt64(s × 10^12)
                ni_acc += isqrt64(s * 1_000_000_000_000u64);

                edge_count += 1;
            }
        }

        (sdd_acc, isi_acc, ni_acc, edge_count, nc)
    }

    /// V3.15: Sombor + Reduced Second Zagreb + Sigma degree-based topological indices.
    ///
    /// Returns (so_ppm, rm2, sigma, edge_count, node_count).
    ///   so_ppm = SO × 10^6 where SO = Σ_{uv∈E} √(da²+db²)          (Gutman 2021)
    ///   rm2    = RM₂       where RM₂= Σ_{uv∈E} (da-1)·(db-1)       (Furtula, Gutman & Ediz 2014)
    ///   sigma  = σ(G)      where σ  = Σ_{uv∈E} (da-db)²            (Gutman et al. 2014)
    ///
    /// SO:  contribution = isqrt64((da²+db²) × 10^12)     (floor √(da²+db²) × 10^6)
    ///      SO = |E| · da · √2 for Δ-regular (exact when 2Δ² perfect square, i.e. never for Δ≥1)
    /// RM₂: exact integer; 0 for pendant edges (da=1 or db=1); = |E|·(Δ-1)² for Δ-regular
    /// σ:   exact integer; 0 for regular graphs (da=db always); measures total degree imbalance
    pub fn graph_topo_indices4_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }

        // 3. Undirected degree per compact-index node.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc {
            deg[ci] = adj[ci].count_ones() as u64;
        }

        // Integer floor-sqrt via Newton-Raphson.
        fn isqrt64(n: u64) -> u64 {
            if n == 0 { return 0; }
            let mut x = n;
            let mut y = (x + 1) / 2;
            while y < x { x = y; y = (x + n / x) / 2; }
            x
        }

        // 4. Scan undirected edges (a < b canonical): accumulate SO, RM₂, σ.
        let mut so_acc:     u64 = 0;
        let mut rm2_acc:    u64 = 0;
        let mut sigma_acc:  u64 = 0;
        let mut edge_count: usize = 0;

        for a in 0..nc {
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b <= a { continue; } // each undirected edge once (a < b)

                let da = deg[a];
                let db = deg[b];

                // SO: floor(√(da²+db²) × 10^6) = isqrt64((da²+db²) × 10^12)
                so_acc += isqrt64((da * da + db * db) * 1_000_000_000_000u64);

                // RM₂: (da-1)·(db-1); pendant edges (da=1 or db=1) contribute 0
                if da > 0 && db > 0 {
                    rm2_acc += (da - 1) * (db - 1);
                }

                // σ: (da-db)²; 0 for regular graphs
                let diff = if da >= db { da - db } else { db - da };
                sigma_acc += diff * diff;

                edge_count += 1;
            }
        }

        (so_acc, rm2_acc, sigma_acc, edge_count, nc)
    }

    /// V3.16: Hyper-Zagreb HM₁ + HM₂ + Arithmetic-Geometric AG degree-based indices.
    ///
    /// Returns (hm1, hm2, ag_ppm, edge_count, node_count).
    ///   hm1    = HM₁(G) = Σ_{uv∈E} (da+db)²                      (exact; Shirdel et al. 2013)
    ///   hm2    = HM₂(G) = Σ_{uv∈E} (da·db)²                      (exact; Das & Trinajstić 2011)
    ///   ag_ppm = AG(G) × 10^6 where AG = Σ_{uv∈E} (da+db)/(2√(da·db))  (Zheng et al. 2020)
    ///
    /// HM₁: contribution = (s)² where s = da + db
    ///   HM₁ = 4·|E|·Δ² for Δ-regular
    /// HM₂: contribution = (p)² where p = da · db
    ///   HM₂ = |E|·Δ⁴ for Δ-regular
    /// AG:  contribution = floor(s·10^12 / (2·isqrt64(p·10^12)))
    ///   AG = |E| (= m) iff graph is regular (AM = GM when da = db); AG ≥ m always (AM-GM)
    ///
    /// KEY CROSS-CHECKS:
    ///   K₃ (Δ=2): HM₁=3×16=48; HM₂=3×16=48; AG=3_000_000 (regular, AM=GM)
    ///   K₄ (Δ=3): HM₁=6×36=216; HM₂=6×81=486; AG=6_000_000 (regular)
    ///   K_{1,4}: HM₁=4×25=100; HM₂=4×16=64; AG=4×1_250_000=5_000_000
    ///   K_{2,3}: HM₁=6×25=150; HM₂=6×36=216; AG=6×1_020_620=6_123_720
    pub fn graph_topo_indices5_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }

        // 3. Undirected degree per compact-index node.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc {
            deg[ci] = adj[ci].count_ones() as u64;
        }

        // Integer floor-sqrt via Newton-Raphson.
        fn isqrt64(n: u64) -> u64 {
            if n == 0 { return 0; }
            let mut x = n;
            let mut y = (x + 1) / 2;
            while y < x { x = y; y = (x + n / x) / 2; }
            x
        }

        // 4. Scan undirected edges (a < b canonical): accumulate HM₁, HM₂, AG.
        let mut hm1_acc:    u64 = 0;
        let mut hm2_acc:    u64 = 0;
        let mut ag_acc:     u64 = 0;
        let mut edge_count: usize = 0;

        for a in 0..nc {
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b <= a { continue; } // each undirected edge once (a < b)

                let da = deg[a];
                let db = deg[b];
                let p  = da * db; // product (> 0 since d ≥ 1 for vertices with edges)
                let s  = da + db; // sum

                // HM₁: (da+db)² = s²
                hm1_acc += s * s;

                // HM₂: (da·db)² = p²
                hm2_acc += p * p;

                // AG: floor(s × 10^12 / (2 × isqrt64(p × 10^12)))
                // = floor((da+db) × 10^6 / (2 × √(da·db)))
                // Denominator 2·x where x = isqrt64(p·10^12) ≥ 1 always (p ≥ 1).
                let x = isqrt64(p * 1_000_000_000_000u64);
                ag_acc += (s * 1_000_000_000_000u64) / (2 * x);

                edge_count += 1;
            }
        }

        (hm1_acc, hm2_acc, ag_acc, edge_count, nc)
    }

    /// V3.17: EM₁ + ABS + RRR degree-based topological indices.
    ///   em1    = EM₁(G)    where EM₁ = Σ_{uv∈E} (da+db-2)²               (exact u64; Milićević et al. 2004)
    ///   abs_ppm = ABS×10^6  where ABS = Σ_{uv∈E} √((da+db-2)/(da+db))    (floor isqrt64; Chen et al. 2022)
    ///   rrr_ppm = RRR×10^6  where RRR = Σ_{uv∈E} √((da-1)·(db-1))        (floor isqrt64; Li & Shi 2008)
    pub fn graph_topo_indices6_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }

        // 3. Undirected degree per compact-index node.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc {
            deg[ci] = adj[ci].count_ones() as u64;
        }

        // Integer floor-sqrt via Newton-Raphson.
        fn isqrt64(n: u64) -> u64 {
            if n == 0 { return 0; }
            let mut x = n;
            let mut y = (x + 1) / 2;
            while y < x { x = y; y = (x + n / x) / 2; }
            x
        }

        // 4. Scan undirected edges (a < b canonical): accumulate EM₁, ABS, RRR.
        let mut em1_acc:    u64 = 0;
        let mut abs_acc:    u64 = 0;
        let mut rrr_acc:    u64 = 0;
        let mut edge_count: usize = 0;

        for a in 0..nc {
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b <= a { continue; } // each undirected edge once (a < b)

                let da = deg[a];
                let db = deg[b];
                let s  = da + db;       // degree sum
                let q  = s - 2;         // s − 2  (≥ 0 since da,db ≥ 1 for connected nodes)
                let p1 = da - 1;        // da − 1 (for RRR)
                let p2 = db - 1;        // db − 1 (for RRR)

                // EM₁: (da+db-2)² = q²  (exact integer; 0 when both pendant)
                em1_acc += q * q;

                // ABS: floor(√((s-2)/s) × 10^6) = isqrt64(q × 10^12 / s)
                // When q=0 (da=db=1 pendant pair): isqrt64(0)=0 naturally (no skip needed).
                abs_acc += isqrt64(q * 1_000_000_000_000u64 / s);

                // RRR: floor(√((da-1)(db-1)) × 10^6) = isqrt64(p1 × p2 × 10^12)
                // When da=1 or db=1: p1 or p2=0, isqrt64(0)=0 naturally (no skip needed).
                rrr_acc += isqrt64(p1 * p2 * 1_000_000_000_000u64);

                edge_count += 1;
            }
        }

        (em1_acc, abs_acc, rrr_acc, edge_count, nc)
    }

    pub fn graph_topo_indices8_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u32, u32, usize, usize) {
        // Eccentricity-based topological indices:
        //   ECI = ξ(G) = Σ_v deg(v) × ecc(v)          (exact integer; Sharma, Goswami & Madan 1997)
        //   avg_ecc_ppm = (Σ_v ecc(v)) / n × 10^6     (floor ppm; Buckley & Harary 1990)
        //   D = diameter = max_{v} ecc(v)              (0 if nc≤1 or all isolated)
        //   R = radius   = min{ecc(v) | ecc(v)>0}     (0 if no connected pairs)
        //
        // ecc(v) = max BFS distance from v to any reachable node (0 for isolated nodes).
        // Algorithm: BFS from each node on undirected projection, O(n·(n+m)).

        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0, 0); }
        let mut deg = [0u32; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u32; }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. BFS from each source; compute eccentricity ecc[src].
        const INF: u8 = 255;
        let mut dist  = [INF; MAX_NODES];
        let mut queue = [0u8; MAX_NODES];
        let mut ecc   = [0u32; MAX_NODES];

        for src in 0..nc {
            for i in 0..nc { dist[i] = INF; }
            dist[src] = 0;
            let mut qhead = 0usize;
            let mut qtail = 0usize;
            queue[qtail] = src as u8; qtail += 1;
            while qhead < qtail {
                let cur   = queue[qhead] as usize; qhead += 1;
                let d_cur = dist[cur];
                let mut bits = adj[cur];
                while bits != 0 {
                    let nb = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    if dist[nb] == INF {
                        dist[nb] = d_cur + 1;
                        queue[qtail] = nb as u8; qtail += 1;
                    }
                }
            }
            let mut max_d = 0u32;
            for v in 0..nc {
                if v == src { continue; }
                if dist[v] != INF {
                    let d = dist[v] as u32;
                    if d > max_d { max_d = d; }
                }
            }
            ecc[src] = max_d;
        }

        // 4. Compute ECI, avg_ecc_ppm, diameter D, radius R.
        let mut eci        = 0u64;
        let mut ecc_sum    = 0u64;
        let mut diameter   = 0u32;
        let mut radius     = u32::MAX;
        let mut has_pos    = false;

        for ci in 0..nc {
            let e = ecc[ci];
            eci     += (deg[ci] as u64) * (e as u64);
            ecc_sum += e as u64;
            if e > diameter { diameter = e; }
            if e > 0 {
                if e < radius { radius = e; }
                has_pos = true;
            }
        }
        if !has_pos { radius = 0; }
        let avg_ecc_ppm = if nc == 0 { 0 } else { ecc_sum * 1_000_000 / (nc as u64) };

        (eci, avg_ecc_ppm, diameter, radius, edge_count, nc)
    }

    pub fn graph_topo_indices7_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        // Distance-based topological indices: Wiener W, Harary H (ppm), Hyper-Wiener WW.
        //   W  = Σ_{u<v} d(u,v)                           (exact; Wiener 1947)
        //   H  = Σ_{u<v} 1/d(u,v) × 10^6                 (floor ppm; Plavšić et al. 1993)
        //   WW = (1/2) Σ_{u<v} [d(u,v) + d(u,v)²]        (exact; Klein & Randić 1993)
        //      = Σ_{u<v} d(u,v)·(d(u,v)+1)/2  (always integer: d·(d+1) is even)
        // Disconnected pairs (d=∞): contribute 0 to all three indices.
        // Algorithm: BFS from each node on undirected projection, O(n·(n+m)).

        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. BFS from each source; accumulate W, H_ppm, WW over pairs (src < v).
        const INF: u8 = 255;
        let mut dist  = [INF; MAX_NODES];
        let mut queue = [0u8; MAX_NODES];

        let mut wiener:        u64 = 0;
        let mut harary_ppm:    u64 = 0;
        let mut hyper_wiener:  u64 = 0;

        for src in 0..nc {
            for i in 0..nc { dist[i] = INF; }
            dist[src] = 0;
            let mut qhead = 0usize;
            let mut qtail = 0usize;
            queue[qtail] = src as u8; qtail += 1;
            while qhead < qtail {
                let cur   = queue[qhead] as usize; qhead += 1;
                let d_cur = dist[cur];
                let mut bits = adj[cur];
                while bits != 0 {
                    let nb = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    if dist[nb] == INF {
                        dist[nb] = d_cur + 1;
                        queue[qtail] = nb as u8; qtail += 1;
                    }
                }
            }
            for v in (src + 1)..nc {
                let d8 = dist[v];
                if d8 == INF { continue; }
                let d = d8 as u64;
                wiener       += d;
                harary_ppm   += 1_000_000 / d;
                hyper_wiener += d * (d + 1) / 2;
            }
        }

        (wiener, harary_ppm, hyper_wiener, edge_count, nc)
    }

    pub fn graph_topo_indices9_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        // Degree-distance hybrid topological indices:
        //   W_S  = Schultz MTI  = Σ_{u<v} (deg(u)+deg(v)) × d(u,v)   (exact; Schultz 1989)
        //   W_G  = Gutman index = Σ_{u<v} deg(u)×deg(v)×d(u,v)        (exact; Gutman 1994)
        //   CξE  = Connective eccentric = Σ_v deg(v)/ecc(v) × 10^6    (floor ppm; Gupta et al. 2000)
        // Disconnected pairs (d=∞): contribute 0 to W_S and W_G.
        // Isolated nodes (ecc=0): contribute 0 to CξE (deg=0 as well).
        // Algorithm: BFS from each node on undirected projection, O(n·(n+m)).

        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut deg = [0u32; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u32; }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. BFS from each source; accumulate W_S, W_G over pairs (src < v); record ecc[src].
        const INF: u8 = 255;
        let mut dist  = [INF; MAX_NODES];
        let mut queue = [0u8; MAX_NODES];
        let mut ecc   = [0u32; MAX_NODES];

        let mut ws: u64 = 0;
        let mut wg: u64 = 0;

        for src in 0..nc {
            for i in 0..nc { dist[i] = INF; }
            dist[src] = 0;
            let mut qhead = 0usize;
            let mut qtail = 0usize;
            queue[qtail] = src as u8; qtail += 1;
            while qhead < qtail {
                let cur   = queue[qhead] as usize; qhead += 1;
                let d_cur = dist[cur];
                let mut bits = adj[cur];
                while bits != 0 {
                    let nb = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    if dist[nb] == INF {
                        dist[nb] = d_cur + 1;
                        queue[qtail] = nb as u8; qtail += 1;
                    }
                }
            }
            let mut max_d = 0u32;
            for v in 0..nc {
                if v == src { continue; }
                let d8 = dist[v];
                if d8 == INF { continue; }
                let d = d8 as u64;
                if d as u32 > max_d { max_d = d as u32; }
                if v > src {
                    let ds = (deg[src] as u64) + (deg[v] as u64);
                    let dp = (deg[src] as u64) * (deg[v] as u64);
                    ws += ds * d;
                    wg += dp * d;
                }
            }
            ecc[src] = max_d;
        }

        // 4. Connective eccentric index CξE = Σ_v deg(v)/ecc(v) × 10^6.
        let mut cxe_ppm: u64 = 0;
        for ci in 0..nc {
            let e = ecc[ci];
            if e > 0 {
                cxe_ppm += (deg[ci] as u64) * 1_000_000 / (e as u64);
            }
        }

        (ws, wg, cxe_ppm, edge_count, nc)
    }

    pub fn graph_topo_indices10_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        // Edge-partition distance topological indices (BFS on undirected projection):
        //   Sz  = Σ_{uv∈E} n_u(uv)·n_v(uv)                        (exact; Gutman & Klavžar 1995)
        //   rSz = Σ_{uv∈E} (n_u+n₀/2)·(n_v+n₀/2) × 10^6          (floor ppm; Pisanski & Randić 2010)
        //   Mo  = Σ_{uv∈E} |n_u − n_v|                             (exact; Doslić et al. 2018)
        // For each undirected edge {a,b} and each vertex w:
        //   n_u = #{w : d(w,a) < d(w,b)},  n_v = #{w : d(w,a) > d(w,b)},
        //   n_0 = #{w : d(w,a) = d(w,b)}  (equidistant; only occurs on cycles)
        // Vertices in other components (both d=∞) excluded; a,b adjacent so same component.
        // rSz: (n_u+n₀/2)(n_v+n₀/2) may be a quarter-integer; stored as 4·rSz·250_000 = rSz×10^6.
        // Tree invariant: n₀=0 for every tree edge → Sz = rSz = Wiener index.
        // Vertex-transitive invariant: n_u = n_v for all edges → Mo = 0.

        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        if edge_count == 0 { return (0, 0, 0, 0, nc); }

        // 3. Build undirected edge list (canonical a < b).
        let mut ue_a   = [0u8; MAX_EDGES]; // endpoint a (compact index)
        let mut ue_b   = [0u8; MAX_EDGES]; // endpoint b (compact index)
        let mut ue_nu  = [0u8; MAX_EDGES]; // n_u per edge (≤nc≤128, fits u8)
        let mut ue_nv  = [0u8; MAX_EDGES]; // n_v per edge
        let mut ue_n0  = [0u8; MAX_EDGES]; // n_0 per edge
        let mut ue_cnt = 0usize;

        for a in 0..nc {
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    ue_a[ue_cnt] = a as u8;
                    ue_b[ue_cnt] = b as u8;
                    ue_cnt += 1;
                }
            }
        }

        // 4. BFS from each vertex w; classify w for every undirected edge.
        const INF: u8 = 255;
        let mut dist  = [INF; MAX_NODES];
        let mut queue = [0u8; MAX_NODES];

        for w in 0..nc {
            for i in 0..nc { dist[i] = INF; }
            dist[w] = 0;
            let mut qhead = 0usize;
            let mut qtail = 0usize;
            queue[qtail] = w as u8; qtail += 1;
            while qhead < qtail {
                let cur   = queue[qhead] as usize; qhead += 1;
                let d_cur = dist[cur];
                let mut bits = adj[cur];
                while bits != 0 {
                    let nb = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    if dist[nb] == INF {
                        dist[nb] = d_cur + 1;
                        queue[qtail] = nb as u8; qtail += 1;
                    }
                }
            }

            for ei in 0..ue_cnt {
                let da = dist[ue_a[ei] as usize];
                let db = dist[ue_b[ei] as usize];
                // a,b adjacent → same component: both INF (other component) or both finite.
                if da == INF { continue; }
                if da < db       { ue_nu[ei] += 1; }
                else if da > db  { ue_nv[ei] += 1; }
                else             { ue_n0[ei] += 1; }
            }
        }

        // 5. Accumulate Sz, 4·rSz (integer), Mo.
        let mut sz:    u64 = 0;
        let mut rsz_4: u64 = 0;
        let mut mo:    u64 = 0;

        for ei in 0..ue_cnt {
            let nu = ue_nu[ei] as u64;
            let nv = ue_nv[ei] as u64;
            let n0 = ue_n0[ei] as u64;
            sz    += nu * nv;
            rsz_4 += (2 * nu + n0) * (2 * nv + n0);
            mo    += if nu >= nv { nu - nv } else { nv - nu };
        }

        // rSz_ppm = rSz × 10^6 = (4·rSz) × 250_000.
        let rsz_ppm = rsz_4 * 250_000;
        (sz, rsz_ppm, mo, edge_count, nc)
    }

    pub fn graph_topo_indices11_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        // Transmission-based topological indices (BFS on undirected projection):
        //   j_ppm  = J(G)  × 10^6  (floor ppm; Balaban 1982)
        //          J = (m/μ) × Σ_{uv∈E} 1/√(T_u·T_v)
        //          μ = max(1, m − n + 2)  (cyclomatic number proxy; avoids ÷0)
        //          T_v = Σ_{w reachable} d(v,w)  (vertex transmittance)
        //   ti     = TI(G) = Σ_{uv∈E} |T_u − T_v|  (exact; Abdo & Dimitrov 2014)
        //   piv    = PI_v(G) = Σ_{uv∈E} (T_u + T_v) (exact; Khalifeh et al. 2008)
        //          equivalently PI_v = Σ_v deg(v)·T_v
        // T_v = 0 iff v is isolated (no finite-distance reachable nodes other than self,
        //   but since {u,v} is an edge both T_u ≥ 1 and T_v ≥ 1 for any live edge).
        // J contribution per edge: isqrt64(10^12/(T_u·T_v)) — uses identity
        //   floor(10^6/√x) = floor(√(10^12/x)) valid for positive integer x.
        // Disconnected: T_v counts only within-component distances (BFS only
        //   reaches the same component); J uses μ = max(1, m−n+2) globally.

        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        if edge_count == 0 { return (0, 0, 0, 0, nc); }

        // 3. Build undirected edge list (canonical a < b).
        let mut ue_a   = [0u8; MAX_EDGES];
        let mut ue_b   = [0u8; MAX_EDGES];
        let mut ue_cnt = 0usize;
        for a in 0..nc {
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    ue_a[ue_cnt] = a as u8;
                    ue_b[ue_cnt] = b as u8;
                    ue_cnt += 1;
                }
            }
        }

        // 4. BFS from each vertex to compute T[v] = Σ_{w reachable} d(v,w).
        const INF: u8 = 255;
        let mut trans = [0u64; MAX_NODES]; // T[ci] = vertex transmittance
        let mut dist  = [INF; MAX_NODES];
        let mut queue = [0u8; MAX_NODES];

        for src in 0..nc {
            for i in 0..nc { dist[i] = INF; }
            dist[src] = 0;
            let mut qhead = 0usize;
            let mut qtail = 0usize;
            queue[qtail] = src as u8; qtail += 1;
            while qhead < qtail {
                let cur   = queue[qhead] as usize; qhead += 1;
                let d_cur = dist[cur];
                let mut bits = adj[cur];
                while bits != 0 {
                    let nb = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    if dist[nb] == INF {
                        dist[nb] = d_cur + 1;
                        queue[qtail] = nb as u8; qtail += 1;
                    }
                }
            }
            for v in 0..nc {
                if v != src && dist[v] != INF {
                    trans[src] += dist[v] as u64;
                }
            }
        }

        // 5. Accumulate J (raw_sum), TI, PI_v over undirected edges.
        fn isqrt64(n: u64) -> u64 {
            if n == 0 { return 0; }
            let mut x = n;
            let mut y = (x + 1) / 2;
            while y < x { x = y; y = (x + n / x) / 2; }
            x
        }

        let mut j_raw: u64 = 0; // Σ floor(10^6/√(T_a·T_b)) per edge
        let mut ti:    u64 = 0;
        let mut piv:   u64 = 0;

        for ei in 0..ue_cnt {
            let ta = trans[ue_a[ei] as usize];
            let tb = trans[ue_b[ei] as usize];
            // ta,tb ≥ 1 since endpoints are in same connected component.
            let prod = ta * tb;
            // floor(10^6/√(ta·tb)) = floor(√(10^12/(ta·tb))) via isqrt64.
            if prod > 0 {
                let ratio = 1_000_000_000_000u64 / prod;
                j_raw += isqrt64(ratio);
            }
            ti  += if ta >= tb { ta - tb } else { tb - ta };
            piv += ta + tb;
        }

        // J_ppm = (m/μ) × raw_sum; μ = max(1, m − n + 2).
        let mu = if edge_count + 2 > nc { (edge_count + 2 - nc) as u64 } else { 1u64 };
        let j_ppm = j_raw * edge_count as u64 / mu;

        (j_ppm, ti, piv, edge_count, nc)
    }

    pub fn graph_topo_indices12_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        // Zagreb eccentricity indices (BFS on undirected projection):
        //   m1e  = M1*(G) = Σ_v ecc(v)²                 (exact u64; Vukičević & Graovac 2010)
        //   m2e  = M2*(G) = Σ_{uv∈E} ecc(u)×ecc(v)      (exact u64; Das et al. 2013)
        //   m3e  = M3*(G) = Σ_{uv∈E} |ecc(u)−ecc(v)|    (exact u64; Farooq & Ali 2021)
        //
        // ecc(v) = max BFS distance from v to any reachable node (0 for isolated).
        // M3* = 0 iff self-centered (all ecc equal, e.g. Kn, even cycles, K_{r,s}).
        // M1*(Kn) = n; M2*(Kn) = m; M3*(Kn) = 0.

        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. BFS from each source; compute eccentricity ecc[src].
        const INF: u8 = 255;
        let mut dist  = [INF; MAX_NODES];
        let mut queue = [0u8; MAX_NODES];
        let mut ecc   = [0u64; MAX_NODES]; // 0 for isolated nodes

        for src in 0..nc {
            for i in 0..nc { dist[i] = INF; }
            dist[src] = 0;
            let mut qhead = 0usize;
            let mut qtail = 0usize;
            queue[qtail] = src as u8; qtail += 1;
            while qhead < qtail {
                let cur   = queue[qhead] as usize; qhead += 1;
                let d_cur = dist[cur];
                let mut bits = adj[cur];
                while bits != 0 {
                    let nb = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    if dist[nb] == INF {
                        dist[nb] = d_cur + 1;
                        queue[qtail] = nb as u8; qtail += 1;
                    }
                }
            }
            let mut max_d = 0u64;
            for v in 0..nc {
                if v != src && dist[v] != INF {
                    let d = dist[v] as u64;
                    if d > max_d { max_d = d; }
                }
            }
            ecc[src] = max_d;
        }

        // 4. M1* (node scan), M2* and M3* (undirected edge scan via a < b).
        let mut m1e = 0u64;
        for ci in 0..nc {
            m1e += ecc[ci] * ecc[ci];
        }

        let mut m2e = 0u64;
        let mut m3e = 0u64;
        for a in 0..nc {
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    m2e += ecc[a] * ecc[b];
                    m3e += if ecc[a] >= ecc[b] { ecc[a] - ecc[b] } else { ecc[b] - ecc[a] };
                }
            }
        }

        (m1e, m2e, m3e, edge_count, nc)
    }

    /// V3.24: Transmission Zagreb TM₁ + TM₂ + Geometric-Arithmetic transmission GA_t.
    ///   TM₁(G)  = Σ_v T_v²                                (exact u64)
    ///   TM₂(G)  = Σ_{uv∈E} T_u·T_v                       (exact u64)
    ///   GA_t(G) = Σ_{uv∈E} 2√(T_u·T_v)/(T_u+T_v) × 10^6 (floor ppm)
    ///
    /// T_v = Σ_{w reachable, w≠v} d(v,w) = vertex transmission.
    /// Isolated nodes: T_v=0, contribute 0 to TM₁, no edge contribution.
    /// GA_t = |E|×10^6 iff transmission-regular (all T_v equal).
    pub fn graph_topo_indices13_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. BFS from each source to compute vertex transmission T_v.
        //    T_v = sum of BFS distances to all reachable nodes (excluding self).
        const INF: u8 = 255;
        let mut dist  = [INF; MAX_NODES];
        let mut queue = [0u8; MAX_NODES];
        let mut trans = [0u64; MAX_NODES];

        for src in 0..nc {
            for i in 0..nc { dist[i] = INF; }
            dist[src] = 0;
            let mut qhead = 0usize;
            let mut qtail = 0usize;
            queue[qtail] = src as u8; qtail += 1;
            while qhead < qtail {
                let cur   = queue[qhead] as usize; qhead += 1;
                let d_cur = dist[cur];
                let mut bits = adj[cur];
                while bits != 0 {
                    let nb = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    if dist[nb] == INF {
                        dist[nb] = d_cur + 1;
                        queue[qtail] = nb as u8; qtail += 1;
                    }
                }
            }
            let mut tv = 0u64;
            for v in 0..nc {
                if v != src && dist[v] != INF {
                    tv += dist[v] as u64;
                }
            }
            trans[src] = tv;
        }

        // 4. Newton-Raphson integer square root for u128 (no float, no_std safe).
        fn isqrt128(n: u128) -> u128 {
            if n == 0 { return 0; }
            let bits = 128u32 - n.leading_zeros();
            let mut x: u128 = 1u128 << ((bits + 1) / 2);
            loop {
                let y = (x + n / x) / 2;
                if y >= x { return x; }
                x = y;
            }
        }

        // 5. TM₁: node scan (Σ_v T_v²).
        let mut tm1 = 0u64;
        for ci in 0..nc {
            tm1 += trans[ci] * trans[ci];
        }

        // 6. TM₂ and GA_t: undirected edge scan (a < b).
        let mut tm2  = 0u64;
        let mut ga_t = 0u64;
        for a in 0..nc {
            let ta = trans[a];
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let tb = trans[b];
                    tm2 += ta * tb;
                    if ta > 0 && tb > 0 {
                        // GA_t per edge = floor(2√(ta·tb) / (ta+tb) × 10^6)
                        //               = isqrt128(4·ta·tb·10^12) / (ta+tb)
                        let p = 4u128 * ta as u128 * tb as u128 * 1_000_000_000_000u128;
                        let s = (ta + tb) as u128;
                        ga_t += (isqrt128(p) / s) as u64;
                    }
                }
            }
        }

        (tm1, tm2, ga_t, edge_count, nc)
    }

    pub fn graph_topo_indices14_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. BFS from each source: compute ecc(v) and T_v simultaneously.
        //    ecc(v) = max BFS distance to any reachable node (0 for isolated).
        //    T_v    = vertex transmission = Σ_{w reachable, w≠v} d(v,w).
        const INF: u8 = 255;
        let mut dist  = [INF; MAX_NODES];
        let mut queue = [0u8; MAX_NODES];
        let mut ecc   = [0u8;  MAX_NODES];
        let mut trans = [0u64; MAX_NODES];

        for src in 0..nc {
            for i in 0..nc { dist[i] = INF; }
            dist[src] = 0;
            let mut qhead = 0usize;
            let mut qtail = 0usize;
            queue[qtail] = src as u8; qtail += 1;
            while qhead < qtail {
                let cur   = queue[qhead] as usize; qhead += 1;
                let d_cur = dist[cur];
                let mut bits = adj[cur];
                while bits != 0 {
                    let nb = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    if dist[nb] == INF {
                        dist[nb] = d_cur + 1;
                        queue[qtail] = nb as u8; qtail += 1;
                    }
                }
            }
            let mut max_d = 0u8;
            let mut tv   = 0u64;
            for v in 0..nc {
                if v != src && dist[v] != INF {
                    if dist[v] > max_d { max_d = dist[v]; }
                    tv += dist[v] as u64;
                }
            }
            ecc[src]   = max_d;
            trans[src] = tv;
        }

        // 4. Newton-Raphson isqrt64 (no float, no_std safe).
        fn isqrt64(n: u64) -> u64 {
            if n == 0 { return 0; }
            let bits = 64u32 - n.leading_zeros();
            let mut x: u64 = 1u64 << ((bits + 1) / 2);
            loop {
                let y = (x + n / x) / 2;
                if y >= x { return x; }
                x = y;
            }
        }

        // 5. Node scan: TE = Σ_v ecc(v);  EDS = Σ_v ecc(v)·T_v.
        let mut te  = 0u64;
        let mut eds = 0u64;
        for ci in 0..nc {
            let e = ecc[ci] as u64;
            te  += e;
            eds += e * trans[ci];
        }

        // 6. Edge scan (a < b): GEA = Σ_{uv∈E} 2√(ecc(u)·ecc(v))/(ecc(u)+ecc(v)) × 10^6.
        //    Per edge: isqrt64(4·ea·eb·10^12) / (ea+eb).
        //    4·ea·eb·10^12 ≤ 4·127²·10^12 ≈ 6.5×10^16 < u64::MAX — no overflow.
        //    GEA = |E|×10^6 iff graph is self-centered (all ecc equal, AM=GM).
        let mut gea = 0u64;
        for a in 0..nc {
            let ea = ecc[a] as u64;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let eb = ecc[b] as u64;
                    if ea > 0 && eb > 0 {
                        let s = ea + eb;
                        let p = 4 * ea * eb * 1_000_000_000_000u64;
                        gea += isqrt64(p) / s;
                    }
                }
            }
        }

        (te, eds, gea, edge_count, nc)
    }

    pub fn graph_topo_indices15_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. BFS from each source: compute d2[src] = |{w : d(src,w) = 2}|.
        //    d2(v) = 2-distance degree (Naji, Soner & Gutman 2017).
        const INF: u8 = 255;
        let mut dist  = [INF; MAX_NODES];
        let mut queue = [0u8; MAX_NODES];
        let mut d2    = [0u32; MAX_NODES];

        for src in 0..nc {
            for i in 0..nc { dist[i] = INF; }
            dist[src] = 0;
            let mut qhead = 0usize;
            let mut qtail = 0usize;
            queue[qtail] = src as u8; qtail += 1;
            while qhead < qtail {
                let cur   = queue[qhead] as usize; qhead += 1;
                let d_cur = dist[cur];
                let mut bits = adj[cur];
                while bits != 0 {
                    let nb = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    if dist[nb] == INF {
                        dist[nb] = d_cur + 1;
                        queue[qtail] = nb as u8; qtail += 1;
                    }
                }
            }
            let mut cnt2 = 0u32;
            for v in 0..nc {
                if dist[v] == 2 { cnt2 += 1; }
            }
            d2[src] = cnt2;
        }

        // 4. Node scan: LM1 = Σ_v d2(v)².
        let mut lm1 = 0u64;
        for ci in 0..nc {
            let d = d2[ci] as u64;
            lm1 += d * d;
        }

        // 5. Edge scan (a < b): LM2 = Σ_{uv∈E} d2(u)·d2(v); LM3 = Σ_{uv∈E} (d2(u)+d2(v)).
        let mut lm2 = 0u64;
        let mut lm3 = 0u64;
        for a in 0..nc {
            let da = d2[a] as u64;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let db = d2[b] as u64;
                    lm2 += da * db;
                    lm3 += da + db;
                }
            }
        }

        (lm1, lm2, lm3, edge_count, nc)
    }

    pub fn graph_topo_indices16_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Newton-Raphson integer sqrt (no float, no_std safe).
        fn isqrt64(n: u64) -> u64 {
            if n == 0 { return 0; }
            let bits = 64u32 - n.leading_zeros();
            let mut x: u64 = 1u64 << ((bits + 1) / 2);
            loop {
                let y = (x + n / x) / 2;
                if y >= x { return x; }
                x = y;
            }
        }

        // 4. Degree array from adj bitmasks.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc {
            deg[ci] = adj[ci].count_ones() as u64;
        }

        // 5. Node scan: Lz(G) = Σ_v d_v²·(n−1−d_v)  (Xia et al. 2019 Lanzhou Index).
        //    d_v ≤ nc−1 by construction → (nf−1−d) ≥ 0 always.
        let mut lz = 0u64;
        let nf = nc as u64;
        for ci in 0..nc {
            let d = deg[ci];
            lz += d * d * (nf - 1 - d);
        }

        // 6. Edge scan (a < b):
        //    ir_ppm = R_{1/2}(G)×10^6 = Σ_{uv∈E} √(d_u·d_v)×10^6    (Product Connectivity; Bollobás & Erdős 1998)
        //    rr_ppm = R_{-1}(G)×10^6  = Σ_{uv∈E} ⌊10^6/(d_u·d_v)⌋   (Reciprocal Randić; floor)
        //    Overflow guard: d_u·d_v ≤ 127²=16_129; 16_129×10^12 < u64::MAX — safe.
        let mut ir_ppm = 0u64;
        let mut rr_ppm = 0u64;
        for a in 0..nc {
            let da = deg[a];
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let db = deg[b];
                    let p  = da * db;
                    ir_ppm += isqrt64(p * 1_000_000_000_000u64);
                    if p > 0 { rr_ppm += 1_000_000 / p; }
                }
            }
        }

        (ir_ppm, rr_ppm, lz, edge_count, nc)
    }

    // ── V3.28: Zagreb coindices M̄₁ + M̄₂ + forgotten coindex F̄ ─────────────
    //
    // Zagreb coindices sum over *non-edges* (pairs {u,v} with u≠v, uv∉E):
    //   M̄₁(G) = Σ_{uv∉E} (d_u + d_v)   (Ashrafi, Došlić & Hamzeh 2010)
    //   M̄₂(G) = Σ_{uv∉E} d_u · d_v     (Ashrafi, Došlić & Hamzeh 2010)
    //   F̄(G)  = Σ_{uv∉E} (d_u² + d_v²) (forgotten coindex; De 2016)
    //
    // Closed-form identities (all derivable from global degree sums):
    //   M̄₁ = 2m(n−1) − M₁      [M₁ = Σ_v d_v² = Σ_{uv∈E}(d_u+d_v)]
    //   M̄₂ = 2m² − M₁/2 − M₂  [M₂ = Σ_{uv∈E} d_u·d_v; M₁ always even]
    //   F̄  = (n−1)·M₁ − F      [F = Σ_v d_v³ (forgotten index)]
    //
    // Proof M₁ always even: M₁=Σ d_v² ≡ #{odd-degree vertices} (mod 2) = 0
    // (handshaking lemma: # odd-degree vertices is always even).
    //
    // Algorithm: single O(V+E) degree scan — no BFS, no complement scan.
    // Stack: adj[128](u128=2KB) + deg[128](u64=1KB) ≈ 3KB total.
    pub fn graph_topo_indices17_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array + accumulate M₁, M₂, F in a single scan.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        let mut m1 = 0u64; // Σ_v d²
        let mut m2 = 0u64; // Σ_{uv∈E} d_u·d_v
        let mut f  = 0u64; // Σ_v d³

        for ci in 0..nc {
            let d = deg[ci];
            m1 += d * d;
            f  += d * d * d;
        }
        for a in 0..nc {
            let da = deg[a];
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a { m2 += da * deg[b]; }
            }
        }

        // 4. Apply closed-form identities.
        let m  = edge_count as u64;
        let n  = nc as u64;
        // M̄₁ = 2m(n−1) − M₁  (n≥1 guaranteed by early return above; 2m(n-1)≥M₁ always)
        let mbar1 = 2 * m * (n - 1) - m1;
        // M̄₂ = 2m² − M₁/2 − M₂  (M₁ always even; cf. proof above)
        let mbar2 = 2 * m * m - m1 / 2 - m2;
        // F̄  = (n−1)·M₁ − F
        let fbar  = (n - 1) * m1 - f;

        (mbar1, mbar2, fbar, edge_count, nc)
    }

    // ── V3.29: Neighborhood Zagreb NM₁ + NM₂ + GA₂ ──────────────────────────
    //
    // Let S(v) = Σ_{u∈N(v)} deg(u)  (sum of neighbor degrees; "2nd-order degree").
    //
    // NM₁(G) = Σ_v S(v)²                                          (Mondal et al. 2019)
    // NM₂(G) = Σ_{uv∈E} S(u)·S(v)                                (Mondal et al. 2019)
    // GA₂(G) = Σ_{uv∈E} 2√(S(u)·S(v))/(S(u)+S(v))              (neighborhood GA)
    //
    // KEY INVARIANTS:
    //   NM₁=NM₂=GA₂=0 for empty graph or all-isolated nodes (S(v)=0 everywhere).
    //   GA₂ = |E| × 10^6  when all S(v) are equal (S-uniform graph).
    //   NM₁=NM₂=GA₂=0 for single isolated node.
    //
    // S-UNIFORM EXAMPLES (all S equal):
    //   P₃: S(A)=S(B)=S(C)=2; K₃: S(v)=4; K₄: S(v)=9; K_{1,4}: S(v)=4; K_{2,3}: S(v)=6.
    //
    // Algorithm: O(V+E) — compute S(v) from adj+deg, then edge scan.
    // Stack: adj[128](u128=2KB) + deg[128](u64=1KB) + sv[128](u64=1KB) ≈ 4KB total.
    pub fn graph_topo_indices18_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. S(v) = Σ_{u∈N(v)} deg(u): neighbor-degree sum.
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Newton-Raphson integer square root for u128 (no float, no_std safe).
        //    S(v) ≤ Δ·(n-1) ≤ 127·127 = 16129; 4·S_u·S_v·10^12 ≤ 4·16129²·10^12 ≈ 10^21 — fits u128.
        fn isqrt128(n: u128) -> u128 {
            if n == 0 { return 0; }
            let bits = 128u32 - n.leading_zeros();
            let mut x: u128 = 1u128 << ((bits + 1) / 2);
            loop {
                let y = (x + n / x) / 2;
                if y >= x { return x; }
                x = y;
            }
        }

        // 6. NM₁ (node scan) + NM₂ + GA₂ (undirected edge scan a < b).
        let mut nm1 = 0u64;
        let mut nm2 = 0u64;
        let mut ga2 = 0u64;

        for ci in 0..nc {
            nm1 += sv[ci] * sv[ci];
        }
        for a in 0..nc {
            let sa = sv[a];
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb = sv[b];
                    nm2 += sa * sb;
                    let s_sum = sa + sb;
                    if s_sum > 0 {
                        // GA₂ per edge = floor(2√(sa·sb)/(sa+sb) × 10^6)
                        //              = isqrt128(4·sa·sb·10^12) / (sa+sb)
                        let p = 4u128 * sa as u128 * sb as u128 * 1_000_000_000_000u128;
                        ga2 += (isqrt128(p) / s_sum as u128) as u64;
                    }
                }
            }
        }

        (nm1, nm2, ga2, edge_count, nc)
    }

    // ── V3.30: Reverse Wiener Λ + Reciprocal Complementary Wiener RCW + Terminal Wiener TW ─
    //
    // Λ(G)   = Σ_c [C(n_c,2) × D_c − W_c]                          (exact u64; Randić et al. 2000)
    //        = Σ_c [n_c(n_c-1)/2 × diam_c − Σ_{u<v in c} d(u,v)]
    //        = 0 iff all components have diam=1 (K_n blocks) or are singletons.
    //
    // RCW(G) = Σ_{u<v, connected} floor(10^6/(D_c+1-d(u,v)))         (floor ppm)
    //        complementary denominator D_c+1-d is maximised at d=1 (→D/1 fractional)
    //        and equals 1 at d=D_c (→1_000_000 floor).
    //        For complete K_n (D=1): all d=1 → denom=1 → each pair contributes 10^6.
    //
    // TW(G)  = Σ_{u<v, both pendant (deg=1)} d(u,v)                  (exact u64; Gutman et al. 2004)
    //        = 0 iff fewer than 2 pendant nodes in the graph.
    //
    // DISCONNECTED GRAPHS: each component c contributes independently.
    //   Λ: per-component C(n_c,2)×D_c − W_c (isolates: C(1,2)=0, contribution=0).
    //   RCW: pairs within the same component only; per-component D_c.
    //   TW: pendant pairs across the whole graph (regardless of component).
    //
    // ALGORITHM: two BFS phases O(n(n+m)) total.
    //   Phase 0: component detection O(V+E).
    //   Phase 1: BFS from each node → ecc[], comp_wiener[], TW.
    //   Phase 2: BFS from each node → RCW (needs per-component D_c from phase 1).
    //   Stack: adj[128](u128=2KB) + aux arrays (~2KB) + dist/queue(256B) ≈ 4.5KB total.
    pub fn graph_topo_indices19_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Phase 0: connected-component detection O(V+E).
        //    comp_id[ci]: component index (0..n_comp-1); u8::MAX = unvisited.
        let mut comp_id   = [u8::MAX; MAX_NODES];
        let mut comp_size = [0u64;    MAX_NODES]; // n_c per component
        let mut n_comp    = 0usize;
        let mut dist      = [255u8;   MAX_NODES];
        let mut queue     = [0u8;     MAX_NODES];

        for start in 0..nc {
            if comp_id[start] != u8::MAX { continue; }
            let c = n_comp; n_comp += 1;
            comp_id[start] = c as u8;
            comp_size[c]  += 1;
            let mut qh = 0usize; let mut qt = 0usize;
            queue[qt] = start as u8; qt += 1;
            while qh < qt {
                let cur = queue[qh] as usize; qh += 1;
                let mut bits = adj[cur];
                while bits != 0 {
                    let nb = bits.trailing_zeros() as usize; bits &= bits - 1;
                    if comp_id[nb] == u8::MAX {
                        comp_id[nb] = c as u8;
                        comp_size[c] += 1;
                        queue[qt] = nb as u8; qt += 1;
                    }
                }
            }
        }

        // 4. Phase 1: BFS from each node → ecc[], comp_wiener[], TW.
        //    Pendant detection: adj[ci].count_ones() == 1.
        let mut ecc         = [0u8;  MAX_NODES]; // eccentricity (max BFS distance from ci)
        let mut comp_wiener = [0u64; MAX_NODES]; // Wiener index per component
        let mut tw          = 0u64;

        for src in 0..nc {
            if adj[src] == 0 { continue; } // isolated: no reachable pairs
            for i in 0..nc { dist[i] = 255; }
            dist[src] = 0;
            let mut qh = 0usize; let mut qt = 0usize;
            queue[qt] = src as u8; qt += 1;
            while qh < qt {
                let cur = queue[qh] as usize; qh += 1;
                let d_cur = dist[cur];
                let mut bits = adj[cur];
                while bits != 0 {
                    let nb = bits.trailing_zeros() as usize; bits &= bits - 1;
                    if dist[nb] == 255 {
                        dist[nb] = d_cur + 1;
                        queue[qt] = nb as u8; qt += 1;
                    }
                }
            }
            let c            = comp_id[src] as usize;
            let src_pendant  = adj[src].count_ones() == 1;
            let mut max_d    = 0u8;
            for v in (src + 1)..nc {
                let d = dist[v];
                if d == 255 { continue; }
                if d > max_d { max_d = d; }
                comp_wiener[c] += d as u64;
                if src_pendant && adj[v].count_ones() == 1 {
                    tw += d as u64;
                }
            }
            if max_d > ecc[src] { ecc[src] = max_d; }
        }

        // 5. Per-component diameter: D_c = max(ecc[v]) for v in c.
        let mut comp_diam = [0u8; MAX_NODES];
        for ci in 0..nc {
            let c = comp_id[ci] as usize;
            if ecc[ci] > comp_diam[c] { comp_diam[c] = ecc[ci]; }
        }

        // 6. Phase 2: BFS from each node → RCW (uses comp_diam).
        let mut rcw_ppm = 0u64;
        for src in 0..nc {
            if adj[src] == 0 { continue; }
            for i in 0..nc { dist[i] = 255; }
            dist[src] = 0;
            let mut qh = 0usize; let mut qt = 0usize;
            queue[qt] = src as u8; qt += 1;
            while qh < qt {
                let cur = queue[qh] as usize; qh += 1;
                let d_cur = dist[cur];
                let mut bits = adj[cur];
                while bits != 0 {
                    let nb = bits.trailing_zeros() as usize; bits &= bits - 1;
                    if dist[nb] == 255 {
                        dist[nb] = d_cur + 1;
                        queue[qt] = nb as u8; qt += 1;
                    }
                }
            }
            let d_c = comp_diam[comp_id[src] as usize] as u64;
            for v in (src + 1)..nc {
                let d = dist[v];
                if d == 255 { continue; }
                // RCW per pair = floor(10^6 / (D_c + 1 − d(u,v)))
                // denom ≥ 1 always since d ≤ D_c.
                rcw_ppm += 1_000_000 / (d_c + 1 - d as u64);
            }
        }

        // 7. Reverse Wiener: Λ = Σ_c [C(n_c,2) × D_c − W_c].
        //    W_c ≤ C(n_c,2) × D_c always (d ≤ D_c for all pairs), so no underflow.
        let mut rw = 0u64;
        for c in 0..n_comp {
            let n_c  = comp_size[c];              // nodes in component c
            let d_c  = comp_diam[c] as u64;       // diameter of c
            let w_c  = comp_wiener[c];            // Wiener index of c
            let pairs = n_c * (n_c - 1) / 2;     // C(n_c, 2)
            rw += pairs * d_c - w_c;
        }

        (rw, rcw_ppm, tw, edge_count, nc)
    }

    // ── V3.31: Modified Sombor SO* + Reciprocal Sombor RSO + Reduced Sombor rSO ──
    //
    // Sombor-family variants (all O(V+E) degree-scan, no BFS):
    //   SO*(G) × 10^6 = Σ_{uv∈E} d_u·d_v / √(d_u²+d_v²) × 10^6   (floor ppm; Ghanbari & Rajabi-Parsa 2021)
    //   RSO(G) × 10^6 = Σ_{uv∈E} 10^6 / √(d_u²+d_v²)              (floor ppm; Gutman 2022)
    //   rSO(G) × 10^6 = Σ_{uv∈E} √((d_u−1)²+(d_v−1)²) × 10^6     (floor ppm; Doslic et al. 2022)
    //
    // Overflow safety (all max-degree=127):
    //   SO*: (d_a·d_b)²·10^12 ≤ (127²)²·10^12 = 260,144,641·10^12 < u128::MAX ✓
    //   RSO: 10^12/(d_a²+d_b²) ≤ 10^12/2 = 500,000,000,000 < u64::MAX ✓
    //   rSO: ((d_a-1)²+(d_b-1)²)·10^12 ≤ 2·126²·10^12 ≈ 3.2×10^16 < u64::MAX ✓
    //
    // Key invariants:
    //   SO*(Δ-regular) = m·Δ/√2·10^6 per edge (≥ m·10^6 for Δ≥√2; AM-GM: d_a·d_b ≤ (d_a²+d_b²)/2)
    //   RSO(Δ-regular) = m·10^6/(Δ√2) per edge (decreasing in Δ)
    //   rSO=0 iff all edges are pendant-pendant (d_u=d_v=1); pendant-hub d_u=1,d_v=k: rSO contribution=(k-1)·10^6 (exact)
    //   SO* per edge = RSO per edge × (d_u·d_v) (the RSO weight is 1, the SO* weight is d_u·d_v)
    //
    // Algorithm: O(V+E) — degree array from adj bitmasks; single undirected edge scan.
    // Stack: adj[128](u128=2KB) + deg[128](u64=1KB) ≈ 3KB total.
    pub fn graph_topo_indices20_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Newton-Raphson integer sqrt helpers (no float, no_std safe).
        fn isqrt64(n: u64) -> u64 {
            if n == 0 { return 0; }
            let bits = 64u32 - n.leading_zeros();
            let mut x: u64 = 1u64 << ((bits + 1) / 2);
            loop {
                let y = (x + n / x) / 2;
                if y >= x { return x; }
                x = y;
            }
        }
        fn isqrt128(n: u128) -> u128 {
            if n == 0 { return 0; }
            let bits = 128u32 - n.leading_zeros();
            let mut x: u128 = 1u128 << ((bits + 1) / 2);
            loop {
                let y = (x + n / x) / 2;
                if y >= x { return x; }
                x = y;
            }
        }

        // 4. Degree array from adj bitmasks.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 5. Edge scan (a < b): accumulate SO*, RSO, rSO.
        //    SO* formula:  isqrt128((d_a·d_b)²·10^12 / (d_a²+d_b²))  [identity: floor(A/√B)=floor(√(A²/B))]
        //    RSO formula:  isqrt64(10^12 / (d_a²+d_b²))               [same identity, A=10^6]
        //    rSO formula:  isqrt64(((d_a-1)²+(d_b-1)²)·10^12)         [floor(√C·10^6)=isqrt64(C·10^12)]
        let mut so_star_ppm = 0u64;
        let mut rso_ppm     = 0u64;
        let mut rso_red_ppm = 0u64;
        for a in 0..nc {
            let da = deg[a];
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let db       = deg[b];
                    let sum_sq   = da * da + db * db;       // d_a² + d_b² ≥ 2
                    let prod     = da * db;                  // d_a · d_b
                    let so_num   = (prod as u128) * (prod as u128) * 1_000_000_000_000u128;
                    so_star_ppm += isqrt128(so_num / (sum_sq as u128)) as u64;
                    rso_ppm     += isqrt64(1_000_000_000_000u64 / sum_sq);
                    let ra       = da - 1;  // ≥ 0; da ≥ 1 guaranteed (adj[a] ≠ 0)
                    let rb       = db - 1;  // ≥ 0; db ≥ 1 guaranteed
                    let red_sq   = ra * ra + rb * rb;
                    rso_red_ppm += isqrt64(red_sq * 1_000_000_000_000u64);
                }
            }
        }

        (so_star_ppm, rso_ppm, rso_red_ppm, edge_count, nc)
    }

    /// V3.32 — ABC₄ + Neighborhood Harmonic NH + Neighborhood Sombor NSO
    ///
    /// All three use S(v) = Σ_{w∈N(v)} d(w) (neighbor degree sum), computed in
    /// one O(V+E) degree scan — no BFS needed.
    ///
    /// abc4_ppm  = ABC₄(G) × 10^6 = Σ_{uv∈E} √((S_u+S_v−2)/(S_u·S_v)) × 10^6
    /// nh_ppm    = NH(G)  × 10^6 = Σ_{uv∈E} 2/(S_u+S_v)              × 10^6
    /// nso_ppm   = NSO(G) × 10^6 = Σ_{uv∈E} √(S_u²+S_v²)             × 10^6
    ///
    /// Formulas (no float, no_std safe):
    ///   ABC₄ per edge: isqrt64((S_u+S_v−2)×10^12/(S_u×S_v)); 0 if S_u+S_v=2
    ///   NH   per edge: 2_000_000 / (S_u+S_v)  (integer floor)
    ///   NSO  per edge: isqrt128((S_u²+S_v²) as u128 × 10^12) cast to u64
    pub fn graph_topo_indices21_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Integer sqrt helpers (Newton-Raphson, no float, no_std safe).
        fn isqrt64(n: u64) -> u64 {
            if n == 0 { return 0; }
            let bits = 64u32 - n.leading_zeros();
            let mut x: u64 = 1u64 << ((bits + 1) / 2);
            loop { let y = (x + n / x) / 2; if y >= x { return x; } x = y; }
        }
        fn isqrt128(n: u128) -> u128 {
            if n == 0 { return 0; }
            let bits = 128u32 - n.leading_zeros();
            let mut x: u128 = 1u128 << ((bits + 1) / 2);
            loop { let y = (x + n / x) / 2; if y >= x { return x; } x = y; }
        }

        // 4. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 5. Neighbor degree sum S(v) = Σ_{w∈N(v)} d(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 6. Edge scan (a < b): accumulate ABC₄, NH, NSO.
        //    ABC₄: isqrt64((S_u+S_v−2)×10^12/(S_u×S_v))  [0 when S_u+S_v=2]
        //    NH:   2_000_000 / (S_u+S_v)                   [floor integer]
        //    NSO:  isqrt128((S_u²+S_v²)×10^12) as u64      [u128 to avoid overflow for large S]
        let mut abc4_ppm = 0u64;
        let mut nh_ppm   = 0u64;
        let mut nso_ppm  = 0u64;
        for a in 0..nc {
            let sa = sv[a];
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb   = sv[b];
                    let ssum = sa + sb;
                    // ABC₄
                    if ssum > 2 {
                        abc4_ppm += isqrt64((ssum - 2) * 1_000_000_000_000u64 / (sa * sb));
                    }
                    // NH (neighborhood harmonic)
                    nh_ppm += 2_000_000u64 / ssum;
                    // NSO (neighborhood Sombor) — use u128 to prevent s²×10^12 overflow
                    let nso_n = ((sa * sa + sb * sb) as u128) * 1_000_000_000_000u128;
                    nso_ppm += isqrt128(nso_n) as u64;
                }
            }
        }

        (abc4_ppm, nh_ppm, nso_ppm, edge_count, nc)
    }

    pub fn graph_topo_indices22_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Integer sqrt helper (Newton-Raphson, no float, no_std safe).
        fn isqrt64(n: u64) -> u64 {
            if n == 0 { return 0; }
            let bits = 64u32 - n.leading_zeros();
            let mut x: u64 = 1u64 << ((bits + 1) / 2);
            loop { let y = (x + n / x) / 2; if y >= x { return x; } x = y; }
        }

        // 4. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 5. Neighbor degree sum S(v) = Σ_{w∈N(v)} d(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 6. Neighborhood Forgotten NF = Σ_v S(v)³  (exact u64; node scan).
        //    S(v) ≤ 127² = 16129; S³ ≤ 16129³ ≈ 4.2×10^12; 128×4.2×10^12 < u64::MAX.
        let mut nf = 0u64;
        for ci in 0..nc { nf += sv[ci] * sv[ci] * sv[ci]; }

        // 7. Edge scan (a < b): accumulate NR and NSC.
        //    NR  = Σ_{uv∈E} 1/√(S_u·S_v)·10^6  = Σ isqrt64(10^12/(S_u·S_v))
        //    NSC = Σ_{uv∈E} 1/√(S_u+S_v)·10^6  = Σ isqrt64(10^12/(S_u+S_v))
        //    Both have S_u,S_v ≥ 1 at edge endpoints (isolated nodes have no edges).
        let mut nr_ppm  = 0u64;
        let mut nsc_ppm = 0u64;
        for a in 0..nc {
            let sa = sv[a];
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb   = sv[b];
                    let sp   = sa * sb;
                    let ssum = sa + sb;
                    nr_ppm  += isqrt64(1_000_000_000_000u64 / sp);
                    nsc_ppm += isqrt64(1_000_000_000_000u64 / ssum);
                }
            }
        }

        (nr_ppm, nf, nsc_ppm, edge_count, nc)
    }

    pub fn graph_topo_indices23_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Edge scan (a < b): accumulate NHM1, NSDD, NM3.
        //    NHM1 = Σ_{uv∈E} (S_u+S_v)²              (exact u64; S-analogue of HM₁)
        //    NSDD = Σ_{uv∈E} (S_u²+S_v²)/(S_u·S_v)  (floor ppm; S-analogue of SDD; ≥2|E|×10^6)
        //    NM3  = Σ_{uv∈E} |S_u−S_v|               (exact u64; S-analogue of M₃ irregularity; =0 iff S-regular)
        //
        //  Overflow safety:
        //    NHM1: (ssum)² ≤ 32258² ≈ 1.04×10^9 per edge; 512 edges × 10^9 < u64::MAX ✓
        //    NSDD: (sa²+sb²)×10^6 ≤ 5.2×10^14 per edge; sum over 512 edges < u64::MAX ✓
        //    NM3:  |sa−sb| ≤ 16129 per edge; 512×16129 < u64::MAX ✓
        let mut nhm1     = 0u64;
        let mut nsdd_ppm = 0u64;
        let mut nm3      = 0u64;
        for a in 0..nc {
            let sa = sv[a];
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb   = sv[b];
                    let ssum = sa + sb;
                    let sp   = sa * sb;
                    // NHM1 = (S_u+S_v)²
                    nhm1 += ssum * ssum;
                    // NSDD = floor((S_u²+S_v²)×10^6 / (S_u·S_v)); sp=0 only if sa or sb=0 (isolated nodes have no edges)
                    if sp > 0 {
                        nsdd_ppm += (sa * sa + sb * sb) * 1_000_000u64 / sp;
                    }
                    // NM3 = |S_u−S_v|
                    nm3 += if sa >= sb { sa - sb } else { sb - sa };
                }
            }
        }

        (nhm1, nsdd_ppm, nm3, edge_count, nc)
    }

    pub fn graph_topo_indices24_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Edge scan (a < b): accumulate NISI, NAZI, NEM1.
        //    NISI_ppm = Σ_{uv∈E} floor(S_u·S_v·10^6/(S_u+S_v))     (floor ppm; S-analogue of ISI)
        //    NAZI_milli = Σ_{uv∈E} floor((S_u·S_v)^3·10^3/(S_u+S_v-2)^3)  (floor milli; S-analogue of AZI;
        //                 skip edges with S_u+S_v=2, i.e. K₂-type pendant pairs)
        //    NEM1     = Σ_{uv∈E} (S_u+S_v-2)^2                      (exact u64; S-analogue of EM₁)
        //
        //  Overflow safety:
        //    NISI:  S_u·S_v·10^6 ≤ 16129²×10^6 ≈ 2.6×10^17 < u64::MAX ✓
        //    NAZI:  (S_u·S_v)^3 ≤ (16129²)^3 ≈ 1.76×10^25 → needs u128 intermediate;
        //           after /q^3: per-edge result ≤ ~5.24×10^14 × 1000 ≈ 5.24×10^14, fits u64 ✓
        //    NEM1:  (ssum-2)^2 ≤ 32256^2 ≈ 10^9 per edge; ×8065 edges ≈ 8×10^12 < u64::MAX ✓
        let mut nisi_ppm  = 0u64;
        let mut nazi_milli = 0u64;
        let mut nem1       = 0u64;
        for a in 0..nc {
            let sa = sv[a];
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb   = sv[b];
                    let ssum = sa + sb;
                    let sp   = sa * sb;
                    // NISI = floor(S_u·S_v·10^6/(S_u+S_v))
                    nisi_ppm += sp * 1_000_000u64 / ssum;
                    // NAZI = floor((S_u·S_v)^3·10^3/(S_u+S_v-2)^3); skip when q=0 (S_u=S_v=1)
                    if ssum > 2 {
                        let q = ssum - 2;
                        let sp3 = (sp as u128) * (sp as u128) * (sp as u128);
                        let q3  = (q  as u128) * (q  as u128) * (q  as u128);
                        nazi_milli += (sp3 * 1000 / q3) as u64;
                    }
                    // NEM1 = (S_u+S_v-2)^2
                    let q64 = if ssum >= 2 { ssum - 2 } else { 0 };
                    nem1 += q64 * q64;
                }
            }
        }

        (nisi_ppm, nazi_milli, nem1, edge_count, nc)
    }

    pub fn graph_topo_indices25_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Edge scan (a < b): accumulate NHM₂, NAG, NABS.
        //
        //    NHM₂     = Σ_{uv∈E} (S_u·S_v)²                          (exact; u128 acc → u64)
        //    NAG_ppm  = Σ_{uv∈E} floor((S_u+S_v)·10^6 / (2√(S_u·S_v)))
        //             = Σ_{uv∈E} floor(ssum·10^12 / (2·isqrt128(sp·10^12)))
        //    NABS_ppm = Σ_{uv∈E} floor(√((S_u+S_v-2)/(S_u+S_v))·10^6)
        //             = Σ_{uv∈E} isqrt64((ssum-2)·10^12 / ssum)
        //
        //  Overflow safety:
        //    NHM₂:  sp = S_u·S_v ≤ 16129² = 260_144_641; sp² ≤ 6.77×10^16 < u64::MAX ✓
        //           accumulator: u128 (sum could exceed u64 for dense large graphs)
        //    NAG:   sp·10^12 ≤ 260_144_641·10^12 ≈ 2.6×10^20 → use u128 for isqrt128 ✓
        //           ssum·10^12 ≤ 32258·10^12 ≈ 3.2×10^16 < u64::MAX ✓
        //           result ≤ ssum·10^6/(2·1) = 16129·10^6 ≈ 1.6×10^13 < u64::MAX per edge ✓
        //    NABS:  (ssum-2)·10^12/ssum ≤ 32256·10^12 ≈ 3.2×10^16 < u64::MAX ✓
        //           result ≤ 10^6 per edge ✓

        // Integer square root u128 — bit-shift init, Babylonian, no float, no_std safe.
        fn isqrt128(n: u128) -> u128 {
            if n == 0 { return 0; }
            let bits = 128u32 - n.leading_zeros();
            let mut x: u128 = 1u128 << ((bits + 1) / 2);
            loop {
                let y = (x + n / x) / 2;
                if y >= x { return x; }
                x = y;
            }
        }

        // Integer square root u64 — Babylonian method, no float, no_std safe.
        fn isqrt64(n: u64) -> u64 {
            if n == 0 { return 0; }
            let mut x = n;
            let mut y = (x + 1) / 2;
            while y < x { x = y; y = (x + n / x) / 2; }
            x
        }

        let mut nhm2_acc: u128 = 0;
        let mut nag_ppm       = 0u64;
        let mut nabs_ppm      = 0u64;
        for a in 0..nc {
            let sa = sv[a];
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb   = sv[b];
                    let ssum = sa + sb;
                    let sp   = sa * sb;
                    // NHM₂ = (S_u·S_v)²
                    nhm2_acc += (sp as u128) * (sp as u128);
                    // NAG = floor(ssum·10^6 / (2·√sp))
                    let isqrt_sp = isqrt128((sp as u128) * 1_000_000_000_000u128);
                    if isqrt_sp > 0 {
                        nag_ppm += (ssum * 1_000_000_000_000u64) / (2 * isqrt_sp as u64);
                    }
                    // NABS = floor(√((ssum-2)/ssum)·10^6) = isqrt64((ssum-2)·10^12/ssum)
                    if ssum >= 2 {
                        nabs_ppm += isqrt64((ssum - 2) * 1_000_000_000_000u64 / ssum);
                    }
                }
            }
        }

        (nhm2_acc as u64, nag_ppm, nabs_ppm, edge_count, nc)
    }

    pub fn graph_topo_indices26_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Edge scan (a < b): accumulate NPC, NRM₂, NRSO.
        //
        //    NPC_ppm  = Σ_{uv∈E} floor(√(S_u·S_v)·10^6)
        //             = Σ_{uv∈E} isqrt128(S_u·S_v·10^12)         (S-analogue of R_{1/2})
        //    NRM2     = Σ_{uv∈E} (S_u-1)·(S_v-1)                 (exact u64; S-analogue of RM₂)
        //    NRSO_ppm = Σ_{uv∈E} floor(10^6/√(S_u²+S_v²))
        //             = Σ_{uv∈E} isqrt64(10^12/(S_u²+S_v²))      (S-analogue of RSO)
        //
        //  Overflow safety:
        //    NPC:  S_u·S_v ≤ 16129² ≈ 2.6×10^8; ×10^12 ≈ 2.6×10^20 → u128 for isqrt128 ✓
        //          result ≤ 16129·10^6 ≈ 1.6×10^10 per edge; total ≤ 512·1.6×10^10 < u64::MAX ✓
        //    NRM₂: (S_u-1)·(S_v-1) ≤ 16128² ≈ 2.6×10^8 < u64::MAX; total < u64::MAX ✓
        //    NRSO: S_u²+S_v² ≥ 2 for all edges; denominator ≤ 2·16129² ≈ 5.2×10^8;
        //          10^12/denom ≤ 5×10^11 < u64::MAX; result ≤ 707_107 per edge ✓

        fn isqrt128(n: u128) -> u128 {
            if n == 0 { return 0; }
            let bits = 128u32 - n.leading_zeros();
            let mut x: u128 = 1u128 << ((bits + 1) / 2);
            loop {
                let y = (x + n / x) / 2;
                if y >= x { return x; }
                x = y;
            }
        }

        fn isqrt64(n: u64) -> u64 {
            if n == 0 { return 0; }
            let mut x = n;
            let mut y = (x + 1) / 2;
            while y < x { x = y; y = (x + n / x) / 2; }
            x
        }

        let mut npc_ppm  = 0u64;
        let mut nrm2     = 0u64;
        let mut nrso_ppm = 0u64;
        for a in 0..nc {
            let sa = sv[a];
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb = sv[b];
                    // NPC = floor(√(S_u·S_v)·10^6) = isqrt128(S_u·S_v·10^12)
                    let sp = sa * sb;
                    npc_ppm += isqrt128((sp as u128) * 1_000_000_000_000u128) as u64;
                    // NRM₂ = (S_u-1)·(S_v-1)  [0 if either S=0, u64 saturating-sub guards underflow]
                    let pa = sa.saturating_sub(1);
                    let pb = sb.saturating_sub(1);
                    nrm2 += pa * pb;
                    // NRSO = isqrt64(10^12 / (S_u²+S_v²))
                    let denom = sa * sa + sb * sb;
                    if denom > 0 {
                        nrso_ppm += isqrt64(1_000_000_000_000u64 / denom);
                    }
                }
            }
        }

        (npc_ppm, nrm2, nrso_ppm, edge_count, nc)
    }

    pub fn graph_topo_indices27_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Edge scan (a < b): accumulate NRR, NSO*, NrSO.
        //
        //    NRR_ppm  = Σ_{uv∈E} floor(10^6/(S_u·S_v))                         (S-analogue of R_{-1})
        //    NSOs_ppm = Σ_{uv∈E} isqrt128(S_u²·S_v²·10^12/(S_u²+S_v²))        (S-analogue of SO*)
        //    NrSO_ppm = Σ_{uv∈E} isqrt128(((S_u-1)²+(S_v-1)²)·10^12) as u64   (S-analogue of rSO)
        //
        //  Overflow:
        //    NRR:  sp≥1; floor(10^6/sp)≤10^6; total≤512×10^6 < u64::MAX ✓
        //    NSOs: S²≤16129²≈2.6×10^8; S²·S²·10^12≤~6.8×10^28 < u128::MAX ✓
        //          result per edge ≤ 16129²/√2·10^6 ≈ 1.8×10^14; total < u64::MAX ✓
        //    NrSO: (S-1)²≤16128²≈2.6×10^8; sum×10^12≤5.2×10^20 > u64::MAX → u128 needed;
        //          result per edge ≤ √(5.2×10^20) ≈ 7.2×10^10; total < u64::MAX ✓

        fn isqrt128(n: u128) -> u128 {
            if n == 0 { return 0; }
            let bits = 128u32 - n.leading_zeros();
            let mut x: u128 = 1u128 << ((bits + 1) / 2);
            loop {
                let y = (x + n / x) / 2;
                if y >= x { return x; }
                x = y;
            }
        }

        let mut nrr_ppm  = 0u64;
        let mut nsos_ppm = 0u64;
        let mut nrso_ppm = 0u64;
        for a in 0..nc {
            let sa = sv[a];
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb = sv[b];
                    // NRR = floor(10^6/(S_u·S_v))
                    let sp = sa * sb;
                    if sp > 0 { nrr_ppm += 1_000_000u64 / sp; }
                    // NSO* = isqrt128(S_u²·S_v²·10^12/(S_u²+S_v²))
                    let ss2 = sa * sa + sb * sb;
                    if ss2 > 0 {
                        let sp2 = (sa as u128) * (sa as u128) * (sb as u128) * (sb as u128);
                        nsos_ppm += isqrt128(sp2 * 1_000_000_000_000u128 / (ss2 as u128)) as u64;
                    }
                    // NrSO = isqrt128(((S_u-1)²+(S_v-1)²)·10^12)
                    let pa = sa.saturating_sub(1) as u128;
                    let pb = sb.saturating_sub(1) as u128;
                    nrso_ppm += isqrt128((pa * pa + pb * pb) * 1_000_000_000_000u128) as u64;
                }
            }
        }

        (nrr_ppm, nsos_ppm, nrso_ppm, edge_count, nc)
    }

    pub fn graph_topo_indices28_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Edge scan (a < b): accumulate NNI, NNMI, NSM1.
        //
        //    NNI_ppm  = Σ_{uv∈E} isqrt64((S_u+S_v)×10^12)              (floor ppm; S-Nirmala)
        //    NNMI_ppm = Σ_{uv∈E} (S_u+S_v)×isqrt64((S_u+S_v)×10^12)   (floor ppm; S-Modified Nirmala)
        //    NSM1     = Σ_{uv∈E} (S_u+S_v)                              (exact u64; S-edge M₁)
        //
        //  NNMI identity: floor((S+S)^{3/2}×10^6) = (S_u+S_v)×floor(√(S_u+S_v)×10^6)
        //  because (S_u+S_v) is integer ⟹ it factors out of the floor.
        //
        //  Overflow:
        //    ssum×10^12: max ssum=32258; 32258×10^12=3.23×10^16 < u64::MAX ✓
        //    NNMI acc:   per edge ≤32258×179_606_381≈5.79×10^12; sum≤8128×5.79×10^12≈4.71×10^16 < u64::MAX ✓
        //    NSM1:       sum ≤ 8128×32258 ≈ 2.62×10^8 << u64::MAX ✓

        fn isqrt64(n: u64) -> u64 {
            if n == 0 { return 0; }
            let bits = 64u32 - n.leading_zeros();
            let mut x: u64 = 1u64 << ((bits + 1) / 2);
            loop {
                let y = (x + n / x) / 2;
                if y >= x { return x; }
                x = y;
            }
        }

        let mut nni_ppm  = 0u64;
        let mut nnmi_ppm = 0u64;
        let mut nsm1     = 0u64;
        for a in 0..nc {
            let sa = sv[a];
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb  = sv[b];
                    let ssum = sa + sb;
                    // NNI per edge = floor(√(S_u+S_v) × 10^6) = isqrt64(ssum × 10^12)
                    let nni_e = isqrt64(ssum * 1_000_000_000_000u64);
                    nni_ppm  += nni_e;
                    // NNMI per edge = floor((S_u+S_v)^{3/2} × 10^6) = ssum × nni_e
                    nnmi_ppm += ssum * nni_e;
                    // NSM1 = exact sum of (S_u+S_v) over all edges
                    nsm1 += ssum;
                }
            }
        }

        (nni_ppm, nnmi_ppm, nsm1, edge_count, nc)
    }

    pub fn graph_topo_indices29_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. isqrt64 helper (Newton-Raphson, no_std safe).
        fn isqrt64(n: u64) -> u64 {
            if n == 0 { return 0; }
            let bits = 64u32 - n.leading_zeros();
            let mut x: u64 = 1u64 << ((bits + 1) / 2);
            loop {
                let y = (x + n / x) / 2;
                if y >= x { return x; }
                x = y;
            }
        }

        // 6. Node scan: NZ₀ (inverse sqrt vertex sum) and NSe (sqrt vertex sum).
        //
        //    NZ₀_ppm = Σ_{v: S(v)>0} isqrt64(10^12 / S(v))  (floor ppm; S-zero-order Randić)
        //    NSe_ppm = Σ_v             isqrt64(S(v) × 10^12) (floor ppm; S-sqrt vertex sum)
        //
        //    Overflow: 10^12/S(v) ≤ 10^12 < u64::MAX ✓
        //              S(v)×10^12 ≤ 16129×10^12 = 1.61×10^16 < u64::MAX ✓
        //    Node-sum ≤ 127 × 10^6 ≈ 1.27×10^8 << u64::MAX ✓

        let mut nz0_ppm = 0u64;
        let mut nse_ppm = 0u64;
        for ci in 0..nc {
            let s = sv[ci];
            if s > 0 {
                nz0_ppm += isqrt64(1_000_000_000_000u64 / s);
            }
            nse_ppm += isqrt64(s * 1_000_000_000_000u64);
        }

        // 7. Edge scan (a < b): accumulate NEM₂.
        //
        //    NEM₂ = Σ_{uv∈E} S_u · S_v · (S_u+S_v−2)  (exact u64; S-Reformulated 2nd Zagreb)
        //
        //    EM₂(G) = Σ_{uv∈E} d_u·d_v·(d_u+d_v-2)  [Miličević et al. 2004]
        //    NEM₂=0 iff all edges have S_u+S_v=2 (both S=1; only K₂-type pairs).
        //    NEM₂ = |E|·S²·(2S-2) for S-regular; = 0 for K₂ (ssum=2, factor=0).
        //
        //    Overflow: max per-edge = 16129×16129×32256 ≈ 8.39×10^12 < u64::MAX ✓
        //              sum ≤ 8128 × 8.39×10^12 ≈ 6.82×10^16 < u64::MAX ✓

        let mut nem2 = 0u64;
        for a in 0..nc {
            let sa = sv[a];
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb   = sv[b];
                    let ssum = sa + sb;
                    nem2 += sa * sb * ssum.saturating_sub(2);
                }
            }
        }

        (nz0_ppm, nem2, nse_ppm, edge_count, nc)
    }

    pub fn graph_topo_indices30_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. isqrt128 helper (Newton-Raphson, no_std safe).
        fn isqrt128(n: u128) -> u128 {
            if n == 0 { return 0; }
            let bits = 128u32 - n.leading_zeros();
            let mut x: u128 = 1u128 << ((bits + 1) / 2);
            loop {
                let y = (x + n / x) / 2;
                if y >= x { return x; }
                x = y;
            }
        }

        // 6. Vertex scan: NVQ (S-Quartic vertex sum).
        //
        //    NVQ(G) = Σ_v S(v)^4  (exact u64; S-analogue of 4th-power vertex sum)
        //
        //    Extension of NM₁ = Σ S² (topo18) and NF = Σ S³ (topo22) to 4th power.
        //    NVQ = n·S^4 for S-regular.
        //
        //    Overflow: S(v) ≤ 127² = 16129; S^4 ≤ 16129^4 ≈ 6.77×10^16 < u64::MAX ✓
        //              sum ≤ 128 × 6.77×10^16 ≈ 8.67×10^18 < u64::MAX ✓

        let mut nvq = 0u64;
        for ci in 0..nc {
            let s2 = sv[ci] * sv[ci];
            nvq += s2 * s2;
        }

        // 7. Edge scan (a < b): NRGS (S-Generalized Randić 3/2) and NHCS (S-Cubic-Sum).
        //
        //    NRGS(G) × 10^6 = Σ_{uv∈E} isqrt128((S_u·S_v)^3 × 10^12)
        //                   = Σ_{uv∈E} (S_u·S_v)^{3/2} × 10^6          (floor ppm)
        //    S-analogue of Generalized Randić χ_{3/2}(G) = Σ_{uv∈E} (d_u·d_v)^{3/2}.
        //    NRGS = |E| × S^3 × 10^6 for S-regular (exact: (S²)^{3/2} = S^3).
        //    K₃ and K_{1,4} share same per-edge NRGS (S-uniform S=4; (16)^{3/2}=64).
        //
        //    Overflow: (S_u·S_v)^3 ≤ (16129)^6 — too large for u64 but fits in u128.
        //    Intermediate: sp = (S_u·S_v) as u128; sp^3 × 10^12 ≤ ~1.76×10^37 < u128::MAX ✓
        //
        //    NHCS(G) = Σ_{uv∈E} (S_u+S_v)^3  (exact u64)
        //    S-analogue of cubic edge-sum. Extends NHM₁ = Σ (S+S)² (topo23) to 3rd power.
        //    NHCS = |E| × (2S)^3 = 8|E|S^3 for S-regular.
        //    K₃ and K_{1,4}: both S-uniform S=4; (4+4)^3=512; totals differ by |E|.
        //
        //    Overflow: (S_u+S_v)^3 ≤ (32258)^3 ≈ 3.36×10^13 per edge; sum ≤ 2.73×10^17 < u64::MAX ✓

        let mut nrgs_ppm = 0u64;
        let mut nhcs     = 0u64;
        for a in 0..nc {
            let sa = sv[a];
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb  = sv[b];
                    // NRGS: (S_a·S_b)^{3/2} × 10^6 via isqrt128((S_a·S_b)^3 × 10^12)
                    let sp  = (sa as u128) * (sb as u128);
                    let sp3 = sp * sp * sp;
                    nrgs_ppm += isqrt128(sp3 * 1_000_000_000_000u128) as u64;
                    // NHCS: (S_a+S_b)^3
                    let ss  = sa + sb;
                    nhcs += ss * ss * ss;
                }
            }
        }

        (nvq, nrgs_ppm, nhcs, edge_count, nc)
    }

    pub fn graph_topo_indices31_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NPS (S-Penta vertex sum = Σ_v S(v)^5).
        //
        //    NPS(G) = Σ_v S(v)^5  (exact for test graphs; S-analogue of 5th-power vertex sum)
        //
        //    Extension of NM₁=Σ S² (topo18), NF=Σ S³ (topo22), NVQ=Σ S⁴ (topo30) to 5th power.
        //    NPS = n·S^5 for S-regular.
        //
        //    Overflow: S(v) ≤ 127² = 16129; S^5 ≤ 16129^5 ≈ 1.09×10^21 > u64::MAX.
        //    Use u128 accumulator; clamp to u64::MAX for pathological inputs.
        //    Test graphs (S ≤ 9): 4 × 9^5 = 236_196 — no overflow in practice.

        let mut nps_acc: u128 = 0;
        for ci in 0..nc {
            let s  = sv[ci] as u128;
            let s2 = s * s;
            nps_acc = nps_acc.saturating_add(s2 * s2 * s);
        }
        let nps = nps_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NSig (S-Sigma) and NHQS (S-Quartic edge-sum).
        //
        //    NSig(G) = Σ_{uv∈E} (S_u−S_v)²  (exact u64; S-variant of Sigma irregularity index)
        //    S-analogue of σ(G) = Σ_{uv∈E} (d_u−d_v)² (Gutman et al.).
        //    NSig = 0 iff S-regular (all S values equal across edge endpoints).
        //    Overflow: (S_u−S_v)² ≤ 16129² ≈ 2.60×10^8; sum ≤ 4064 × 2.60×10^8 ≈ 1.06×10^12 < u64::MAX ✓
        //
        //    NHQS(G) = Σ_{uv∈E} (S_u+S_v)^4  (S-quartic edge-sum; extends NHM1=Σ(S+S)², NHCS=Σ(S+S)³)
        //    S-analogue of 4th-power edge-sum. NHQS = |E|·(2S)^4 = 16|E|S^4 for S-regular.
        //    K₃ and K_{1,4}: both S-uniform S=4 → same per-edge NHQS (8^4=4096); totals differ by |E|.
        //    Overflow per edge: (2×16129)^4 = 32258^4 ≈ 1.08×10^18 < u64::MAX ✓
        //    Sum: 4064 × 1.08×10^18 ≈ 4.4×10^21 > u64::MAX — use u128 accumulator.

        let mut nsig:     u64  = 0;
        let mut nhqs_acc: u128 = 0;
        for a in 0..nc {
            let sa = sv[a];
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb = sv[b];
                    // NSig: (S_a - S_b)^2 (u64 safe per overflow analysis above)
                    let diff = if sa >= sb { sa - sb } else { sb - sa };
                    nsig += diff * diff;
                    // NHQS: (S_a + S_b)^4 accumulated in u128
                    let ss = (sa + sb) as u128;
                    let ss2 = ss * ss;
                    nhqs_acc = nhqs_acc.saturating_add(ss2 * ss2);
                }
            }
        }
        let nhqs = nhqs_acc.min(u64::MAX as u128) as u64;

        (nsig, nhqs, nps, edge_count, nc)
    }

    pub fn graph_topo_indices32_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NSH (S-Hextic vertex sum = Σ_v S(v)^6).
        //
        //    NSH(G) = Σ_v S(v)^6  (S-analogue of 6th-power vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → NF=Σ S³ (topo22) → NVQ=Σ S⁴ (topo30)
        //      → NPS=Σ S⁵ (topo31) → NSH=Σ S⁶ (topo32)
        //    NSH = n·S^6 for S-regular.
        //
        //    Overflow: S(v) ≤ 127² = 16129; S^6 ≤ 16129^6 ≈ 1.76×10^25 > u64::MAX.
        //    Use u128 accumulator; clamp to u64::MAX for pathological inputs.
        //    Test graphs (S ≤ 9): 4 × 9^6 = 2_125_764 — no overflow in practice.

        let mut nsh_acc: u128 = 0;
        for ci in 0..nc {
            let s  = sv[ci] as u128;
            let s2 = s * s;
            let s3 = s2 * s;
            nsh_acc = nsh_acc.saturating_add(s3 * s3);
        }
        let nsh = nsh_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHPS (S-Quintic edge-sum) and NWSO (S-Weighted Sombor).
        //
        //    NHPS(G) = Σ_{uv∈E} (S_u+S_v)^5  (S-quintic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → NHCS=Σ(S+S)³ (topo30)
        //      → NHQS=Σ(S+S)⁴ (topo31) → NHPS=Σ(S+S)⁵ (topo32)
        //    NHPS = |E|·(2S)^5 = 32|E|S^5 for S-regular.
        //    Overflow per edge: (2×16129)^5 = 32258^5 ≈ 3.49×10^22 > u64::MAX → u128 accumulator.
        //    u128::MAX ≈ 3.4×10^38; sum ≤ 4064 × 3.49×10^22 ≈ 1.42×10^26 < u128::MAX ✓.
        //
        //    NWSO(G) × 10^6 = Σ_{uv∈E} S_u·S_v·√(S_u²+S_v²) × 10^6  (floor ppm)
        //    S-Weighted Sombor: weight each Sombor edge term by S_u·S_v.
        //    NSO = Σ√(S²+S²) (topo21); NWSO = Σ S_u·S_v·√(S_u²+S_v²) (topo32).
        //    NWSO = |E|·S²·S√2·10^6 = |E|·S³√2·10^6 for S-regular.
        //    Implementation: floor(√(S_u²·S_v²·(S_u²+S_v²)·10^12)) via isqrt128.
        //    Overflow: S_u²·S_v²·(S_u²+S_v²) ≤ 16129^4·2·16129^2 = 2·16129^6 ≈ 3.52×10^25.
        //    × 10^12 ≈ 3.52×10^37 < u128::MAX (3.4×10^38) ✓ per-edge.
        //    Sum of ppm values: ≤ 4064 × (16129^3·√2·10^6) ≈ very large → use u128 accumulator.

        // Integer square root u128 — bit-shift init, Babylonian, no float, no_std safe.
        fn isqrt128_t32(n: u128) -> u128 {
            if n == 0 { return 0; }
            let bits = 128u32 - n.leading_zeros();
            let mut x: u128 = 1u128 << ((bits + 1) / 2);
            loop {
                let y = (x + n / x) / 2;
                if y >= x { return x; }
                x = y;
            }
        }

        let mut nhps_acc:  u128 = 0;
        let mut nwso_acc:  u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb = sv[b] as u128;
                    // NHPS: (S_a + S_b)^5 accumulated in u128
                    let ss  = sa + sb;
                    let ss2 = ss * ss;
                    let ss4 = ss2 * ss2;
                    nhps_acc = nhps_acc.saturating_add(ss4 * ss);
                    // NWSO ppm: floor(√(S_a²·S_b²·(S_a²+S_b²)·10^12)) via isqrt128
                    let sa2 = sa * sa;
                    let sb2 = sb * sb;
                    let inner = sa2.saturating_mul(sb2).saturating_mul(sa2.saturating_add(sb2));
                    let inner_scaled = inner.saturating_mul(1_000_000_000_000u128);
                    nwso_acc = nwso_acc.saturating_add(isqrt128_t32(inner_scaled));
                }
            }
        }
        let nhps     = nhps_acc.min(u64::MAX as u128) as u64;
        let nwso_ppm = nwso_acc.min(u64::MAX as u128) as u64;

        (nsh, nhps, nwso_ppm, edge_count, nc)
    }

    pub fn graph_topo_indices33_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NSHP (S-Heptic vertex sum = Σ_v S(v)^7).
        //
        //    NSHP(G) = Σ_v S(v)^7  (S-analogue of 7th-power vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → NF=Σ S³ (topo22) → NVQ=Σ S⁴ (topo30)
        //      → NPS=Σ S⁵ (topo31) → NSH=Σ S⁶ (topo32) → NSHP=Σ S⁷ (topo33)
        //    NSHP = n·S^7 for S-regular.
        //
        //    Overflow: S(v) ≤ 127² = 16129; S^7 ≤ 16129^7 ≈ 2.84×10^28 > u64::MAX.
        //    Use u128 accumulator; clamp to u64::MAX.
        //    Test graphs (S ≤ 9): 4 × 9^7 = 19_131_876 — no overflow in practice.

        let mut nshp_acc: u128 = 0;
        for ci in 0..nc {
            let s  = sv[ci] as u128;
            let s3 = s * s * s;
            let s7 = s3 * s3 * s;
            nshp_acc = nshp_acc.saturating_add(s7);
        }
        let nshp = nshp_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHSE (S-Sextic edge-sum) and NCSO (S-Cubic Sombor).
        //
        //    NHSE(G) = Σ_{uv∈E} (S_u+S_v)^6  (S-sextic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → NHCS=Σ(S+S)³ (topo30) → NHQS=Σ(S+S)⁴ (topo31)
        //      → NHPS=Σ(S+S)⁵ (topo32) → NHSE=Σ(S+S)⁶ (topo33)
        //    NHSE = |E|·(2S)^6 = 64|E|S^6 for S-regular.
        //    Overflow per edge: (2×16129)^6 ≈ 1.24×10^27 > u64::MAX → u128 accumulator.
        //
        //    NCSO(G) × 10^6 = Σ_{uv∈E} (S_u²+S_v²)^{3/2} × 10^6  (floor ppm)
        //    S-Cubic Sombor: generalised Sombor SO^α with α=3, applied to S-variant.
        //    NSO(topo21) = Σ√(S_u²+S_v²) = SO^1 applied to S.
        //    NCSO = Σ (S_u²+S_v²)·√(S_u²+S_v²) = SO^3 applied to S.
        //    NCSO = |E|·(2S²)^{3/2}·10^6 = |E|·2√2·S³·10^6 for S-regular
        //         = √2 · NWSO/S per edge (for S-regular; = 2×NSO_per_edge² via ppm scaling).
        //    Implementation: per edge = isqrt128((S_u²+S_v²)^3 · 10^12) via isqrt128.
        //    Overflow: (S_u²+S_v²)^3 ≤ (2×16129²)^3 ≈ 1.41×10^26.
        //      × 10^12 ≈ 1.41×10^38 < u128::MAX (3.4×10^38) ✓ per-edge.
        //    Sum of ppm values: ≤ 4064 × (2√2·S³·10^6) for S=16129 ≈ large → u128 accumulator.

        fn isqrt128_t33(n: u128) -> u128 {
            if n == 0 { return 0; }
            let bits = 128u32 - n.leading_zeros();
            let mut x: u128 = 1u128 << ((bits + 1) / 2);
            loop {
                let y = (x + n / x) / 2;
                if y >= x { return x; }
                x = y;
            }
        }

        let mut nhse_acc:  u128 = 0;
        let mut ncso_acc:  u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb = sv[b] as u128;
                    // NHSE: (S_a + S_b)^6 accumulated in u128
                    let ss  = sa + sb;
                    let ss2 = ss * ss;
                    let ss3 = ss2 * ss;
                    nhse_acc = nhse_acc.saturating_add(ss3 * ss3);
                    // NCSO ppm: floor(√((S_a²+S_b²)^3 · 10^12)) via isqrt128
                    let sa2  = sa * sa;
                    let sb2  = sb * sb;
                    let s2s  = sa2.saturating_add(sb2);
                    let s2s3 = s2s.saturating_mul(s2s).saturating_mul(s2s);
                    let inner_scaled = s2s3.saturating_mul(1_000_000_000_000u128);
                    ncso_acc = ncso_acc.saturating_add(isqrt128_t33(inner_scaled));
                }
            }
        }
        let nhse     = nhse_acc.min(u64::MAX as u128) as u64;
        let ncso_ppm = ncso_acc.min(u64::MAX as u128) as u64;

        (nshp, nhse, ncso_ppm, edge_count, nc)
    }

    pub fn graph_topo_indices34_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NOC (S-Octic vertex sum = Σ_v S(v)^8).
        //
        //    NOC(G) = Σ_v S(v)^8  (exact u128→u64; S-octic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → NF=Σ S³ (topo22) → NVQ=Σ S⁴ (topo30)
        //      → NPS=Σ S⁵ (topo31) → NSH=Σ S⁶ (topo32) → NSHP=Σ S⁷ (topo33) → NOC=Σ S⁸ (topo34)
        //    NOC = n·S^8 for S-regular.
        //    Overflow: S(v) ≤ 127² = 16129; S^8 ≤ 16129^8 ≈ 5.6×10^32 > u64::MAX.
        //    Use u128 accumulator (n × S^8 ≤ 127 × 5.6×10^32 ≈ 7.2×10^34 < u128::MAX); clamp.

        let mut noc_acc: u128 = 0;
        for ci in 0..nc {
            let s  = sv[ci] as u128;
            let s4 = s * s * s * s;
            let s8 = s4 * s4;
            noc_acc = noc_acc.saturating_add(s8);
        }
        let noc = noc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHS (S-Septic edge-sum) and NFSO (S-Fourth Sombor).
        //
        //    NHHS(G) = Σ_{uv∈E} (S_u+S_v)^7  (exact u128→u64; S-septic/hepta edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → NHCS=Σ(S+S)³ (topo30) → NHQS=Σ(S+S)⁴ (topo31)
        //      → NHPS=Σ(S+S)⁵ (topo32) → NHSE=Σ(S+S)⁶ (topo33) → NHHS=Σ(S+S)⁷ (topo34)
        //    NHHS = |E|·(2S)^7 = 128|E|S^7 for S-regular.
        //    Overflow per edge: (2×16129)^7 ≈ 1.51×10^30 > u64::MAX → u128 accumulator.
        //    Total: m × max ≤ 8001 × 1.51×10^30 ≈ 1.2×10^34 < u128::MAX ✓.
        //
        //    NFSO(G) = Σ_{uv∈E} (S_u²+S_v²)²  (exact u128→u64; S-Fourth Sombor)
        //    S-variant generalised Sombor SO^α with α=4: (S²+S²)^{α/2} = (S²+S²)^2.
        //    NSO(topo21)=Σ(S²+S²)^{1/2} (α=1), NCSO(topo33)=Σ(S²+S²)^{3/2} (α=3),
        //    NFSO(topo34)=Σ(S²+S²)^2 (α=4) — exact integer, no isqrt.
        //    NFSO = |E|·(2S²)² = 4|E|S⁴ for S-regular.
        //    Overflow per edge: (2×16129²)^2 ≈ 2.7×10^17 > u64::MAX → u128 accumulator.
        //    Total: m × 2.7×10^17 ≤ 8001 × 2.7×10^17 ≈ 2.2×10^21 < u128::MAX ✓.

        let mut nhhs_acc: u128 = 0;
        let mut nfso_acc: u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb  = sv[b] as u128;
                    // NHHS: (S_a + S_b)^7 in u128; ss^7 = ss^4 · ss^2 · ss
                    let ss  = sa + sb;
                    let ss2 = ss * ss;
                    let ss4 = ss2 * ss2;
                    nhhs_acc = nhhs_acc.saturating_add(ss4.saturating_mul(ss2.saturating_mul(ss)));
                    // NFSO: (S_a² + S_b²)² in u128
                    let s2s = sa * sa + sb * sb;
                    nfso_acc = nfso_acc.saturating_add(s2s * s2s);
                }
            }
        }
        let nhhs = nhhs_acc.min(u64::MAX as u128) as u64;
        let nfso = nfso_acc.min(u64::MAX as u128) as u64;

        (noc, nhhs, nfso, edge_count, nc)
    }

    pub fn graph_topo_indices35_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NNC (S-Nonic vertex sum = Σ_v S(v)^9).
        //
        //    NNC(G) = Σ_v S(v)^9  (exact u128→u64; S-nonic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → NF=Σ S³ (topo22) → NVQ=Σ S⁴ (topo30)
        //      → NPS=Σ S⁵ (topo31) → NSH=Σ S⁶ (topo32) → NSHP=Σ S⁷ (topo33)
        //      → NOC=Σ S⁸ (topo34) → NNC=Σ S⁹ (topo35)
        //    NNC = n·S^9 for S-regular.
        //    Overflow: S(v) ≤ 127² = 16129; S^9 ≤ 16129^9 ≈ 9×10^36 > u64::MAX.
        //    Use u128 accumulator; clamp to u64::MAX.

        let mut nnc_acc: u128 = 0;
        for ci in 0..nc {
            let s  = sv[ci] as u128;
            let s4 = s * s * s * s;
            let s8 = s4 * s4;
            let s9 = s8.saturating_mul(s);
            nnc_acc = nnc_acc.saturating_add(s9);
        }
        let nnc = nnc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHOC (S-Octic edge-sum) and NHSO (S-Hextic Sombor).
        //
        //    NHOC(G) = Σ_{uv∈E} (S_u+S_v)^8  (exact u128→u64; S-octic/eighth edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → NHCS=Σ(S+S)³ (topo30) → NHQS=Σ(S+S)⁴ (topo31)
        //      → NHPS=Σ(S+S)⁵ (topo32) → NHSE=Σ(S+S)⁶ (topo33) → NHHS=Σ(S+S)⁷ (topo34)
        //      → NHOC=Σ(S+S)⁸ (topo35)
        //    NHOC = |E|·(2S)^8 = 256|E|S^8 for S-regular.
        //    Overflow per edge: (2×16129)^8 ≈ 1.37×10^35 → u128 accumulator.
        //
        //    NHSO(G) = Σ_{uv∈E} (S_u²+S_v²)^3  (exact u128→u64; S-Hextic Sombor)
        //    S-variant generalised Sombor SO^α with α=6: SO^α=(S²+S²)^{α/2}.
        //    NSO(topo21)=Σ(S²+S²)^{1/2} (α=1), NCSO(topo33)=Σ(S²+S²)^{3/2} (α=3),
        //    NFSO(topo34)=Σ(S²+S²)^2 (α=4), NHSO(topo35)=Σ(S²+S²)^3 (α=6) — exact, no isqrt.
        //    NHSO = |E|·(2S²)^3 = 8|E|S^6 for S-regular.
        //    Overflow per edge: (2×16129²)^3 ≈ 1.4×10^26 → u128 accumulator.

        let mut nhoc_acc: u128 = 0;
        let mut nhso_acc: u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb  = sv[b] as u128;
                    // NHOC: (S_a + S_b)^8 = ((S_a+S_b)^4)^2
                    let ss  = sa + sb;
                    let ss2 = ss * ss;
                    let ss4 = ss2 * ss2;
                    let ss8 = ss4.saturating_mul(ss4);
                    nhoc_acc = nhoc_acc.saturating_add(ss8);
                    // NHSO: (S_a² + S_b²)^3
                    let s2s = sa * sa + sb * sb;
                    let s2s3 = s2s.saturating_mul(s2s.saturating_mul(s2s));
                    nhso_acc = nhso_acc.saturating_add(s2s3);
                }
            }
        }
        let nhoc = nhoc_acc.min(u64::MAX as u128) as u64;
        let nhso = nhso_acc.min(u64::MAX as u128) as u64;

        (nnc, nhoc, nhso, edge_count, nc)
    }

    pub fn graph_topo_indices36_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NDC (S-Decic vertex sum = Σ_v S(v)^10).
        //
        //    NDC(G) = Σ_v S(v)^10  (exact u128→u64; S-decic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → NF=Σ S³ (topo22) → NVQ=Σ S⁴ (topo30)
        //      → NPS=Σ S⁵ (topo31) → NSH=Σ S⁶ (topo32) → NSHP=Σ S⁷ (topo33)
        //      → NOC=Σ S⁸ (topo34) → NNC=Σ S⁹ (topo35) → NDC=Σ S¹⁰ (topo36)
        //    NDC = n·S^10 for S-regular.
        //    Overflow: S(v) ≤ 16129; S^10 ≤ 16129^10 ≈ 2.6×10^41 > u128::MAX.
        //    Use saturating u128 accumulator; clamp to u64::MAX.

        let mut ndc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s10 = s8.saturating_mul(s2);
            ndc_acc = ndc_acc.saturating_add(s10);
        }
        let ndc = ndc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHNC (S-Nonic edge-sum) and NOSO (S-Octic Sombor).
        //
        //    NHNC(G) = Σ_{uv∈E} (S_u+S_v)^9  (exact u128→u64; S-nonic/ninth edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → NHCS=Σ(S+S)³ (topo30) → NHQS=Σ(S+S)⁴ (topo31)
        //      → NHPS=Σ(S+S)⁵ (topo32) → NHSE=Σ(S+S)⁶ (topo33) → NHHS=Σ(S+S)⁷ (topo34)
        //      → NHOC=Σ(S+S)⁸ (topo35) → NHNC=Σ(S+S)⁹ (topo36)
        //    NHNC = |E|·(2S)^9 = 512|E|S^9 for S-regular.
        //    Overflow per edge: (2×16129)^9 ≈ 3.5×10^40 > u128::MAX → saturating.
        //
        //    NOSO(G) = Σ_{uv∈E} (S_u²+S_v²)^4  (exact u128→u64; S-Octic Sombor)
        //    S-variant generalised Sombor SO^α with α=8: SO^α=(S²+S²)^{α/2}.
        //    NSO(topo21)=α=1, NCSO(topo33)=α=3, NFSO(topo34)=α=4,
        //    NHSO(topo35)=α=6, NOSO(topo36)=Σ(S²+S²)^4 (α=8) — exact, no isqrt.
        //    NOSO = |E|·(2S²)^4 = 16|E|S^8 for S-regular.
        //    Overflow per edge: (2×16129²)^4 ≈ 7.3×10^34 < u128::MAX. Sum ≤ 128 terms → safe.

        let mut nhnc_acc: u128 = 0;
        let mut noso_acc: u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb   = sv[b] as u128;
                    // NHNC: (S_a + S_b)^9 = ((S_a+S_b)^8) × (S_a+S_b)
                    let ss   = sa + sb;
                    let ss2  = ss * ss;
                    let ss4  = ss2 * ss2;
                    let ss8  = ss4.saturating_mul(ss4);
                    let ss9  = ss8.saturating_mul(ss);
                    nhnc_acc = nhnc_acc.saturating_add(ss9);
                    // NOSO: (S_a² + S_b²)^4 = ((S_a²+S_b²)^2)^2
                    let s2s  = sa * sa + sb * sb;
                    let s2s2 = s2s * s2s;
                    let s2s4 = s2s2.saturating_mul(s2s2);
                    noso_acc = noso_acc.saturating_add(s2s4);
                }
            }
        }
        let nhnc = nhnc_acc.min(u64::MAX as u128) as u64;
        let noso = noso_acc.min(u64::MAX as u128) as u64;

        (ndc, nhnc, noso, edge_count, nc)
    }

    pub fn graph_topo_indices37_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NUC (S-Undecic vertex sum = Σ_v S(v)^11).
        //
        //    NUC(G) = Σ_v S(v)^11  (exact u128→u64; S-undecic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → NF=Σ S³ (topo22) → NVQ=Σ S⁴ (topo30)
        //      → NPS=Σ S⁵ (topo31) → NSH=Σ S⁶ (topo32) → NSHP=Σ S⁷ (topo33)
        //      → NOC=Σ S⁸ (topo34) → NNC=Σ S⁹ (topo35) → NDC=Σ S¹⁰ (topo36)
        //      → NUC=Σ S¹¹ (topo37)
        //    NUC = n·S^11 for S-regular.
        //    Overflow: S^11 ≤ 16129^11 ≈ 4.2×10^45 > u128::MAX → saturating.

        let mut nuc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s11 = s8.saturating_mul(s2).saturating_mul(s);
            nuc_acc = nuc_acc.saturating_add(s11);
        }
        let nuc = nuc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHDC (S-Decic edge-sum) and NTSO (S-Tenth Sombor).
        //
        //    NHDC(G) = Σ_{uv∈E} (S_u+S_v)^10  (exact u128→u64; S-decic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHOC=Σ(S+S)⁸ (topo35)
        //      → NHNC=Σ(S+S)⁹ (topo36) → NHDC=Σ(S+S)¹⁰ (topo37)
        //    NHDC = |E|·(2S)^10 = 1024|E|S^10 for S-regular.
        //    Overflow per edge: (2×16129)^10 ≈ 5.6×10^44 > u128::MAX → saturating.
        //
        //    NTSO(G) = Σ_{uv∈E} (S_u²+S_v²)^5  (exact u128→u64; S-Tenth Sombor α=10)
        //    S-variant generalised Sombor SO^α with α=10: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37).
        //    NTSO = |E|·(2S²)^5 = 32|E|S^10 for S-regular.
        //    Overflow per edge: (2×16129²)^5 ≈ 3.8×10^43 > u128::MAX → saturating.

        let mut nhdc_acc: u128 = 0;
        let mut ntso_acc: u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb   = sv[b] as u128;
                    // NHDC: (S_a + S_b)^10 = ((S_a+S_b)^8) × (S_a+S_b)^2
                    let ss   = sa + sb;
                    let ss2  = ss * ss;
                    let ss4  = ss2 * ss2;
                    let ss8  = ss4.saturating_mul(ss4);
                    let ss10 = ss8.saturating_mul(ss2);
                    nhdc_acc = nhdc_acc.saturating_add(ss10);
                    // NTSO: (S_a² + S_b²)^5 = ((S_a²+S_b²)^4) × (S_a²+S_b²)
                    let s2s  = sa * sa + sb * sb;
                    let s2s2 = s2s * s2s;
                    let s2s4 = s2s2.saturating_mul(s2s2);
                    let s2s5 = s2s4.saturating_mul(s2s);
                    ntso_acc = ntso_acc.saturating_add(s2s5);
                }
            }
        }
        let nhdc = nhdc_acc.min(u64::MAX as u128) as u64;
        let ntso = ntso_acc.min(u64::MAX as u128) as u64;

        (nuc, nhdc, ntso, edge_count, nc)
    }

    pub fn graph_topo_indices38_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NDoC (S-Dodecic vertex sum = Σ_v S(v)^12).
        //
        //    NDoC(G) = Σ_v S(v)^12  (exact u128→u64; S-dodecic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → NF=Σ S³ (topo22) → NVQ=Σ S⁴ (topo30)
        //      → NPS=Σ S⁵ (topo31) → NSH=Σ S⁶ (topo32) → NSHP=Σ S⁷ (topo33)
        //      → NOC=Σ S⁸ (topo34) → NNC=Σ S⁹ (topo35) → NDC=Σ S¹⁰ (topo36)
        //      → NUC=Σ S¹¹ (topo37) → NDoC=Σ S¹² (topo38)
        //    NDoC = n·S^12 for S-regular.
        //    Overflow: S^12 ≤ 16129^12 ≈ 3.8×10^49 > u128::MAX → saturating.

        let mut ndoc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s12 = s8.saturating_mul(s4);
            ndoc_acc = ndoc_acc.saturating_add(s12);
        }
        let ndoc = ndoc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHUC (S-Undecic edge-sum) and NDSO (S-Duodecic Sombor).
        //
        //    NHUC(G) = Σ_{uv∈E} (S_u+S_v)^11  (exact u128→u64; S-undecic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHDC=Σ(S+S)¹⁰ (topo37)
        //      → NHUC=Σ(S+S)¹¹ (topo38)
        //    NHUC = |E|·(2S)^11 = 2048|E|S^11 for S-regular.
        //    Overflow per edge: (2×16129)^11 ≈ 9.0×10^48 > u128::MAX → saturating.
        //
        //    NDSO(G) = Σ_{uv∈E} (S_u²+S_v²)^6  (exact u128→u64; S-Duodecic Sombor α=12)
        //    S-variant generalised Sombor SO^α with α=12: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37), NDSO(α=12,topo38).
        //    NDSO = |E|·(2S²)^6 = 64|E|S^12 for S-regular.
        //    Overflow per edge: (2×16129²)^6 ≈ 6.1×10^52 > u128::MAX → saturating.

        let mut nhuc_acc: u128 = 0;
        let mut ndso_acc: u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb   = sv[b] as u128;
                    // NHUC: (S_a + S_b)^11 = ((S_a+S_b)^8) × (S_a+S_b)^2 × (S_a+S_b)
                    let ss   = sa + sb;
                    let ss2  = ss * ss;
                    let ss4  = ss2 * ss2;
                    let ss8  = ss4.saturating_mul(ss4);
                    let ss11 = ss8.saturating_mul(ss2).saturating_mul(ss);
                    nhuc_acc = nhuc_acc.saturating_add(ss11);
                    // NDSO: (S_a² + S_b²)^6 = ((S_a²+S_b²)^4) × (S_a²+S_b²)^2
                    let s2s  = sa * sa + sb * sb;
                    let s2s2 = s2s * s2s;
                    let s2s4 = s2s2.saturating_mul(s2s2);
                    let s2s6 = s2s4.saturating_mul(s2s2);
                    ndso_acc = ndso_acc.saturating_add(s2s6);
                }
            }
        }
        let nhuc = nhuc_acc.min(u64::MAX as u128) as u64;
        let ndso = ndso_acc.min(u64::MAX as u128) as u64;

        (ndoc, nhuc, ndso, edge_count, nc)
    }

    pub fn graph_topo_indices39_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NTC (S-Tridecic vertex sum = Σ_v S(v)^13).
        //
        //    NTC(G) = Σ_v S(v)^13  (exact u128→u64; S-tridecic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → NF=Σ S³ (topo22) → NVQ=Σ S⁴ (topo30)
        //      → NPS=Σ S⁵ (topo31) → NSH=Σ S⁶ (topo32) → NSHP=Σ S⁷ (topo33)
        //      → NOC=Σ S⁸ (topo34) → NNC=Σ S⁹ (topo35) → NDC=Σ S¹⁰ (topo36)
        //      → NUC=Σ S¹¹ (topo37) → NDoC=Σ S¹² (topo38) → NTC=Σ S¹³ (topo39)
        //    NTC = n·S^13 for S-regular.
        //    Overflow: S^13 ≤ 16129^13 ≈ 6.1×10^53 > u128::MAX → saturating.

        let mut ntc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s13 = s8.saturating_mul(s4).saturating_mul(s);
            ntc_acc = ntc_acc.saturating_add(s13);
        }
        let ntc = ntc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHDOC (S-Dodecic edge-sum) and NESO (S-Tetradecic Sombor).
        //
        //    NHDOC(G) = Σ_{uv∈E} (S_u+S_v)^12  (exact u128→u64; S-dodecic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHUC=Σ(S+S)¹¹ (topo38)
        //      → NHDOC=Σ(S+S)¹² (topo39)
        //    NHDOC = |E|·(2S)^12 = 4096|E|S^12 for S-regular.
        //    Overflow per edge: (2×16129)^12 ≈ 2.9×10^52 > u128::MAX → saturating.
        //
        //    NESO(G) = Σ_{uv∈E} (S_u²+S_v²)^7  (exact u128→u64; S-Tetradecic Sombor α=14)
        //    S-variant generalised Sombor SO^α with α=14: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39).
        //    NESO = |E|·(2S²)^7 = 128|E|S^14 for S-regular.
        //    Overflow per edge: (2×16129²)^7 ≈ 2.7×10^61 > u128::MAX → saturating.

        let mut nhdoc_acc: u128 = 0;
        let mut neso_acc:  u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb   = sv[b] as u128;
                    // NHDOC: (S_a + S_b)^12 = ss^8 × ss^4
                    let ss   = sa + sb;
                    let ss2  = ss * ss;
                    let ss4  = ss2 * ss2;
                    let ss8  = ss4.saturating_mul(ss4);
                    let ss12 = ss8.saturating_mul(ss4);
                    nhdoc_acc = nhdoc_acc.saturating_add(ss12);
                    // NESO: (S_a² + S_b²)^7 = s2s^4 × s2s^2 × s2s
                    let s2s  = sa * sa + sb * sb;
                    let s2s2 = s2s * s2s;
                    let s2s4 = s2s2.saturating_mul(s2s2);
                    let s2s7 = s2s4.saturating_mul(s2s2).saturating_mul(s2s);
                    neso_acc = neso_acc.saturating_add(s2s7);
                }
            }
        }
        let nhdoc = nhdoc_acc.min(u64::MAX as u128) as u64;
        let neso  = neso_acc.min(u64::MAX as u128) as u64;

        (ntc, nhdoc, neso, edge_count, nc)
    }

    pub fn graph_topo_indices40_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NQTC (S-Tetradecic vertex sum = Σ_v S(v)^14).
        //
        //    NQTC(G) = Σ_v S(v)^14  (exact u128→u64; S-Tetradecic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → NF=Σ S³ (topo22) → NVQ=Σ S⁴ (topo30)
        //      → NPS=Σ S⁵ (topo31) → NSH=Σ S⁶ (topo32) → NSHP=Σ S⁷ (topo33)
        //      → NOC=Σ S⁸ (topo34) → NNC=Σ S⁹ (topo35) → NDC=Σ S¹⁰ (topo36)
        //      → NUC=Σ S¹¹ (topo37) → NDoC=Σ S¹² (topo38) → NTC=Σ S¹³ (topo39)
        //      → NQTC=Σ S¹⁴ (topo40)
        //    NQTC = n·S^14 for S-regular.
        //    Overflow: S^14 ≤ 16129^14 → saturating u128 accumulator, clamp to u64::MAX.

        let mut nqtc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s14 = s8.saturating_mul(s4).saturating_mul(s2);
            nqtc_acc = nqtc_acc.saturating_add(s14);
        }
        let nqtc = nqtc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHTC (S-Tridecic edge-sum) and NGSO (S-Hexadecic Sombor).
        //
        //    NHTC(G) = Σ_{uv∈E} (S_u+S_v)^13  (exact u128→u64; S-Tridecic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHDOC=Σ(S+S)¹² (topo39)
        //      → NHTC=Σ(S+S)¹³ (topo40)
        //    NHTC = |E|·(2S)^13 = 8192|E|S^13 for S-regular.
        //    Overflow per edge: (2×16129)^13 → saturating u128 accumulator.
        //
        //    NGSO(G) = Σ_{uv∈E} (S_u²+S_v²)^8  (exact u128→u64; S-Hexadecic Sombor α=16)
        //    S-variant generalised Sombor SO^α with α=16: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40).
        //    NGSO = |E|·(2S²)^8 = 256|E|S^16 for S-regular.
        //    Overflow per edge: (2×16129²)^8 → saturating u128 accumulator.

        let mut nhtc_acc: u128 = 0;
        let mut ngso_acc: u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb   = sv[b] as u128;
                    // NHTC: (S_a + S_b)^13 = ss^8 × ss^4 × ss
                    let ss   = sa + sb;
                    let ss2  = ss * ss;
                    let ss4  = ss2 * ss2;
                    let ss8  = ss4.saturating_mul(ss4);
                    let ss13 = ss8.saturating_mul(ss4).saturating_mul(ss);
                    nhtc_acc = nhtc_acc.saturating_add(ss13);
                    // NGSO: (S_a² + S_b²)^8 = s2s^4 × s2s^4
                    let s2s  = sa * sa + sb * sb;
                    let s2s2 = s2s * s2s;
                    let s2s4 = s2s2.saturating_mul(s2s2);
                    let s2s8 = s2s4.saturating_mul(s2s4);
                    ngso_acc = ngso_acc.saturating_add(s2s8);
                }
            }
        }
        let nhtc = nhtc_acc.min(u64::MAX as u128) as u64;
        let ngso = ngso_acc.min(u64::MAX as u128) as u64;

        (nqtc, nhtc, ngso, edge_count, nc)
    }

    pub fn graph_topo_indices41_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NPTC (S-Pentadecic vertex sum = Σ_v S(v)^15).
        //
        //    NPTC(G) = Σ_v S(v)^15  (exact u128→u64; S-Pentadecic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → NF=Σ S³ (topo22) → NVQ=Σ S⁴ (topo30)
        //      → NPS=Σ S⁵ (topo31) → NSH=Σ S⁶ (topo32) → NSHP=Σ S⁷ (topo33)
        //      → NOC=Σ S⁸ (topo34) → NNC=Σ S⁹ (topo35) → NDC=Σ S¹⁰ (topo36)
        //      → NUC=Σ S¹¹ (topo37) → NDoC=Σ S¹² (topo38) → NTC=Σ S¹³ (topo39)
        //      → NQTC=Σ S¹⁴ (topo40) → NPTC=Σ S¹⁵ (topo41)
        //    NPTC = n·S^15 for S-regular.
        //    Overflow: S^15 ≤ 16129^15 → saturating u128 accumulator, clamp to u64::MAX.

        let mut nptc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s15 = s8.saturating_mul(s4).saturating_mul(s2).saturating_mul(s);
            nptc_acc = nptc_acc.saturating_add(s15);
        }
        let nptc = nptc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHQTC (S-Tetradecic edge-sum) and NIOSO (S-Octadecic Sombor).
        //
        //    NHQTC(G) = Σ_{uv∈E} (S_u+S_v)^14  (exact u128→u64; S-Tetradecic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHTC=Σ(S+S)¹³ (topo40)
        //      → NHQTC=Σ(S+S)¹⁴ (topo41)
        //    NHQTC = |E|·(2S)^14 = 16384|E|S^14 for S-regular.
        //    Overflow per edge: (2×16129)^14 → saturating u128 accumulator.
        //
        //    NIOSO(G) = Σ_{uv∈E} (S_u²+S_v²)^9  (exact u128→u64; S-Octadecic Sombor α=18)
        //    S-variant generalised Sombor SO^α with α=18: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40), NIOSO(α=18,topo41).
        //    NIOSO = |E|·(2S²)^9 = 512|E|S^18 for S-regular.
        //    Overflow per edge: (2×16129²)^9 → saturating u128 accumulator.

        let mut nhqtc_acc: u128 = 0;
        let mut nioso_acc: u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb   = sv[b] as u128;
                    // NHQTC: (S_a + S_b)^14 = ss^8 × ss^4 × ss^2
                    let ss   = sa + sb;
                    let ss2  = ss * ss;
                    let ss4  = ss2 * ss2;
                    let ss8  = ss4.saturating_mul(ss4);
                    let ss14 = ss8.saturating_mul(ss4).saturating_mul(ss2);
                    nhqtc_acc = nhqtc_acc.saturating_add(ss14);
                    // NIOSO: (S_a² + S_b²)^9 = s2s^8 × s2s
                    let s2s  = sa * sa + sb * sb;
                    let s2s2 = s2s * s2s;
                    let s2s4 = s2s2.saturating_mul(s2s2);
                    let s2s8 = s2s4.saturating_mul(s2s4);
                    let s2s9 = s2s8.saturating_mul(s2s);
                    nioso_acc = nioso_acc.saturating_add(s2s9);
                }
            }
        }
        let nhqtc = nhqtc_acc.min(u64::MAX as u128) as u64;
        let nioso = nioso_acc.min(u64::MAX as u128) as u64;

        (nptc, nhqtc, nioso, edge_count, nc)
    }

    pub fn graph_topo_indices42_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NSTC (S-Hexadecic vertex sum = Σ_v S(v)^16).
        //
        //    NSTC(G) = Σ_v S(v)^16  (exact u128→u64; S-Hexadecic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NPTC=Σ S¹⁵ (topo41) → NSTC=Σ S¹⁶ (topo42)
        //    NSTC = n·S^16 for S-regular.
        //    Overflow: S^16 ≤ 16129^16 → saturating u128 accumulator, clamp to u64::MAX.

        let mut nstc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            nstc_acc = nstc_acc.saturating_add(s16);
        }
        let nstc = nstc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHPTC (S-Pentadecic edge-sum) and NJSO (S-Eicosic Sombor).
        //
        //    NHPTC(G) = Σ_{uv∈E} (S_u+S_v)^15  (exact u128→u64; S-Pentadecic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHQTC=Σ(S+S)¹⁴ (topo41)
        //      → NHPTC=Σ(S+S)¹⁵ (topo42)
        //    NHPTC = |E|·(2S)^15 = 32768|E|·S^15 for S-regular.
        //    Overflow per edge: (2×16129)^15 → saturating u128 accumulator.
        //
        //    NJSO(G) = Σ_{uv∈E} (S_u²+S_v²)^10  (exact u128→u64; S-Eicosic Sombor α=20)
        //    S-variant generalised Sombor SO^α with α=20: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40),
        //    NIOSO(α=18,topo41), NJSO(α=20,topo42).
        //    NJSO = |E|·(2S²)^10 = 1024|E|·S^20 for S-regular.
        //    Overflow per edge: (2×16129²)^10 → saturating u128 accumulator.

        let mut nhptc_acc: u128 = 0;
        let mut njso_acc:  u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb   = sv[b] as u128;
                    // NHPTC: (S_a + S_b)^15 = ss^8 × ss^4 × ss^2 × ss
                    let ss   = sa + sb;
                    let ss2  = ss * ss;
                    let ss4  = ss2 * ss2;
                    let ss8  = ss4.saturating_mul(ss4);
                    let ss15 = ss8.saturating_mul(ss4).saturating_mul(ss2).saturating_mul(ss);
                    nhptc_acc = nhptc_acc.saturating_add(ss15);
                    // NJSO: (S_a² + S_b²)^10 = s2s^8 × s2s^2
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s10 = s2s8.saturating_mul(s2s2);
                    njso_acc = njso_acc.saturating_add(s2s10);
                }
            }
        }
        let nhptc = nhptc_acc.min(u64::MAX as u128) as u64;
        let njso  = njso_acc.min(u64::MAX as u128) as u64;

        (nstc, nhptc, njso, edge_count, nc)
    }

    pub fn graph_topo_indices43_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEPTC (S-Heptadecic vertex sum = Σ_v S(v)^17).
        //
        //    NHEPTC(G) = Σ_v S(v)^17  (exact u128→u64; S-Heptadecic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NSTC=Σ S¹⁶ (topo42) → NHEPTC=Σ S¹⁷ (topo43)
        //    NHEPTC = n·S^17 for S-regular.
        //    Overflow: S^17 ≤ 16129^17 → saturating u128 accumulator, clamp to u64::MAX.

        let mut nheptc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s17 = s16.saturating_mul(s);
            nheptc_acc = nheptc_acc.saturating_add(s17);
        }
        let nheptc = nheptc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHSTC (S-Hexadecic edge-sum) and NKSO (S-Docosic Sombor).
        //
        //    NHSTC(G) = Σ_{uv∈E} (S_u+S_v)^16  (exact u128→u64; S-Hexadecic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHPTC=Σ(S+S)¹⁵ (topo42)
        //      → NHSTC=Σ(S+S)¹⁶ (topo43)
        //    NHSTC = |E|·(2S)^16 = 65536|E|·S^16 for S-regular.
        //    Overflow per edge: (2×16129)^16 → saturating u128 accumulator.
        //
        //    NKSO(G) = Σ_{uv∈E} (S_u²+S_v²)^11  (exact u128→u64; S-Docosic Sombor α=22)
        //    S-variant generalised Sombor SO^α with α=22: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40),
        //    NIOSO(α=18,topo41), NJSO(α=20,topo42), NKSO(α=22,topo43) — exact, no isqrt.
        //    NKSO = |E|·(2S²)^11 = 2048|E|·S^22 for S-regular.
        //    Overflow per edge: (2×16129²)^11 → saturating u128 accumulator.

        let mut nhstc_acc: u128 = 0;
        let mut nkso_acc:  u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb   = sv[b] as u128;
                    // NHSTC: (S_a + S_b)^16 = ss^8 × ss^8
                    let ss   = sa + sb;
                    let ss2  = ss * ss;
                    let ss4  = ss2 * ss2;
                    let ss8  = ss4.saturating_mul(ss4);
                    let ss16 = ss8.saturating_mul(ss8);
                    nhstc_acc = nhstc_acc.saturating_add(ss16);
                    // NKSO: (S_a² + S_b²)^11 = s2s^8 × s2s^2 × s2s
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s11 = s2s8.saturating_mul(s2s2).saturating_mul(s2s);
                    nkso_acc = nkso_acc.saturating_add(s2s11);
                }
            }
        }
        let nhstc = nhstc_acc.min(u64::MAX as u128) as u64;
        let nkso  = nkso_acc.min(u64::MAX as u128) as u64;

        (nheptc, nhstc, nkso, edge_count, nc)
    }

    pub fn graph_topo_indices44_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NOCTC (S-Octadecic vertex sum = Σ_v S(v)^18).
        //
        //    NOCTC(G) = Σ_v S(v)^18  (exact u128→u64; S-Octadecic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NHEPTC=Σ S¹⁷ (topo43) → NOCTC=Σ S¹⁸ (topo44)
        //    NOCTC = n·S^18 for S-regular.
        //    Overflow: S^18 ≤ 16129^18 → saturating u128 accumulator, clamp to u64::MAX.

        let mut noctc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s18 = s16.saturating_mul(s2);
            noctc_acc = noctc_acc.saturating_add(s18);
        }
        let noctc = noctc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHOCTC (S-Heptadecic edge-sum) and NLSO (S-Tetracosic Sombor).
        //
        //    NHOCTC(G) = Σ_{uv∈E} (S_u+S_v)^17  (exact u128→u64; S-Heptadecic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHSTC=Σ(S+S)¹⁶ (topo43)
        //      → NHOCTC=Σ(S+S)¹⁷ (topo44)
        //    NHOCTC = |E|·(2S)^17 = 131072|E|·S^17 for S-regular.
        //    Overflow per edge: (2×16129)^17 → saturating u128 accumulator.
        //
        //    NLSO(G) = Σ_{uv∈E} (S_u²+S_v²)^12  (exact u128→u64; S-Tetracosic Sombor α=24)
        //    S-variant generalised Sombor SO^α with α=24: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40),
        //    NIOSO(α=18,topo41), NJSO(α=20,topo42), NKSO(α=22,topo43),
        //    NLSO(α=24,topo44) — exact, no isqrt.
        //    NLSO = |E|·(2S²)^12 = 4096|E|·S^24 for S-regular.
        //    Overflow per edge: (2×16129²)^12 → saturating u128 accumulator.

        let mut nhoctc_acc: u128 = 0;
        let mut nlso_acc:   u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb   = sv[b] as u128;
                    // NHOCTC: (S_a + S_b)^17 = ss^16 × ss
                    let ss   = sa + sb;
                    let ss2  = ss * ss;
                    let ss4  = ss2 * ss2;
                    let ss8  = ss4.saturating_mul(ss4);
                    let ss16 = ss8.saturating_mul(ss8);
                    let ss17 = ss16.saturating_mul(ss);
                    nhoctc_acc = nhoctc_acc.saturating_add(ss17);
                    // NLSO: (S_a² + S_b²)^12 = s2s^8 × s2s^4
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s12 = s2s8.saturating_mul(s2s4);
                    nlso_acc = nlso_acc.saturating_add(s2s12);
                }
            }
        }
        let nhoctc = nhoctc_acc.min(u64::MAX as u128) as u64;
        let nlso   = nlso_acc.min(u64::MAX as u128) as u64;

        (noctc, nhoctc, nlso, edge_count, nc)
    }

    pub fn graph_topo_indices45_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NNONTC (S-Nonadecic vertex sum = Σ_v S(v)^19).
        //
        //    NNONTC(G) = Σ_v S(v)^19  (exact u128→u64; S-Nonadecic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NOCTC=Σ S¹⁸ (topo44) → NNONTC=Σ S¹⁹ (topo45)
        //    NNONTC = n·S^19 for S-regular.
        //    Overflow: S^19 ≤ 16129^19 → saturating u128 accumulator, clamp to u64::MAX.

        let mut nnontc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s3  = s2 * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s19 = s16.saturating_mul(s3);
            nnontc_acc = nnontc_acc.saturating_add(s19);
        }
        let nnontc = nnontc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHNONTC (S-Octadecic edge-sum) and NMSO (S-Hexacosic Sombor).
        //
        //    NHNONTC(G) = Σ_{uv∈E} (S_u+S_v)^18  (exact u128→u64; S-Octadecic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHOCTC=Σ(S+S)¹⁷ (topo44)
        //      → NHNONTC=Σ(S+S)¹⁸ (topo45)
        //    NHNONTC = |E|·(2S)^18 = 262144|E|·S^18 for S-regular.
        //    Overflow per edge: (2×16129)^18 → saturating u128 accumulator.
        //
        //    NMSO(G) = Σ_{uv∈E} (S_u²+S_v²)^13  (exact u128→u64; S-Hexacosic Sombor α=26)
        //    S-variant generalised Sombor SO^α with α=26: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40),
        //    NIOSO(α=18,topo41), NJSO(α=20,topo42), NKSO(α=22,topo43),
        //    NLSO(α=24,topo44), NMSO(α=26,topo45) — exact, no isqrt.
        //    NMSO = |E|·(2S²)^13 = 8192|E|·S^26 for S-regular.
        //    Overflow per edge: (2×16129²)^13 → saturating u128 accumulator.

        let mut nhnontc_acc: u128 = 0;
        let mut nmso_acc:    u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHNONTC: (S_a + S_b)^18 = ss^16 × ss^2
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss18  = ss16.saturating_mul(ss2);
                    nhnontc_acc = nhnontc_acc.saturating_add(ss18);
                    // NMSO: (S_a² + S_b²)^13 = s2s^8 × s2s^4 × s2s
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s13 = s2s8.saturating_mul(s2s4).saturating_mul(s2s);
                    nmso_acc = nmso_acc.saturating_add(s2s13);
                }
            }
        }
        let nhnontc = nhnontc_acc.min(u64::MAX as u128) as u64;
        let nmso    = nmso_acc.min(u64::MAX as u128) as u64;

        (nnontc, nhnontc, nmso, edge_count, nc)
    }

    pub fn graph_topo_indices46_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NEICTC (S-Eicosic vertex sum = Σ_v S(v)^20).
        //
        //    NEICTC(G) = Σ_v S(v)^20  (exact u128→u64; S-Eicosic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NNONTC=Σ S¹⁹ (topo45) → NEICTC=Σ S²⁰ (topo46)
        //    NEICTC = n·S^20 for S-regular.
        //    Overflow: S^20 ≤ 16129^20 → saturating u128 accumulator, clamp to u64::MAX.

        let mut neictc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s20 = s16.saturating_mul(s4);
            neictc_acc = neictc_acc.saturating_add(s20);
        }
        let neictc = neictc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHEICTC (S-Nonadecic edge-sum) and NNSO (S-Octacosic Sombor).
        //
        //    NHEICTC(G) = Σ_{uv∈E} (S_u+S_v)^19  (exact u128→u64; S-Nonadecic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHNONTC=Σ(S+S)¹⁸ (topo45)
        //      → NHEICTC=Σ(S+S)¹⁹ (topo46)
        //    NHEICTC = |E|·(2S)^19 = 524288|E|·S^19 for S-regular.
        //    Overflow per edge: (2×16129)^19 → saturating u128 accumulator.
        //
        //    NNSO(G) = Σ_{uv∈E} (S_u²+S_v²)^14  (exact u128→u64; S-Octacosic Sombor α=28)
        //    S-variant generalised Sombor SO^α with α=28: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40),
        //    NIOSO(α=18,topo41), NJSO(α=20,topo42), NKSO(α=22,topo43),
        //    NLSO(α=24,topo44), NMSO(α=26,topo45), NNSO(α=28,topo46) — exact, no isqrt.
        //    NNSO = |E|·(2S²)^14 = 16384|E|·S^28 for S-regular.
        //    Overflow per edge: (2×16129²)^14 → saturating u128 accumulator.

        let mut nheictc_acc: u128 = 0;
        let mut nnso_acc:    u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHEICTC: (S_a + S_b)^19 = ss^16 × ss^2 × ss
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss19  = ss16.saturating_mul(ss2).saturating_mul(ss);
                    nheictc_acc = nheictc_acc.saturating_add(ss19);
                    // NNSO: (S_a² + S_b²)^14 = s2s^8 × s2s^4 × s2s^2
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s14 = s2s8.saturating_mul(s2s4).saturating_mul(s2s2);
                    nnso_acc = nnso_acc.saturating_add(s2s14);
                }
            }
        }
        let nheictc = nheictc_acc.min(u64::MAX as u128) as u64;
        let nnso    = nnso_acc.min(u64::MAX as u128) as u64;

        (neictc, nheictc, nnso, edge_count, nc)
    }

    pub fn graph_topo_indices47_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHENTC (S-Heneicosic vertex sum = Σ_v S(v)^21).
        //
        //    NHENTC(G) = Σ_v S(v)^21  (exact u128→u64; S-Heneicosic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NEICTC=Σ S²⁰ (topo46) → NHENTC=Σ S²¹ (topo47)
        //    NHENTC = n·S^21 for S-regular.
        //    Overflow: S^21 ≤ 16129^21 → saturating u128 accumulator, clamp to u64::MAX.

        let mut nhentc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s21 = s16.saturating_mul(s4).saturating_mul(s);
            nhentc_acc = nhentc_acc.saturating_add(s21);
        }
        let nhentc = nhentc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHENTC (S-Eicosic edge-sum) and NPSO (S-Triacontyl Sombor).
        //
        //    NHHENTC(G) = Σ_{uv∈E} (S_u+S_v)^20  (exact u128→u64; S-Eicosic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHEICTC=Σ(S+S)¹⁹ (topo46)
        //      → NHHENTC=Σ(S+S)²⁰ (topo47)
        //    NHHENTC = |E|·(2S)^20 = 1048576|E|·S^20 for S-regular.
        //    Overflow per edge: (2×16129)^20 → saturating u128 accumulator.
        //
        //    NPSO(G) = Σ_{uv∈E} (S_u²+S_v²)^15  (exact u128→u64; S-Triacontyl Sombor α=30)
        //    S-variant generalised Sombor SO^α with α=30: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40),
        //    NIOSO(α=18,topo41), NJSO(α=20,topo42), NKSO(α=22,topo43),
        //    NLSO(α=24,topo44), NMSO(α=26,topo45), NNSO(α=28,topo46),
        //    NPSO(α=30,topo47) — exact, no isqrt. (O skipped: NOSO=α=8 already taken)
        //    NPSO = |E|·(2S²)^15 = 32768|E|·S^30 for S-regular.
        //    Overflow per edge: (2×16129²)^15 → saturating u128 accumulator.

        let mut nhhentc_acc: u128 = 0;
        let mut npso_acc:    u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHHENTC: (S_a + S_b)^20 = ss^16 × ss^4
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss20   = ss16.saturating_mul(ss4);
                    nhhentc_acc = nhhentc_acc.saturating_add(ss20);
                    // NPSO: (S_a² + S_b²)^15 = s2s^8 × s2s^4 × s2s^2 × s2s
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s15  = s2s8.saturating_mul(s2s4).saturating_mul(s2s2).saturating_mul(s2s);
                    npso_acc = npso_acc.saturating_add(s2s15);
                }
            }
        }
        let nhhentc = nhhentc_acc.min(u64::MAX as u128) as u64;
        let npso    = npso_acc.min(u64::MAX as u128) as u64;

        (nhentc, nhhentc, npso, edge_count, nc)
    }

    pub fn graph_topo_indices48_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NDOCTC (S-Docosic vertex sum = Σ_v S(v)^22).
        //
        //    NDOCTC(G) = Σ_v S(v)^22  (exact u128→u64; S-Docosic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NHENTC=Σ S²¹ (topo47) → NDOCTC=Σ S²² (topo48)
        //    NDOCTC = n·S^22 for S-regular.
        //    Overflow: S^22 ≤ 16129^22 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^22 = s^16 × s^4 × s^2.

        let mut ndoctc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s22 = s16.saturating_mul(s4).saturating_mul(s2);
            ndoctc_acc = ndoctc_acc.saturating_add(s22);
        }
        let ndoctc = ndoctc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHDOCTC (S-Heneicosic edge-sum) and NQSO (S-Dotriacontyl Sombor).
        //
        //    NHDOCTC(G) = Σ_{uv∈E} (S_u+S_v)^21  (exact u128→u64; S-Heneicosic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHHENTC=Σ(S+S)²⁰ (topo47)
        //      → NHDOCTC=Σ(S+S)²¹ (topo48)
        //    NHDOCTC = |E|·(2S)^21 = 2097152|E|·S^21 for S-regular.
        //    Overflow per edge: (2×16129)^21 → saturating u128 accumulator.
        //    Implementation: ss^21 = ss^16 × ss^4 × ss.
        //
        //    NQSO(G) = Σ_{uv∈E} (S_u²+S_v²)^16  (exact u128→u64; S-Dotriacontyl Sombor α=32)
        //    S-variant generalised Sombor SO^α with α=32: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40),
        //    NIOSO(α=18,topo41), NJSO(α=20,topo42), NKSO(α=22,topo43),
        //    NLSO(α=24,topo44), NMSO(α=26,topo45), NNSO(α=28,topo46),
        //    NPSO(α=30,topo47), NQSO(α=32,topo48) — exact, no isqrt.
        //    (Q used: O=α=8 taken; P=α=30 taken; Q follows in sequence)
        //    NQSO = |E|·(2S²)^16 = 65536|E|·S^32 for S-regular.
        //    Overflow per edge: (2×16129²)^16 → saturating u128 accumulator.
        //    Implementation: s2s^16 = s2s^8 × s2s^8.

        let mut nhdoctc_acc: u128 = 0;
        let mut nqso_acc:    u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHDOCTC: (S_a + S_b)^21 = ss^16 × ss^4 × ss
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss21   = ss16.saturating_mul(ss4).saturating_mul(ss);
                    nhdoctc_acc = nhdoctc_acc.saturating_add(ss21);
                    // NQSO: (S_a² + S_b²)^16 = s2s^8 × s2s^8
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    nqso_acc = nqso_acc.saturating_add(s2s16);
                }
            }
        }
        let nhdoctc = nhdoctc_acc.min(u64::MAX as u128) as u64;
        let nqso    = nqso_acc.min(u64::MAX as u128) as u64;

        (ndoctc, nhdoctc, nqso, edge_count, nc)
    }

    pub fn graph_topo_indices49_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NTRICTC (S-Tricosic vertex sum = Σ_v S(v)^23).
        //
        //    NTRICTC(G) = Σ_v S(v)^23  (exact u128→u64; S-Tricosic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NDOCTC=Σ S²² (topo48) → NTRICTC=Σ S²³ (topo49)
        //    NTRICTC = n·S^23 for S-regular.
        //    Overflow: S^23 ≤ 16129^23 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^23 = s^16 × s^4 × s^2 × s.

        let mut ntrictc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s23 = s16.saturating_mul(s4).saturating_mul(s2).saturating_mul(s);
            ntrictc_acc = ntrictc_acc.saturating_add(s23);
        }
        let ntrictc = ntrictc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHTRICTC (S-Docosic edge-sum) and NRSO (S-Tetratriacontyl Sombor).
        //
        //    NHTRICTC(G) = Σ_{uv∈E} (S_u+S_v)^22  (exact u128→u64; S-Docosic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHDOCTC=Σ(S+S)²¹ (topo48)
        //      → NHTRICTC=Σ(S+S)²² (topo49)
        //    NHTRICTC = |E|·(2S)^22 = 4194304|E|·S^22 for S-regular.
        //    Overflow per edge: (2×16129)^22 → saturating u128 accumulator.
        //    Implementation: ss^22 = ss^16 × ss^4 × ss^2.
        //
        //    NRSO(G) = Σ_{uv∈E} (S_u²+S_v²)^17  (exact u128→u64; S-Tetratriacontyl Sombor α=34)
        //    S-variant generalised Sombor SO^α with α=34: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40),
        //    NIOSO(α=18,topo41), NJSO(α=20,topo42), NKSO(α=22,topo43),
        //    NLSO(α=24,topo44), NMSO(α=26,topo45), NNSO(α=28,topo46),
        //    NPSO(α=30,topo47), NQSO(α=32,topo48), NRSO(α=34,topo49) — exact, no isqrt.
        //    (R used: O=α=8 taken; P=α=30 taken; Q=α=32 taken; R follows in sequence)
        //    NRSO = |E|·(2S²)^17 = 131072|E|·S^34 for S-regular.
        //    Overflow per edge: (2×16129²)^17 → saturating u128 accumulator.
        //    Implementation: s2s^17 = s2s^8 × s2s^8 × s2s.

        let mut nhtrictc_acc: u128 = 0;
        let mut nrso_acc:     u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHTRICTC: (S_a + S_b)^22 = ss^16 × ss^4 × ss^2
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss22   = ss16.saturating_mul(ss4).saturating_mul(ss2);
                    nhtrictc_acc = nhtrictc_acc.saturating_add(ss22);
                    // NRSO: (S_a² + S_b²)^17 = s2s^8 × s2s^8 × s2s
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s17  = s2s8.saturating_mul(s2s8).saturating_mul(s2s);
                    nrso_acc = nrso_acc.saturating_add(s2s17);
                }
            }
        }
        let nhtrictc = nhtrictc_acc.min(u64::MAX as u128) as u64;
        let nrso     = nrso_acc.min(u64::MAX as u128) as u64;

        (ntrictc, nhtrictc, nrso, edge_count, nc)
    }

    pub fn graph_topo_indices54_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NOCTATC (S-Octacosic vertex sum = Σ_v S(v)^28).
        //
        //    NOCTATC(G) = Σ_v S(v)^28  (exact u128→u64; S-Octacosic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NHEPTATC=Σ S²⁷ (topo53) → NOCTATC=Σ S²⁸ (topo54)
        //    NOCTATC = n·S^28 for S-regular.
        //    Overflow: S^28 ≤ 16129^28 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^28 = s^16 × s^8 × s^4.

        let mut noctatc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s28 = s16.saturating_mul(s8).saturating_mul(s4);
            noctatc_acc = noctatc_acc.saturating_add(s28);
        }
        let noctatc = noctatc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHOCTATC (S-Heptacosic edge-sum) and NYSO (S-Tetratetracontyl Sombor).
        //
        //    NHOCTATC(G) = Σ_{uv∈E} (S_u+S_v)^27  (exact u128→u64; S-Heptacosic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHHEPTATC=Σ(S+S)²⁶ (topo53)
        //      → NHOCTATC=Σ(S+S)²⁷ (topo54)
        //    NHOCTATC = |E|·(2S)^27 = 134217728|E|·S^27 for S-regular.
        //    Overflow per edge: (2×16129)^27 → saturating u128 accumulator.
        //    Implementation: ss^27 = ss^16 × ss^8 × ss^2 × ss.
        //
        //    NYSO(G) = Σ_{uv∈E} (S_u²+S_v²)^22  (exact u128→u64; S-Tetratetracontyl Sombor α=44)
        //    S-variant generalised Sombor SO^α with α=44: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40),
        //    NIOSO(α=18,topo41), NJSO(α=20,topo42), NKSO(α=22,topo43),
        //    NLSO(α=24,topo44), NMSO(α=26,topo45), NNSO(α=28,topo46),
        //    NPSO(α=30,topo47), NQSO(α=32,topo48), NRSO(α=34,topo49),
        //    NSSO(α=36,topo50), NUSO(α=38,topo51), NVSO(α=40,topo52), NXSO(α=42,topo53),
        //    NYSO(α=44,topo54).
        //    NYSO = |E|·(2S²)^22 = 4194304|E|·S^44 for S-regular.
        //    Overflow per edge: (2×16129²)^22 → saturating u128 accumulator.
        //    Implementation: s2s^22 = s2s^16 × s2s^4 × s2s^2.

        let mut nhoctatc_acc: u128 = 0;
        let mut nyso_acc:     u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHOCTATC: (S_a + S_b)^27 = ss^16 × ss^8 × ss^2 × ss
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss27   = ss16.saturating_mul(ss8).saturating_mul(ss2).saturating_mul(ss);
                    nhoctatc_acc = nhoctatc_acc.saturating_add(ss27);
                    // NYSO: (S_a² + S_b²)^22 = s2s^16 × s2s^4 × s2s^2
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s22  = s2s16.saturating_mul(s2s4).saturating_mul(s2s2);
                    nyso_acc = nyso_acc.saturating_add(s2s22);
                }
            }
        }
        let nhoctatc = nhoctatc_acc.min(u64::MAX as u128) as u64;
        let nyso     = nyso_acc.min(u64::MAX as u128) as u64;

        (noctatc, nhoctatc, nyso, edge_count, nc)
    }

    pub fn graph_topo_indices62_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEXATRIACTC (S-Hexatriacontic vertex sum = Σ_v S(v)^36).
        //
        //    NHEXATRIACTC(G) = Σ_v S(v)^36  (exact u128→u64; S-Hexatriacontic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NPENTTRIACTC=Σ S³⁵ (topo61) → NHEXATRIACTC=Σ S³⁶ (topo62)
        //    NHEXATRIACTC = n·S^36 for S-regular.
        //    Overflow: S^36 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^36 = s32 × s4  (s32 = s16^2 perfect square; s4 = s2^2).

        let mut nhexatriactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s36 = s32.saturating_mul(s4);
            nhexatriactc_acc = nhexatriactc_acc.saturating_add(s36);
        }
        let nhexatriactc = nhexatriactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEXATRIACTC (S-Pentatriacontic edge-sum) and NAESO (S-Hexacontyl Sombor).
        //
        //    NHHEXATRIACTC(G) = Σ_{uv∈E} (S_u+S_v)^35  (exact u128→u64; S-Pentatriacontic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHPENTTRIACTC=Σ(S+S)³⁴ (topo61)
        //      → NHHEXATRIACTC=Σ(S+S)³⁵ (topo62)
        //    NHHEXATRIACTC = |E|·(2S)^35 = 34359738368|E|·S^35 for S-regular.
        //    Overflow per edge: (2×16129)^35 → saturating u128 accumulator.
        //    Implementation: ss^35 = ss32 × ss2 × ss  (ss32 = ss16^2 perfect square).
        //
        //    NAESO(G) = Σ_{uv∈E} (S_u²+S_v²)^30  (exact u128→u64; S-Hexacontyl Sombor α=60)
        //    S-variant generalised Sombor SO^α with α=60: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40),
        //    NIOSO(α=18,topo41), NJSO(α=20,topo42), NKSO(α=22,topo43),
        //    NLSO(α=24,topo44), NMSO(α=26,topo45), NNSO(α=28,topo46),
        //    NPSO(α=30,topo47), NQSO(α=32,topo48), NRSO(α=34,topo49),
        //    NSSO(α=36,topo50), NUSO(α=38,topo51), NVSO(α=40,topo52), NXSO(α=42,topo53),
        //    NYSO(α=44,topo54), NZSO(α=46,topo55), NASO(α=48,topo56), NBSO(α=50,topo57),
        //    NAASO(α=52,topo58), NABSO(α=54,topo59), NACSO(α=56,topo60), NADSO(α=58,topo61),
        //    NAESO(α=60,topo62). (3rd-pass AE.)
        //    NAESO = |E|·(2S²)^30 = 1073741824|E|·S^60 for S-regular.
        //    Overflow per edge: (2×16129²)^30 → saturating u128 accumulator.
        //    Implementation: s2s^30 = s2s16 × s2s8 × s2s4 × s2s2.

        let mut nhhexatriactc_acc: u128 = 0;
        let mut naeso_acc:          u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHHEXATRIACTC: (S_a + S_b)^35 = ss32 × ss2 × ss  (ss32 = ss16^2)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    let ss35   = ss32.saturating_mul(ss2).saturating_mul(ss);
                    nhhexatriactc_acc = nhhexatriactc_acc.saturating_add(ss35);
                    // NAESO: (S_a² + S_b²)^30 = s2s16 × s2s8 × s2s4 × s2s2
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s30  = s2s16.saturating_mul(s2s8).saturating_mul(s2s4).saturating_mul(s2s2);
                    naeso_acc = naeso_acc.saturating_add(s2s30);
                }
            }
        }
        let nhhexatriactc = nhhexatriactc_acc.min(u64::MAX as u128) as u64;
        let naeso         = naeso_acc.min(u64::MAX as u128) as u64;

        (nhexatriactc, nhhexatriactc, naeso, edge_count, nc)
    }

    pub fn graph_topo_indices63_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEPTATRIACTC (S-Heptatriacontic vertex sum = Σ_v S(v)^37).
        //
        //    NHEPTATRIACTC(G) = Σ_v S(v)^37  (exact u128→u64; S-Heptatriacontic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NHEXATRIACTC=Σ S³⁶ (topo62) → NHEPTATRIACTC=Σ S³⁷ (topo63)
        //    NHEPTATRIACTC = n·S^37 for S-regular.
        //    Overflow: S^37 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^37 = s32 × s4 × s  (s32 = s16^2 perfect square; s4 = s2^2).

        let mut nheptatriactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s37 = s32.saturating_mul(s4).saturating_mul(s);
            nheptatriactc_acc = nheptatriactc_acc.saturating_add(s37);
        }
        let nheptatriactc = nheptatriactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEPTATRIACTC (S-Hexatriacontic edge-sum) and NAFSO (S-Hexahexacontyl Sombor).
        //
        //    NHHEPTATRIACTC(G) = Σ_{uv∈E} (S_u+S_v)^36  (exact u128→u64; S-Hexatriacontic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHHEXATRIACTC=Σ(S+S)³⁵ (topo62)
        //      → NHHEPTATRIACTC=Σ(S+S)³⁶ (topo63)
        //    NHHEPTATRIACTC = |E|·(2S)^36 = 68719476736|E|·S^36 for S-regular.
        //    Overflow per edge: (2×16129)^36 → saturating u128 accumulator.
        //    Implementation: ss^36 = ss32 × ss4  (ss32 = ss16^2 perfect square; ss4 = ss2^2).
        //
        //    NAFSO(G) = Σ_{uv∈E} (S_u²+S_v²)^31  (exact u128→u64; S-Hexahexacontyl Sombor α=62)
        //    S-variant generalised Sombor SO^α with α=62: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40),
        //    NIOSO(α=18,topo41), NJSO(α=20,topo42), NKSO(α=22,topo43),
        //    NLSO(α=24,topo44), NMSO(α=26,topo45), NNSO(α=28,topo46),
        //    NPSO(α=30,topo47), NQSO(α=32,topo48), NRSO(α=34,topo49),
        //    NSSO(α=36,topo50), NUSO(α=38,topo51), NVSO(α=40,topo52), NXSO(α=42,topo53),
        //    NYSO(α=44,topo54), NZSO(α=46,topo55), NASO(α=48,topo56), NBSO(α=50,topo57),
        //    NAASO(α=52,topo58), NABSO(α=54,topo59), NACSO(α=56,topo60), NADSO(α=58,topo61),
        //    NAESO(α=60,topo62), NAFSO(α=62,topo63). (3rd-pass AF.)
        //    NAFSO = |E|·(2S²)^31 = 2147483648|E|·S^62 for S-regular.
        //    Overflow per edge: (2×16129²)^31 → saturating u128 accumulator.
        //    Implementation: s2s^31 = s2s16 × s2s8 × s2s4 × s2s2 × s2s.

        let mut nhheptatriactc_acc: u128 = 0;
        let mut nafso_acc:           u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHHEPTATRIACTC: (S_a + S_b)^36 = ss32 × ss4  (ss32 = ss16^2; ss4 = ss2^2)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    let ss36   = ss32.saturating_mul(ss4);
                    nhheptatriactc_acc = nhheptatriactc_acc.saturating_add(ss36);
                    // NAFSO: (S_a² + S_b²)^31 = s2s16 × s2s8 × s2s4 × s2s2 × s2s
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s31  = s2s16.saturating_mul(s2s8).saturating_mul(s2s4).saturating_mul(s2s2).saturating_mul(s2s);
                    nafso_acc = nafso_acc.saturating_add(s2s31);
                }
            }
        }
        let nhheptatriactc = nhheptatriactc_acc.min(u64::MAX as u128) as u64;
        let nafso          = nafso_acc.min(u64::MAX as u128) as u64;

        (nheptatriactc, nhheptatriactc, nafso, edge_count, nc)
    }

    pub fn graph_topo_indices64_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NOCTATRIACTC (S-Octatriacontic vertex sum = Σ_v S(v)^38).
        //
        //    NOCTATRIACTC(G) = Σ_v S(v)^38  (exact u128→u64; S-Octatriacontic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NHEPTATRIACTC=Σ S³⁷ (topo63) → NOCTATRIACTC=Σ S³⁸ (topo64)
        //    NOCTATRIACTC = n·S^38 for S-regular.
        //    Overflow: S^38 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^38 = s32 × s4 × s2  (s32=s16^2 perfect square; s4=s2^2; 38=32+4+2).

        let mut noctatriactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s38 = s32.saturating_mul(s4).saturating_mul(s2);
            noctatriactc_acc = noctatriactc_acc.saturating_add(s38);
        }
        let noctatriactc = noctatriactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHOCTATRIACTC (S-Heptatriacontic edge-sum) and NAGSO (S-Tetrahexacontyl Sombor).
        //
        //    NHOCTATRIACTC(G) = Σ_{uv∈E} (S_u+S_v)^37  (exact u128→u64; S-Heptatriacontic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHHEPTATRIACTC=Σ(S+S)³⁶ (topo63)
        //      → NHOCTATRIACTC=Σ(S+S)³⁷ (topo64)
        //    NHOCTATRIACTC = |E|·(2S)^37 = 137438953472|E|·S^37 for S-regular.
        //    Overflow per edge: (2×16129)^37 → saturating u128 accumulator.
        //    Implementation: ss^37 = ss32 × ss4 × ss  (ss32=ss16^2; ss4=ss2^2; 37=32+4+1).
        //
        //    NAGSO(G) = Σ_{uv∈E} (S_u²+S_v²)^32  (exact u128→u64; S-Tetrahexacontyl Sombor α=64)
        //    S-variant generalised Sombor SO^α with α=64: exact integer (no isqrt).
        //    NSO(α=1), NCSO(α=3), NFSO(α=4), NHSO(α=6), NOSO(α=8), NTSO(α=10),
        //    NDSO(α=12), NESO(α=14), NGSO(α=16), NIOSO(α=18), NJSO(α=20), NKSO(α=22),
        //    NLSO(α=24), NMSO(α=26), NNSO(α=28), NPSO(α=30), NQSO(α=32), NRSO(α=34),
        //    NSSO(α=36), NUSO(α=38), NVSO(α=40), NXSO(α=42), NYSO(α=44), NZSO(α=46),
        //    NASO(α=48), NBSO(α=50), NAASO(α=52), NABSO(α=54), NACSO(α=56), NADSO(α=58),
        //    NAESO(α=60), NAFSO(α=62), NAGSO(α=64). (3rd-pass AG.)
        //    NAGSO = |E|·(2S²)^32 = 4294967296|E|·S^64 for S-regular.
        //    Overflow per edge: (2×16129²)^32 → saturating u128 accumulator.
        //    Implementation: s2s^32 = s2s16 × s2s16  (perfect square; 32=16+16).

        let mut nhoctatriactc_acc: u128 = 0;
        let mut nagso_acc:          u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHOCTATRIACTC: (S_a + S_b)^37 = ss32 × ss4 × ss  (ss32=ss16^2; ss4=ss2^2)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    let ss37   = ss32.saturating_mul(ss4).saturating_mul(ss);
                    nhoctatriactc_acc = nhoctatriactc_acc.saturating_add(ss37);
                    // NAGSO: (S_a² + S_b²)^32 = s2s16 × s2s16  (perfect square; 32=16+16)
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s32  = s2s16.saturating_mul(s2s16);
                    nagso_acc = nagso_acc.saturating_add(s2s32);
                }
            }
        }
        let nhoctatriactc = nhoctatriactc_acc.min(u64::MAX as u128) as u64;
        let nagso         = nagso_acc.min(u64::MAX as u128) as u64;

        (noctatriactc, nhoctatriactc, nagso, edge_count, nc)
    }

    pub fn graph_topo_indices65_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NNONATRIACTC (S-Nonatriacontic vertex sum = Σ_v S(v)^39).
        //
        //    NNONATRIACTC(G) = Σ_v S(v)^39  (exact u128→u64; S-Nonatriacontic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NOCTATRIACTC=Σ S³⁸ (topo64) → NNONATRIACTC=Σ S³⁹ (topo65)
        //    NNONATRIACTC = n·S^39 for S-regular.
        //    Overflow: S^39 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^39 = s32 × s4 × s2 × s  (s32=s16^2; s4=s2^2; 39=32+4+2+1).

        let mut nnonatriactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s39 = s32.saturating_mul(s4).saturating_mul(s2).saturating_mul(s);
            nnonatriactc_acc = nnonatriactc_acc.saturating_add(s39);
        }
        let nnonatriactc = nnonatriactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHNONATRIACTC (S-Octatriacontic edge-sum) and NAHSO (S-Hexahexacontyl Sombor).
        //
        //    NHNONATRIACTC(G) = Σ_{uv∈E} (S_u+S_v)^38  (exact u128→u64; S-Octatriacontic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHOCTATRIACTC=Σ(S+S)³⁷ (topo64)
        //      → NHNONATRIACTC=Σ(S+S)³⁸ (topo65)
        //    NHNONATRIACTC = |E|·(2S)^38 = 274877906944|E|·S^38 for S-regular.
        //    Overflow per edge: (2×16129)^38 → saturating u128 accumulator.
        //    Implementation: ss^38 = ss32 × ss4 × ss2  (ss32=ss16^2; ss4=ss2^2; 38=32+4+2).
        //
        //    NAHSO(G) = Σ_{uv∈E} (S_u²+S_v²)^33  (exact u128→u64; S-Hexahexacontyl Sombor α=66)
        //    S-variant generalised Sombor SO^α with α=66: exact integer (no isqrt).
        //    NSO(α=1), NCSO(α=3), NFSO(α=4), NHSO(α=6), NOSO(α=8), NTSO(α=10),
        //    NDSO(α=12), NESO(α=14), NGSO(α=16), NIOSO(α=18), NJSO(α=20), NKSO(α=22),
        //    NLSO(α=24), NMSO(α=26), NNSO(α=28), NPSO(α=30), NQSO(α=32), NRSO(α=34),
        //    NSSO(α=36), NUSO(α=38), NVSO(α=40), NXSO(α=42), NYSO(α=44), NZSO(α=46),
        //    NASO(α=48), NBSO(α=50), NAASO(α=52), NABSO(α=54), NACSO(α=56), NADSO(α=58),
        //    NAESO(α=60), NAFSO(α=62), NAGSO(α=64), NAHSO(α=66). (3rd-pass AH.)
        //    NAHSO = |E|·(2S²)^33 = 8589934592|E|·S^66 for S-regular.
        //    Overflow per edge: (2×16129²)^33 → saturating u128 accumulator.
        //    Implementation: s2s^33 = s2s32 × s2s  (s2s32=s2s16^2; 33=32+1).

        let mut nhnonatriactc_acc: u128 = 0;
        let mut nahso_acc:          u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHNONATRIACTC: (S_a + S_b)^38 = ss32 × ss4 × ss2  (ss32=ss16^2; ss4=ss2^2)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    let ss38   = ss32.saturating_mul(ss4).saturating_mul(ss2);
                    nhnonatriactc_acc = nhnonatriactc_acc.saturating_add(ss38);
                    // NAHSO: (S_a² + S_b²)^33 = s2s32 × s2s  (s2s32=s2s16^2; 33=32+1)
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s32  = s2s16.saturating_mul(s2s16);
                    let s2s33  = s2s32.saturating_mul(s2s);
                    nahso_acc = nahso_acc.saturating_add(s2s33);
                }
            }
        }
        let nhnonatriactc = nhnonatriactc_acc.min(u64::MAX as u128) as u64;
        let nahso         = nahso_acc.min(u64::MAX as u128) as u64;

        (nnonatriactc, nhnonatriactc, nahso, edge_count, nc)
    }

    pub fn graph_topo_indices66_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NTETRAACTC (S-Tetracontic vertex sum = Σ_v S(v)^40).
        //
        //    NTETRAACTC(G) = Σ_v S(v)^40  (exact u128→u64; S-Tetracontic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NNONATRIACTC=Σ S³⁹ (topo65) → NTETRAACTC=Σ S⁴⁰ (topo66)
        //    NTETRAACTC = n·S^40 for S-regular.
        //    Overflow: S^40 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^40 = s32 × s8  (s32=s16^2; s8=s4^2; 40=32+8).

        let mut ntetraactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s40 = s32.saturating_mul(s8);
            ntetraactc_acc = ntetraactc_acc.saturating_add(s40);
        }
        let ntetraactc = ntetraactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHTETRAACTC (S-Nonatriacontic edge-sum) and NAISO (S-Octahexacontyl Sombor).
        //
        //    NHTETRAACTC(G) = Σ_{uv∈E} (S_u+S_v)^39  (exact u128→u64; S-Nonatriacontic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHNONATRIACTC=Σ(S+S)³⁸ (topo65)
        //      → NHTETRAACTC=Σ(S+S)³⁹ (topo66)
        //    NHTETRAACTC = |E|·(2S)^39 = 549755813888|E|·S^39 for S-regular.
        //    Overflow per edge: (2×16129)^39 → saturating u128 accumulator.
        //    Implementation: ss^39 = ss32 × ss4 × ss2 × ss  (ss32=ss16^2; ss4=ss2^2; 39=32+4+2+1).
        //
        //    NAISO(G) = Σ_{uv∈E} (S_u²+S_v²)^34  (exact u128→u64; S-Octahexacontyl Sombor α=68)
        //    S-variant generalised Sombor SO^α with α=68: exact integer (no isqrt).
        //    NSO(α=1), NCSO(α=3), NFSO(α=4), NHSO(α=6), NOSO(α=8), NTSO(α=10),
        //    NDSO(α=12), NESO(α=14), NGSO(α=16), NIOSO(α=18), NJSO(α=20), NKSO(α=22),
        //    NLSO(α=24), NMSO(α=26), NNSO(α=28), NPSO(α=30), NQSO(α=32), NRSO(α=34),
        //    NSSO(α=36), NUSO(α=38), NVSO(α=40), NXSO(α=42), NYSO(α=44), NZSO(α=46),
        //    NASO(α=48), NBSO(α=50), NAASO(α=52), NABSO(α=54), NACSO(α=56), NADSO(α=58),
        //    NAESO(α=60), NAFSO(α=62), NAGSO(α=64), NAHSO(α=66), NAISO(α=68). (3rd-pass AI.)
        //    NAISO = |E|·(2S²)^34 = 17179869184|E|·S^68 for S-regular.
        //    Overflow per edge: (2×16129²)^34 → saturating u128 accumulator.
        //    Implementation: s2s^34 = s2s32 × s2s2  (s2s32=s2s16^2; 34=32+2).

        let mut nhtetraactc_acc: u128 = 0;
        let mut naiso_acc:        u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHTETRAACTC: (S_a + S_b)^39 = ss32 × ss4 × ss2 × ss  (39=32+4+2+1)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    let ss39   = ss32.saturating_mul(ss4).saturating_mul(ss2).saturating_mul(ss);
                    nhtetraactc_acc = nhtetraactc_acc.saturating_add(ss39);
                    // NAISO: (S_a² + S_b²)^34 = s2s32 × s2s2  (34=32+2)
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s32  = s2s16.saturating_mul(s2s16);
                    let s2s34  = s2s32.saturating_mul(s2s2);
                    naiso_acc = naiso_acc.saturating_add(s2s34);
                }
            }
        }
        let nhtetraactc = nhtetraactc_acc.min(u64::MAX as u128) as u64;
        let naiso       = naiso_acc.min(u64::MAX as u128) as u64;

        (ntetraactc, nhtetraactc, naiso, edge_count, nc)
    }

    pub fn graph_topo_indices67_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHENTETRAACTC (S-Hentetracontic vertex sum = Σ_v S(v)^41).
        //
        //    NHENTETRAACTC(G) = Σ_v S(v)^41  (exact u128→u64; S-Hentetracontic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NTETRAACTC=Σ S⁴⁰ (topo66) → NHENTETRAACTC=Σ S⁴¹ (topo67)
        //    NHENTETRAACTC = n·S^41 for S-regular.
        //    Overflow: S^41 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^41 = s32 × s8 × s  (s32=s16^2; s8=s4^2; 41=32+8+1).

        let mut nhentetraactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s41 = s32.saturating_mul(s8).saturating_mul(s);
            nhentetraactc_acc = nhentetraactc_acc.saturating_add(s41);
        }
        let nhentetraactc = nhentetraactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHENTETRAACTC (S-Tetracontic edge-sum) and NAJSO (S-Tetracontyl Sombor).
        //
        //    NHHENTETRAACTC(G) = Σ_{uv∈E} (S_u+S_v)^40  (exact u128→u64; S-Tetracontic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHTETRAACTC=Σ(S+S)³⁹ (topo66)
        //      → NHHENTETRAACTC=Σ(S+S)⁴⁰ (topo67)
        //    NHHENTETRAACTC = |E|·(2S)^40 = 1099511627776|E|·S^40 for S-regular.
        //    Overflow per edge: (2×16129)^40 → saturating u128 accumulator.
        //    Implementation: ss^40 = ss32 × ss8  (ss32=ss16^2; ss8=ss4^2; 40=32+8, two powers of 2).
        //
        //    NAJSO(G) = Σ_{uv∈E} (S_u²+S_v²)^35  (exact u128→u64; S-Tetracontyl Sombor α=70)
        //    S-variant generalised Sombor SO^α with α=70: exact integer (no isqrt).
        //    NSO(α=1), NCSO(α=3), NFSO(α=4), NHSO(α=6), NOSO(α=8), NTSO(α=10),
        //    NDSO(α=12), NESO(α=14), NGSO(α=16), NIOSO(α=18), NJSO(α=20), NKSO(α=22),
        //    NLSO(α=24), NMSO(α=26), NNSO(α=28), NPSO(α=30), NQSO(α=32), NRSO(α=34),
        //    NSSO(α=36), NUSO(α=38), NVSO(α=40), NXSO(α=42), NYSO(α=44), NZSO(α=46),
        //    NASO(α=48), NBSO(α=50), NAASO(α=52), NABSO(α=54), NACSO(α=56), NADSO(α=58),
        //    NAESO(α=60), NAFSO(α=62), NAGSO(α=64), NAHSO(α=66), NAISO(α=68), NAJSO(α=70). (3rd-pass AJ.)
        //    NAJSO = |E|·(2S²)^35 = 34359738368|E|·S^70 for S-regular.
        //    Overflow per edge: (2×16129²)^35 → saturating u128 accumulator.
        //    Implementation: s2s^35 = s2s32 × s2s2 × s2s  (s2s32=s2s16^2; 35=32+2+1).

        let mut nhhentetraactc_acc: u128 = 0;
        let mut najso_acc:           u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHHENTETRAACTC: (S_a + S_b)^40 = ss32 × ss8  (40=32+8, sum of two powers of 2)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    let ss40   = ss32.saturating_mul(ss8);
                    nhhentetraactc_acc = nhhentetraactc_acc.saturating_add(ss40);
                    // NAJSO: (S_a² + S_b²)^35 = s2s32 × s2s2 × s2s  (35=32+2+1)
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s32  = s2s16.saturating_mul(s2s16);
                    let s2s35  = s2s32.saturating_mul(s2s2).saturating_mul(s2s);
                    najso_acc = najso_acc.saturating_add(s2s35);
                }
            }
        }
        let nhhentetraactc = nhhentetraactc_acc.min(u64::MAX as u128) as u64;
        let najso          = najso_acc.min(u64::MAX as u128) as u64;

        (nhentetraactc, nhhentetraactc, najso, edge_count, nc)
    }

    pub fn graph_topo_indices68_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NDOTETRAACTC (S-Dotetracontic vertex sum = Σ_v S(v)^42).
        //
        //    NDOTETRAACTC(G) = Σ_v S(v)^42  (exact u128→u64; S-Dotetracontic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NHENTETRAACTC=Σ S⁴¹ (topo67) → NDOTETRAACTC=Σ S⁴² (topo68)
        //    NDOTETRAACTC = n·S^42 for S-regular.
        //    Overflow: S^42 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^42 = s32 × s8 × s2  (s32=s16^2; s8=s4^2; s2=s×s; 42=32+8+2).

        let mut ndotetraactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s42 = s32.saturating_mul(s8).saturating_mul(s2);
            ndotetraactc_acc = ndotetraactc_acc.saturating_add(s42);
        }
        let ndotetraactc = ndotetraactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHDOTETRAACTC (S-Hentetracontic edge-sum) and NAKSO (S-Dotetracontyl Sombor).
        //
        //    NHDOTETRAACTC(G) = Σ_{uv∈E} (S_u+S_v)^41  (exact u128→u64; S-Hentetracontic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHHENTETRAACTC=Σ(S+S)⁴⁰ (topo67)
        //      → NHDOTETRAACTC=Σ(S+S)⁴¹ (topo68)
        //    NHDOTETRAACTC = |E|·(2S)^41 = 2199023255552|E|·S^41 for S-regular.
        //    Overflow per edge: (2×16129)^41 → saturating u128 accumulator.
        //    Implementation: ss^41 = ss32 × ss8 × ss  (ss32=ss16^2; ss8=ss4^2; 41=32+8+1).
        //
        //    NAKSO(G) = Σ_{uv∈E} (S_u²+S_v²)^36  (exact u128→u64; S-Dotetracontyl Sombor α=72)
        //    S-variant generalised Sombor SO^α with α=72: exact integer (no isqrt).
        //    NSO(α=1), NCSO(α=3), NFSO(α=4), NHSO(α=6), NOSO(α=8), NTSO(α=10),
        //    NDSO(α=12), NESO(α=14), NGSO(α=16), NIOSO(α=18), NJSO(α=20), NKSO(α=22),
        //    NLSO(α=24), NMSO(α=26), NNSO(α=28), NPSO(α=30), NQSO(α=32), NRSO(α=34),
        //    NSSO(α=36), NUSO(α=38), NVSO(α=40), NXSO(α=42), NYSO(α=44), NZSO(α=46),
        //    NASO(α=48), NBSO(α=50), NAASO(α=52), NABSO(α=54), NACSO(α=56), NADSO(α=58),
        //    NAESO(α=60), NAFSO(α=62), NAGSO(α=64), NAHSO(α=66), NAISO(α=68), NAJSO(α=70),
        //    NAKSO(α=72). (3rd-pass AK.)
        //    NAKSO = |E|·(2S²)^36 = 68719476736|E|·S^72 for S-regular.
        //    Overflow per edge: (2×16129²)^36 → saturating u128 accumulator.
        //    Implementation: s2s^36 = s2s32 × s2s4  (s2s32=s2s16^2; s2s4=s2s2^2; 36=32+4).

        let mut nhdotetraactc_acc: u128 = 0;
        let mut nakso_acc:          u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHDOTETRAACTC: (S_a + S_b)^41 = ss32 × ss8 × ss  (41=32+8+1)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    let ss41   = ss32.saturating_mul(ss8).saturating_mul(ss);
                    nhdotetraactc_acc = nhdotetraactc_acc.saturating_add(ss41);
                    // NAKSO: (S_a² + S_b²)^36 = s2s32 × s2s4  (36=32+4, sum of two powers of 2)
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s32  = s2s16.saturating_mul(s2s16);
                    let s2s36  = s2s32.saturating_mul(s2s4);
                    nakso_acc = nakso_acc.saturating_add(s2s36);
                }
            }
        }
        let nhdotetraactc = nhdotetraactc_acc.min(u64::MAX as u128) as u64;
        let nakso         = nakso_acc.min(u64::MAX as u128) as u64;

        (ndotetraactc, nhdotetraactc, nakso, edge_count, nc)
    }

    pub fn graph_topo_indices69_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NTRITETRAACTC (S-Tritetracontic vertex sum = Σ_v S(v)^43).
        //
        //    NTRITETRAACTC(G) = Σ_v S(v)^43  (exact u128→u64; S-Tritetracontic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      ... → NDOTETRAACTC=Σ S⁴² (topo68) → NTRITETRAACTC=Σ S⁴³ (topo69)
        //    NTRITETRAACTC = n·S^43 for S-regular.
        //    Overflow: S^43 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^43 = s32 × s8 × s2 × s  (43=32+8+2+1).

        let mut ntritetraactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s43 = s32.saturating_mul(s8).saturating_mul(s2).saturating_mul(s);
            ntritetraactc_acc = ntritetraactc_acc.saturating_add(s43);
        }
        let ntritetraactc = ntritetraactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHTRITETRAACTC (S-Dotetracontic edge-sum) and NALSO (S-Tritetracontyl Sombor).
        //
        //    NHTRITETRAACTC(G) = Σ_{uv∈E} (S_u+S_v)^42  (exact u128→u64; S-Dotetracontic edge-sum)
        //    Extends the S-power-edge series:
        //      → NHDOTETRAACTC=Σ(S+S)⁴¹ (topo68) → NHTRITETRAACTC=Σ(S+S)⁴² (topo69)
        //    NHTRITETRAACTC = |E|·(2S)^42 = 4398046511104|E|·S^42 for S-regular.
        //    Overflow per edge: (2×16129)^42 → saturating u128 accumulator.
        //    Implementation: ss^42 = ss32 × ss8 × ss2  (42=32+8+2).
        //
        //    NALSO(G) = Σ_{uv∈E} (S_u²+S_v²)^37  (exact u128→u64; S-Tritetracontyl Sombor α=74)
        //    S-variant generalised Sombor SO^α with α=74: exact integer (no isqrt).
        //    NAASO(α=52)→...→NAKSO(α=72,topo68)→NALSO(α=74,topo69). (3rd-pass AL.)
        //    NALSO = |E|·(2S²)^37 = 137438953472|E|·S^74 for S-regular.
        //    Overflow per edge: (2×16129²)^37 → saturating u128 accumulator.
        //    Implementation: s2s^37 = s2s32 × s2s4 × s2s  (37=32+4+1).

        let mut nhtritetraactc_acc: u128 = 0;
        let mut nalso_acc:           u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHTRITETRAACTC: (S_a + S_b)^42 = ss32 × ss8 × ss2  (42=32+8+2)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    let ss42   = ss32.saturating_mul(ss8).saturating_mul(ss2);
                    nhtritetraactc_acc = nhtritetraactc_acc.saturating_add(ss42);
                    // NALSO: (S_a² + S_b²)^37 = s2s32 × s2s4 × s2s  (37=32+4+1)
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s32  = s2s16.saturating_mul(s2s16);
                    let s2s37  = s2s32.saturating_mul(s2s4).saturating_mul(s2s);
                    nalso_acc = nalso_acc.saturating_add(s2s37);
                }
            }
        }
        let nhtritetraactc = nhtritetraactc_acc.min(u64::MAX as u128) as u64;
        let nalso          = nalso_acc.min(u64::MAX as u128) as u64;

        (ntritetraactc, nhtritetraactc, nalso, edge_count, nc)
    }

    pub fn graph_topo_indices70_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NTETRATETRAACTC (S-Tetratetracontic vertex sum = Σ_v S(v)^44).
        //
        //    NTETRATETRAACTC(G) = Σ_v S(v)^44  (exact u128→u64; S-Tetratetracontic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      ... → NTRITETRAACTC=Σ S⁴³ (topo69) → NTETRATETRAACTC=Σ S⁴⁴ (topo70)
        //    NTETRATETRAACTC = n·S^44 for S-regular.
        //    Overflow: S^44 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^44 = s32 × s8 × s4  (44=32+8+4; 3 mults).

        let mut ntetratetraactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s44 = s32.saturating_mul(s8).saturating_mul(s4);
            ntetratetraactc_acc = ntetratetraactc_acc.saturating_add(s44);
        }
        let ntetratetraactc = ntetratetraactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHTETRATETRAACTC (S-Tritetracontic edge-sum) and NAMSO (S-Tetratetracontyl Sombor).
        //
        //    NHTETRATETRAACTC(G) = Σ_{uv∈E} (S_u+S_v)^43  (exact u128→u64; S-Tritetracontic edge-sum)
        //    Extends the S-power-edge series:
        //      → NHTRITETRAACTC=Σ(S+S)⁴² (topo69) → NHTETRATETRAACTC=Σ(S+S)⁴³ (topo70)
        //    NHTETRATETRAACTC = |E|·(2S)^43 = 8796093022208|E|·S^43 for S-regular.
        //    Overflow per edge: (2×16129)^43 → saturating u128 accumulator.
        //    Implementation: ss^43 = ss32 × ss8 × ss2 × ss  (43=32+8+2+1).
        //
        //    NAMSO(G) = Σ_{uv∈E} (S_u²+S_v²)^38  (exact u128→u64; S-Tetratetracontyl Sombor α=76)
        //    S-variant generalised Sombor SO^α with α=76: exact integer (no isqrt).
        //    NAASO(α=52)→...→NALSO(α=74,topo69)→NAMSO(α=76,topo70). (3rd-pass AM.)
        //    NAMSO = |E|·(2S²)^38 = 274877906944|E|·S^76 for S-regular.
        //    Overflow per edge: (2×16129²)^38 → saturating u128 accumulator.
        //    Implementation: s2s^38 = s2s32 × s2s4 × s2s2  (38=32+4+2).

        let mut nhtetratetraactc_acc: u128 = 0;
        let mut namso_acc:             u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHTETRATETRAACTC: (S_a + S_b)^43 = ss32 × ss8 × ss2 × ss  (43=32+8+2+1)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    let ss43   = ss32.saturating_mul(ss8).saturating_mul(ss2).saturating_mul(ss);
                    nhtetratetraactc_acc = nhtetratetraactc_acc.saturating_add(ss43);
                    // NAMSO: (S_a² + S_b²)^38 = s2s32 × s2s4 × s2s2  (38=32+4+2)
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s32  = s2s16.saturating_mul(s2s16);
                    let s2s38  = s2s32.saturating_mul(s2s4).saturating_mul(s2s2);
                    namso_acc = namso_acc.saturating_add(s2s38);
                }
            }
        }
        let nhtetratetraactc = nhtetratetraactc_acc.min(u64::MAX as u128) as u64;
        let namso            = namso_acc.min(u64::MAX as u128) as u64;

        (ntetratetraactc, nhtetratetraactc, namso, edge_count, nc)
    }

    pub fn graph_topo_indices71_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NPENTETRAACTC (S-Pentatetracontic vertex sum = Σ_v S(v)^45).
        //
        //    NPENTETRAACTC(G) = Σ_v S(v)^45  (exact u128→u64; S-Pentatetracontic vertex sum)
        //
        //    Extends: ... → NTETRATETRAACTC=Σ S⁴⁴ (topo70) → NPENTETRAACTC=Σ S⁴⁵ (topo71)
        //    NPENTETRAACTC = n·S^45 for S-regular.
        //    Overflow: S^45 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^45 = s32 × s8 × s4 × s  (45=32+8+4+1; 4 mults).

        let mut npentetraactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s45 = s32.saturating_mul(s8).saturating_mul(s4).saturating_mul(s);
            npentetraactc_acc = npentetraactc_acc.saturating_add(s45);
        }
        let npentetraactc = npentetraactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHPENTETRAACTC (S-Tetratetracontic edge-sum) and NANSO (S-Pentatetracontyl Sombor).
        //
        //    NHPENTETRAACTC(G) = Σ_{uv∈E} (S_u+S_v)^44  (exact u128→u64; S-Tetratetracontic edge-sum)
        //    Extends: → NHTETRATETRAACTC=Σ(S+S)⁴³ (topo70) → NHPENTETRAACTC=Σ(S+S)⁴⁴ (topo71)
        //    NHPENTETRAACTC = |E|·(2S)^44 = 17592186044416|E|·S^44 for S-regular.
        //    Overflow per edge: (2×16129)^44 → saturating u128 accumulator.
        //    Implementation: ss^44 = ss32 × ss8 × ss4  (44=32+8+4; 3 mults — efficient!).
        //
        //    NANSO(G) = Σ_{uv∈E} (S_u²+S_v²)^39  (exact u128→u64; S-Pentatetracontyl Sombor α=78)
        //    S-variant generalised Sombor SO^α with α=78: exact integer (no isqrt).
        //    NAMSO(α=76,topo70) → NANSO(α=78,topo71). (3rd-pass AN.)
        //    NANSO = |E|·(2S²)^39 = 549755813888|E|·S^78 for S-regular.
        //    Overflow per edge: (2×16129²)^39 → saturating u128 accumulator.
        //    Implementation: s2s^39 = s2s32 × s2s4 × s2s2 × s2s  (39=32+4+2+1; 4 mults).

        let mut nhpentetraactc_acc: u128 = 0;
        let mut nanso_acc:           u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHPENTETRAACTC: (S_a + S_b)^44 = ss32 × ss8 × ss4  (44=32+8+4)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    let ss44   = ss32.saturating_mul(ss8).saturating_mul(ss4);
                    nhpentetraactc_acc = nhpentetraactc_acc.saturating_add(ss44);
                    // NANSO: (S_a² + S_b²)^39 = s2s32 × s2s4 × s2s2 × s2s  (39=32+4+2+1)
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s32  = s2s16.saturating_mul(s2s16);
                    let s2s39  = s2s32.saturating_mul(s2s4).saturating_mul(s2s2).saturating_mul(s2s);
                    nanso_acc = nanso_acc.saturating_add(s2s39);
                }
            }
        }
        let nhpentetraactc = nhpentetraactc_acc.min(u64::MAX as u128) as u64;
        let nanso          = nanso_acc.min(u64::MAX as u128) as u64;

        (npentetraactc, nhpentetraactc, nanso, edge_count, nc)
    }

    pub fn graph_topo_indices72_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEXTETRAACTC (S-Hexatetracontic vertex sum = Σ_v S(v)^46).
        //
        //    NHEXTETRAACTC(G) = Σ_v S(v)^46  (exact u128→u64; S-Hexatetracontic vertex sum)
        //
        //    Extends: ... → NPENTETRAACTC=Σ S⁴⁵ (topo71) → NHEXTETRAACTC=Σ S⁴⁶ (topo72)
        //    NHEXTETRAACTC = n·S^46 for S-regular.
        //    Overflow: S^46 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^46 = s32 × s8 × s4 × s2  (46=32+8+4+2; 4 mults).

        let mut nhextetraactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s46 = s32.saturating_mul(s8).saturating_mul(s4).saturating_mul(s2);
            nhextetraactc_acc = nhextetraactc_acc.saturating_add(s46);
        }
        let nhextetraactc = nhextetraactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEXTETRAACTC (S-Pentatetracontic edge-sum) and NAOSO (S-Octacontyl Sombor).
        //
        //    NHHEXTETRAACTC(G) = Σ_{uv∈E} (S_u+S_v)^45  (exact u128→u64; S-Pentatetracontic edge-sum)
        //    Extends: → NHPENTETRAACTC=Σ(S+S)⁴⁴ (topo71) → NHHEXTETRAACTC=Σ(S+S)⁴⁵ (topo72)
        //    NHHEXTETRAACTC = |E|·(2S)^45 = 35184372088832|E|·S^45 for S-regular.
        //    Overflow per edge: (2×16129)^45 → saturating u128 accumulator.
        //    Implementation: ss^45 = ss32 × ss8 × ss4 × ss  (45=32+8+4+1; 4 mults).
        //
        //    NAOSO(G) = Σ_{uv∈E} (S_u²+S_v²)^40  (exact u128→u64; S-Octacontyl Sombor α=80)
        //    S-variant generalised Sombor SO^α with α=80: exact integer (no isqrt).
        //    NANSO(α=78,topo71) → NAOSO(α=80,topo72). (3rd-pass AO.)
        //    NAOSO = |E|·(2S²)^40 = 1099511627776|E|·S^80 for S-regular.
        //    Overflow per edge: (2×16129²)^40 → saturating u128 accumulator.
        //    Implementation: s2s^40 = s2s32 × s2s8  (40=32+8; 2 mults — efficient!).

        let mut nhhextetraactc_acc: u128 = 0;
        let mut naoso_acc:           u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHHEXTETRAACTC: (S_a + S_b)^45 = ss32 × ss8 × ss4 × ss  (45=32+8+4+1)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    let ss45   = ss32.saturating_mul(ss8).saturating_mul(ss4).saturating_mul(ss);
                    nhhextetraactc_acc = nhhextetraactc_acc.saturating_add(ss45);
                    // NAOSO: (S_a² + S_b²)^40 = s2s32 × s2s8  (40=32+8; efficient 2 mults)
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s32  = s2s16.saturating_mul(s2s16);
                    let s2s40  = s2s32.saturating_mul(s2s8);
                    naoso_acc = naoso_acc.saturating_add(s2s40);
                }
            }
        }
        let nhhextetraactc = nhhextetraactc_acc.min(u64::MAX as u128) as u64;
        let naoso          = naoso_acc.min(u64::MAX as u128) as u64;

        (nhextetraactc, nhhextetraactc, naoso, edge_count, nc)
    }

    pub fn graph_topo_indices73_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEPTETRAACTC (S-Heptatetracontic vertex sum = Σ_v S(v)^47).
        //
        //    NHEPTETRAACTC(G) = Σ_v S(v)^47  (exact u128→u64; S-Heptatetracontic vertex sum)
        //
        //    Extends: ... → NHEXTETRAACTC=Σ S⁴⁶ (topo72) → NHEPTETRAACTC=Σ S⁴⁷ (topo73)
        //    NHEPTETRAACTC = n·S^47 for S-regular.
        //    Overflow: S^47 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^47 = s32 × s8 × s4 × s2 × s  (47=32+8+4+2+1; 5 mults).

        let mut nheptetraactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s47 = s32.saturating_mul(s8).saturating_mul(s4).saturating_mul(s2).saturating_mul(s);
            nheptetraactc_acc = nheptetraactc_acc.saturating_add(s47);
        }
        let nheptetraactc = nheptetraactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEPTETRAACTC (S-Hexatetracontic edge-sum) and NAPSO (S-Docosacontyl Sombor).
        //
        //    NHHEPTETRAACTC(G) = Σ_{uv∈E} (S_u+S_v)^46  (exact u128→u64; S-Hexatetracontic edge-sum)
        //    Extends: → NHHEXTETRAACTC=Σ(S+S)⁴⁵ (topo72) → NHHEPTETRAACTC=Σ(S+S)⁴⁶ (topo73)
        //    NHHEPTETRAACTC = |E|·(2S)^46 = 70368744177664|E|·S^46 for S-regular.
        //    Overflow per edge: (2×16129)^46 → saturating u128 accumulator.
        //    Implementation: ss^46 = ss32 × ss8 × ss4 × ss2  (46=32+8+4+2; 4 mults — efficient!).
        //
        //    NAPSO(G) = Σ_{uv∈E} (S_u²+S_v²)^41  (exact u128→u64; S-Docosacontyl Sombor α=82)
        //    S-variant generalised Sombor SO^α with α=82: exact integer (no isqrt).
        //    NAOSO(α=80,topo72) → NAPSO(α=82,topo73). (3rd-pass AP.)
        //    NAPSO = |E|·(2S²)^41 = 2199023255552|E|·S^82 for S-regular.
        //    Overflow per edge: (2×16129²)^41 → saturating u128 accumulator.
        //    Implementation: s2s^41 = s2s32 × s2s8 × s2s  (41=32+8+1; 3 mults).

        let mut nhheptetraactc_acc: u128 = 0;
        let mut napso_acc:           u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHHEPTETRAACTC: (S_a + S_b)^46 = ss32 × ss8 × ss4 × ss2  (46=32+8+4+2; efficient 4 mults)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    let ss46   = ss32.saturating_mul(ss8).saturating_mul(ss4).saturating_mul(ss2);
                    nhheptetraactc_acc = nhheptetraactc_acc.saturating_add(ss46);
                    // NAPSO: (S_a² + S_b²)^41 = s2s32 × s2s8 × s2s  (41=32+8+1; 3 mults)
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s32  = s2s16.saturating_mul(s2s16);
                    let s2s41  = s2s32.saturating_mul(s2s8).saturating_mul(s2s);
                    napso_acc = napso_acc.saturating_add(s2s41);
                }
            }
        }
        let nhheptetraactc = nhheptetraactc_acc.min(u64::MAX as u128) as u64;
        let napso          = napso_acc.min(u64::MAX as u128) as u64;

        (nheptetraactc, nhheptetraactc, napso, edge_count, nc)
    }

    pub fn graph_topo_indices74_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NOCTOTETRAACTC (S-Octotetracontic vertex sum = Σ_v S(v)^48).
        //
        //    NOCTOTETRAACTC(G) = Σ_v S(v)^48  (exact u128→u64; S-Octotetracontic vertex sum)
        //
        //    Extends: ... → NHEPTETRAACTC=Σ S⁴⁷ (topo73) → NOCTOTETRAACTC=Σ S⁴⁸ (topo74)
        //    NOCTOTETRAACTC = n·S^48 for S-regular.
        //    Overflow: S^48 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^48 = s32 × s16  (48=32+16; 2 mults — very efficient!).

        let mut noctotetraactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s48 = s32.saturating_mul(s16);
            noctotetraactc_acc = noctotetraactc_acc.saturating_add(s48);
        }
        let noctotetraactc = noctotetraactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHOCTOTETRAACTC (S-Heptotetracontic edge-sum) and NAQSO (S-Tetrahexacontyl Sombor).
        //
        //    NHOCTOTETRAACTC(G) = Σ_{uv∈E} (S_u+S_v)^47  (exact u128→u64; S-Heptotetracontic edge-sum)
        //    Extends: → NHHEPTETRAACTC=Σ(S+S)⁴⁶ (topo73) → NHOCTOTETRAACTC=Σ(S+S)⁴⁷ (topo74)
        //    NHOCTOTETRAACTC = |E|·(2S)^47 = 140737488355328|E|·S^47 for S-regular.
        //    Overflow per edge: (2×16129)^47 → saturating u128 accumulator.
        //    Implementation: ss^47 = ss32 × ss8 × ss4 × ss2 × ss  (47=32+8+4+2+1; 5 mults).
        //
        //    NAQSO(G) = Σ_{uv∈E} (S_u²+S_v²)^42  (exact u128→u64; S-Tetrahexacontyl Sombor α=84)
        //    S-variant generalised Sombor SO^α with α=84: exact integer (no isqrt).
        //    NAPSO(α=82,topo73) → NAQSO(α=84,topo74). (3rd-pass AQ.)
        //    NAQSO = |E|·(2S²)^42 = 4398046511104|E|·S^84 for S-regular.
        //    Overflow per edge: (2×16129²)^42 → saturating u128 accumulator.
        //    Implementation: s2s^42 = s2s32 × s2s8 × s2s2  (42=32+8+2; 3 mults).

        let mut nhoctotetraactc_acc: u128 = 0;
        let mut naqso_acc:            u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHOCTOTETRAACTC: (S_a + S_b)^47 = ss32 × ss8 × ss4 × ss2 × ss  (47=32+8+4+2+1; 5 mults)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    let ss47   = ss32.saturating_mul(ss8).saturating_mul(ss4).saturating_mul(ss2).saturating_mul(ss);
                    nhoctotetraactc_acc = nhoctotetraactc_acc.saturating_add(ss47);
                    // NAQSO: (S_a² + S_b²)^42 = s2s32 × s2s8 × s2s2  (42=32+8+2; 3 mults)
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s32  = s2s16.saturating_mul(s2s16);
                    let s2s42  = s2s32.saturating_mul(s2s8).saturating_mul(s2s2);
                    naqso_acc = naqso_acc.saturating_add(s2s42);
                }
            }
        }
        let nhoctotetraactc = nhoctotetraactc_acc.min(u64::MAX as u128) as u64;
        let naqso           = naqso_acc.min(u64::MAX as u128) as u64;

        (noctotetraactc, nhoctotetraactc, naqso, edge_count, nc)
    }

    pub fn graph_topo_indices75_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NNONATETRAACTC (S-Nonatetracontic vertex sum = Σ_v S(v)^49).
        //
        //    NNONATETRAACTC(G) = Σ_v S(v)^49  (exact u128→u64; S-Nonatetracontic vertex sum)
        //
        //    Extends: ... → NOCTOTETRAACTC=Σ S⁴⁸ (topo74) → NNONATETRAACTC=Σ S⁴⁹ (topo75)
        //    NNONATETRAACTC = n·S^49 for S-regular.
        //    Overflow: S^49 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^49 = s32 × s16 × s  (49=32+16+1; 3 mults — efficient!).

        let mut nnonatetraactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s49 = s32.saturating_mul(s16).saturating_mul(s);
            nnonatetraactc_acc = nnonatetraactc_acc.saturating_add(s49);
        }
        let nnonatetraactc = nnonatetraactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHNONATETRAACTC (S-Octotetracontic edge-sum) and NARSO (S-Hexaoctacontyl Sombor).
        //
        //    NHNONATETRAACTC(G) = Σ_{uv∈E} (S_u+S_v)^48  (exact u128→u64; S-Octotetracontic edge-sum)
        //    Extends: → NHOCTOTETRAACTC=Σ(S+S)⁴⁷ (topo74) → NHNONATETRAACTC=Σ(S+S)⁴⁸ (topo75)
        //    NHNONATETRAACTC = |E|·(2S)^48 = 281474976710656|E|·S^48 for S-regular.
        //    Overflow per edge: (2×16129)^48 → saturating u128 accumulator.
        //    Implementation: ss^48 = ss32 × ss16  (48=32+16; 2 mults — very efficient!).
        //
        //    NARSO(G) = Σ_{uv∈E} (S_u²+S_v²)^43  (exact u128→u64; S-Hexaoctacontyl Sombor α=86)
        //    S-variant generalised Sombor SO^α with α=86: exact integer (no isqrt).
        //    NAQSO(α=84,topo74) → NARSO(α=86,topo75). (3rd-pass AR.)
        //    NARSO = |E|·(2S²)^43 = 8796093022208|E|·S^86 for S-regular.
        //    Overflow per edge: (2×16129²)^43 → saturating u128 accumulator.
        //    Implementation: s2s^43 = s2s32 × s2s8 × s2s2 × s2s  (43=32+8+2+1; 4 mults).

        let mut nhnonatetraactc_acc: u128 = 0;
        let mut narso_acc:            u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHNONATETRAACTC: (S_a + S_b)^48 = ss32 × ss16  (48=32+16; 2 mults — very efficient!)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    let ss48   = ss32.saturating_mul(ss16);
                    nhnonatetraactc_acc = nhnonatetraactc_acc.saturating_add(ss48);
                    // NARSO: (S_a² + S_b²)^43 = s2s32 × s2s8 × s2s2 × s2s  (43=32+8+2+1; 4 mults)
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s32  = s2s16.saturating_mul(s2s16);
                    let s2s43  = s2s32.saturating_mul(s2s8).saturating_mul(s2s2).saturating_mul(s2s);
                    narso_acc = narso_acc.saturating_add(s2s43);
                }
            }
        }
        let nhnonatetraactc = nhnonatetraactc_acc.min(u64::MAX as u128) as u64;
        let narso           = narso_acc.min(u64::MAX as u128) as u64;

        (nnonatetraactc, nhnonatetraactc, narso, edge_count, nc)
    }

    pub fn graph_topo_indices76_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NPENTAACTC (S-Pentacontic vertex sum = Σ_v S(v)^50).
        //
        //    NPENTAACTC(G) = Σ_v S(v)^50  (exact u128→u64; S-Pentacontic vertex sum)
        //
        //    Extends: ... → NNONATETRAACTC=Σ S⁴⁹ (topo75) → NPENTAACTC=Σ S⁵⁰ (topo76)
        //    NPENTAACTC = n·S^50 for S-regular.
        //    Overflow: S^50 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^50 = s32 × s16 × s2  (50=32+16+2; 3 mults — efficient!).

        let mut npentaactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s50 = s32.saturating_mul(s16).saturating_mul(s2);
            npentaactc_acc = npentaactc_acc.saturating_add(s50);
        }
        let npentaactc = npentaactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHPENTAACTC (S-Nonapentacontic edge-sum) and NASSO (S-Variant Sombor α=88).
        //
        //    NHPENTAACTC(G) = Σ_{uv∈E} (S_u+S_v)^49  (exact u128→u64; S-Nonapentacontic edge-sum)
        //    Extends: → NHNONATETRAACTC=Σ(S+S)⁴⁸ (topo75) → NHPENTAACTC=Σ(S+S)⁴⁹ (topo76)
        //    NHPENTAACTC = |E|·(2S)^49 = 562949953421312|E|·S^49 for S-regular.
        //    Overflow per edge: (2×16129)^49 → saturating u128 accumulator.
        //    Implementation: ss^49 = ss32 × ss16 × ss  (49=32+16+1; 3 mults).
        //
        //    NASSO(G) = Σ_{uv∈E} (S_u²+S_v²)^44  (exact u128→u64; S-Variant Sombor α=88)
        //    S-variant generalised Sombor SO^α with α=88: exact integer (no isqrt).
        //    NARSO(α=86,topo75) → NASSO(α=88,topo76). (3rd-pass AS.)
        //    NASSO = |E|·(2S²)^44 = 17592186044416|E|·S^88 for S-regular.
        //    Overflow per edge: (2×16129²)^44 → saturating u128 accumulator.
        //    Implementation: s2s^44 = s2s32 × s2s8 × s2s4  (44=32+8+4; 3 mults — efficient!).

        let mut nhpentaactc_acc: u128 = 0;
        let mut nasso_acc:        u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHPENTAACTC: (S_a + S_b)^49 = ss32 × ss16 × ss  (49=32+16+1; 3 mults)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    let ss49   = ss32.saturating_mul(ss16).saturating_mul(ss);
                    nhpentaactc_acc = nhpentaactc_acc.saturating_add(ss49);
                    // NASSO: (S_a² + S_b²)^44 = s2s32 × s2s8 × s2s4  (44=32+8+4; 3 mults — efficient!)
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s32  = s2s16.saturating_mul(s2s16);
                    let s2s44  = s2s32.saturating_mul(s2s8).saturating_mul(s2s4);
                    nasso_acc = nasso_acc.saturating_add(s2s44);
                }
            }
        }
        let nhpentaactc = nhpentaactc_acc.min(u64::MAX as u128) as u64;
        let nasso       = nasso_acc.min(u64::MAX as u128) as u64;

        (npentaactc, nhpentaactc, nasso, edge_count, nc)
    }

    pub fn graph_topo_indices77_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHENPENTAACTC (S-Henpentacontic vertex sum = Σ_v S(v)^51).
        //
        //    NHENPENTAACTC(G) = Σ_v S(v)^51  (exact u128→u64; S-Henpentacontic vertex sum)
        //
        //    Extends: → NPENTAACTC=Σ S⁵⁰ (topo76) → NHENPENTAACTC=Σ S⁵¹ (topo77)
        //    NHENPENTAACTC = n·S^51 for S-regular.
        //    Overflow: S^51 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^51 = s32 × s16 × s2 × s  (51=32+16+2+1; 4 mults).

        let mut nhenpentaactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s51 = s32.saturating_mul(s16).saturating_mul(s2).saturating_mul(s);
            nhenpentaactc_acc = nhenpentaactc_acc.saturating_add(s51);
        }
        let nhenpentaactc = nhenpentaactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHENPENTAACTC (S-Pentacontic edge-sum) and NATSO (S-Variant Sombor α=90).
        //
        //    NHHENPENTAACTC(G) = Σ_{uv∈E} (S_u+S_v)^50  (exact u128→u64; S-Pentacontic edge-sum)
        //    Extends: → NHPENTAACTC=Σ(S+S)⁴⁹ (topo76) → NHHENPENTAACTC=Σ(S+S)⁵⁰ (topo77)
        //    NHHENPENTAACTC = |E|·(2S)^50 = 1125899906842624|E|·S^50 for S-regular.
        //    Overflow per edge: (2×16129)^50 → saturating u128 accumulator.
        //    Implementation: ss^50 = ss32 × ss16 × ss2  (50=32+16+2; 3 mults — efficient!).
        //
        //    NATSO(G) = Σ_{uv∈E} (S_u²+S_v²)^45  (exact u128→u64; S-Variant Sombor α=90)
        //    S-variant generalised Sombor SO^α with α=90: exact integer (no isqrt).
        //    NASSO(α=88,topo76) → NATSO(α=90,topo77). (3rd-pass AT.)
        //    NATSO = |E|·(2S²)^45 = 35184372088832|E|·S^90 for S-regular.
        //    Overflow per edge: (2×16129²)^45 → saturating u128 accumulator.
        //    Implementation: s2s^45 = s2s32 × s2s8 × s2s4 × s2s  (45=32+8+4+1; 4 mults).

        let mut nhhenpentaactc_acc: u128 = 0;
        let mut natso_acc:           u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHHENPENTAACTC: (S_a + S_b)^50 = ss32 × ss16 × ss2  (50=32+16+2; 3 mults — efficient!)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    let ss50   = ss32.saturating_mul(ss16).saturating_mul(ss2);
                    nhhenpentaactc_acc = nhhenpentaactc_acc.saturating_add(ss50);
                    // NATSO: (S_a² + S_b²)^45 = s2s32 × s2s8 × s2s4 × s2s  (45=32+8+4+1; 4 mults)
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s32  = s2s16.saturating_mul(s2s16);
                    let s2s45  = s2s32.saturating_mul(s2s8).saturating_mul(s2s4).saturating_mul(s2s);
                    natso_acc = natso_acc.saturating_add(s2s45);
                }
            }
        }
        let nhhenpentaactc = nhhenpentaactc_acc.min(u64::MAX as u128) as u64;
        let natso          = natso_acc.min(u64::MAX as u128) as u64;

        (nhenpentaactc, nhhenpentaactc, natso, edge_count, nc)
    }

    pub fn graph_topo_indices78_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NDOPENTAACTC (S-Dopentacontic vertex sum = Σ_v S(v)^52).
        //
        //    NDOPENTAACTC(G) = Σ_v S(v)^52  (exact u128→u64; S-Dopentacontic vertex sum)
        //
        //    Extends: → NHENPENTAACTC=Σ S⁵¹ (topo77) → NDOPENTAACTC=Σ S⁵² (topo78)
        //    NDOPENTAACTC = n·S^52 for S-regular.
        //    Overflow: S^52 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^52 = s32 × s16 × s4  (52=32+16+4; 3 mults — efficient!).

        let mut ndopentaactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s52 = s32.saturating_mul(s16).saturating_mul(s4);
            ndopentaactc_acc = ndopentaactc_acc.saturating_add(s52);
        }
        let ndopentaactc = ndopentaactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHDOPENTAACTC (S-Henpentacontic edge-sum) and NAUSO (S-Variant Sombor α=92).
        //
        //    NHDOPENTAACTC(G) = Σ_{uv∈E} (S_u+S_v)^51  (exact u128→u64; S-Henpentacontic edge-sum)
        //    Extends: → NHHENPENTAACTC=Σ(S+S)⁵⁰ (topo77) → NHDOPENTAACTC=Σ(S+S)⁵¹ (topo78)
        //    NHDOPENTAACTC = |E|·(2S)^51 = 2251799813685248|E|·S^51 for S-regular.
        //    Overflow per edge: (2×16129)^51 → saturating u128 accumulator.
        //    Implementation: ss^51 = ss32 × ss16 × ss2 × ss  (51=32+16+2+1; 4 mults).
        //
        //    NAUSO(G) = Σ_{uv∈E} (S_u²+S_v²)^46  (exact u128→u64; S-Variant Sombor α=92)
        //    S-variant generalised Sombor SO^α with α=92: exact integer (no isqrt).
        //    NATSO(α=90,topo77) → NAUSO(α=92,topo78). (3rd-pass AU.)
        //    NAUSO = |E|·(2S²)^46 = 70368744177664|E|·S^92 for S-regular.
        //    Overflow per edge: (2×16129²)^46 → saturating u128 accumulator.
        //    Implementation: s2s^46 = s2s32 × s2s8 × s2s4 × s2s2  (46=32+8+4+2; 4 mults).

        let mut nhdopentaactc_acc: u128 = 0;
        let mut nauso_acc:          u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHDOPENTAACTC: (S_a + S_b)^51 = ss32 × ss16 × ss2 × ss  (51=32+16+2+1; 4 mults)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    let ss51   = ss32.saturating_mul(ss16).saturating_mul(ss2).saturating_mul(ss);
                    nhdopentaactc_acc = nhdopentaactc_acc.saturating_add(ss51);
                    // NAUSO: (S_a² + S_b²)^46 = s2s32 × s2s8 × s2s4 × s2s2  (46=32+8+4+2; 4 mults)
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s32  = s2s16.saturating_mul(s2s16);
                    let s2s46  = s2s32.saturating_mul(s2s8).saturating_mul(s2s4).saturating_mul(s2s2);
                    nauso_acc = nauso_acc.saturating_add(s2s46);
                }
            }
        }
        let nhdopentaactc = nhdopentaactc_acc.min(u64::MAX as u128) as u64;
        let nauso         = nauso_acc.min(u64::MAX as u128) as u64;

        (ndopentaactc, nhdopentaactc, nauso, edge_count, nc)
    }

    pub fn graph_topo_indices79_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NTRIPENTAACTC (S-Tripentacontic vertex sum = Σ_v S(v)^53).
        //
        //    NTRIPENTAACTC(G) = Σ_v S(v)^53  (exact u128→u64; S-Tripentacontic vertex sum)
        //
        //    Extends: → NDOPENTAACTC=Σ S⁵² (topo78) → NTRIPENTAACTC=Σ S⁵³ (topo79)
        //    NTRIPENTAACTC = n·S^53 for S-regular.
        //    Overflow: S^53 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^53 = s32 × s16 × s4 × s  (53=32+16+4+1; 4 mults).

        let mut ntripentaactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s53 = s32.saturating_mul(s16).saturating_mul(s4).saturating_mul(s);
            ntripentaactc_acc = ntripentaactc_acc.saturating_add(s53);
        }
        let ntripentaactc = ntripentaactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHTRIPENTAACTC (S-Dopentacontic edge-sum) and NAVSO (S-Variant Sombor α=94).
        //
        //    NHTRIPENTAACTC(G) = Σ_{uv∈E} (S_u+S_v)^52  (exact u128→u64; S-Dopentacontic edge-sum)
        //    Extends: → NHDOPENTAACTC=Σ(S+S)⁵¹ (topo78) → NHTRIPENTAACTC=Σ(S+S)⁵² (topo79)
        //    NHTRIPENTAACTC = |E|·(2S)^52 = 4503599627370496|E|·S^52 for S-regular.
        //    Overflow per edge: (2×16129)^52 → saturating u128 accumulator.
        //    Implementation: ss^52 = ss32 × ss16 × ss4  (52=32+16+4; 3 mults — efficient!).
        //
        //    NAVSO(G) = Σ_{uv∈E} (S_u²+S_v²)^47  (exact u128→u64; S-Variant Sombor α=94)
        //    S-variant generalised Sombor SO^α with α=94: exact integer (no isqrt).
        //    NAUSO(α=92,topo78) → NAVSO(α=94,topo79). (3rd-pass AV.)
        //    NAVSO = |E|·(2S²)^47 = 140737488355328|E|·S^94 for S-regular.
        //    Overflow per edge: (2×16129²)^47 → saturating u128 accumulator.
        //    Implementation: s2s^47 = s2s32 × s2s8 × s2s4 × s2s2 × s2s  (47=32+8+4+2+1; 5 mults).

        let mut nhtripentaactc_acc: u128 = 0;
        let mut navso_acc:          u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHTRIPENTAACTC: (S_a + S_b)^52 = ss32 × ss16 × ss4  (52=32+16+4; 3 mults — efficient!)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    let ss52   = ss32.saturating_mul(ss16).saturating_mul(ss4);
                    nhtripentaactc_acc = nhtripentaactc_acc.saturating_add(ss52);
                    // NAVSO: (S_a² + S_b²)^47 = s2s32 × s2s8 × s2s4 × s2s2 × s2s  (47=32+8+4+2+1; 5 mults)
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s32  = s2s16.saturating_mul(s2s16);
                    let s2s47  = s2s32.saturating_mul(s2s8).saturating_mul(s2s4).saturating_mul(s2s2).saturating_mul(s2s);
                    navso_acc = navso_acc.saturating_add(s2s47);
                }
            }
        }
        let nhtripentaactc = nhtripentaactc_acc.min(u64::MAX as u128) as u64;
        let navso          = navso_acc.min(u64::MAX as u128) as u64;

        (ntripentaactc, nhtripentaactc, navso, edge_count, nc)
    }

    pub fn graph_topo_indices80_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NTETRAPENTAACTC (S-Tetrapentacontic vertex sum = Σ_v S(v)^54).
        //
        //    NTETRAPENTAACTC(G) = Σ_v S(v)^54  (exact u128→u64; S-Tetrapentacontic vertex sum)
        //
        //    Extends: → NTRIPENTAACTC=Σ S⁵³ (topo79) → NTETRAPENTAACTC=Σ S⁵⁴ (topo80)
        //    NTETRAPENTAACTC = n·S^54 for S-regular.
        //    Overflow: S^54 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^54 = s32 × s16 × s4 × s2  (54=32+16+4+2; 4 mults).

        let mut ntetrapentaactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s54 = s32.saturating_mul(s16).saturating_mul(s4).saturating_mul(s2);
            ntetrapentaactc_acc = ntetrapentaactc_acc.saturating_add(s54);
        }
        let ntetrapentaactc = ntetrapentaactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHTETRAPENTAACTC (S-Tripentacontic edge-sum) and NAWSO (S-Variant Sombor α=96).
        //
        //    NHTETRAPENTAACTC(G) = Σ_{uv∈E} (S_u+S_v)^53  (exact u128→u64; S-Tripentacontic edge-sum)
        //    Extends: → NHTRIPENTAACTC=Σ(S+S)⁵² (topo79) → NHTETRAPENTAACTC=Σ(S+S)⁵³ (topo80)
        //    NHTETRAPENTAACTC = |E|·(2S)^53 = 9007199254740992|E|·S^53 for S-regular.
        //    Overflow per edge: (2×16129)^53 → saturating u128 accumulator.
        //    Implementation: ss^53 = ss32 × ss16 × ss4 × ss  (53=32+16+4+1; 4 mults).
        //
        //    NAWSO(G) = Σ_{uv∈E} (S_u²+S_v²)^48  (exact u128→u64; S-Variant Sombor α=96)
        //    S-variant generalised Sombor SO^α with α=96: exact integer (no isqrt).
        //    NAVSO(α=94,topo79) → NAWSO(α=96,topo80). (3rd-pass AW.)
        //    NAWSO = |E|·(2S²)^48 = 281474976710656|E|·S^96 for S-regular.
        //    Overflow per edge: (2×16129²)^48 → saturating u128 accumulator.
        //    Implementation: s2s^48 = s2s32 × s2s16  (48=32+16; 2 mults — very efficient!).

        let mut nhtetrapentaactc_acc: u128 = 0;
        let mut nawso_acc:            u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHTETRAPENTAACTC: (S_a + S_b)^53 = ss32 × ss16 × ss4 × ss  (53=32+16+4+1; 4 mults)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    let ss53   = ss32.saturating_mul(ss16).saturating_mul(ss4).saturating_mul(ss);
                    nhtetrapentaactc_acc = nhtetrapentaactc_acc.saturating_add(ss53);
                    // NAWSO: (S_a² + S_b²)^48 = s2s32 × s2s16  (48=32+16; 2 mults — very efficient!)
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s32  = s2s16.saturating_mul(s2s16);
                    let s2s48  = s2s32.saturating_mul(s2s16);
                    nawso_acc = nawso_acc.saturating_add(s2s48);
                }
            }
        }
        let nhtetrapentaactc = nhtetrapentaactc_acc.min(u64::MAX as u128) as u64;
        let nawso            = nawso_acc.min(u64::MAX as u128) as u64;

        (ntetrapentaactc, nhtetrapentaactc, nawso, edge_count, nc)
    }

    pub fn graph_topo_indices81_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NPENTAPENTAACTC (S-Pentapentacontic vertex sum = Σ_v S(v)^55).
        //
        //    NPENTAPENTAACTC(G) = Σ_v S(v)^55  (exact u128→u64; S-Pentapentacontic vertex sum)
        //
        //    Extends: → NTETRAPENTAACTC=Σ S⁵⁴ (topo80) → NPENTAPENTAACTC=Σ S⁵⁵ (topo81)
        //    NPENTAPENTAACTC = n·S^55 for S-regular.
        //    Overflow: S^55 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^55 = s32 × s16 × s4 × s2 × s  (55=32+16+4+2+1; 5 mults).

        let mut npentapentaactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s55 = s32.saturating_mul(s16).saturating_mul(s4).saturating_mul(s2).saturating_mul(s);
            npentapentaactc_acc = npentapentaactc_acc.saturating_add(s55);
        }
        let npentapentaactc = npentapentaactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHPENTAPENTAACTC (S-Tetrapentacontic edge-sum) and NAXSO (S-Variant Sombor α=98).
        //
        //    NHPENTAPENTAACTC(G) = Σ_{uv∈E} (S_u+S_v)^54  (exact u128→u64; S-Tetrapentacontic edge-sum)
        //    Extends: → NHTETRAPENTAACTC=Σ(S+S)⁵³ (topo80) → NHPENTAPENTAACTC=Σ(S+S)⁵⁴ (topo81)
        //    NHPENTAPENTAACTC = |E|·(2S)^54 = 18014398509481984|E|·S^54 for S-regular.
        //    Overflow per edge: (2×16129)^54 → saturating u128 accumulator.
        //    Implementation: ss^54 = ss32 × ss16 × ss4 × ss2  (54=32+16+4+2; 4 mults).
        //
        //    NAXSO(G) = Σ_{uv∈E} (S_u²+S_v²)^49  (exact u128→u64; S-Variant Sombor α=98)
        //    S-variant generalised Sombor SO^α with α=98: exact integer (no isqrt).
        //    NAWSO(α=96,topo80) → NAXSO(α=98,topo81). (3rd-pass AX.)
        //    NAXSO = |E|·(2S²)^49 = 562949953421312|E|·S^98 for S-regular.
        //    Overflow per edge: (2×16129²)^49 → saturating u128 accumulator.
        //    Implementation: s2s^49 = s2s32 × s2s16 × s2s  (49=32+16+1; 3 mults).

        let mut nhpentapentaactc_acc: u128 = 0;
        let mut naxso_acc:            u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHPENTAPENTAACTC: (S_a + S_b)^54 = ss32 × ss16 × ss4 × ss2  (54=32+16+4+2; 4 mults)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    let ss54   = ss32.saturating_mul(ss16).saturating_mul(ss4).saturating_mul(ss2);
                    nhpentapentaactc_acc = nhpentapentaactc_acc.saturating_add(ss54);
                    // NAXSO: (S_a² + S_b²)^49 = s2s32 × s2s16 × s2s  (49=32+16+1; 3 mults)
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s32  = s2s16.saturating_mul(s2s16);
                    let s2s49  = s2s32.saturating_mul(s2s16).saturating_mul(s2s);
                    naxso_acc = naxso_acc.saturating_add(s2s49);
                }
            }
        }
        let nhpentapentaactc = nhpentapentaactc_acc.min(u64::MAX as u128) as u64;
        let naxso            = naxso_acc.min(u64::MAX as u128) as u64;

        (npentapentaactc, nhpentapentaactc, naxso, edge_count, nc)
    }

    pub fn graph_topo_indices82_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEXPENTAACTC (S-Hexapentacontic vertex sum = Σ_v S(v)^56).
        //
        //    NHEXPENTAACTC(G) = Σ_v S(v)^56  (exact u128→u64; S-Hexapentacontic vertex sum)
        //
        //    Extends: → NPENTAPENTAACTC=Σ S⁵⁵ (topo81) → NHEXPENTAACTC=Σ S⁵⁶ (topo82)
        //    NHEXPENTAACTC = n·S^56 for S-regular.
        //    Overflow: S^56 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^56 = s32 × s16 × s8  (56=32+16+8; 3 mults — efficient!).

        let mut nhexpentaactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s56 = s32.saturating_mul(s16).saturating_mul(s8);
            nhexpentaactc_acc = nhexpentaactc_acc.saturating_add(s56);
        }
        let nhexpentaactc = nhexpentaactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEXPENTAACTC (S-Pentapentacontic edge-sum) and NAYSO (S-Variant Sombor α=100).
        //
        //    NHHEXPENTAACTC(G) = Σ_{uv∈E} (S_u+S_v)^55  (exact u128→u64; S-Pentapentacontic edge-sum)
        //    Extends: → NHPENTAPENTAACTC=Σ(S+S)⁵⁴ (topo81) → NHHEXPENTAACTC=Σ(S+S)⁵⁵ (topo82)
        //    NHHEXPENTAACTC = |E|·(2S)^55 = 36028797018963968|E|·S^55 for S-regular.
        //    Overflow per edge: (2×16129)^55 → saturating u128 accumulator.
        //    Implementation: ss^55 = ss32 × ss16 × ss4 × ss2 × ss  (55=32+16+4+2+1; 5 mults).
        //
        //    NAYSO(G) = Σ_{uv∈E} (S_u²+S_v²)^50  (exact u128→u64; S-Variant Sombor α=100)
        //    S-variant generalised Sombor SO^α with α=100: exact integer (no isqrt).
        //    NAXSO(α=98,topo81) → NAYSO(α=100,topo82). (3rd-pass AY.)
        //    NAYSO = |E|·(2S²)^50 = 1125899906842624|E|·S^100 for S-regular.
        //    Overflow per edge: (2×16129²)^50 → saturating u128 accumulator.
        //    Implementation: s2s^50 = s2s32 × s2s16 × s2s2  (50=32+16+2; 3 mults).

        let mut nhhexpentaactc_acc: u128 = 0;
        let mut nayso_acc:          u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHHEXPENTAACTC: (S_a + S_b)^55 = ss32 × ss16 × ss4 × ss2 × ss  (55=32+16+4+2+1; 5 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss55  = ss32.saturating_mul(ss16).saturating_mul(ss4).saturating_mul(ss2).saturating_mul(ss);
                    nhhexpentaactc_acc = nhhexpentaactc_acc.saturating_add(ss55);
                    // NAYSO: (S_a² + S_b²)^50 = s2s32 × s2s16 × s2s2  (50=32+16+2; 3 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s50 = s2s32.saturating_mul(s2s16).saturating_mul(s2s2);
                    nayso_acc = nayso_acc.saturating_add(s2s50);
                }
            }
        }
        let nhhexpentaactc = nhhexpentaactc_acc.min(u64::MAX as u128) as u64;
        let nayso          = nayso_acc.min(u64::MAX as u128) as u64;

        (nhexpentaactc, nhhexpentaactc, nayso, edge_count, nc)
    }

    pub fn graph_topo_indices83_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEPTPENTAACTC (S-Heptapentacontic vertex sum = Σ_v S(v)^57).
        //
        //    NHEPTPENTAACTC(G) = Σ_v S(v)^57  (exact u128→u64; S-Heptapentacontic vertex sum)
        //
        //    Extends: → NHEXPENTAACTC=Σ S⁵⁶ (topo82) → NHEPTPENTAACTC=Σ S⁵⁷ (topo83)
        //    NHEPTPENTAACTC = n·S^57 for S-regular.
        //    Overflow: S^57 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^57 = s32 × s16 × s8 × s  (57=32+16+8+1; 4 mults).

        let mut nheptpentaactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s57 = s32.saturating_mul(s16).saturating_mul(s8).saturating_mul(s);
            nheptpentaactc_acc = nheptpentaactc_acc.saturating_add(s57);
        }
        let nheptpentaactc = nheptpentaactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEPTPENTAACTC (S-Hexapentacontic edge-sum) and NAZSO (S-Variant Sombor α=102).
        //
        //    NHHEPTPENTAACTC(G) = Σ_{uv∈E} (S_u+S_v)^56  (exact u128→u64; S-Hexapentacontic edge-sum)
        //    Extends: → NHHEXPENTAACTC=Σ(S+S)⁵⁵ (topo82) → NHHEPTPENTAACTC=Σ(S+S)⁵⁶ (topo83)
        //    NHHEPTPENTAACTC = |E|·(2S)^56 = 72057594037927936|E|·S^56 for S-regular.
        //    Overflow per edge: (2×16129)^56 → saturating u128 accumulator.
        //    Implementation: ss^56 = ss32 × ss16 × ss8  (56=32+16+8; 3 mults — efficient!).
        //
        //    NAZSO(G) = Σ_{uv∈E} (S_u²+S_v²)^51  (exact u128→u64; S-Variant Sombor α=102)
        //    S-variant generalised Sombor SO^α with α=102: exact integer (no isqrt).
        //    NAYSO(α=100,topo82) → NAZSO(α=102,topo83). (3rd-pass AZ.)
        //    NAZSO = |E|·(2S²)^51 = 2251799813685248|E|·S^102 for S-regular.
        //    Overflow per edge: (2×16129²)^51 → saturating u128 accumulator.
        //    Implementation: s2s^51 = s2s32 × s2s16 × s2s2 × s2s  (51=32+16+2+1; 4 mults).

        let mut nhheptpentaactc_acc: u128 = 0;
        let mut nazso_acc:           u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHHEPTPENTAACTC: (S_a + S_b)^56 = ss32 × ss16 × ss8  (56=32+16+8; 3 mults — efficient!)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss56  = ss32.saturating_mul(ss16).saturating_mul(ss8);
                    nhheptpentaactc_acc = nhheptpentaactc_acc.saturating_add(ss56);
                    // NAZSO: (S_a² + S_b²)^51 = s2s32 × s2s16 × s2s2 × s2s  (51=32+16+2+1; 4 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s51 = s2s32.saturating_mul(s2s16).saturating_mul(s2s2).saturating_mul(s2s);
                    nazso_acc = nazso_acc.saturating_add(s2s51);
                }
            }
        }
        let nhheptpentaactc = nhheptpentaactc_acc.min(u64::MAX as u128) as u64;
        let nazso           = nazso_acc.min(u64::MAX as u128) as u64;

        (nheptpentaactc, nhheptpentaactc, nazso, edge_count, nc)
    }

    pub fn graph_topo_indices84_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NOCTOPENTAACTC (S-Octopentacontic vertex sum = Σ_v S(v)^58).
        //
        //    NOCTOPENTAACTC(G) = Σ_v S(v)^58  (exact u128→u64; S-Octopentacontic vertex sum)
        //
        //    Extends: → NHEPTPENTAACTC=Σ S⁵⁷ (topo83) → NOCTOPENTAACTC=Σ S⁵⁸ (topo84)
        //    NOCTOPENTAACTC = n·S^58 for S-regular.
        //    Overflow: S^58 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^58 = s32 × s16 × s8 × s2  (58=32+16+8+2; 4 mults).

        let mut noctopentaactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s58 = s32.saturating_mul(s16).saturating_mul(s8).saturating_mul(s2);
            noctopentaactc_acc = noctopentaactc_acc.saturating_add(s58);
        }
        let noctopentaactc = noctopentaactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHOCTOPENTAACTC (S-Heptapentacontic edge-sum) and NBASO (S-Variant Sombor α=104).
        //
        //    NHOCTOPENTAACTC(G) = Σ_{uv∈E} (S_u+S_v)^57  (exact u128→u64; S-Heptapentacontic edge-sum)
        //    Extends: → NHHEPTPENTAACTC=Σ(S+S)⁵⁶ (topo83) → NHOCTOPENTAACTC=Σ(S+S)⁵⁷ (topo84)
        //    NHOCTOPENTAACTC = |E|·(2S)^57 = 144115188075855872|E|·S^57 for S-regular.
        //    Overflow per edge: (2×16129)^57 → saturating u128 accumulator.
        //    Implementation: ss^57 = ss32 × ss16 × ss8 × ss  (57=32+16+8+1; 4 mults).
        //
        //    NBASO(G) = Σ_{uv∈E} (S_u²+S_v²)^52  (exact u128→u64; S-Variant Sombor α=104)
        //    S-variant generalised Sombor SO^α with α=104: exact integer (no isqrt).
        //    NAZSO(α=102,topo83) → NBASO(α=104,topo84). (4th-pass BA; first of NB series.)
        //    NBASO = |E|·(2S²)^52 = 4503599627370496|E|·S^104 for S-regular.
        //    Overflow per edge: (2×16129²)^52 → saturating u128 accumulator.
        //    Implementation: s2s^52 = s2s32 × s2s16 × s2s4  (52=32+16+4; 3 mults — efficient!).

        let mut nhoctopentaactc_acc: u128 = 0;
        let mut nbaso_acc:           u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHOCTOPENTAACTC: (S_a + S_b)^57 = ss32 × ss16 × ss8 × ss  (57=32+16+8+1; 4 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss57  = ss32.saturating_mul(ss16).saturating_mul(ss8).saturating_mul(ss);
                    nhoctopentaactc_acc = nhoctopentaactc_acc.saturating_add(ss57);
                    // NBASO: (S_a² + S_b²)^52 = s2s32 × s2s16 × s2s4  (52=32+16+4; 3 mults — efficient!)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s52 = s2s32.saturating_mul(s2s16).saturating_mul(s2s4);
                    nbaso_acc = nbaso_acc.saturating_add(s2s52);
                }
            }
        }
        let nhoctopentaactc = nhoctopentaactc_acc.min(u64::MAX as u128) as u64;
        let nbaso           = nbaso_acc.min(u64::MAX as u128) as u64;

        (noctopentaactc, nhoctopentaactc, nbaso, edge_count, nc)
    }

    pub fn graph_topo_indices85_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NNONAPENTAACTC (S-Nonapentacontic vertex sum = Σ_v S(v)^59).
        //
        //    NNONAPENTAACTC(G) = Σ_v S(v)^59  (exact u128→u64; S-Nonapentacontic vertex sum)
        //
        //    Extends: → NOCTOPENTAACTC=Σ S⁵⁸ (topo84) → NNONAPENTAACTC=Σ S⁵⁹ (topo85)
        //    Tenth and last of the pentacontic (50-59) series.
        //    NNONAPENTAACTC = n·S^59 for S-regular.
        //    Overflow: S^59 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^59 = s32 × s16 × s8 × s2 × s  (59=32+16+8+2+1; 5 mults).

        let mut nnonapentaactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s59 = s32.saturating_mul(s16).saturating_mul(s8).saturating_mul(s2).saturating_mul(s);
            nnonapentaactc_acc = nnonapentaactc_acc.saturating_add(s59);
        }
        let nnonapentaactc = nnonapentaactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHNONAPENTAACTC (S-Octapentacontic edge-sum) and NBBSO (S-Variant Sombor α=106).
        //
        //    NHNONAPENTAACTC(G) = Σ_{uv∈E} (S_u+S_v)^58  (exact u128→u64; S-Octapentacontic edge-sum)
        //    Extends: → NHOCTOPENTAACTC=Σ(S+S)⁵⁷ (topo84) → NHNONAPENTAACTC=Σ(S+S)⁵⁸ (topo85)
        //    NHNONAPENTAACTC = |E|·(2S)^58 = 288230376151711744|E|·S^58 for S-regular.
        //    Overflow per edge: (2×16129)^58 → saturating u128 accumulator.
        //    Implementation: ss^58 = ss32 × ss16 × ss8 × ss2  (58=32+16+8+2; 4 mults — efficient!).
        //
        //    NBBSO(G) = Σ_{uv∈E} (S_u²+S_v²)^53  (exact u128→u64; S-Variant Sombor α=106)
        //    S-variant generalised Sombor SO^α with α=106: exact integer (no isqrt).
        //    NBASO(α=104,topo84) → NBBSO(α=106,topo85). (4th-pass BB; second of NB series.)
        //    NBBSO = |E|·(2S²)^53 = 9007199254740992|E|·S^106 for S-regular.
        //    Overflow per edge: (2×16129²)^53 → saturating u128 accumulator.
        //    Implementation: s2s^53 = s2s32 × s2s16 × s2s4 × s2s  (53=32+16+4+1; 4 mults).

        let mut nhnonapentaactc_acc: u128 = 0;
        let mut nbbso_acc:           u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHNONAPENTAACTC: (S_a + S_b)^58 = ss32 × ss16 × ss8 × ss2  (58=32+16+8+2; 4 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss58  = ss32.saturating_mul(ss16).saturating_mul(ss8).saturating_mul(ss2);
                    nhnonapentaactc_acc = nhnonapentaactc_acc.saturating_add(ss58);
                    // NBBSO: (S_a² + S_b²)^53 = s2s32 × s2s16 × s2s4 × s2s  (53=32+16+4+1; 4 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s53 = s2s32.saturating_mul(s2s16).saturating_mul(s2s4).saturating_mul(s2s);
                    nbbso_acc = nbbso_acc.saturating_add(s2s53);
                }
            }
        }
        let nhnonapentaactc = nhnonapentaactc_acc.min(u64::MAX as u128) as u64;
        let nbbso           = nbbso_acc.min(u64::MAX as u128) as u64;

        (nnonapentaactc, nhnonapentaactc, nbbso, edge_count, nc)
    }

    pub fn graph_topo_indices86_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEXAACTC (S-Hexacontic vertex sum = Σ_v S(v)^60).
        //
        //    NHEXAACTC(G) = Σ_v S(v)^60  (exact u128→u64; S-Hexacontic vertex sum)
        //
        //    Extends: NNONAPENTAACTC=Σ S⁵⁹ (topo85) → NHEXAACTC=Σ S⁶⁰ (topo86).
        //    First of the hexacontic (60-69) series.
        //    NHEXAACTC = n·S^60 for S-regular.
        //    Overflow: S^60 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^60 = s32 × s16 × s8 × s4  (60=32+16+8+4; 4 mults — efficient!).

        let mut nhexaactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s60 = s32.saturating_mul(s16).saturating_mul(s8).saturating_mul(s4);
            nhexaactc_acc = nhexaactc_acc.saturating_add(s60);
        }
        let nhexaactc = nhexaactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEXAACTC (S-Nonapentacontic edge-sum) and NBCSO (S-Variant Sombor α=108).
        //
        //    NHHEXAACTC(G) = Σ_{uv∈E} (S_u+S_v)^59  (exact u128→u64; S-Nonapentacontic edge-sum)
        //    Extends: NHNONAPENTAACTC=Σ(S+S)⁵⁸ (topo85) → NHHEXAACTC=Σ(S+S)⁵⁹ (topo86).
        //    NHHEXAACTC = |E|·(2S)^59 = 576460752303423488|E|·S^59 for S-regular.
        //    Overflow per edge: (2×16129)^59 → saturating u128 accumulator.
        //    Implementation: ss^59 = ss32 × ss16 × ss8 × ss2 × ss  (59=32+16+8+2+1; 5 mults).
        //
        //    NBCSO(G) = Σ_{uv∈E} (S_u²+S_v²)^54  (exact u128→u64; S-Variant Sombor α=108)
        //    S-variant generalised Sombor SO^α with α=108: exact integer (no isqrt).
        //    NBBSO(α=106,topo85) → NBCSO(α=108,topo86). (3rd of NB series, letter C.)
        //    NBCSO = |E|·(2S²)^54 = 18014398509481984|E|·S^108 for S-regular.
        //    Overflow per edge: (2×16129²)^54 → saturating u128 accumulator.
        //    Implementation: s2s^54 = s2s32 × s2s16 × s2s4 × s2s2  (54=32+16+4+2; 4 mults).

        let mut nhhexaactc_acc: u128 = 0;
        let mut nbcso_acc:      u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHHEXAACTC: (S_a + S_b)^59 = ss32 × ss16 × ss8 × ss2 × ss  (59=32+16+8+2+1; 5 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss59  = ss32.saturating_mul(ss16).saturating_mul(ss8).saturating_mul(ss2).saturating_mul(ss);
                    nhhexaactc_acc = nhhexaactc_acc.saturating_add(ss59);
                    // NBCSO: (S_a² + S_b²)^54 = s2s32 × s2s16 × s2s4 × s2s2  (54=32+16+4+2; 4 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s54 = s2s32.saturating_mul(s2s16).saturating_mul(s2s4).saturating_mul(s2s2);
                    nbcso_acc = nbcso_acc.saturating_add(s2s54);
                }
            }
        }
        let nhhexaactc = nhhexaactc_acc.min(u64::MAX as u128) as u64;
        let nbcso      = nbcso_acc.min(u64::MAX as u128) as u64;

        (nhexaactc, nhhexaactc, nbcso, edge_count, nc)
    }

    pub fn graph_topo_indices87_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEXAENACTC (S-Hexaencontic vertex sum = Σ_v S(v)^61).
        //
        //    NHEXAENACTC(G) = Σ_v S(v)^61  (exact u128→u64; S-Hexaencontic vertex sum)
        //
        //    Extends: NHEXAACTC=Σ S⁶⁰ (topo86) → NHEXAENACTC=Σ S⁶¹ (topo87).
        //    Second of the hexacontic (60-69) series.
        //    NHEXAENACTC = n·S^61 for S-regular.
        //    Overflow: S^61 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^61 = s32 × s16 × s8 × s4 × s  (61=32+16+8+4+1; 5 mults).

        let mut nhexaenactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s61 = s32.saturating_mul(s16).saturating_mul(s8).saturating_mul(s4).saturating_mul(s);
            nhexaenactc_acc = nhexaenactc_acc.saturating_add(s61);
        }
        let nhexaenactc = nhexaenactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEXAENACTC (S-Hexacontic edge-sum) and NBDSO (S-Variant Sombor α=110).
        //
        //    NHHEXAENACTC(G) = Σ_{uv∈E} (S_u+S_v)^60  (exact u128→u64; S-Hexacontic edge-sum)
        //    Extends: NHHEXAACTC=Σ(S+S)⁵⁹ (topo86) → NHHEXAENACTC=Σ(S+S)⁶⁰ (topo87).
        //    NHHEXAENACTC = |E|·(2S)^60 = 1152921504606846976|E|·S^60 for S-regular.
        //    Overflow per edge: (2×16129)^60 → saturating u128 accumulator.
        //    Implementation: ss^60 = ss32 × ss16 × ss8 × ss4  (60=32+16+8+4; 4 mults — efficient!).
        //
        //    NBDSO(G) = Σ_{uv∈E} (S_u²+S_v²)^55  (exact u128→u64; S-Variant Sombor α=110)
        //    S-variant generalised Sombor SO^α with α=110: exact integer (no isqrt).
        //    NBCSO(α=108,topo86) → NBDSO(α=110,topo87). (4th of NB series, letter D.)
        //    NBDSO = |E|·(2S²)^55 = 36028797018963968|E|·S^110 for S-regular.
        //    Overflow per edge: (2×16129²)^55 → saturating u128 accumulator.
        //    Implementation: s2s^55 = s2s32 × s2s16 × s2s4 × s2s2 × s2s  (55=32+16+4+2+1; 5 mults).

        let mut nhhexaenactc_acc: u128 = 0;
        let mut nbdso_acc:        u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHHEXAENACTC: (S_a + S_b)^60 = ss32 × ss16 × ss8 × ss4  (60=32+16+8+4; 4 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss60  = ss32.saturating_mul(ss16).saturating_mul(ss8).saturating_mul(ss4);
                    nhhexaenactc_acc = nhhexaenactc_acc.saturating_add(ss60);
                    // NBDSO: (S_a² + S_b²)^55 = s2s32 × s2s16 × s2s4 × s2s2 × s2s  (55=32+16+4+2+1; 5 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s55 = s2s32.saturating_mul(s2s16).saturating_mul(s2s4).saturating_mul(s2s2).saturating_mul(s2s);
                    nbdso_acc = nbdso_acc.saturating_add(s2s55);
                }
            }
        }
        let nhhexaenactc = nhhexaenactc_acc.min(u64::MAX as u128) as u64;
        let nbdso        = nbdso_acc.min(u64::MAX as u128) as u64;

        (nhexaenactc, nhhexaenactc, nbdso, edge_count, nc)
    }

    pub fn graph_topo_indices88_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEXADYACTC (S-Hexadycontic vertex sum = Σ_v S(v)^62).
        //
        //    NHEXADYACTC(G) = Σ_v S(v)^62  (exact u128→u64; S-Hexadycontic vertex sum)
        //
        //    Extends: NHEXAENACTC=Σ S⁶¹ (topo87) → NHEXADYACTC=Σ S⁶² (topo88).
        //    Third of the hexacontic (60-69) series.
        //    NHEXADYACTC = n·S^62 for S-regular.
        //    Overflow: S^62 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^62 = s32 × s16 × s8 × s4 × s2  (62=32+16+8+4+2; 5 mults).

        let mut nhexadyactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s62 = s32.saturating_mul(s16).saturating_mul(s8).saturating_mul(s4).saturating_mul(s2);
            nhexadyactc_acc = nhexadyactc_acc.saturating_add(s62);
        }
        let nhexadyactc = nhexadyactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEXADYACTC (S-Hexaencontic edge-sum) and NBESO (S-Variant Sombor α=112).
        //
        //    NHHEXADYACTC(G) = Σ_{uv∈E} (S_u+S_v)^61  (exact u128→u64; S-Hexaencontic edge-sum)
        //    Extends: NHHEXAENACTC=Σ(S+S)⁶⁰ (topo87) → NHHEXADYACTC=Σ(S+S)⁶¹ (topo88).
        //    NHHEXADYACTC = |E|·(2S)^61 = 2305843009213693952|E|·S^61 for S-regular.
        //    Overflow per edge: (2×16129)^61 → saturating u128 accumulator.
        //    Implementation: ss^61 = ss32 × ss16 × ss8 × ss4 × ss  (61=32+16+8+4+1; 5 mults).
        //
        //    NBESO(G) = Σ_{uv∈E} (S_u²+S_v²)^56  (exact u128→u64; S-Variant Sombor α=112)
        //    S-variant generalised Sombor SO^α with α=112: exact integer (no isqrt).
        //    NBDSO(α=110,topo87) → NBESO(α=112,topo88). (5th of NB series, letter E.)
        //    NBESO = |E|·(2S²)^56 = 72057594037927936|E|·S^112 for S-regular.
        //    Overflow per edge: (2×16129²)^56 → saturating u128 accumulator.
        //    Implementation: s2s^56 = s2s32 × s2s16 × s2s8  (56=32+16+8; 3 mults — efficient!).

        let mut nhhexadyactc_acc: u128 = 0;
        let mut nbeso_acc:        u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHHEXADYACTC: (S_a + S_b)^61 = ss32 × ss16 × ss8 × ss4 × ss  (61=32+16+8+4+1; 5 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss61  = ss32.saturating_mul(ss16).saturating_mul(ss8).saturating_mul(ss4).saturating_mul(ss);
                    nhhexadyactc_acc = nhhexadyactc_acc.saturating_add(ss61);
                    // NBESO: (S_a² + S_b²)^56 = s2s32 × s2s16 × s2s8  (56=32+16+8; 3 mults — efficient!)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s56 = s2s32.saturating_mul(s2s16).saturating_mul(s2s8);
                    nbeso_acc = nbeso_acc.saturating_add(s2s56);
                }
            }
        }
        let nhhexadyactc = nhhexadyactc_acc.min(u64::MAX as u128) as u64;
        let nbeso        = nbeso_acc.min(u64::MAX as u128) as u64;

        (nhexadyactc, nhhexadyactc, nbeso, edge_count, nc)
    }

    pub fn graph_topo_indices89_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEXATRIACTC (S-Hexatricontic vertex sum = Σ_v S(v)^63).
        //
        //    NHEXATRIACTC(G) = Σ_v S(v)^63  (exact u128→u64; S-Hexatricontic vertex sum)
        //
        //    Extends: NHEXADYACTC=Σ S⁶² (topo88) → NHEXATRIACTC=Σ S⁶³ (topo89).
        //    Fourth of the hexacontic (60-69) series.
        //    NHEXATRIACTC = n·S^63 for S-regular.
        //    Overflow: S^63 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^63 = s32 × s16 × s8 × s4 × s2 × s  (63=32+16+8+4+2+1; 6 mults).

        let mut nhexatriactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s63 = s32.saturating_mul(s16).saturating_mul(s8).saturating_mul(s4).saturating_mul(s2).saturating_mul(s);
            nhexatriactc_acc = nhexatriactc_acc.saturating_add(s63);
        }
        let nhexatriactc = nhexatriactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEXATRIACTC (S-Hexatricontic edge-sum) and NBFSO (S-Variant Sombor α=114).
        //
        //    NHHEXATRIACTC(G) = Σ_{uv∈E} (S_u+S_v)^62  (exact u128→u64; S-Hexatricontic edge-sum)
        //    Extends: NHHEXADYACTC=Σ(S+S)⁶¹ (topo88) → NHHEXATRIACTC=Σ(S+S)⁶² (topo89).
        //    NHHEXATRIACTC = |E|·(2S)^62 = 4611686018427387904|E|·S^62 for S-regular.
        //    Overflow per edge: (2×16129)^62 → saturating u128 accumulator.
        //    Implementation: ss^62 = ss32 × ss16 × ss8 × ss4 × ss2  (62=32+16+8+4+2; 5 mults).
        //
        //    NBFSO(G) = Σ_{uv∈E} (S_u²+S_v²)^57  (exact u128→u64; S-Variant Sombor α=114)
        //    S-variant generalised Sombor SO^α with α=114: exact integer (no isqrt).
        //    NBESO(α=112,topo88) → NBFSO(α=114,topo89). (6th of NB series, letter F.)
        //    NBFSO = |E|·(2S²)^57 = 144115188075855872|E|·S^114 for S-regular.
        //    Overflow per edge: (2×16129²)^57 → saturating u128 accumulator.
        //    Implementation: s2s^57 = s2s32 × s2s16 × s2s8 × s2s  (57=32+16+8+1; 4 mults).

        let mut nhhexatriactc_acc: u128 = 0;
        let mut nbfso_acc:         u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHHEXATRIACTC: (S_a + S_b)^62 = ss32 × ss16 × ss8 × ss4 × ss2  (62=32+16+8+4+2; 5 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss62  = ss32.saturating_mul(ss16).saturating_mul(ss8).saturating_mul(ss4).saturating_mul(ss2);
                    nhhexatriactc_acc = nhhexatriactc_acc.saturating_add(ss62);
                    // NBFSO: (S_a² + S_b²)^57 = s2s32 × s2s16 × s2s8 × s2s  (57=32+16+8+1; 4 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s57 = s2s32.saturating_mul(s2s16).saturating_mul(s2s8).saturating_mul(s2s);
                    nbfso_acc = nbfso_acc.saturating_add(s2s57);
                }
            }
        }
        let nhhexatriactc = nhhexatriactc_acc.min(u64::MAX as u128) as u64;
        let nbfso         = nbfso_acc.min(u64::MAX as u128) as u64;

        (nhexatriactc, nhhexatriactc, nbfso, edge_count, nc)
    }

    pub fn graph_topo_indices90_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEXATETRAACTC (S-Hexacontictetradic vertex sum = Σ_v S(v)^64).
        //
        //    NHEXATETRAACTC(G) = Σ_v S(v)^64  (exact u128→u64; S-Hexacontictetradic vertex sum)
        //
        //    Extends: NHEXATRIACTC=Σ S⁶³ (topo89) → NHEXATETRAACTC=Σ S⁶⁴ (topo90).
        //    Fifth of the hexacontic (60-69) series.
        //    NHEXATETRAACTC = n·S^64 for S-regular.
        //    Overflow: S^64 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^64 = s32 × s32  (64=32+32; 1 final mult; 6 squarings total).

        let mut nhexatetraactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            nhexatetraactc_acc = nhexatetraactc_acc.saturating_add(s64);
        }
        let nhexatetraactc = nhexatetraactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEXATETRAACTC (S-Hexacontictetradic edge-sum) and NBGSO (S-Variant Sombor α=116).
        //
        //    NHHEXATETRAACTC(G) = Σ_{uv∈E} (S_u+S_v)^63  (exact u128→u64; S-Hexacontictetradic edge-sum)
        //    Extends: NHHEXATRIACTC=Σ(S+S)⁶² (topo89) → NHHEXATETRAACTC=Σ(S+S)⁶³ (topo90).
        //    NHHEXATETRAACTC = |E|·(2S)^63 = 9223372036854775808|E|·S^63 for S-regular.
        //    Overflow per edge: (2×16129)^63 → saturating u128 accumulator.
        //    Implementation: ss^63 = ss32 × ss16 × ss8 × ss4 × ss2 × ss  (63=32+16+8+4+2+1; 6 mults).
        //
        //    NBGSO(G) = Σ_{uv∈E} (S_u²+S_v²)^58  (exact u128→u64; S-Variant Sombor α=116)
        //    S-variant generalised Sombor SO^α with α=116: exact integer (no isqrt).
        //    NBFSO(α=114,topo89) → NBGSO(α=116,topo90). (7th of NB series, letter G.)
        //    NBGSO = |E|·(2S²)^58 = 288230376151711744|E|·S^116 for S-regular.
        //    Overflow per edge: (2×16129²)^58 → saturating u128 accumulator.
        //    Implementation: s2s^58 = s2s32 × s2s16 × s2s8 × s2s2  (58=32+16+8+2; 4 mults).

        let mut nhhexatetraactc_acc: u128 = 0;
        let mut nbgso_acc:           u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHHEXATETRAACTC: (S_a + S_b)^63 = ss32 × ss16 × ss8 × ss4 × ss2 × ss  (6 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss63  = ss32.saturating_mul(ss16).saturating_mul(ss8).saturating_mul(ss4).saturating_mul(ss2).saturating_mul(ss);
                    nhhexatetraactc_acc = nhhexatetraactc_acc.saturating_add(ss63);
                    // NBGSO: (S_a² + S_b²)^58 = s2s32 × s2s16 × s2s8 × s2s2  (58=32+16+8+2; 4 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s58 = s2s32.saturating_mul(s2s16).saturating_mul(s2s8).saturating_mul(s2s2);
                    nbgso_acc = nbgso_acc.saturating_add(s2s58);
                }
            }
        }
        let nhhexatetraactc = nhhexatetraactc_acc.min(u64::MAX as u128) as u64;
        let nbgso           = nbgso_acc.min(u64::MAX as u128) as u64;

        (nhexatetraactc, nhhexatetraactc, nbgso, edge_count, nc)
    }

    pub fn graph_topo_indices91_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEXAPENTACTC (S-Hexapentacontic vertex sum = Σ_v S(v)^65).
        //
        //    NHEXAPENTACTC(G) = Σ_v S(v)^65  (exact u128→u64; S-Hexapentacontic vertex sum)
        //
        //    Extends: NHEXATETRAACTC=Σ S⁶⁴ (topo90) → NHEXAPENTACTC=Σ S⁶⁵ (topo91).
        //    Sixth of the hexacontic (60-69) series.
        //    NHEXAPENTACTC = n·S^65 for S-regular.
        //    Overflow: S^65 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^65 = s64 × s  (65=64+1; s64=s32×s32; 7 mults total).

        let mut nhexapentactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s65 = s64.saturating_mul(s);
            nhexapentactc_acc = nhexapentactc_acc.saturating_add(s65);
        }
        let nhexapentactc = nhexapentactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEXAPENTACTC (S-Hexapentacontic edge-sum) and NBHSO (S-Variant Sombor α=118).
        //
        //    NHHEXAPENTACTC(G) = Σ_{uv∈E} (S_u+S_v)^64  (exact u128→u64; S-Hexapentacontic edge-sum)
        //    Extends: NHHEXATETRAACTC=Σ(S+S)⁶³ (topo90) → NHHEXAPENTACTC=Σ(S+S)⁶⁴ (topo91).
        //    NHHEXAPENTACTC = |E|·(2S)^64 = 18446744073709551616|E|·S^64 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^64 → saturating u128 accumulator.
        //    Implementation: ss^64 = ss32 × ss32  (64=32+32; 6 squarings; EFFICIENT — all powers of 2).
        //
        //    NBHSO(G) = Σ_{uv∈E} (S_u²+S_v²)^59  (exact u128→u64; S-Variant Sombor α=118)
        //    S-variant generalised Sombor SO^α with α=118: exact integer (no isqrt).
        //    NBGSO(α=116,topo90) → NBHSO(α=118,topo91). (8th of NB series, letter H.)
        //    NBHSO = |E|·(2S²)^59 = 576460752303423488|E|·S^118 for S-regular.
        //    Overflow per edge: (2×16129²)^59 → saturating u128 accumulator.
        //    Implementation: s2s^59 = s2s32 × s2s16 × s2s8 × s2s2 × s2s  (59=32+16+8+2+1; 5 mults).

        let mut nhhexapentactc_acc: u128 = 0;
        let mut nbhso_acc:          u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHHEXAPENTACTC: (S_a + S_b)^64 = ss32 × ss32  (6 squarings)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss64  = ss32.saturating_mul(ss32);
                    nhhexapentactc_acc = nhhexapentactc_acc.saturating_add(ss64);
                    // NBHSO: (S_a² + S_b²)^59 = s2s32 × s2s16 × s2s8 × s2s2 × s2s  (59=32+16+8+2+1; 5 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s59 = s2s32.saturating_mul(s2s16).saturating_mul(s2s8).saturating_mul(s2s2).saturating_mul(s2s);
                    nbhso_acc = nbhso_acc.saturating_add(s2s59);
                }
            }
        }
        let nhhexapentactc = nhhexapentactc_acc.min(u64::MAX as u128) as u64;
        let nbhso          = nbhso_acc.min(u64::MAX as u128) as u64;

        (nhexapentactc, nhhexapentactc, nbhso, edge_count, nc)
    }

    pub fn graph_topo_indices92_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEXAHEXAACTC (S-Hexahexacontic vertex sum = Σ_v S(v)^66).
        //
        //    NHEXAHEXAACTC(G) = Σ_v S(v)^66  (exact u128→u64; S-Hexahexacontic vertex sum)
        //
        //    Extends: NHEXAPENTACTC=Σ S⁶⁵ (topo91) → NHEXAHEXAACTC=Σ S⁶⁶ (topo92).
        //    Seventh of the hexacontic (60-69) series.
        //    NHEXAHEXAACTC = n·S^66 for S-regular.
        //    Overflow: S^66 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^66 = s64 × s2  (66=64+2; s2=s×s, s64=s32×s32; 7 mults total).

        let mut nhexahexaactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s66 = s64.saturating_mul(s2);
            nhexahexaactc_acc = nhexahexaactc_acc.saturating_add(s66);
        }
        let nhexahexaactc = nhexahexaactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEXAHEXAACTC (S-Hexahexacontic edge-sum) and NBISOS (S-Variant Sombor α=120).
        //
        //    NHHEXAHEXAACTC(G) = Σ_{uv∈E} (S_u+S_v)^65  (exact u128→u64; S-Hexahexacontic edge-sum)
        //    Extends: NHHEXAPENTACTC=Σ(S+S)⁶⁴ (topo91) → NHHEXAHEXAACTC=Σ(S+S)⁶⁵ (topo92).
        //    NHHEXAHEXAACTC = |E|·(2S)^65 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^65 → saturating u128 accumulator.
        //    Implementation: ss^65 = ss64 × ss  (65=64+1; ss64=ss32×ss32; 7 mults).
        //
        //    NBISOS(G) = Σ_{uv∈E} (S_u²+S_v²)^60  (exact u128→u64; S-Variant Sombor α=120)
        //    S-variant generalised Sombor SO^α with α=120: exact integer (no isqrt).
        //    NBHSO(α=118,topo91) → NBISOS(α=120,topo92). (9th of NB series, letter I.)
        //    NBISOS = |E|·(2S²)^60 for S-regular.
        //    Overflow per edge: (2×16129²)^60 → saturating u128 accumulator.
        //    Implementation: s2s^60 = s2s32 × s2s16 × s2s8 × s2s4  (60=32+16+8+4; 4 mults — EFFICIENT).

        let mut nhhexahexaactc_acc: u128 = 0;
        let mut nbisos_acc:          u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHHEXAHEXAACTC: (S_a + S_b)^65 = ss64 × ss  (7 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss64  = ss32.saturating_mul(ss32);
                    let ss65  = ss64.saturating_mul(ss);
                    nhhexahexaactc_acc = nhhexahexaactc_acc.saturating_add(ss65);
                    // NBISOS: (S_a² + S_b²)^60 = s2s32 × s2s16 × s2s8 × s2s4  (60=32+16+8+4; 4 mults — EFFICIENT)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s60 = s2s32.saturating_mul(s2s16).saturating_mul(s2s8).saturating_mul(s2s4);
                    nbisos_acc = nbisos_acc.saturating_add(s2s60);
                }
            }
        }
        let nhhexahexaactc = nhhexahexaactc_acc.min(u64::MAX as u128) as u64;
        let nbisos          = nbisos_acc.min(u64::MAX as u128) as u64;

        (nhexahexaactc, nhhexahexaactc, nbisos, edge_count, nc)
    }

    pub fn graph_topo_indices93_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEXAHEPTACTC (S-Hexaheptacontic vertex sum = Σ_v S(v)^67).
        //
        //    NHEXAHEPTACTC(G) = Σ_v S(v)^67  (exact u128→u64; S-Hexaheptacontic vertex sum)
        //
        //    Extends: NHEXAHEXAACTC=Σ S⁶⁶ (topo92) → NHEXAHEPTACTC=Σ S⁶⁷ (topo93).
        //    Eighth of the hexacontic (60-69) series.
        //    NHEXAHEPTACTC = n·S^67 for S-regular.
        //    Overflow: S^67 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^67 = s64 × s2 × s  (67=64+2+1; 8 mults total).

        let mut nhexaheptactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s66 = s64.saturating_mul(s2);
            let s67 = s66.saturating_mul(s);
            nhexaheptactc_acc = nhexaheptactc_acc.saturating_add(s67);
        }
        let nhexaheptactc = nhexaheptactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEXAHEPTACTC (S-Hexaheptacontic edge-sum) and NBJSO (S-Variant Sombor α=122).
        //
        //    NHHEXAHEPTACTC(G) = Σ_{uv∈E} (S_u+S_v)^66  (exact u128→u64; S-Hexaheptacontic edge-sum)
        //    Extends: NHHEXAHEXAACTC=Σ(S+S)^65 (topo92) → NHHEXAHEPTACTC=Σ(S+S)^66 (topo93).
        //    NHHEXAHEPTACTC = |E|·(2S)^66 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^66 → saturating u128 accumulator.
        //    Implementation: ss^66 = ss64 × ss2  (66=64+2; 7 mults).
        //
        //    NBJSO(G) = Σ_{uv∈E} (S_u²+S_v²)^61  (exact u128→u64; S-Variant Sombor α=122)
        //    S-variant generalised Sombor SO^α with α=122: exact integer (no isqrt).
        //    NBISOS(α=120,topo92) → NBJSO(α=122,topo93). (10th of NB series, letter J.)
        //    NBJSO = |E|·(2S²)^61 for S-regular.
        //    Overflow per edge: (2×16129²)^61 → saturating u128 accumulator.
        //    Implementation: s2s^61 = s2s32 × s2s16 × s2s8 × s2s4 × s2s  (61=32+16+8+4+1; 5 mults).

        let mut nhhexaheptactc_acc: u128 = 0;
        let mut nbjso_acc:           u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHHEXAHEPTACTC: (S_a + S_b)^66 = ss64 × ss2  (7 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss64  = ss32.saturating_mul(ss32);
                    let ss66  = ss64.saturating_mul(ss2);
                    nhhexaheptactc_acc = nhhexaheptactc_acc.saturating_add(ss66);
                    // NBJSO: (S_a² + S_b²)^61 = s2s32 × s2s16 × s2s8 × s2s4 × s2s  (61=32+16+8+4+1; 5 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s61 = s2s32.saturating_mul(s2s16).saturating_mul(s2s8).saturating_mul(s2s4).saturating_mul(s2s);
                    nbjso_acc = nbjso_acc.saturating_add(s2s61);
                }
            }
        }
        let nhhexaheptactc = nhhexaheptactc_acc.min(u64::MAX as u128) as u64;
        let nbjso           = nbjso_acc.min(u64::MAX as u128) as u64;

        (nhexaheptactc, nhhexaheptactc, nbjso, edge_count, nc)
    }

    pub fn graph_topo_indices94_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEXAOCTACTC (S-Hexaoctatontic vertex sum = Σ_v S(v)^68).
        //
        //    NHEXAOCTACTC(G) = Σ_v S(v)^68  (exact u128→u64; S-Hexaoctatontic vertex sum)
        //
        //    Extends: NHEXAHEPTACTC=Σ S⁶⁷ (topo93) → NHEXAOCTACTC=Σ S⁶⁸ (topo94).
        //    Ninth of the hexacontic (60-69) series.
        //    NHEXAOCTACTC = n·S^68 for S-regular.
        //    Overflow: S^68 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^68 = s64 × s4  (68=64+4; 7 mults total).

        let mut nhexaoctactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s68 = s64.saturating_mul(s4);
            nhexaoctactc_acc = nhexaoctactc_acc.saturating_add(s68);
        }
        let nhexaoctactc = nhexaoctactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEXAOCTACTC (S-Hexaoctatontic edge-sum) and NBKSO (S-Variant Sombor α=124).
        //
        //    NHHEXAOCTACTC(G) = Σ_{uv∈E} (S_u+S_v)^67  (exact u128→u64; S-Hexaoctatontic edge-sum)
        //    Extends: NHHEXAHEPTACTC=Σ(S+S)^66 (topo93) → NHHEXAOCTACTC=Σ(S+S)^67 (topo94).
        //    NHHEXAOCTACTC = |E|·(2S)^67 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^67 → saturating u128 accumulator.
        //    Implementation: ss^67 = ss64 × ss2 × ss  (67=64+2+1; 8 mults).
        //
        //    NBKSO(G) = Σ_{uv∈E} (S_u²+S_v²)^62  (exact u128→u64; S-Variant Sombor α=124)
        //    S-variant generalised Sombor SO^α with α=124: exact integer (no isqrt).
        //    NBJSO(α=122,topo93) → NBKSO(α=124,topo94). (11th of NB series, letter K.)
        //    NBKSO = |E|·(2S²)^62 for S-regular.
        //    Overflow per edge: (2×16129²)^62 → saturating u128 accumulator.
        //    Implementation: s2s^62 = s2s32 × s2s16 × s2s8 × s2s4 × s2s2  (62=32+16+8+4+2; 5 mults).

        let mut nhhexaoctactc_acc: u128 = 0;
        let mut nbkso_acc:          u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHHEXAOCTACTC: (S_a + S_b)^67 = ss64 × ss2 × ss  (8 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss64  = ss32.saturating_mul(ss32);
                    let ss66  = ss64.saturating_mul(ss2);
                    let ss67  = ss66.saturating_mul(ss);
                    nhhexaoctactc_acc = nhhexaoctactc_acc.saturating_add(ss67);
                    // NBKSO: (S_a² + S_b²)^62 = s2s32 × s2s16 × s2s8 × s2s4 × s2s2  (62=32+16+8+4+2; 5 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s62 = s2s32.saturating_mul(s2s16).saturating_mul(s2s8).saturating_mul(s2s4).saturating_mul(s2s2);
                    nbkso_acc = nbkso_acc.saturating_add(s2s62);
                }
            }
        }
        let nhhexaoctactc = nhhexaoctactc_acc.min(u64::MAX as u128) as u64;
        let nbkso          = nbkso_acc.min(u64::MAX as u128) as u64;

        (nhexaoctactc, nhhexaoctactc, nbkso, edge_count, nc)
    }

    pub fn graph_topo_indices95_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEXAENNACTC (S-Hexaennacontic vertex sum = Σ_v S(v)^69).
        //
        //    NHEXAENNACTC(G) = Σ_v S(v)^69  (exact u128→u64; S-Hexaennacontic vertex sum)
        //
        //    Extends: NHEXAOCTACTC=Σ S⁶⁸ (topo94) → NHEXAENNACTC=Σ S⁶⁹ (topo95).
        //    TENTH (last) of the hexacontic (60-69) series. Completes the series.
        //    NHEXAENNACTC = n·S^69 for S-regular.
        //    Overflow: S^69 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^69 = s64 × s4 × s  (69=64+4+1; 8 mults total).

        let mut nhexaennactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s68 = s64.saturating_mul(s4);
            let s69 = s68.saturating_mul(s);
            nhexaennactc_acc = nhexaennactc_acc.saturating_add(s69);
        }
        let nhexaennactc = nhexaennactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEXAENNACTC (S-Hexaennacontic edge-sum) and NBLSO (S-Variant Sombor α=126).
        //
        //    NHHEXAENNACTC(G) = Σ_{uv∈E} (S_u+S_v)^68  (exact u128→u64; S-Hexaennacontic edge-sum)
        //    Extends: NHHEXAOCTACTC=Σ(S+S)^67 (topo94) → NHHEXAENNACTC=Σ(S+S)^68 (topo95).
        //    NHHEXAENNACTC = |E|·(2S)^68 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^68 → saturating u128 accumulator.
        //    Implementation: ss^68 = ss64 × ss4  (68=64+4; 7 mults).
        //
        //    NBLSO(G) = Σ_{uv∈E} (S_u²+S_v²)^63  (exact u128→u64; S-Variant Sombor α=126)
        //    S-variant generalised Sombor SO^α with α=126: exact integer (no isqrt).
        //    NBKSO(α=124,topo94) → NBLSO(α=126,topo95). (12th of NB series, letter L.)
        //    NBLSO = |E|·(2S²)^63 for S-regular.
        //    Overflow per edge: (2×16129²)^63 → saturating u128 accumulator.
        //    Implementation: s2s^63 = s2s32 × s2s16 × s2s8 × s2s4 × s2s2 × s2s  (63=32+16+8+4+2+1; 6 mults).

        let mut nhhexaennactc_acc: u128 = 0;
        let mut nblso_acc:          u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHHEXAENNACTC: (S_a + S_b)^68 = ss64 × ss4  (7 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss64  = ss32.saturating_mul(ss32);
                    let ss68  = ss64.saturating_mul(ss4);
                    nhhexaennactc_acc = nhhexaennactc_acc.saturating_add(ss68);
                    // NBLSO: (S_a² + S_b²)^63 = s2s32 × s2s16 × s2s8 × s2s4 × s2s2 × s2s  (63=32+16+8+4+2+1; 6 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s63 = s2s32.saturating_mul(s2s16).saturating_mul(s2s8).saturating_mul(s2s4).saturating_mul(s2s2).saturating_mul(s2s);
                    nblso_acc = nblso_acc.saturating_add(s2s63);
                }
            }
        }
        let nhhexaennactc = nhhexaennactc_acc.min(u64::MAX as u128) as u64;
        let nblso          = nblso_acc.min(u64::MAX as u128) as u64;

        (nhexaennactc, nhhexaennactc, nblso, edge_count, nc)
    }

    pub fn graph_topo_indices96_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEPTAACTC (S-Heptacontic vertex sum = Σ_v S(v)^70).
        //
        //    NHEPTAACTC(G) = Σ_v S(v)^70  (exact u128→u64; S-Heptacontic vertex sum)
        //
        //    Extends hexacontic series: NHEXAENNACTC=Σ S⁶⁹ (topo95) → NHEPTAACTC=Σ S⁷⁰ (topo96).
        //    FIRST of the heptacontic (70-79) series.
        //    NHEPTAACTC = n·S^70 for S-regular.
        //    Overflow: S^70 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^70 = s64 × s4 × s2  (70=64+4+2; 8 mults total).

        let mut nheptaactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s68 = s64.saturating_mul(s4);
            let s70 = s68.saturating_mul(s2);
            nheptaactc_acc = nheptaactc_acc.saturating_add(s70);
        }
        let nheptaactc = nheptaactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEPTAACTC (S-Heptacontic edge-sum) and NBMSO (S-Variant Sombor α=128).
        //
        //    NHHEPTAACTC(G) = Σ_{uv∈E} (S_u+S_v)^69  (exact u128→u64; S-Heptacontic edge-sum)
        //    Extends: NHHEXAENNACTC=Σ(S+S)^68 (topo95) → NHHEPTAACTC=Σ(S+S)^69 (topo96).
        //    NHHEPTAACTC = |E|·(2S)^69 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^69 → saturating u128 accumulator.
        //    Implementation: ss^69 = ss64 × ss4 × ss  (69=64+4+1; 8 mults).
        //
        //    NBMSO(G) = Σ_{uv∈E} (S_u²+S_v²)^64  (exact u128→u64; S-Variant Sombor α=128)
        //    S-variant generalised Sombor SO^α with α=128: exact integer (no isqrt).
        //    NBLSO(α=126,topo95) → NBMSO(α=128,topo96). (13th of NB series, letter M.)
        //    NBMSO = |E|·(2S²)^64 for S-regular.
        //    Overflow per edge: (2×16129²)^64 → saturating u128 accumulator.
        //    Implementation: s2s^64 = s2s32 × s2s32  (64=32+32; 7 mults total).

        let mut nhheptaactc_acc: u128 = 0;
        let mut nbmso_acc:        u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHHEPTAACTC: (S_a + S_b)^69 = ss64 × ss4 × ss  (8 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss64  = ss32.saturating_mul(ss32);
                    let ss68  = ss64.saturating_mul(ss4);
                    let ss69  = ss68.saturating_mul(ss);
                    nhheptaactc_acc = nhheptaactc_acc.saturating_add(ss69);
                    // NBMSO: (S_a² + S_b²)^64 = s2s32 × s2s32  (7 mults for s2s64)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s64 = s2s32.saturating_mul(s2s32);
                    nbmso_acc = nbmso_acc.saturating_add(s2s64);
                }
            }
        }
        let nhheptaactc = nhheptaactc_acc.min(u64::MAX as u128) as u64;
        let nbmso        = nbmso_acc.min(u64::MAX as u128) as u64;

        (nheptaactc, nhheptaactc, nbmso, edge_count, nc)
    }

    pub fn graph_topo_indices97_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEPTAENACTC (S-Heptaencontic vertex sum = Σ_v S(v)^71).
        //
        //    NHEPTAENACTC(G) = Σ_v S(v)^71  (exact u128→u64; S-Heptaencontic vertex sum)
        //
        //    Extends heptacontic series: NHEPTAACTC=Σ S⁷⁰ (topo96) → NHEPTAENACTC=Σ S⁷¹ (topo97).
        //    SECOND of the heptacontic (70-79) series.
        //    NHEPTAENACTC = n·S^71 for S-regular.
        //    Overflow: S^71 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^71 = s64 × s4 × s2 × s  (71=64+4+2+1; 9 mults total).

        let mut nheptaenactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s68 = s64.saturating_mul(s4);
            let s70 = s68.saturating_mul(s2);
            let s71 = s70.saturating_mul(s);
            nheptaenactc_acc = nheptaenactc_acc.saturating_add(s71);
        }
        let nheptaenactc = nheptaenactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEPTAENACTC (S-Heptaencontic edge-sum) and NBNSO (S-Variant Sombor α=130).
        //
        //    NHHEPTAENACTC(G) = Σ_{uv∈E} (S_u+S_v)^70  (exact u128→u64; S-Heptaencontic edge-sum)
        //    Extends: NHHEPTAACTC=Σ(S+S)^69 (topo96) → NHHEPTAENACTC=Σ(S+S)^70 (topo97).
        //    NHHEPTAENACTC = |E|·(2S)^70 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^70 → saturating u128 accumulator.
        //    Implementation: ss^70 = ss64 × ss4 × ss2  (70=64+4+2; 8 mults).
        //
        //    NBNSO(G) = Σ_{uv∈E} (S_u²+S_v²)^65  (exact u128→u64; S-Variant Sombor α=130)
        //    S-variant generalised Sombor SO^α with α=130: exact integer (no isqrt).
        //    NBMSO(α=128,topo96) → NBNSO(α=130,topo97). (14th of NB series, letter N.)
        //    NBNSO = |E|·(2S²)^65 for S-regular.
        //    Overflow per edge: (2×16129²)^65 → saturating u128 accumulator.
        //    Implementation: s2s^65 = s2s64 × s2s  (65=64+1; 7 mults total).

        let mut nhheptaenactc_acc: u128 = 0;
        let mut nbnso_acc:          u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHHEPTAENACTC: (S_a + S_b)^70 = ss64 × ss4 × ss2  (8 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss64  = ss32.saturating_mul(ss32);
                    let ss68  = ss64.saturating_mul(ss4);
                    let ss70  = ss68.saturating_mul(ss2);
                    nhheptaenactc_acc = nhheptaenactc_acc.saturating_add(ss70);
                    // NBNSO: (S_a² + S_b²)^65 = s2s64 × s2s  (7 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s64 = s2s32.saturating_mul(s2s32);
                    let s2s65 = s2s64.saturating_mul(s2s);
                    nbnso_acc = nbnso_acc.saturating_add(s2s65);
                }
            }
        }
        let nhheptaenactc = nhheptaenactc_acc.min(u64::MAX as u128) as u64;
        let nbnso          = nbnso_acc.min(u64::MAX as u128) as u64;

        (nheptaenactc, nhheptaenactc, nbnso, edge_count, nc)
    }

    pub fn graph_topo_indices98_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEPTADIACTC (S-Heptadicontic vertex sum = Σ_v S(v)^72).
        //
        //    NHEPTADIACTC(G) = Σ_v S(v)^72  (exact u128→u64; S-Heptadicontic vertex sum)
        //
        //    Extends heptacontic series: NHEPTAENACTC=Σ S^71 (topo97) → NHEPTADIACTC=Σ S^72 (topo98).
        //    THIRD of the heptacontic (70-79) series.
        //    NHEPTADIACTC = n·S^72 for S-regular.
        //    Overflow: S^72 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^72 = s64 × s8  (72=64+8; 7 mults total — both powers of 2, efficient!).

        let mut nheptadiactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s72 = s64.saturating_mul(s8);
            nheptadiactc_acc = nheptadiactc_acc.saturating_add(s72);
        }
        let nheptadiactc = nheptadiactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEPTADIACTC (S-Heptadicontic edge-sum) and NBOSO (S-Variant Sombor α=132).
        //
        //    NHHEPTADIACTC(G) = Σ_{uv∈E} (S_u+S_v)^71  (exact u128→u64; S-Heptadicontic edge-sum)
        //    Extends: NHHEPTAENACTC=Σ(S+S)^70 (topo97) → NHHEPTADIACTC=Σ(S+S)^71 (topo98).
        //    NHHEPTADIACTC = |E|·(2S)^71 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^71 → saturating u128 accumulator.
        //    Implementation: ss^71 = ss64 × ss4 × ss2 × ss  (71=64+4+2+1; 9 mults total).
        //
        //    NBOSO(G) = Σ_{uv∈E} (S_u²+S_v²)^66  (exact u128→u64; S-Variant Sombor α=132)
        //    S-variant generalised Sombor SO^α with α=132: exact integer (no isqrt).
        //    NBNSO(α=130,topo97) → NBOSO(α=132,topo98). (15th of NB series, letter O.)
        //    NBOSO = |E|·(2S²)^66 for S-regular.
        //    Overflow per edge: (2×16129²)^66 → saturating u128 accumulator.
        //    Implementation: s2s^66 = s2s64 × s2s2  (66=64+2; 7 mults total — efficient!).

        let mut nhheptadiactc_acc: u128 = 0;
        let mut nboso_acc:          u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHHEPTADIACTC: (S_a + S_b)^71 = ss64 × ss4 × ss2 × ss  (9 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss64  = ss32.saturating_mul(ss32);
                    let ss68  = ss64.saturating_mul(ss4);
                    let ss70  = ss68.saturating_mul(ss2);
                    let ss71  = ss70.saturating_mul(ss);
                    nhheptadiactc_acc = nhheptadiactc_acc.saturating_add(ss71);
                    // NBOSO: (S_a² + S_b²)^66 = s2s64 × s2s2  (7 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s64 = s2s32.saturating_mul(s2s32);
                    let s2s66 = s2s64.saturating_mul(s2s2);
                    nboso_acc = nboso_acc.saturating_add(s2s66);
                }
            }
        }
        let nhheptadiactc = nhheptadiactc_acc.min(u64::MAX as u128) as u64;
        let nboso          = nboso_acc.min(u64::MAX as u128) as u64;

        (nheptadiactc, nhheptadiactc, nboso, edge_count, nc)
    }

    pub fn graph_topo_indices99_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEPTATRIACTC (S-Heptatricontic vertex sum = Σ_v S(v)^73).
        //
        //    NHEPTATRIACTC(G) = Σ_v S(v)^73  (exact u128→u64; S-Heptatricontic vertex sum)
        //
        //    Extends heptacontic series: NHEPTADIACTC=Σ S^72 (topo98) → NHEPTATRIACTC=Σ S^73 (topo99).
        //    FOURTH of the heptacontic (70-79) series.
        //    NHEPTATRIACTC = n·S^73 for S-regular.
        //    Overflow: S^73 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^73 = s64 × s8 × s  (73=64+8+1; 8 mults total).

        let mut nheptatriactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s72 = s64.saturating_mul(s8);
            let s73 = s72.saturating_mul(s);
            nheptatriactc_acc = nheptatriactc_acc.saturating_add(s73);
        }
        let nheptatriactc = nheptatriactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEPTATRIACTC (S-Heptatricontic edge-sum) and NBPSO (S-Variant Sombor α=134).
        //
        //    NHHEPTATRIACTC(G) = Σ_{uv∈E} (S_u+S_v)^72  (exact u128→u64; S-Heptatricontic edge-sum)
        //    Extends: NHHEPTADIACTC=Σ(S+S)^71 (topo98) → NHHEPTATRIACTC=Σ(S+S)^72 (topo99).
        //    NHHEPTATRIACTC = |E|·(2S)^72 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^72 → saturating u128 accumulator.
        //    Implementation: ss^72 = ss64 × ss8  (72=64+8; 7 mults total — efficient!).
        //
        //    NBPSO(G) = Σ_{uv∈E} (S_u²+S_v²)^67  (exact u128→u64; S-Variant Sombor α=134)
        //    S-variant generalised Sombor SO^α with α=134: exact integer (no isqrt).
        //    NBOSO(α=132,topo98) → NBPSO(α=134,topo99). (16th of NB series, letter P.)
        //    NBPSO = |E|·(2S²)^67 for S-regular.
        //    Overflow per edge: (2×16129²)^67 → saturating u128 accumulator.
        //    Implementation: s2s^67 = s2s64 × s2s2 × s2s  (67=64+2+1; 8 mults total).

        let mut nhheptatriactc_acc: u128 = 0;
        let mut nbpso_acc:           u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHHEPTATRIACTC: (S_a + S_b)^72 = ss64 × ss8  (7 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss64  = ss32.saturating_mul(ss32);
                    let ss72  = ss64.saturating_mul(ss8);
                    nhheptatriactc_acc = nhheptatriactc_acc.saturating_add(ss72);
                    // NBPSO: (S_a² + S_b²)^67 = s2s64 × s2s2 × s2s  (8 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s64 = s2s32.saturating_mul(s2s32);
                    let s2s66 = s2s64.saturating_mul(s2s2);
                    let s2s67 = s2s66.saturating_mul(s2s);
                    nbpso_acc = nbpso_acc.saturating_add(s2s67);
                }
            }
        }
        let nhheptatriactc = nhheptatriactc_acc.min(u64::MAX as u128) as u64;
        let nbpso           = nbpso_acc.min(u64::MAX as u128) as u64;

        (nheptatriactc, nhheptatriactc, nbpso, edge_count, nc)
    }

    pub fn graph_topo_indices101_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEPTAPENTACTC (S-Heptapentacontic vertex sum = Σ_v S(v)^75).
        //
        //    NHEPTAPENTACTC(G) = Σ_v S(v)^75  (exact u128→u64; S-Heptapentacontic vertex sum)
        //
        //    Extends heptacontic series: NHEPTATETRAACTC=Σ S^74 (topo100) → NHEPTAPENTACTC=Σ S^75 (topo101).
        //    SIXTH of the heptacontic (70-79) series.
        //    NHEPTAPENTACTC = n·S^75 for S-regular.
        //    Overflow: S^75 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^75 = s64 × s8 × s2 × s  (75=64+8+2+1; 9 mults total).

        let mut nheptapentactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s72 = s64.saturating_mul(s8);
            let s74 = s72.saturating_mul(s2);
            let s75 = s74.saturating_mul(s);
            nheptapentactc_acc = nheptapentactc_acc.saturating_add(s75);
        }
        let nheptapentactc = nheptapentactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEPTAPENTACTC (S-Heptapentacontic edge-sum) and NBRSO (S-Variant Sombor α=138).
        //
        //    NHHEPTAPENTACTC(G) = Σ_{uv∈E} (S_u+S_v)^74  (exact u128→u64; S-Heptapentacontic edge-sum)
        //    Extends: NHHEPTATETRAACTC=Σ(S+S)^73 (topo100) → NHHEPTAPENTACTC=Σ(S+S)^74 (topo101).
        //    NHHEPTAPENTACTC = |E|·(2S)^74 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^74 → saturating u128 accumulator.
        //    Implementation: ss^74 = ss64 × ss8 × ss2  (74=64+8+2; 8 mults total).
        //
        //    NBRSO(G) = Σ_{uv∈E} (S_u²+S_v²)^69  (exact u128→u64; S-Variant Sombor α=138)
        //    S-variant generalised Sombor SO^α with α=138: exact integer (no isqrt).
        //    NBQSO(α=136,topo100) → NBRSO(α=138,topo101). (18th of NB series, letter R.)
        //    NBRSO = |E|·(2S²)^69 for S-regular.
        //    Overflow per edge: (2×16129²)^69 → saturating u128 accumulator.
        //    Implementation: s2s^69 = s2s64 × s2s4 × s2s  (69=64+4+1; 8 mults total).

        let mut nhheptapentactc_acc: u128 = 0;
        let mut nbrso_acc:            u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHHEPTAPENTACTC: (S_a + S_b)^74 = ss64 × ss8 × ss2  (8 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss64  = ss32.saturating_mul(ss32);
                    let ss72  = ss64.saturating_mul(ss8);
                    let ss74  = ss72.saturating_mul(ss2);
                    nhheptapentactc_acc = nhheptapentactc_acc.saturating_add(ss74);
                    // NBRSO: (S_a² + S_b²)^69 = s2s64 × s2s4 × s2s  (8 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s64 = s2s32.saturating_mul(s2s32);
                    let s2s68 = s2s64.saturating_mul(s2s4);
                    let s2s69 = s2s68.saturating_mul(s2s);
                    nbrso_acc = nbrso_acc.saturating_add(s2s69);
                }
            }
        }
        let nhheptapentactc = nhheptapentactc_acc.min(u64::MAX as u128) as u64;
        let nbrso            = nbrso_acc.min(u64::MAX as u128) as u64;

        (nheptapentactc, nhheptapentactc, nbrso, edge_count, nc)
    }

    pub fn graph_topo_indices117_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc { let mut bits = adj[ci]; while bits != 0 { let nb = bits.trailing_zeros() as usize; bits &= bits - 1; sv[ci] += deg[nb]; } }
        // NENNAMONOACTC: S_v S(v)^91. s^91=s90*s, s90=s88*s2. 2nd of ennacontic(90-99).
        let mut nennamonoactc_acc: u128 = 0;
        for ci in 0..nc {
            let s=sv[ci] as u128; let s2=s*s; let s4=s2*s2;
            let s8=s4.saturating_mul(s4); let s16=s8.saturating_mul(s8);
            let s32=s16.saturating_mul(s16); let s64=s32.saturating_mul(s32);
            let s80=s64.saturating_mul(s16); let s88=s80.saturating_mul(s8);
            let s90=s88.saturating_mul(s2); let s91=s90.saturating_mul(s);
            nennamonoactc_acc=nennamonoactc_acc.saturating_add(s91);
        }
        let nennamonoactc=nennamonoactc_acc.min(u64::MAX as u128) as u64;
        // NHENNAMONOACTC: (S_u+S_v)^90; NBHHSO: (S_u^2+S_v^2)^85 alpha=170.
        // ss^90=ss88*ss2 (9 mults); s2s^85=s2s84*s2s (9 mults, 85=64+16+4+1).
        let mut nhennamonoactc_acc:u128=0; let mut nbhhso_acc:u128=0;
        for a in 0..nc {
            let sa=sv[a] as u128; let mut bits=adj[a];
            while bits!=0 { let b=bits.trailing_zeros() as usize; bits&=bits-1;
                if b>a {
                    let sb=sv[b] as u128;
                    let ss=sa+sb; let ss2=ss*ss; let ss4=ss2*ss2;
                    let ss8=ss4.saturating_mul(ss4); let ss16=ss8.saturating_mul(ss8);
                    let ss32=ss16.saturating_mul(ss16); let ss64=ss32.saturating_mul(ss32);
                    let ss80=ss64.saturating_mul(ss16); let ss88=ss80.saturating_mul(ss8);
                    let ss90=ss88.saturating_mul(ss2);
                    nhennamonoactc_acc=nhennamonoactc_acc.saturating_add(ss90);
                    let s2s=sa*sa+sb*sb; let s2s2=s2s*s2s;
                    let s2s4=s2s2.saturating_mul(s2s2); let s2s8=s2s4.saturating_mul(s2s4);
                    let s2s16=s2s8.saturating_mul(s2s8); let s2s32=s2s16.saturating_mul(s2s16);
                    let s2s64=s2s32.saturating_mul(s2s32); let s2s80=s2s64.saturating_mul(s2s16);
                    let s2s84=s2s80.saturating_mul(s2s4); let s2s85=s2s84.saturating_mul(s2s);
                    nbhhso_acc=nbhhso_acc.saturating_add(s2s85);
                }
            }
        }
        let nhennamonoactc=nhennamonoactc_acc.min(u64::MAX as u128) as u64;
        let nbhhso=nbhhso_acc.min(u64::MAX as u128) as u64;
        (nennamonoactc,nhennamonoactc,nbhhso,edge_count,nc)
    }

    pub fn graph_topo_indices116_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc { let mut bits = adj[ci]; while bits != 0 { let nb = bits.trailing_zeros() as usize; bits &= bits - 1; sv[ci] += deg[nb]; } }
        // NENNAACTC: S_v S(v)^90. s^90=s88*s2, s88=s64*s16*s8. FIRST of ennacontic(90-99).
        let mut nennaactc_acc: u128 = 0;
        for ci in 0..nc {
            let s=sv[ci] as u128; let s2=s*s; let s4=s2*s2;
            let s8=s4.saturating_mul(s4); let s16=s8.saturating_mul(s8);
            let s32=s16.saturating_mul(s16); let s64=s32.saturating_mul(s32);
            let s80=s64.saturating_mul(s16); let s88=s80.saturating_mul(s8);
            let s90=s88.saturating_mul(s2);
            nennaactc_acc=nennaactc_acc.saturating_add(s90);
        }
        let nennaactc=nennaactc_acc.min(u64::MAX as u128) as u64;
        // NHENNAACTC: (S_u+S_v)^89; NBGGSO: (S_u^2+S_v^2)^84 alpha=168.
        let mut nhennaactc_acc:u128=0; let mut nbggso_acc:u128=0;
        for a in 0..nc {
            let sa=sv[a] as u128; let mut bits=adj[a];
            while bits!=0 { let b=bits.trailing_zeros() as usize; bits&=bits-1;
                if b>a {
                    let sb=sv[b] as u128;
                    let ss=sa+sb; let ss2=ss*ss; let ss4=ss2*ss2;
                    let ss8=ss4.saturating_mul(ss4); let ss16=ss8.saturating_mul(ss8);
                    let ss32=ss16.saturating_mul(ss16); let ss64=ss32.saturating_mul(ss32);
                    let ss80=ss64.saturating_mul(ss16); let ss88=ss80.saturating_mul(ss8);
                    let ss89=ss88.saturating_mul(ss);
                    nhennaactc_acc=nhennaactc_acc.saturating_add(ss89);
                    let s2s=sa*sa+sb*sb; let s2s2=s2s*s2s;
                    let s2s4=s2s2.saturating_mul(s2s2); let s2s8=s2s4.saturating_mul(s2s4);
                    let s2s16=s2s8.saturating_mul(s2s8); let s2s32=s2s16.saturating_mul(s2s16);
                    let s2s64=s2s32.saturating_mul(s2s32); let s2s80=s2s64.saturating_mul(s2s16);
                    let s2s84=s2s80.saturating_mul(s2s4);
                    nbggso_acc=nbggso_acc.saturating_add(s2s84);
                }
            }
        }
        let nhennaactc=nhennaactc_acc.min(u64::MAX as u128) as u64;
        let nbggso=nbggso_acc.min(u64::MAX as u128) as u64;
        (nennaactc,nhennaactc,nbggso,edge_count,nc)
    }

    pub fn graph_topo_indices115_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NOCTAENNACTC (S-Octaennacontic vertex sum = Σ_v S(v)^89).
        //
        //    NOCTAENNACTC(G) = Σ_v S(v)^89  (exact integer, but SATURATING at the
        //    u128→u64 clamp; S-Octaennacontic vertex sum)
        //
        //    TENTH and FINAL of the octacontic (80-89) series.
        //    Extends: NOCTAOCTACTC=Σ S^88 (topo114) → NOCTAENNACTC=Σ S^89 (topo115).
        //    NOCTAENNACTC = n·S^89 for S-regular.
        //    Overflow: S^89 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^89 = s64 × s16 × s8 × s  (89=64+16+8+1; 9 mults).

        let mut noctaennactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s80 = s64.saturating_mul(s16);
            let s88 = s80.saturating_mul(s8);
            let s89 = s88.saturating_mul(s);
            noctaennactc_acc = noctaennactc_acc.saturating_add(s89);
        }
        let noctaennactc = noctaennactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHOCTAENNACTC (S-Octaennacontic edge-sum) and NBFFSO (S-Variant Sombor α=166).
        //
        //    NHOCTAENNACTC(G) = Σ_{uv∈E} (S_u+S_v)^88  (exact integer, but SATURATING
        //    at the u128→u64 clamp; S-Octaennacontic edge-sum)
        //    Extends: NHOCTAOCTACTC=Σ(S+S)^87 (topo114) → NHOCTAENNACTC=Σ(S+S)^88 (topo115).
        //    NHOCTAENNACTC = |E|·(2S)^88 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^88 → saturating u128 accumulator.
        //    Implementation: ss^88 = ss64 × ss16 × ss8  (88=64+16+8; 8 mults total).
        //
        //    NBFFSO(G) = Σ_{uv∈E} (S_u²+S_v²)^83  (exact integer, but SATURATING at the
        //    u128→u64 clamp; S-Variant Sombor α=166)
        //    S-variant generalised Sombor SO^α with α=166 on S-variant.
        //    NBEESO(α=164,topo114) → NBFFSO(α=166,topo115). (32nd of NB series, letters FF.)
        //    NBFFSO = |E|·(2S²)^83 for S-regular.
        //    Overflow per edge: (2×16129²)^83 → saturating u128 accumulator.
        //    Implementation: s2s^83 = s2s64 × s2s16 × s2s2 × s2s  (83=64+16+2+1; 9 mults total).

        let mut nhoctaennactc_acc: u128 = 0;
        let mut nbffso_acc:        u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb   = sv[b] as u128;
                    // NHOCTAENNACTC: (S_a + S_b)^88 = ss64 × ss16 × ss8  (8 mults)
                    let ss   = sa + sb;
                    let ss2  = ss * ss;
                    let ss4  = ss2 * ss2;
                    let ss8  = ss4.saturating_mul(ss4);
                    let ss16 = ss8.saturating_mul(ss8);
                    let ss32 = ss16.saturating_mul(ss16);
                    let ss64 = ss32.saturating_mul(ss32);
                    let ss80 = ss64.saturating_mul(ss16);
                    let ss88 = ss80.saturating_mul(ss8);
                    nhoctaennactc_acc = nhoctaennactc_acc.saturating_add(ss88);
                    // NBFFSO: (S_a² + S_b²)^83 = s2s64 × s2s16 × s2s2 × s2s  (9 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s64 = s2s32.saturating_mul(s2s32);
                    let s2s80 = s2s64.saturating_mul(s2s16);
                    let s2s82 = s2s80.saturating_mul(s2s2);
                    let s2s83 = s2s82.saturating_mul(s2s);
                    nbffso_acc = nbffso_acc.saturating_add(s2s83);
                }
            }
        }
        let nhoctaennactc = nhoctaennactc_acc.min(u64::MAX as u128) as u64;
        let nbffso        = nbffso_acc.min(u64::MAX as u128) as u64;

        (noctaennactc, nhoctaennactc, nbffso, edge_count, nc)
    }

    pub fn graph_topo_indices114_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NOCTAOCTACTC (S-Octaoctocontic vertex sum = Σ_v S(v)^88).
        //
        //    NOCTAOCTACTC(G) = Σ_v S(v)^88  (exact integer, but SATURATING at the
        //    u128→u64 clamp; S-Octaoctocontic vertex sum)
        //
        //    NINTH of the octacontic (80-89) series.
        //    Extends: NOCTAHEPTACTC=Σ S^87 (topo113) → NOCTAOCTACTC=Σ S^88 (topo114).
        //    NOCTAOCTACTC = n·S^88 for S-regular.
        //    Overflow: S^88 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^88 = s64 × s16 × s8  (88=64+16+8; 8 mults).

        let mut noctaoctactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s80 = s64.saturating_mul(s16);
            let s88 = s80.saturating_mul(s8);
            noctaoctactc_acc = noctaoctactc_acc.saturating_add(s88);
        }
        let noctaoctactc = noctaoctactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHOCTAOCTACTC (S-Octaoctocontic edge-sum) and NBEESO (S-Variant Sombor α=164).
        //
        //    NHOCTAOCTACTC(G) = Σ_{uv∈E} (S_u+S_v)^87  (exact integer, but SATURATING
        //    at the u128→u64 clamp; S-Octaoctocontic edge-sum)
        //    Extends: NHOCTAHEPTACTC=Σ(S+S)^86 (topo113) → NHOCTAOCTACTC=Σ(S+S)^87 (topo114).
        //    NHOCTAOCTACTC = |E|·(2S)^87 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^87 → saturating u128 accumulator.
        //    Implementation: ss^87 = ss64 × ss16 × ss4 × ss2 × ss  (87=64+16+4+2+1; 10 mults total).
        //
        //    NBEESO(G) = Σ_{uv∈E} (S_u²+S_v²)^82  (exact integer, but SATURATING at the
        //    u128→u64 clamp; S-Variant Sombor α=164)
        //    S-variant generalised Sombor SO^α with α=164: exact integer (no isqrt).
        //    NBDDSO(α=162,topo113) → NBEESO(α=164,topo114). (31st of NB series, letters EE.)
        //    NBEESO = |E|·(2S²)^82 for S-regular.
        //    Overflow per edge: (2×16129²)^82 → saturating u128 accumulator.
        //    Implementation: s2s^82 = s2s64 × s2s16 × s2s2  (82=64+16+2; 8 mults total).

        let mut nhoctaoctactc_acc: u128 = 0;
        let mut nbeeso_acc:        u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb   = sv[b] as u128;
                    // NHOCTAOCTACTC: (S_a + S_b)^87 = ss64 × ss16 × ss4 × ss2 × ss  (10 mults)
                    let ss   = sa + sb;
                    let ss2  = ss * ss;
                    let ss4  = ss2 * ss2;
                    let ss8  = ss4.saturating_mul(ss4);
                    let ss16 = ss8.saturating_mul(ss8);
                    let ss32 = ss16.saturating_mul(ss16);
                    let ss64 = ss32.saturating_mul(ss32);
                    let ss80 = ss64.saturating_mul(ss16);
                    let ss84 = ss80.saturating_mul(ss4);
                    let ss86 = ss84.saturating_mul(ss2);
                    let ss87 = ss86.saturating_mul(ss);
                    nhoctaoctactc_acc = nhoctaoctactc_acc.saturating_add(ss87);
                    // NBEESO: (S_a² + S_b²)^82 = s2s64 × s2s16 × s2s2  (8 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s64 = s2s32.saturating_mul(s2s32);
                    let s2s80 = s2s64.saturating_mul(s2s16);
                    let s2s82 = s2s80.saturating_mul(s2s2);
                    nbeeso_acc = nbeeso_acc.saturating_add(s2s82);
                }
            }
        }
        let nhoctaoctactc = nhoctaoctactc_acc.min(u64::MAX as u128) as u64;
        let nbeeso        = nbeeso_acc.min(u64::MAX as u128) as u64;

        (noctaoctactc, nhoctaoctactc, nbeeso, edge_count, nc)
    }

    pub fn graph_topo_indices113_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NOCTAHEPTACTC (S-Octaheptic vertex sum = Σ_v S(v)^87).
        //
        //    NOCTAHEPTACTC(G) = Σ_v S(v)^87  (exact u128→u64; S-Octaheptic vertex sum)
        //
        //    EIGHTH of the octacontic (80-89) series.
        //    Extends: NOCTAHEXACTC=Σ S^86 (topo112) → NOCTAHEPTACTC=Σ S^87 (topo113).
        //    NOCTAHEPTACTC = n·S^87 for S-regular.
        //    Overflow: S^87 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^87 = s64 × s16 × s4 × s2 × s  (87=64+16+4+2+1; 10 mults).

        let mut noctaheptactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s80 = s64.saturating_mul(s16);
            let s84 = s80.saturating_mul(s4);
            let s86 = s84.saturating_mul(s2);
            let s87 = s86.saturating_mul(s);
            noctaheptactc_acc = noctaheptactc_acc.saturating_add(s87);
        }
        let noctaheptactc = noctaheptactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHOCTAHEPTACTC (S-Octaheptic edge-sum) and NBDDSO (S-Variant Sombor α=162).
        //
        //    NHOCTAHEPTACTC(G) = Σ_{uv∈E} (S_u+S_v)^86  (exact u128→u64; S-Octaheptic edge-sum)
        //    Extends: NHOCTAHEXACTC=Σ(S+S)^85 (topo112) → NHOCTAHEPTACTC=Σ(S+S)^86 (topo113).
        //    NHOCTAHEPTACTC = |E|·(2S)^86 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^86 → saturating u128 accumulator.
        //    Implementation: ss^86 = ss64 × ss16 × ss4 × ss2  (86=64+16+4+2; 9 mults total).
        //
        //    NBDDSO(G) = Σ_{uv∈E} (S_u²+S_v²)^81  (exact u128→u64; S-Variant Sombor α=162)
        //    S-variant generalised Sombor SO^α with α=162: exact integer (no isqrt).
        //    NBCCSO(α=160,topo112) → NBDDSO(α=162,topo113). (30th of NB series, letters DD.)
        //    NBDDSO = |E|·(2S²)^81 for S-regular.
        //    Overflow per edge: (2×16129²)^81 → saturating u128 accumulator.
        //    Implementation: s2s^81 = s2s64 × s2s16 × s2s  (81=64+16+1; 8 mults total).

        let mut nhoctaheptactc_acc: u128 = 0;
        let mut nbddso_acc:         u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb   = sv[b] as u128;
                    // NHOCTAHEPTACTC: (S_a + S_b)^86 = ss64 × ss16 × ss4 × ss2  (9 mults)
                    let ss   = sa + sb;
                    let ss2  = ss * ss;
                    let ss4  = ss2 * ss2;
                    let ss8  = ss4.saturating_mul(ss4);
                    let ss16 = ss8.saturating_mul(ss8);
                    let ss32 = ss16.saturating_mul(ss16);
                    let ss64 = ss32.saturating_mul(ss32);
                    let ss80 = ss64.saturating_mul(ss16);
                    let ss84 = ss80.saturating_mul(ss4);
                    let ss86 = ss84.saturating_mul(ss2);
                    nhoctaheptactc_acc = nhoctaheptactc_acc.saturating_add(ss86);
                    // NBDDSO: (S_a² + S_b²)^81 = s2s64 × s2s16 × s2s  (8 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s64 = s2s32.saturating_mul(s2s32);
                    let s2s80 = s2s64.saturating_mul(s2s16);
                    let s2s81 = s2s80.saturating_mul(s2s);
                    nbddso_acc = nbddso_acc.saturating_add(s2s81);
                }
            }
        }
        let nhoctaheptactc = nhoctaheptactc_acc.min(u64::MAX as u128) as u64;
        let nbddso         = nbddso_acc.min(u64::MAX as u128) as u64;

        (noctaheptactc, nhoctaheptactc, nbddso, edge_count, nc)
    }

    pub fn graph_topo_indices112_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NOCTAHEXACTC (S-Octahexic vertex sum = Σ_v S(v)^86).
        //
        //    NOCTAHEXACTC(G) = Σ_v S(v)^86  (exact u128→u64; S-Octahexic vertex sum)
        //
        //    SEVENTH of the octacontic (80-89) series.
        //    Extends: NOCTAPENTACTC=Σ S^85 (topo111) → NOCTAHEXACTC=Σ S^86 (topo112).
        //    NOCTAHEXACTC = n·S^86 for S-regular.
        //    Overflow: S^86 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^86 = s64 × s16 × s4 × s2  (86=64+16+4+2; 9 mults).

        let mut noctahexactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s80 = s64.saturating_mul(s16);
            let s84 = s80.saturating_mul(s4);
            let s86 = s84.saturating_mul(s2);
            noctahexactc_acc = noctahexactc_acc.saturating_add(s86);
        }
        let noctahexactc = noctahexactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHOCTAHEXACTC (S-Octahexic edge-sum) and NBCCSO (S-Variant Sombor α=160).
        //
        //    NHOCTAHEXACTC(G) = Σ_{uv∈E} (S_u+S_v)^85  (exact u128→u64; S-Octahexic edge-sum)
        //    Extends: NHOCTAPENTACTC=Σ(S+S)^84 (topo111) → NHOCTAHEXACTC=Σ(S+S)^85 (topo112).
        //    NHOCTAHEXACTC = |E|·(2S)^85 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^85 → saturating u128 accumulator.
        //    Implementation: ss^85 = ss64 × ss16 × ss4 × ss  (85=64+16+4+1; 9 mults total).
        //
        //    NBCCSO(G) = Σ_{uv∈E} (S_u²+S_v²)^80  (exact u128→u64; S-Variant Sombor α=160)
        //    S-variant generalised Sombor SO^α with α=160: exact integer (no isqrt).
        //    NBBSO(α=158,topo111) → NBCCSO(α=160,topo112). (29th of NB series, letters CC.)
        //    NBCCSO = |E|·(2S²)^80 for S-regular.
        //    Overflow per edge: (2×16129²)^80 → saturating u128 accumulator.
        //    Implementation: s2s^80 = s2s64 × s2s16  (80=64+16; 7 mults total).

        let mut nhoctahexactc_acc: u128 = 0;
        let mut nbccso_acc:        u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb   = sv[b] as u128;
                    // NHOCTAHEXACTC: (S_a + S_b)^85 = ss64 × ss16 × ss4 × ss  (9 mults)
                    let ss   = sa + sb;
                    let ss2  = ss * ss;
                    let ss4  = ss2 * ss2;
                    let ss8  = ss4.saturating_mul(ss4);
                    let ss16 = ss8.saturating_mul(ss8);
                    let ss32 = ss16.saturating_mul(ss16);
                    let ss64 = ss32.saturating_mul(ss32);
                    let ss80 = ss64.saturating_mul(ss16);
                    let ss84 = ss80.saturating_mul(ss4);
                    let ss85 = ss84.saturating_mul(ss);
                    nhoctahexactc_acc = nhoctahexactc_acc.saturating_add(ss85);
                    // NBCCSO: (S_a² + S_b²)^80 = s2s64 × s2s16  (7 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s64 = s2s32.saturating_mul(s2s32);
                    let s2s80 = s2s64.saturating_mul(s2s16);
                    nbccso_acc = nbccso_acc.saturating_add(s2s80);
                }
            }
        }
        let nhoctahexactc = nhoctahexactc_acc.min(u64::MAX as u128) as u64;
        let nbccso        = nbccso_acc.min(u64::MAX as u128) as u64;

        (noctahexactc, nhoctahexactc, nbccso, edge_count, nc)
    }

    pub fn graph_topo_indices111_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NOCTAPENTACTC (S-Octapentic vertex sum = Σ_v S(v)^85).
        //
        //    NOCTAPENTACTC(G) = Σ_v S(v)^85  (exact u128→u64; S-Octapentic vertex sum)
        //
        //    SIXTH of the octacontic (80-89) series.
        //    Extends: NOCTATETRAACTC=Σ S^84 (topo110) → NOCTAPENTACTC=Σ S^85 (topo111).
        //    NOCTAPENTACTC = n·S^85 for S-regular.
        //    Overflow: S^85 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^85 = s64 × s16 × s4 × s  (85=64+16+4+1; 9 mults).

        let mut noctapentactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s80 = s64.saturating_mul(s16);
            let s84 = s80.saturating_mul(s4);
            let s85 = s84.saturating_mul(s);
            noctapentactc_acc = noctapentactc_acc.saturating_add(s85);
        }
        let noctapentactc = noctapentactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHOCTAPENTACTC (S-Octapentic edge-sum) and NBBSO (S-Variant Sombor α=158).
        //
        //    NHOCTAPENTACTC(G) = Σ_{uv∈E} (S_u+S_v)^84  (exact u128→u64; S-Octapentic edge-sum)
        //    Extends: NHOCTATETRAACTC=Σ(S+S)^83 (topo110) → NHOCTAPENTACTC=Σ(S+S)^84 (topo111).
        //    NHOCTAPENTACTC = |E|·(2S)^84 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^84 → saturating u128 accumulator.
        //    Implementation: ss^84 = ss64 × ss16 × ss4  (84=64+16+4; 8 mults total).
        //
        //    NBBSO(G) = Σ_{uv∈E} (S_u²+S_v²)^79  (exact u128→u64; S-Variant Sombor α=158)
        //    S-variant generalised Sombor SO^α with α=158: exact integer (no isqrt).
        //    NBAASO(α=156,topo110) → NBBSO(α=158,topo111). (28th of NB series, letters BB.)
        //    NBBSO = |E|·(2S²)^79 for S-regular.
        //    Overflow per edge: (2×16129²)^79 → saturating u128 accumulator.
        //    Implementation: s2s^79 = s2s64 × s2s8 × s2s4 × s2s2 × s2s  (79=64+8+4+2+1; 10 mults total).

        let mut nhoctapentactc_acc: u128 = 0;
        let mut nbbso_acc:          u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb   = sv[b] as u128;
                    // NHOCTAPENTACTC: (S_a + S_b)^84 = ss64 × ss16 × ss4  (8 mults)
                    let ss   = sa + sb;
                    let ss2  = ss * ss;
                    let ss4  = ss2 * ss2;
                    let ss8  = ss4.saturating_mul(ss4);
                    let ss16 = ss8.saturating_mul(ss8);
                    let ss32 = ss16.saturating_mul(ss16);
                    let ss64 = ss32.saturating_mul(ss32);
                    let ss80 = ss64.saturating_mul(ss16);
                    let ss84 = ss80.saturating_mul(ss4);
                    nhoctapentactc_acc = nhoctapentactc_acc.saturating_add(ss84);
                    // NBBSO: (S_a² + S_b²)^79 = s2s64 × s2s8 × s2s4 × s2s2 × s2s  (10 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s64 = s2s32.saturating_mul(s2s32);
                    let s2s72 = s2s64.saturating_mul(s2s8);
                    let s2s76 = s2s72.saturating_mul(s2s4);
                    let s2s78 = s2s76.saturating_mul(s2s2);
                    let s2s79 = s2s78.saturating_mul(s2s);
                    nbbso_acc = nbbso_acc.saturating_add(s2s79);
                }
            }
        }
        let nhoctapentactc = nhoctapentactc_acc.min(u64::MAX as u128) as u64;
        let nbbso          = nbbso_acc.min(u64::MAX as u128) as u64;

        (noctapentactc, nhoctapentactc, nbbso, edge_count, nc)
    }

    pub fn graph_topo_indices110_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NOCTATETRAACTC (S-Octatetracontic vertex sum = Σ_v S(v)^84).
        //
        //    NOCTATETRAACTC(G) = Σ_v S(v)^84  (exact u128→u64; S-Octatetracontic vertex sum)
        //
        //    FIFTH of the octacontic (80-89) series.
        //    Extends: NOCTATRIACTC=Σ S^83 (topo109) → NOCTATETRAACTC=Σ S^84 (topo110).
        //    NOCTATETRAACTC = n·S^84 for S-regular.
        //    Overflow: S^84 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^84 = s64 × s16 × s4  (84=64+16+4; 8 mults).

        let mut noctatetraactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s80 = s64.saturating_mul(s16);
            let s84 = s80.saturating_mul(s4);
            noctatetraactc_acc = noctatetraactc_acc.saturating_add(s84);
        }
        let noctatetraactc = noctatetraactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHOCTATETRAACTC (S-Octatetracontic edge-sum) and NBAASO (S-Variant Sombor α=156).
        //
        //    NHOCTATETRAACTC(G) = Σ_{uv∈E} (S_u+S_v)^83  (exact u128→u64; S-Octatetracontic edge-sum)
        //    Extends: NHOCTATRIACTC=Σ(S+S)^82 (topo109) → NHOCTATETRAACTC=Σ(S+S)^83 (topo110).
        //    NHOCTATETRAACTC = |E|·(2S)^83 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^83 → saturating u128 accumulator.
        //    Implementation: ss^83 = ss64 × ss16 × ss2 × ss  (83=64+16+2+1; 9 mults total).
        //
        //    NBAASO(G) = Σ_{uv∈E} (S_u²+S_v²)^78  (exact u128→u64; S-Variant Sombor α=156)
        //    S-variant generalised Sombor SO^α with α=156: exact integer (no isqrt).
        //    NBZSO(α=154,topo109) → NBAASO(α=156,topo110). (27th of NB series, letters AA.)
        //    NBAASO = |E|·(2S²)^78 for S-regular.
        //    Overflow per edge: (2×16129²)^78 → saturating u128 accumulator.
        //    Implementation: s2s^78 = s2s64 × s2s8 × s2s4 × s2s2  (78=64+8+4+2; 9 mults total).

        let mut nhoctatetraactc_acc: u128 = 0;
        let mut nbaaso_acc:          u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHOCTATETRAACTC: (S_a + S_b)^83 = ss64 × ss16 × ss2 × ss  (9 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss64  = ss32.saturating_mul(ss32);
                    let ss80  = ss64.saturating_mul(ss16);
                    let ss82  = ss80.saturating_mul(ss2);
                    let ss83  = ss82.saturating_mul(ss);
                    nhoctatetraactc_acc = nhoctatetraactc_acc.saturating_add(ss83);
                    // NBAASO: (S_a² + S_b²)^78 = s2s64 × s2s8 × s2s4 × s2s2  (9 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s64 = s2s32.saturating_mul(s2s32);
                    let s2s72 = s2s64.saturating_mul(s2s8);
                    let s2s76 = s2s72.saturating_mul(s2s4);
                    let s2s78 = s2s76.saturating_mul(s2s2);
                    nbaaso_acc = nbaaso_acc.saturating_add(s2s78);
                }
            }
        }
        let nhoctatetraactc = nhoctatetraactc_acc.min(u64::MAX as u128) as u64;
        let nbaaso          = nbaaso_acc.min(u64::MAX as u128) as u64;

        (noctatetraactc, nhoctatetraactc, nbaaso, edge_count, nc)
    }

    pub fn graph_topo_indices109_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NOCTATRIACTC (S-Octatricontic vertex sum = Σ_v S(v)^83).
        //
        //    NOCTATRIACTC(G) = Σ_v S(v)^83  (exact u128→u64; S-Octatricontic vertex sum)
        //
        //    FOURTH of the octacontic (80-89) series.
        //    Extends: NOCTADIACTC=Σ S^82 (topo108) → NOCTATRIACTC=Σ S^83 (topo109).
        //    NOCTATRIACTC = n·S^83 for S-regular.
        //    Overflow: S^83 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^83 = s64 × s16 × s2 × s  (83=64+16+2+1; 9 mults).

        let mut noctatriactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s80 = s64.saturating_mul(s16);
            let s82 = s80.saturating_mul(s2);
            let s83 = s82.saturating_mul(s);
            noctatriactc_acc = noctatriactc_acc.saturating_add(s83);
        }
        let noctatriactc = noctatriactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHOCTATRIACTC (S-Octatricontic edge-sum) and NBZSO (S-Variant Sombor α=154).
        //
        //    NHOCTATRIACTC(G) = Σ_{uv∈E} (S_u+S_v)^82  (exact u128→u64; S-Octatricontic edge-sum)
        //    Extends: NHOCTADIACTC=Σ(S+S)^81 (topo108) → NHOCTATRIACTC=Σ(S+S)^82 (topo109).
        //    NHOCTATRIACTC = |E|·(2S)^82 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^82 → saturating u128 accumulator.
        //    Implementation: ss^82 = ss64 × ss16 × ss2  (82=64+16+2; 8 mults total).
        //
        //    NBZSO(G) = Σ_{uv∈E} (S_u²+S_v²)^77  (exact u128→u64; S-Variant Sombor α=154)
        //    S-variant generalised Sombor SO^α with α=154: exact integer (no isqrt).
        //    NBYSO(α=152,topo108) → NBZSO(α=154,topo109). (26th of NB series, letter Z.)
        //    NBZSO = |E|·(2S²)^77 for S-regular.
        //    Overflow per edge: (2×16129²)^77 → saturating u128 accumulator.
        //    Implementation: s2s^77 = s2s64 × s2s8 × s2s4 × s2s  (77=64+8+4+1; 9 mults total).

        let mut nhoctatriactc_acc: u128 = 0;
        let mut nbzso_acc:         u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHOCTATRIACTC: (S_a + S_b)^82 = ss64 × ss16 × ss2  (8 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss64  = ss32.saturating_mul(ss32);
                    let ss80  = ss64.saturating_mul(ss16);
                    let ss82  = ss80.saturating_mul(ss2);
                    nhoctatriactc_acc = nhoctatriactc_acc.saturating_add(ss82);
                    // NBZSO: (S_a² + S_b²)^77 = s2s64 × s2s8 × s2s4 × s2s  (9 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s64 = s2s32.saturating_mul(s2s32);
                    let s2s72 = s2s64.saturating_mul(s2s8);
                    let s2s76 = s2s72.saturating_mul(s2s4);
                    let s2s77 = s2s76.saturating_mul(s2s);
                    nbzso_acc = nbzso_acc.saturating_add(s2s77);
                }
            }
        }
        let nhoctatriactc = nhoctatriactc_acc.min(u64::MAX as u128) as u64;
        let nbzso         = nbzso_acc.min(u64::MAX as u128) as u64;

        (noctatriactc, nhoctatriactc, nbzso, edge_count, nc)
    }

    pub fn graph_topo_indices108_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NOCTADIACTC (S-Octadicontic vertex sum = Σ_v S(v)^82).
        //
        //    NOCTADIACTC(G) = Σ_v S(v)^82  (exact u128→u64; S-Octadicontic vertex sum)
        //
        //    THIRD of the octacontic (80-89) series.
        //    Extends: NOCTAMONOACTC=Σ S^81 (topo107) → NOCTADIACTC=Σ S^82 (topo108).
        //    NOCTADIACTC = n·S^82 for S-regular.
        //    Overflow: S^82 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^82 = s64 × s16 × s2  (82=64+16+2; 8 mults).

        let mut noctadiactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s80 = s64.saturating_mul(s16);
            let s82 = s80.saturating_mul(s2);
            noctadiactc_acc = noctadiactc_acc.saturating_add(s82);
        }
        let noctadiactc = noctadiactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHOCTADIACTC (S-Octadicontic edge-sum) and NBYSO (S-Variant Sombor α=152).
        //
        //    NHOCTADIACTC(G) = Σ_{uv∈E} (S_u+S_v)^81  (exact u128→u64; S-Octadicontic edge-sum)
        //    Extends: NHOCTAMONOACTC=Σ(S+S)^80 (topo107) → NHOCTADIACTC=Σ(S+S)^81 (topo108).
        //    NHOCTADIACTC = |E|·(2S)^81 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^81 → saturating u128 accumulator.
        //    Implementation: ss^81 = ss64 × ss16 × ss  (81=64+16+1; 8 mults total).
        //
        //    NBYSO(G) = Σ_{uv∈E} (S_u²+S_v²)^76  (exact u128→u64; S-Variant Sombor α=152)
        //    S-variant generalised Sombor SO^α with α=152: exact integer (no isqrt).
        //    NBXSO(α=150,topo107) → NBYSO(α=152,topo108). (25th of NB series, letter Y.)
        //    NBYSO = |E|·(2S²)^76 for S-regular.
        //    Overflow per edge: (2×16129²)^76 → saturating u128 accumulator.
        //    Implementation: s2s^76 = s2s64 × s2s8 × s2s4  (76=64+8+4; 8 mults total).

        let mut nhoctadiactc_acc: u128 = 0;
        let mut nbyso_acc:        u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHOCTADIACTC: (S_a + S_b)^81 = ss64 × ss16 × ss  (8 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss64  = ss32.saturating_mul(ss32);
                    let ss80  = ss64.saturating_mul(ss16);
                    let ss81  = ss80.saturating_mul(ss);
                    nhoctadiactc_acc = nhoctadiactc_acc.saturating_add(ss81);
                    // NBYSO: (S_a² + S_b²)^76 = s2s64 × s2s8 × s2s4  (8 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s64 = s2s32.saturating_mul(s2s32);
                    let s2s72 = s2s64.saturating_mul(s2s8);
                    let s2s76 = s2s72.saturating_mul(s2s4);
                    nbyso_acc = nbyso_acc.saturating_add(s2s76);
                }
            }
        }
        let nhoctadiactc = nhoctadiactc_acc.min(u64::MAX as u128) as u64;
        let nbyso        = nbyso_acc.min(u64::MAX as u128) as u64;

        (noctadiactc, nhoctadiactc, nbyso, edge_count, nc)
    }

    pub fn graph_topo_indices107_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NOCTAMONOACTC (S-Octamonocontic vertex sum = Σ_v S(v)^81).
        //
        //    NOCTAMONOACTC(G) = Σ_v S(v)^81  (exact u128→u64; S-Octamonocontic vertex sum)
        //
        //    SECOND of the octacontic (80-89) series.
        //    Extends: NOCTAACTC=Σ S^80 (topo106) → NOCTAMONOACTC=Σ S^81 (topo107).
        //    NOCTAMONOACTC = n·S^81 for S-regular.
        //    Overflow: S^81 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^81 = s64 × s16 × s  (81=64+16+1; 8 mults).

        let mut noctamonoactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s80 = s64.saturating_mul(s16);
            let s81 = s80.saturating_mul(s);
            noctamonoactc_acc = noctamonoactc_acc.saturating_add(s81);
        }
        let noctamonoactc = noctamonoactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHOCTAMONOACTC (S-Octamonocontic edge-sum) and NBXSO (S-Variant Sombor α=150).
        //
        //    NHOCTAMONOACTC(G) = Σ_{uv∈E} (S_u+S_v)^80  (exact u128→u64; S-Octamonocontic edge-sum)
        //    Extends: NHOCTAACTC=Σ(S+S)^79 (topo106) → NHOCTAMONOACTC=Σ(S+S)^80 (topo107).
        //    NHOCTAMONOACTC = |E|·(2S)^80 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^80 → saturating u128 accumulator.
        //    Implementation: ss^80 = ss64 × ss16  (80=64+16; 7 mults total).
        //
        //    NBXSO(G) = Σ_{uv∈E} (S_u²+S_v²)^75  (exact u128→u64; S-Variant Sombor α=150)
        //    S-variant generalised Sombor SO^α with α=150: exact integer (no isqrt).
        //    NBWSO(α=148,topo106) → NBXSO(α=150,topo107). (24th of NB series, letter X.)
        //    NBXSO = |E|·(2S²)^75 for S-regular.
        //    Overflow per edge: (2×16129²)^75 → saturating u128 accumulator.
        //    Implementation: s2s^75 = s2s64 × s2s8 × s2s2 × s2s  (75=64+8+2+1; 9 mults total).

        let mut nhoctamonoactc_acc: u128 = 0;
        let mut nbxso_acc:          u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHOCTAMONOACTC: (S_a + S_b)^80 = ss64 × ss16  (7 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss64  = ss32.saturating_mul(ss32);
                    let ss80  = ss64.saturating_mul(ss16);
                    nhoctamonoactc_acc = nhoctamonoactc_acc.saturating_add(ss80);
                    // NBXSO: (S_a² + S_b²)^75 = s2s64 × s2s8 × s2s2 × s2s  (9 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s64 = s2s32.saturating_mul(s2s32);
                    let s2s72 = s2s64.saturating_mul(s2s8);
                    let s2s74 = s2s72.saturating_mul(s2s2);
                    let s2s75 = s2s74.saturating_mul(s2s);
                    nbxso_acc = nbxso_acc.saturating_add(s2s75);
                }
            }
        }
        let nhoctamonoactc = nhoctamonoactc_acc.min(u64::MAX as u128) as u64;
        let nbxso          = nbxso_acc.min(u64::MAX as u128) as u64;

        (noctamonoactc, nhoctamonoactc, nbxso, edge_count, nc)
    }

    pub fn graph_topo_indices106_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NOCTAACTC (S-Octacontic vertex sum = Σ_v S(v)^80).
        //
        //    NOCTAACTC(G) = Σ_v S(v)^80  (exact u128→u64; S-Octacontic vertex sum)
        //
        //    FIRST of the octacontic (80-89) series.
        //    Extends: NHEPTAENNACTC=Σ S^79 (topo105) → NOCTAACTC=Σ S^80 (topo106).
        //    NOCTAACTC = n·S^80 for S-regular.
        //    Overflow: S^80 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^80 = s64 × s16  (80=64+16; 7 mults via s→s2→s4→s8→s16→s32→s64→s80).

        let mut noctaactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s80 = s64.saturating_mul(s16);
            noctaactc_acc = noctaactc_acc.saturating_add(s80);
        }
        let noctaactc = noctaactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHOCTAACTC (S-Octacontic edge-sum) and NBWSO (S-Variant Sombor α=148).
        //
        //    NHOCTAACTC(G) = Σ_{uv∈E} (S_u+S_v)^79  (exact u128→u64; S-Octacontic edge-sum)
        //    Extends: NHHEPTAENNACTC=Σ(S+S)^78 (topo105) → NHOCTAACTC=Σ(S+S)^79 (topo106).
        //    NHOCTAACTC = |E|·(2S)^79 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^79 → saturating u128 accumulator.
        //    Implementation: ss^79 = ss64 × ss8 × ss4 × ss2 × ss  (79=64+8+4+2+1; 10 mults total).
        //
        //    NBWSO(G) = Σ_{uv∈E} (S_u²+S_v²)^74  (exact u128→u64; S-Variant Sombor α=148)
        //    S-variant generalised Sombor SO^α with α=148: exact integer (no isqrt).
        //    NBVSO(α=146,topo105) → NBWSO(α=148,topo106). (23rd of NB series, letter W.)
        //    NBWSO = |E|·(2S²)^74 for S-regular.
        //    Overflow per edge: (2×16129²)^74 → saturating u128 accumulator.
        //    Implementation: s2s^74 = s2s64 × s2s8 × s2s2  (74=64+8+2; 9 mults total).

        let mut nhoctaactc_acc: u128 = 0;
        let mut nbwso_acc:      u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHOCTAACTC: (S_a + S_b)^79 = ss64 × ss8 × ss4 × ss2 × ss  (10 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss64  = ss32.saturating_mul(ss32);
                    let ss72  = ss64.saturating_mul(ss8);
                    let ss76  = ss72.saturating_mul(ss4);
                    let ss78  = ss76.saturating_mul(ss2);
                    let ss79  = ss78.saturating_mul(ss);
                    nhoctaactc_acc = nhoctaactc_acc.saturating_add(ss79);
                    // NBWSO: (S_a² + S_b²)^74 = s2s64 × s2s8 × s2s2  (9 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s64 = s2s32.saturating_mul(s2s32);
                    let s2s72 = s2s64.saturating_mul(s2s8);
                    let s2s74 = s2s72.saturating_mul(s2s2);
                    nbwso_acc = nbwso_acc.saturating_add(s2s74);
                }
            }
        }
        let nhoctaactc = nhoctaactc_acc.min(u64::MAX as u128) as u64;
        let nbwso      = nbwso_acc.min(u64::MAX as u128) as u64;

        (noctaactc, nhoctaactc, nbwso, edge_count, nc)
    }

    pub fn graph_topo_indices105_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEPTAENNACTC (S-Heptaennacontic vertex sum = Σ_v S(v)^79).
        //
        //    NHEPTAENNACTC(G) = Σ_v S(v)^79  (exact u128→u64; S-Heptaennacontic vertex sum)
        //
        //    Extends heptacontic series: NHEPTAOCTAACTC=Σ S^78 (topo104) → NHEPTAENNACTC=Σ S^79 (topo105).
        //    TENTH (and final) of the heptacontic (70-79) series.
        //    NHEPTAENNACTC = n·S^79 for S-regular.
        //    Overflow: S^79 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^79 = s64 × s8 × s4 × s2 × s  (79=64+8+4+2+1; 10 mults total).

        let mut nheptaennactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s72 = s64.saturating_mul(s8);
            let s76 = s72.saturating_mul(s4);
            let s78 = s76.saturating_mul(s2);
            let s79 = s78.saturating_mul(s);
            nheptaennactc_acc = nheptaennactc_acc.saturating_add(s79);
        }
        let nheptaennactc = nheptaennactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEPTAENNACTC (S-Heptaennacontic edge-sum) and NBVSO (S-Variant Sombor α=146).
        //
        //    NHHEPTAENNACTC(G) = Σ_{uv∈E} (S_u+S_v)^78  (exact u128→u64; S-Heptaennacontic edge-sum)
        //    Extends: NHHEPTAOCTAACTC=Σ(S+S)^77 (topo104) → NHHEPTAENNACTC=Σ(S+S)^78 (topo105).
        //    NHHEPTAENNACTC = |E|·(2S)^78 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^78 → saturating u128 accumulator.
        //    Implementation: ss^78 = ss64 × ss8 × ss4 × ss2  (78=64+8+4+2; 9 mults total).
        //
        //    NBVSO(G) = Σ_{uv∈E} (S_u²+S_v²)^73  (exact u128→u64; S-Variant Sombor α=146)
        //    S-variant generalised Sombor SO^α with α=146: exact integer (no isqrt).
        //    NBUSO(α=144,topo104) → NBVSO(α=146,topo105). (22nd of NB series, letter V.)
        //    NBVSO = |E|·(2S²)^73 for S-regular.
        //    Overflow per edge: (2×16129²)^73 → saturating u128 accumulator.
        //    Implementation: s2s^73 = s2s64 × s2s8 × s2s  (73=64+8+1; 8 mults total).

        let mut nhheptaennactc_acc: u128 = 0;
        let mut nbvso_acc:           u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHHEPTAENNACTC: (S_a + S_b)^78 = ss64 × ss8 × ss4 × ss2  (9 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss64  = ss32.saturating_mul(ss32);
                    let ss72  = ss64.saturating_mul(ss8);
                    let ss76  = ss72.saturating_mul(ss4);
                    let ss78  = ss76.saturating_mul(ss2);
                    nhheptaennactc_acc = nhheptaennactc_acc.saturating_add(ss78);
                    // NBVSO: (S_a² + S_b²)^73 = s2s64 × s2s8 × s2s  (8 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s64 = s2s32.saturating_mul(s2s32);
                    let s2s72 = s2s64.saturating_mul(s2s8);
                    let s2s73 = s2s72.saturating_mul(s2s);
                    nbvso_acc = nbvso_acc.saturating_add(s2s73);
                }
            }
        }
        let nhheptaennactc = nhheptaennactc_acc.min(u64::MAX as u128) as u64;
        let nbvso           = nbvso_acc.min(u64::MAX as u128) as u64;

        (nheptaennactc, nhheptaennactc, nbvso, edge_count, nc)
    }

    pub fn graph_topo_indices104_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEPTAOCTAACTC (S-Heptaoctacontic vertex sum = Σ_v S(v)^78).
        //
        //    NHEPTAOCTAACTC(G) = Σ_v S(v)^78  (exact u128→u64; S-Heptaoctacontic vertex sum)
        //
        //    Extends heptacontic series: NHEPTAHEPTAACTC=Σ S^77 (topo103) → NHEPTAOCTAACTC=Σ S^78 (topo104).
        //    NINTH of the heptacontic (70-79) series.
        //    NHEPTAOCTAACTC = n·S^78 for S-regular.
        //    Overflow: S^78 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^78 = s64 × s8 × s4 × s2  (78=64+8+4+2; 9 mults total).

        let mut nheptaoctaactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s72 = s64.saturating_mul(s8);
            let s76 = s72.saturating_mul(s4);
            let s78 = s76.saturating_mul(s2);
            nheptaoctaactc_acc = nheptaoctaactc_acc.saturating_add(s78);
        }
        let nheptaoctaactc = nheptaoctaactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEPTAOCTAACTC (S-Heptaoctacontic edge-sum) and NBUSO (S-Variant Sombor α=144).
        //
        //    NHHEPTAOCTAACTC(G) = Σ_{uv∈E} (S_u+S_v)^77  (exact u128→u64; S-Heptaoctacontic edge-sum)
        //    Extends: NHHEPTAHEPTAACTC=Σ(S+S)^76 (topo103) → NHHEPTAOCTAACTC=Σ(S+S)^77 (topo104).
        //    NHHEPTAOCTAACTC = |E|·(2S)^77 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^77 → saturating u128 accumulator.
        //    Implementation: ss^77 = ss64 × ss8 × ss4 × ss  (77=64+8+4+1; 9 mults total).
        //
        //    NBUSO(G) = Σ_{uv∈E} (S_u²+S_v²)^72  (exact u128→u64; S-Variant Sombor α=144)
        //    S-variant generalised Sombor SO^α with α=144: exact integer (no isqrt).
        //    NBTSO(α=142,topo103) → NBUSO(α=144,topo104). (21st of NB series, letter U.)
        //    NBUSO = |E|·(2S²)^72 for S-regular.
        //    Overflow per edge: (2×16129²)^72 → saturating u128 accumulator.
        //    Implementation: s2s^72 = s2s64 × s2s8  (72=64+8; 7 mults total).

        let mut nhheptaoctaactc_acc: u128 = 0;
        let mut nbuso_acc:            u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHHEPTAOCTAACTC: (S_a + S_b)^77 = ss64 × ss8 × ss4 × ss  (9 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss64  = ss32.saturating_mul(ss32);
                    let ss72  = ss64.saturating_mul(ss8);
                    let ss76  = ss72.saturating_mul(ss4);
                    let ss77  = ss76.saturating_mul(ss);
                    nhheptaoctaactc_acc = nhheptaoctaactc_acc.saturating_add(ss77);
                    // NBUSO: (S_a² + S_b²)^72 = s2s64 × s2s8  (7 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s64 = s2s32.saturating_mul(s2s32);
                    let s2s72 = s2s64.saturating_mul(s2s8);
                    nbuso_acc = nbuso_acc.saturating_add(s2s72);
                }
            }
        }
        let nhheptaoctaactc = nhheptaoctaactc_acc.min(u64::MAX as u128) as u64;
        let nbuso            = nbuso_acc.min(u64::MAX as u128) as u64;

        (nheptaoctaactc, nhheptaoctaactc, nbuso, edge_count, nc)
    }

    pub fn graph_topo_indices103_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEPTAHEPTAACTC (S-Heptaheptacontic vertex sum = Σ_v S(v)^77).
        //
        //    NHEPTAHEPTAACTC(G) = Σ_v S(v)^77  (exact u128→u64; S-Heptaheptacontic vertex sum)
        //
        //    Extends heptacontic series: NHEPTAHEXAACTC=Σ S^76 (topo102) → NHEPTAHEPTAACTC=Σ S^77 (topo103).
        //    EIGHTH of the heptacontic (70-79) series.
        //    NHEPTAHEPTAACTC = n·S^77 for S-regular.
        //    Overflow: S^77 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^77 = s64 × s8 × s4 × s  (77=64+8+4+1; 9 mults total).

        let mut nheptaheptaactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s72 = s64.saturating_mul(s8);
            let s76 = s72.saturating_mul(s4);
            let s77 = s76.saturating_mul(s);
            nheptaheptaactc_acc = nheptaheptaactc_acc.saturating_add(s77);
        }
        let nheptaheptaactc = nheptaheptaactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEPTAHEPTAACTC (S-Heptaheptacontic edge-sum) and NBTSO (S-Variant Sombor α=142).
        //
        //    NHHEPTAHEPTAACTC(G) = Σ_{uv∈E} (S_u+S_v)^76  (exact u128→u64; S-Heptaheptacontic edge-sum)
        //    Extends: NHHEPTAHEXAACTC=Σ(S+S)^75 (topo102) → NHHEPTAHEPTAACTC=Σ(S+S)^76 (topo103).
        //    NHHEPTAHEPTAACTC = |E|·(2S)^76 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^76 → saturating u128 accumulator.
        //    Implementation: ss^76 = ss64 × ss8 × ss4  (76=64+8+4; 8 mults total).
        //
        //    NBTSO(G) = Σ_{uv∈E} (S_u²+S_v²)^71  (exact u128→u64; S-Variant Sombor α=142)
        //    S-variant generalised Sombor SO^α with α=142: exact integer (no isqrt).
        //    NBSSO(α=140,topo102) → NBTSO(α=142,topo103). (20th of NB series, letter T.)
        //    NBTSO = |E|·(2S²)^71 for S-regular.
        //    Overflow per edge: (2×16129²)^71 → saturating u128 accumulator.
        //    Implementation: s2s^71 = s2s64 × s2s4 × s2s2 × s2s  (71=64+4+2+1; 9 mults total).

        let mut nhheptaheptaactc_acc: u128 = 0;
        let mut nbtso_acc:             u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHHEPTAHEPTAACTC: (S_a + S_b)^76 = ss64 × ss8 × ss4  (8 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss64  = ss32.saturating_mul(ss32);
                    let ss72  = ss64.saturating_mul(ss8);
                    let ss76  = ss72.saturating_mul(ss4);
                    nhheptaheptaactc_acc = nhheptaheptaactc_acc.saturating_add(ss76);
                    // NBTSO: (S_a² + S_b²)^71 = s2s64 × s2s4 × s2s2 × s2s  (9 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s64 = s2s32.saturating_mul(s2s32);
                    let s2s68 = s2s64.saturating_mul(s2s4);
                    let s2s70 = s2s68.saturating_mul(s2s2);
                    let s2s71 = s2s70.saturating_mul(s2s);
                    nbtso_acc = nbtso_acc.saturating_add(s2s71);
                }
            }
        }
        let nhheptaheptaactc = nhheptaheptaactc_acc.min(u64::MAX as u128) as u64;
        let nbtso             = nbtso_acc.min(u64::MAX as u128) as u64;

        (nheptaheptaactc, nhheptaheptaactc, nbtso, edge_count, nc)
    }

    pub fn graph_topo_indices102_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEPTAHEXAACTC (S-Heptahexacontic vertex sum = Σ_v S(v)^76).
        //
        //    NHEPTAHEXAACTC(G) = Σ_v S(v)^76  (exact u128→u64; S-Heptahexacontic vertex sum)
        //
        //    Extends heptacontic series: NHEPTAPENTACTC=Σ S^75 (topo101) → NHEPTAHEXAACTC=Σ S^76 (topo102).
        //    SEVENTH of the heptacontic (70-79) series.
        //    NHEPTAHEXAACTC = n·S^76 for S-regular.
        //    Overflow: S^76 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^76 = s64 × s8 × s4  (76=64+8+4; 8 mults total).

        let mut nheptahexaactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s72 = s64.saturating_mul(s8);
            let s76 = s72.saturating_mul(s4);
            nheptahexaactc_acc = nheptahexaactc_acc.saturating_add(s76);
        }
        let nheptahexaactc = nheptahexaactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEPTAHEXAACTC (S-Heptahexacontic edge-sum) and NBSSO (S-Variant Sombor α=140).
        //
        //    NHHEPTAHEXAACTC(G) = Σ_{uv∈E} (S_u+S_v)^75  (exact u128→u64; S-Heptahexacontic edge-sum)
        //    Extends: NHHEPTAPENTACTC=Σ(S+S)^74 (topo101) → NHHEPTAHEXAACTC=Σ(S+S)^75 (topo102).
        //    NHHEPTAHEXAACTC = |E|·(2S)^75 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^75 → saturating u128 accumulator.
        //    Implementation: ss^75 = ss64 × ss8 × ss2 × ss  (75=64+8+2+1; 9 mults total).
        //
        //    NBSSO(G) = Σ_{uv∈E} (S_u²+S_v²)^70  (exact u128→u64; S-Variant Sombor α=140)
        //    S-variant generalised Sombor SO^α with α=140: exact integer (no isqrt).
        //    NBRSO(α=138,topo101) → NBSSO(α=140,topo102). (19th of NB series, letter S.)
        //    NBSSO = |E|·(2S²)^70 for S-regular.
        //    Overflow per edge: (2×16129²)^70 → saturating u128 accumulator.
        //    Implementation: s2s^70 = s2s64 × s2s4 × s2s2  (70=64+4+2; 8 mults total).

        let mut nhheptahexaactc_acc: u128 = 0;
        let mut nbsso_acc:            u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHHEPTAHEXAACTC: (S_a + S_b)^75 = ss64 × ss8 × ss2 × ss  (9 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss64  = ss32.saturating_mul(ss32);
                    let ss72  = ss64.saturating_mul(ss8);
                    let ss74  = ss72.saturating_mul(ss2);
                    let ss75  = ss74.saturating_mul(ss);
                    nhheptahexaactc_acc = nhheptahexaactc_acc.saturating_add(ss75);
                    // NBSSO: (S_a² + S_b²)^70 = s2s64 × s2s4 × s2s2  (8 mults)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s64 = s2s32.saturating_mul(s2s32);
                    let s2s68 = s2s64.saturating_mul(s2s4);
                    let s2s70 = s2s68.saturating_mul(s2s2);
                    nbsso_acc = nbsso_acc.saturating_add(s2s70);
                }
            }
        }
        let nhheptahexaactc = nhheptahexaactc_acc.min(u64::MAX as u128) as u64;
        let nbsso            = nbsso_acc.min(u64::MAX as u128) as u64;

        (nheptahexaactc, nhheptahexaactc, nbsso, edge_count, nc)
    }

    pub fn graph_topo_indices100_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEPTATETRAACTC (S-Heptatetracontic vertex sum = Σ_v S(v)^74).
        //
        //    NHEPTATETRAACTC(G) = Σ_v S(v)^74  (exact u128→u64; S-Heptatetracontic vertex sum)
        //
        //    Extends heptacontic series: NHEPTATRIACTC=Σ S^73 (topo99) → NHEPTATETRAACTC=Σ S^74 (topo100).
        //    FIFTH of the heptacontic (70-79) series.
        //    NHEPTATETRAACTC = n·S^74 for S-regular.
        //    Overflow: S^74 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^74 = s64 × s8 × s2  (74=64+8+2; 8 mults total).

        let mut nheptatetraactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s64 = s32.saturating_mul(s32);
            let s72 = s64.saturating_mul(s8);
            let s74 = s72.saturating_mul(s2);
            nheptatetraactc_acc = nheptatetraactc_acc.saturating_add(s74);
        }
        let nheptatetraactc = nheptatetraactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEPTATETRAACTC (S-Heptatetracontic edge-sum) and NBQSO (S-Variant Sombor α=136).
        //
        //    NHHEPTATETRAACTC(G) = Σ_{uv∈E} (S_u+S_v)^73  (exact u128→u64; S-Heptatetracontic edge-sum)
        //    Extends: NHHEPTATRIACTC=Σ(S+S)^72 (topo99) → NHHEPTATETRAACTC=Σ(S+S)^73 (topo100).
        //    NHHEPTATETRAACTC = |E|·(2S)^73 for S-regular (saturates for |E|≥1,S≥1).
        //    Overflow per edge: (2×16129)^73 → saturating u128 accumulator.
        //    Implementation: ss^73 = ss64 × ss8 × ss  (73=64+8+1; 8 mults total).
        //
        //    NBQSO(G) = Σ_{uv∈E} (S_u²+S_v²)^68  (exact u128→u64; S-Variant Sombor α=136)
        //    S-variant generalised Sombor SO^α with α=136: exact integer (no isqrt).
        //    NBPSO(α=134,topo99) → NBQSO(α=136,topo100). (17th of NB series, letter Q.)
        //    NBQSO = |E|·(2S²)^68 for S-regular.
        //    Overflow per edge: (2×16129²)^68 → saturating u128 accumulator.
        //    Implementation: s2s^68 = s2s64 × s2s4  (68=64+4; 7 mults total — efficient!).

        let mut nhheptatetraactc_acc: u128 = 0;
        let mut nbqso_acc:             u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb    = sv[b] as u128;
                    // NHHEPTATETRAACTC: (S_a + S_b)^73 = ss64 × ss8 × ss  (8 mults)
                    let ss    = sa + sb;
                    let ss2   = ss * ss;
                    let ss4   = ss2 * ss2;
                    let ss8   = ss4.saturating_mul(ss4);
                    let ss16  = ss8.saturating_mul(ss8);
                    let ss32  = ss16.saturating_mul(ss16);
                    let ss64  = ss32.saturating_mul(ss32);
                    let ss72  = ss64.saturating_mul(ss8);
                    let ss73  = ss72.saturating_mul(ss);
                    nhheptatetraactc_acc = nhheptatetraactc_acc.saturating_add(ss73);
                    // NBQSO: (S_a² + S_b²)^68 = s2s64 × s2s4  (7 mults — efficient!)
                    let s2s   = sa * sa + sb * sb;
                    let s2s2  = s2s * s2s;
                    let s2s4  = s2s2.saturating_mul(s2s2);
                    let s2s8  = s2s4.saturating_mul(s2s4);
                    let s2s16 = s2s8.saturating_mul(s2s8);
                    let s2s32 = s2s16.saturating_mul(s2s16);
                    let s2s64 = s2s32.saturating_mul(s2s32);
                    let s2s68 = s2s64.saturating_mul(s2s4);
                    nbqso_acc = nbqso_acc.saturating_add(s2s68);
                }
            }
        }
        let nhheptatetraactc = nhheptatetraactc_acc.min(u64::MAX as u128) as u64;
        let nbqso             = nbqso_acc.min(u64::MAX as u128) as u64;

        (nheptatetraactc, nhheptatetraactc, nbqso, edge_count, nc)
    }

    pub fn graph_topo_indices61_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NPENTTRIACTC (S-Pentatriacontic vertex sum = Σ_v S(v)^35).
        //
        //    NPENTTRIACTC(G) = Σ_v S(v)^35  (exact u128→u64; S-Pentatriacontic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NTETRTRIACTC=Σ S³⁴ (topo60) → NPENTTRIACTC=Σ S³⁵ (topo61)
        //    NPENTTRIACTC = n·S^35 for S-regular.
        //    Overflow: S^35 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^35 = s16 × s16 × s2 × s  (s^32 as perfect square, then × s^2 × s).

        let mut npenttriactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s35 = s32.saturating_mul(s2).saturating_mul(s);
            npenttriactc_acc = npenttriactc_acc.saturating_add(s35);
        }
        let npenttriactc = npenttriactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHPENTTRIACTC (S-Tetratriacontic edge-sum) and NADSO (S-Octopentacontyl Sombor).
        //
        //    NHPENTTRIACTC(G) = Σ_{uv∈E} (S_u+S_v)^34  (exact u128→u64; S-Tetratriacontic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHTETRTRIACTC=Σ(S+S)³³ (topo60)
        //      → NHPENTTRIACTC=Σ(S+S)³⁴ (topo61)
        //    NHPENTTRIACTC = |E|·(2S)^34 = 17179869184|E|·S^34 for S-regular.
        //    Overflow per edge: (2×16129)^34 → saturating u128 accumulator.
        //    Implementation: ss^34 = ss16 × ss16 × ss2  (ss^32 as perfect square, then × ss^2).
        //
        //    NADSO(G) = Σ_{uv∈E} (S_u²+S_v²)^29  (exact u128→u64; S-Octopentacontyl Sombor α=58)
        //    S-variant generalised Sombor SO^α with α=58: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40),
        //    NIOSO(α=18,topo41), NJSO(α=20,topo42), NKSO(α=22,topo43),
        //    NLSO(α=24,topo44), NMSO(α=26,topo45), NNSO(α=28,topo46),
        //    NPSO(α=30,topo47), NQSO(α=32,topo48), NRSO(α=34,topo49),
        //    NSSO(α=36,topo50), NUSO(α=38,topo51), NVSO(α=40,topo52), NXSO(α=42,topo53),
        //    NYSO(α=44,topo54), NZSO(α=46,topo55), NASO(α=48,topo56), NBSO(α=50,topo57),
        //    NAASO(α=52,topo58), NABSO(α=54,topo59), NACSO(α=56,topo60), NADSO(α=58,topo61). (3rd-pass AD.)
        //    NADSO = |E|·(2S²)^29 = 536870912|E|·S^58 for S-regular.
        //    Overflow per edge: (2×16129²)^29 → saturating u128 accumulator.
        //    Implementation: s2s^29 = s2s16 × s2s8 × s2s4 × s2s.

        let mut nhpenttriactc_acc: u128 = 0;
        let mut nadso_acc:          u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHPENTTRIACTC: (S_a + S_b)^34 = ss^32 × ss^2  (ss^32 as perfect square)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    let ss34   = ss32.saturating_mul(ss2);
                    nhpenttriactc_acc = nhpenttriactc_acc.saturating_add(ss34);
                    // NADSO: (S_a² + S_b²)^29 = s2s16 × s2s8 × s2s4 × s2s
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s29  = s2s16.saturating_mul(s2s8).saturating_mul(s2s4).saturating_mul(s2s);
                    nadso_acc = nadso_acc.saturating_add(s2s29);
                }
            }
        }
        let nhpenttriactc = nhpenttriactc_acc.min(u64::MAX as u128) as u64;
        let nadso         = nadso_acc.min(u64::MAX as u128) as u64;

        (npenttriactc, nhpenttriactc, nadso, edge_count, nc)
    }

    pub fn graph_topo_indices60_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NTETRTRIACTC (S-Tetratriacontic vertex sum = Σ_v S(v)^34).
        //
        //    NTETRTRIACTC(G) = Σ_v S(v)^34  (exact u128→u64; S-Tetratriacontic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NTRITRIACTC=Σ S³³ (topo59) → NTETRTRIACTC=Σ S³⁴ (topo60)
        //    NTETRTRIACTC = n·S^34 for S-regular.
        //    Overflow: S^34 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^34 = s16 × s16 × s2  (s^32 as perfect square, then × s^2).

        let mut ntetrtriactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s34 = s32.saturating_mul(s2);
            ntetrtriactc_acc = ntetrtriactc_acc.saturating_add(s34);
        }
        let ntetrtriactc = ntetrtriactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHTETRTRIACTC (S-Tritriacontic edge-sum) and NACSO (S-Hexapentacontyl Sombor).
        //
        //    NHTETRTRIACTC(G) = Σ_{uv∈E} (S_u+S_v)^33  (exact u128→u64; S-Tritriacontic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHTRITRIACTC=Σ(S+S)³² (topo59)
        //      → NHTETRTRIACTC=Σ(S+S)³³ (topo60)
        //    NHTETRTRIACTC = |E|·(2S)^33 = 8589934592|E|·S^33 for S-regular.
        //    Overflow per edge: (2×16129)^33 → saturating u128 accumulator.
        //    Implementation: ss^33 = ss16 × ss16 × ss  (ss^32 as perfect square, then × ss).
        //
        //    NACSO(G) = Σ_{uv∈E} (S_u²+S_v²)^28  (exact u128→u64; S-Hexapentacontyl Sombor α=56)
        //    S-variant generalised Sombor SO^α with α=56: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40),
        //    NIOSO(α=18,topo41), NJSO(α=20,topo42), NKSO(α=22,topo43),
        //    NLSO(α=24,topo44), NMSO(α=26,topo45), NNSO(α=28,topo46),
        //    NPSO(α=30,topo47), NQSO(α=32,topo48), NRSO(α=34,topo49),
        //    NSSO(α=36,topo50), NUSO(α=38,topo51), NVSO(α=40,topo52), NXSO(α=42,topo53),
        //    NYSO(α=44,topo54), NZSO(α=46,topo55), NASO(α=48,topo56), NBSO(α=50,topo57),
        //    NAASO(α=52,topo58), NABSO(α=54,topo59), NACSO(α=56,topo60). (3rd-pass AC.)
        //    NACSO = |E|·(2S²)^28 = 268435456|E|·S^56 for S-regular.
        //    Overflow per edge: (2×16129²)^28 → saturating u128 accumulator.
        //    Implementation: s2s^28 = s2s16 × s2s8 × s2s4.

        let mut nhtetrtriactc_acc: u128 = 0;
        let mut nacso_acc:          u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHTETRTRIACTC: (S_a + S_b)^33 = ss^32 × ss  (ss^32 as perfect square)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    let ss33   = ss32.saturating_mul(ss);
                    nhtetrtriactc_acc = nhtetrtriactc_acc.saturating_add(ss33);
                    // NACSO: (S_a² + S_b²)^28 = s2s16 × s2s8 × s2s4
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s28  = s2s16.saturating_mul(s2s8).saturating_mul(s2s4);
                    nacso_acc = nacso_acc.saturating_add(s2s28);
                }
            }
        }
        let nhtetrtriactc = nhtetrtriactc_acc.min(u64::MAX as u128) as u64;
        let nacso         = nacso_acc.min(u64::MAX as u128) as u64;

        (ntetrtriactc, nhtetrtriactc, nacso, edge_count, nc)
    }

    pub fn graph_topo_indices59_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NTRITRIACTC (S-Tritriacontic vertex sum = Σ_v S(v)^33).
        //
        //    NTRITRIACTC(G) = Σ_v S(v)^33  (exact u128→u64; S-Tritriacontic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NDOTRIACTC=Σ S³² (topo58) → NTRITRIACTC=Σ S³³ (topo59)
        //    NTRITRIACTC = n·S^33 for S-regular.
        //    Overflow: S^33 > u64::MAX for S≥2 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^33 = s16 × s16 × s  (s^32 as perfect square, then × s).

        let mut ntritriactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            let s33 = s32.saturating_mul(s);
            ntritriactc_acc = ntritriactc_acc.saturating_add(s33);
        }
        let ntritriactc = ntritriactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHTRITRIACTC (S-Dotriacontic edge-sum) and NABSO (S-Dopentatecontyl Sombor).
        //
        //    NHTRITRIACTC(G) = Σ_{uv∈E} (S_u+S_v)^32  (exact u128→u64; S-Dotriacontic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHDOTRIACTC=Σ(S+S)³¹ (topo58)
        //      → NHTRITRIACTC=Σ(S+S)³² (topo59)
        //    NHTRITRIACTC = |E|·(2S)^32 = 4294967296|E|·S^32 for S-regular.
        //    Overflow per edge: (2×16129)^32 → saturating u128 accumulator.
        //    Implementation: ss^32 = ss16 × ss16  (perfect square, simplest form).
        //
        //    NABSO(G) = Σ_{uv∈E} (S_u²+S_v²)^27  (exact u128→u64; S-Dopentatecontyl Sombor α=54)
        //    S-variant generalised Sombor SO^α with α=54: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40),
        //    NIOSO(α=18,topo41), NJSO(α=20,topo42), NKSO(α=22,topo43),
        //    NLSO(α=24,topo44), NMSO(α=26,topo45), NNSO(α=28,topo46),
        //    NPSO(α=30,topo47), NQSO(α=32,topo48), NRSO(α=34,topo49),
        //    NSSO(α=36,topo50), NUSO(α=38,topo51), NVSO(α=40,topo52), NXSO(α=42,topo53),
        //    NYSO(α=44,topo54), NZSO(α=46,topo55), NASO(α=48,topo56), NBSO(α=50,topo57),
        //    NAASO(α=52,topo58), NABSO(α=54,topo59). (3rd-pass double-letter AB.)
        //    NABSO = |E|·(2S²)^27 = 134217728|E|·S^54 for S-regular.
        //    Overflow per edge: (2×16129²)^27 → saturating u128 accumulator.
        //    Implementation: s2s^27 = s2s16 × s2s8 × s2s2 × s2s.

        let mut nhtritriactc_acc: u128 = 0;
        let mut nabso_acc:         u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHTRITRIACTC: (S_a + S_b)^32 = ss^16 × ss^16  (perfect square)
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss32   = ss16.saturating_mul(ss16);
                    nhtritriactc_acc = nhtritriactc_acc.saturating_add(ss32);
                    // NABSO: (S_a² + S_b²)^27 = s2s^16 × s2s^8 × s2s^2 × s2s
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s27  = s2s16.saturating_mul(s2s8).saturating_mul(s2s2).saturating_mul(s2s);
                    nabso_acc = nabso_acc.saturating_add(s2s27);
                }
            }
        }
        let nhtritriactc = nhtritriactc_acc.min(u64::MAX as u128) as u64;
        let nabso        = nabso_acc.min(u64::MAX as u128) as u64;

        (ntritriactc, nhtritriactc, nabso, edge_count, nc)
    }

    pub fn graph_topo_indices58_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NDOTRIACTC (S-Dotriacontic vertex sum = Σ_v S(v)^32).
        //
        //    NDOTRIACTC(G) = Σ_v S(v)^32  (exact u128→u64; S-Dotriacontic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NHENTRIACTC=Σ S³¹ (topo57) → NDOTRIACTC=Σ S³² (topo58)
        //    NDOTRIACTC = n·S^32 for S-regular.
        //    Overflow: S^32 ≤ 16129^32 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^32 = s16 × s16  (perfect square, simplest form).

        let mut ndotriactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s32 = s16.saturating_mul(s16);
            ndotriactc_acc = ndotriactc_acc.saturating_add(s32);
        }
        let ndotriactc = ndotriactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHDOTRIACTC (S-Hentriacontic edge-sum) and NAASO (S-Dopentecontyl Sombor).
        //
        //    NHDOTRIACTC(G) = Σ_{uv∈E} (S_u+S_v)^31  (exact u128→u64; S-Hentriacontic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHHENTRIACTC=Σ(S+S)³⁰ (topo57)
        //      → NHDOTRIACTC=Σ(S+S)³¹ (topo58)
        //    NHDOTRIACTC = |E|·(2S)^31 = 2147483648|E|·S^31 for S-regular.
        //    Overflow per edge: (2×16129)^31 → saturating u128 accumulator.
        //    Implementation: ss^31 = ss16 × ss8 × ss4 × ss2 × ss.
        //
        //    NAASO(G) = Σ_{uv∈E} (S_u²+S_v²)^26  (exact u128→u64; S-Dopentecontyl Sombor α=52)
        //    S-variant generalised Sombor SO^α with α=52: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40),
        //    NIOSO(α=18,topo41), NJSO(α=20,topo42), NKSO(α=22,topo43),
        //    NLSO(α=24,topo44), NMSO(α=26,topo45), NNSO(α=28,topo46),
        //    NPSO(α=30,topo47), NQSO(α=32,topo48), NRSO(α=34,topo49),
        //    NSSO(α=36,topo50), NUSO(α=38,topo51), NVSO(α=40,topo52), NXSO(α=42,topo53),
        //    NYSO(α=44,topo54), NZSO(α=46,topo55), NASO(α=48,topo56), NBSO(α=50,topo57),
        //    NAASO(α=52,topo58). (All 26 single letters exhausted; 3rd-pass double-letter AA.)
        //    NAASO = |E|·(2S²)^26 = 67108864|E|·S^52 for S-regular.
        //    Overflow per edge: (2×16129²)^26 → saturating u128 accumulator.
        //    Implementation: s2s^26 = s2s16 × s2s8 × s2s2.

        let mut nhdotriactc_acc: u128 = 0;
        let mut naaso_acc:        u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHDOTRIACTC: (S_a + S_b)^31 = ss^16 × ss^8 × ss^4 × ss^2 × ss
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss31   = ss16.saturating_mul(ss8).saturating_mul(ss4).saturating_mul(ss2).saturating_mul(ss);
                    nhdotriactc_acc = nhdotriactc_acc.saturating_add(ss31);
                    // NAASO: (S_a² + S_b²)^26 = s2s^16 × s2s^8 × s2s^2
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s26  = s2s16.saturating_mul(s2s8).saturating_mul(s2s2);
                    naaso_acc = naaso_acc.saturating_add(s2s26);
                }
            }
        }
        let nhdotriactc = nhdotriactc_acc.min(u64::MAX as u128) as u64;
        let naaso       = naaso_acc.min(u64::MAX as u128) as u64;

        (ndotriactc, nhdotriactc, naaso, edge_count, nc)
    }

    pub fn graph_topo_indices57_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHENTRIACTC (S-Hentriacontic vertex sum = Σ_v S(v)^31).
        //
        //    NHENTRIACTC(G) = Σ_v S(v)^31  (exact u128→u64; S-Hentriacontic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NTRIACTC=Σ S³⁰ (topo56) → NHENTRIACTC=Σ S³¹ (topo57)
        //    NHENTRIACTC = n·S^31 for S-regular.
        //    Overflow: S^31 ≤ 16129^31 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^31 = s^16 × s^8 × s^4 × s^2 × s.

        let mut nhentriactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s31 = s16.saturating_mul(s8).saturating_mul(s4).saturating_mul(s2).saturating_mul(s);
            nhentriactc_acc = nhentriactc_acc.saturating_add(s31);
        }
        let nhentriactc = nhentriactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHENTRIACTC (S-Triacontic edge-sum) and NBSO (S-Pentacontyl Sombor).
        //
        //    NHHENTRIACTC(G) = Σ_{uv∈E} (S_u+S_v)^30  (exact u128→u64; S-Triacontic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHTRIACTC=Σ(S+S)²⁹ (topo56)
        //      → NHHENTRIACTC=Σ(S+S)³⁰ (topo57)
        //    NHHENTRIACTC = |E|·(2S)^30 = 1073741824|E|·S^30 for S-regular.
        //    Overflow per edge: (2×16129)^30 → saturating u128 accumulator.
        //    Implementation: ss^30 = ss^16 × ss^8 × ss^4 × ss^2.
        //
        //    NBSO(G) = Σ_{uv∈E} (S_u²+S_v²)^25  (exact u128→u64; S-Pentacontyl Sombor α=50)
        //    S-variant generalised Sombor SO^α with α=50: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40),
        //    NIOSO(α=18,topo41), NJSO(α=20,topo42), NKSO(α=22,topo43),
        //    NLSO(α=24,topo44), NMSO(α=26,topo45), NNSO(α=28,topo46),
        //    NPSO(α=30,topo47), NQSO(α=32,topo48), NRSO(α=34,topo49),
        //    NSSO(α=36,topo50), NUSO(α=38,topo51), NVSO(α=40,topo52), NXSO(α=42,topo53),
        //    NYSO(α=44,topo54), NZSO(α=46,topo55), NASO(α=48,topo56), NBSO(α=50,topo57).
        //    NBSO = |E|·(2S²)^25 = 33554432|E|·S^50 for S-regular.
        //    Overflow per edge: (2×16129²)^25 → saturating u128 accumulator.
        //    Implementation: s2s^25 = s2s^16 × s2s^8 × s2s.

        let mut nhhentriactc_acc: u128 = 0;
        let mut nbso_acc:         u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHHENTRIACTC: (S_a + S_b)^30 = ss^16 × ss^8 × ss^4 × ss^2
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss30   = ss16.saturating_mul(ss8).saturating_mul(ss4).saturating_mul(ss2);
                    nhhentriactc_acc = nhhentriactc_acc.saturating_add(ss30);
                    // NBSO: (S_a² + S_b²)^25 = s2s^16 × s2s^8 × s2s
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s25  = s2s16.saturating_mul(s2s8).saturating_mul(s2s);
                    nbso_acc = nbso_acc.saturating_add(s2s25);
                }
            }
        }
        let nhhentriactc = nhhentriactc_acc.min(u64::MAX as u128) as u64;
        let nbso         = nbso_acc.min(u64::MAX as u128) as u64;

        (nhentriactc, nhhentriactc, nbso, edge_count, nc)
    }

    pub fn graph_topo_indices56_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NTRIACTC (S-Triacontyl vertex sum = Σ_v S(v)^30).
        //
        //    NTRIACTC(G) = Σ_v S(v)^30  (exact u128→u64; S-Triacontyl vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NNONATC=Σ S²⁹ (topo55) → NTRIACTC=Σ S³⁰ (topo56)
        //    NTRIACTC = n·S^30 for S-regular.
        //    Overflow: S^30 ≤ 16129^30 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^30 = s^16 × s^8 × s^4 × s^2.

        let mut ntriactc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s30 = s16.saturating_mul(s8).saturating_mul(s4).saturating_mul(s2);
            ntriactc_acc = ntriactc_acc.saturating_add(s30);
        }
        let ntriactc = ntriactc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHTRIACTC (S-Nonacosic edge-sum) and NASO (S-Octatetracontyl Sombor).
        //
        //    NHTRIACTC(G) = Σ_{uv∈E} (S_u+S_v)^29  (exact u128→u64; S-Nonacosic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHNONATC=Σ(S+S)²⁸ (topo55)
        //      → NHTRIACTC=Σ(S+S)²⁹ (topo56)
        //    NHTRIACTC = |E|·(2S)^29 = 536870912|E|·S^29 for S-regular.
        //    Overflow per edge: (2×16129)^29 → saturating u128 accumulator.
        //    Implementation: ss^29 = ss^16 × ss^8 × ss^4 × ss.
        //
        //    NASO(G) = Σ_{uv∈E} (S_u²+S_v²)^24  (exact u128→u64; S-Octatetracontyl Sombor α=48)
        //    S-variant generalised Sombor SO^α with α=48: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40),
        //    NIOSO(α=18,topo41), NJSO(α=20,topo42), NKSO(α=22,topo43),
        //    NLSO(α=24,topo44), NMSO(α=26,topo45), NNSO(α=28,topo46),
        //    NPSO(α=30,topo47), NQSO(α=32,topo48), NRSO(α=34,topo49),
        //    NSSO(α=36,topo50), NUSO(α=38,topo51), NVSO(α=40,topo52), NXSO(α=42,topo53),
        //    NYSO(α=44,topo54), NZSO(α=46,topo55), NASO(α=48,topo56).
        //    NASO = |E|·(2S²)^24 = 16777216|E|·S^48 for S-regular.
        //    Overflow per edge: (2×16129²)^24 → saturating u128 accumulator.
        //    Implementation: s2s^24 = s2s^16 × s2s^8.

        let mut nhtriactc_acc: u128 = 0;
        let mut naso_acc:      u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHTRIACTC: (S_a + S_b)^29 = ss^16 × ss^8 × ss^4 × ss
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss29   = ss16.saturating_mul(ss8).saturating_mul(ss4).saturating_mul(ss);
                    nhtriactc_acc = nhtriactc_acc.saturating_add(ss29);
                    // NASO: (S_a² + S_b²)^24 = s2s^16 × s2s^8
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s24  = s2s16.saturating_mul(s2s8);
                    naso_acc = naso_acc.saturating_add(s2s24);
                }
            }
        }
        let nhtriactc = nhtriactc_acc.min(u64::MAX as u128) as u64;
        let naso      = naso_acc.min(u64::MAX as u128) as u64;

        (ntriactc, nhtriactc, naso, edge_count, nc)
    }

    pub fn graph_topo_indices55_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NNONATC (S-Nonacosic vertex sum = Σ_v S(v)^29).
        //
        //    NNONATC(G) = Σ_v S(v)^29  (exact u128→u64; S-Nonacosic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NOCTATC=Σ S²⁸ (topo54) → NNONATC=Σ S²⁹ (topo55)
        //    NNONATC = n·S^29 for S-regular.
        //    Overflow: S^29 ≤ 16129^29 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^29 = s^16 × s^8 × s^4 × s.

        let mut nnonatc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s29 = s16.saturating_mul(s8).saturating_mul(s4).saturating_mul(s);
            nnonatc_acc = nnonatc_acc.saturating_add(s29);
        }
        let nnonatc = nnonatc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHNONATC (S-Octacosic edge-sum) and NZSO (S-Hexatetracontyl Sombor).
        //
        //    NHNONATC(G) = Σ_{uv∈E} (S_u+S_v)^28  (exact u128→u64; S-Octacosic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHOCTATC=Σ(S+S)²⁷ (topo54)
        //      → NHNONATC=Σ(S+S)²⁸ (topo55)
        //    NHNONATC = |E|·(2S)^28 = 268435456|E|·S^28 for S-regular.
        //    Overflow per edge: (2×16129)^28 → saturating u128 accumulator.
        //    Implementation: ss^28 = ss^16 × ss^8 × ss^4.
        //
        //    NZSO(G) = Σ_{uv∈E} (S_u²+S_v²)^23  (exact u128→u64; S-Hexatetracontyl Sombor α=46)
        //    S-variant generalised Sombor SO^α with α=46: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40),
        //    NIOSO(α=18,topo41), NJSO(α=20,topo42), NKSO(α=22,topo43),
        //    NLSO(α=24,topo44), NMSO(α=26,topo45), NNSO(α=28,topo46),
        //    NPSO(α=30,topo47), NQSO(α=32,topo48), NRSO(α=34,topo49),
        //    NSSO(α=36,topo50), NUSO(α=38,topo51), NVSO(α=40,topo52), NXSO(α=42,topo53),
        //    NYSO(α=44,topo54), NZSO(α=46,topo55).
        //    NZSO = |E|·(2S²)^23 = 8388608|E|·S^46 for S-regular.
        //    Overflow per edge: (2×16129²)^23 → saturating u128 accumulator.
        //    Implementation: s2s^23 = s2s^16 × s2s^4 × s2s^2 × s2s.

        let mut nhnonatc_acc: u128 = 0;
        let mut nzso_acc:     u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHNONATC: (S_a + S_b)^28 = ss^16 × ss^8 × ss^4
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss28   = ss16.saturating_mul(ss8).saturating_mul(ss4);
                    nhnonatc_acc = nhnonatc_acc.saturating_add(ss28);
                    // NZSO: (S_a² + S_b²)^23 = s2s^16 × s2s^4 × s2s^2 × s2s
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s23  = s2s16.saturating_mul(s2s4).saturating_mul(s2s2).saturating_mul(s2s);
                    nzso_acc = nzso_acc.saturating_add(s2s23);
                }
            }
        }
        let nhnonatc = nhnonatc_acc.min(u64::MAX as u128) as u64;
        let nzso     = nzso_acc.min(u64::MAX as u128) as u64;

        (nnonatc, nhnonatc, nzso, edge_count, nc)
    }

    pub fn graph_topo_indices53_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEPTATC (S-Heptacosic vertex sum = Σ_v S(v)^27).
        //
        //    NHEPTATC(G) = Σ_v S(v)^27  (exact u128→u64; S-Heptacosic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NHEXATC=Σ S²⁶ (topo52) → NHEPTATC=Σ S²⁷ (topo53)
        //    NHEPTATC = n·S^27 for S-regular.
        //    Overflow: S^27 ≤ 16129^27 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^27 = s^16 × s^8 × s^2 × s.

        let mut nheptatc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s27 = s16.saturating_mul(s8).saturating_mul(s2).saturating_mul(s);
            nheptatc_acc = nheptatc_acc.saturating_add(s27);
        }
        let nheptatc = nheptatc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEPTATC (S-Hexacosic edge-sum) and NXSO (S-Dotetracontyl Sombor).
        //
        //    NHHEPTATC(G) = Σ_{uv∈E} (S_u+S_v)^26  (exact u128→u64; S-Hexacosic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHHEXATC=Σ(S+S)²⁵ (topo52)
        //      → NHHEPTATC=Σ(S+S)²⁶ (topo53)
        //    NHHEPTATC = |E|·(2S)^26 = 67108864|E|·S^26 for S-regular.
        //    Overflow per edge: (2×16129)^26 → saturating u128 accumulator.
        //    Implementation: ss^26 = ss^16 × ss^8 × ss^2.
        //
        //    NXSO(G) = Σ_{uv∈E} (S_u²+S_v²)^21  (exact u128→u64; S-Dotetracontyl Sombor α=42)
        //    S-variant generalised Sombor SO^α with α=42: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40),
        //    NIOSO(α=18,topo41), NJSO(α=20,topo42), NKSO(α=22,topo43),
        //    NLSO(α=24,topo44), NMSO(α=26,topo45), NNSO(α=28,topo46),
        //    NPSO(α=30,topo47), NQSO(α=32,topo48), NRSO(α=34,topo49),
        //    NSSO(α=36,topo50), NUSO(α=38,topo51), NVSO(α=40,topo52), NXSO(α=42,topo53).
        //    NXSO = |E|·(2S²)^21 = 2097152|E|·S^42 for S-regular.
        //    Overflow per edge: (2×16129²)^21 → saturating u128 accumulator.
        //    Implementation: s2s^21 = s2s^16 × s2s^4 × s2s.

        let mut nhheptatc_acc: u128 = 0;
        let mut nxso_acc:      u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHHEPTATC: (S_a + S_b)^26 = ss^16 × ss^8 × ss^2
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss26   = ss16.saturating_mul(ss8).saturating_mul(ss2);
                    nhheptatc_acc = nhheptatc_acc.saturating_add(ss26);
                    // NXSO: (S_a² + S_b²)^21 = s2s^16 × s2s^4 × s2s
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s21  = s2s16.saturating_mul(s2s4).saturating_mul(s2s);
                    nxso_acc = nxso_acc.saturating_add(s2s21);
                }
            }
        }
        let nhheptatc = nhheptatc_acc.min(u64::MAX as u128) as u64;
        let nxso      = nxso_acc.min(u64::MAX as u128) as u64;

        (nheptatc, nhheptatc, nxso, edge_count, nc)
    }

    pub fn graph_topo_indices52_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NHEXATC (S-Hexacosic vertex sum = Σ_v S(v)^26).
        //
        //    NHEXATC(G) = Σ_v S(v)^26  (exact u128→u64; S-Hexacosic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NPENTTC=Σ S²⁵ (topo51) → NHEXATC=Σ S²⁶ (topo52)
        //    NHEXATC = n·S^26 for S-regular.
        //    Overflow: S^26 ≤ 16129^26 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^26 = s^16 × s^8 × s^2.

        let mut nhexatc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s26 = s16.saturating_mul(s8).saturating_mul(s2);
            nhexatc_acc = nhexatc_acc.saturating_add(s26);
        }
        let nhexatc = nhexatc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHHEXATC (S-Pentacosic edge-sum) and NVSO (S-Tetracontyl Sombor).
        //
        //    NHHEXATC(G) = Σ_{uv∈E} (S_u+S_v)^25  (exact u128→u64; S-Pentacosic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHPENTTC=Σ(S+S)²⁴ (topo51)
        //      → NHHEXATC=Σ(S+S)²⁵ (topo52)
        //    NHHEXATC = |E|·(2S)^25 = 33554432|E|·S^25 for S-regular.
        //    Overflow per edge: (2×16129)^25 → saturating u128 accumulator.
        //    Implementation: ss^25 = ss^16 × ss^8 × ss.
        //
        //    NVSO(G) = Σ_{uv∈E} (S_u²+S_v²)^20  (exact u128→u64; S-Tetracontyl Sombor α=40)
        //    S-variant generalised Sombor SO^α with α=40: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40),
        //    NIOSO(α=18,topo41), NJSO(α=20,topo42), NKSO(α=22,topo43),
        //    NLSO(α=24,topo44), NMSO(α=26,topo45), NNSO(α=28,topo46),
        //    NPSO(α=30,topo47), NQSO(α=32,topo48), NRSO(α=34,topo49),
        //    NSSO(α=36,topo50), NUSO(α=38,topo51), NVSO(α=40,topo52).
        //    NVSO = |E|·(2S²)^20 = 1048576|E|·S^40 for S-regular.
        //    Overflow per edge: (2×16129²)^20 → saturating u128 accumulator.
        //    Implementation: s2s^20 = s2s^16 × s2s^4.

        let mut nhhexatc_acc: u128 = 0;
        let mut nvso_acc:     u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHHEXATC: (S_a + S_b)^25 = ss^16 × ss^8 × ss
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss25   = ss16.saturating_mul(ss8).saturating_mul(ss);
                    nhhexatc_acc = nhhexatc_acc.saturating_add(ss25);
                    // NVSO: (S_a² + S_b²)^20 = s2s^16 × s2s^4
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s20  = s2s16.saturating_mul(s2s4);
                    nvso_acc = nvso_acc.saturating_add(s2s20);
                }
            }
        }
        let nhhexatc = nhhexatc_acc.min(u64::MAX as u128) as u64;
        let nvso     = nvso_acc.min(u64::MAX as u128) as u64;

        (nhexatc, nhhexatc, nvso, edge_count, nc)
    }

    pub fn graph_topo_indices51_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NPENTTC (S-Pentacosic vertex sum = Σ_v S(v)^25).
        //
        //    NPENTTC(G) = Σ_v S(v)^25  (exact u128→u64; S-Pentacosic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NTETRTC=Σ S²⁴ (topo50) → NPENTTC=Σ S²⁵ (topo51)
        //    NPENTTC = n·S^25 for S-regular.
        //    Overflow: S^25 ≤ 16129^25 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^25 = s^16 × s^8 × s.

        let mut npenttc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s25 = s16.saturating_mul(s8).saturating_mul(s);
            npenttc_acc = npenttc_acc.saturating_add(s25);
        }
        let npenttc = npenttc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHPENTTC (S-Tetracosic edge-sum) and NUSO (S-Octatriacontyl Sombor).
        //
        //    NHPENTTC(G) = Σ_{uv∈E} (S_u+S_v)^24  (exact u128→u64; S-Tetracosic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHTETRTC=Σ(S+S)²³ (topo50)
        //      → NHPENTTC=Σ(S+S)²⁴ (topo51)
        //    NHPENTTC = |E|·(2S)^24 = 16777216|E|·S^24 for S-regular.
        //    Overflow per edge: (2×16129)^24 → saturating u128 accumulator.
        //    Implementation: ss^24 = ss^16 × ss^8.
        //
        //    NUSO(G) = Σ_{uv∈E} (S_u²+S_v²)^19  (exact u128→u64; S-Octatriacontyl Sombor α=38)
        //    S-variant generalised Sombor SO^α with α=38: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40),
        //    NIOSO(α=18,topo41), NJSO(α=20,topo42), NKSO(α=22,topo43),
        //    NLSO(α=24,topo44), NMSO(α=26,topo45), NNSO(α=28,topo46),
        //    NPSO(α=30,topo47), NQSO(α=32,topo48), NRSO(α=34,topo49),
        //    NSSO(α=36,topo50), NUSO(α=38,topo51).
        //    (T skipped: NTSO already used for α=10)
        //    NUSO = |E|·(2S²)^19 = 524288|E|·S^38 for S-regular.
        //    Overflow per edge: (2×16129²)^19 → saturating u128 accumulator.
        //    Implementation: s2s^19 = s2s^16 × s2s^2 × s2s.

        let mut nhpenttc_acc: u128 = 0;
        let mut nuso_acc:     u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHPENTTC: (S_a + S_b)^24 = ss^16 × ss^8
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss24   = ss16.saturating_mul(ss8);
                    nhpenttc_acc = nhpenttc_acc.saturating_add(ss24);
                    // NUSO: (S_a² + S_b²)^19 = s2s^16 × s2s^2 × s2s
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s19  = s2s16.saturating_mul(s2s2).saturating_mul(s2s);
                    nuso_acc = nuso_acc.saturating_add(s2s19);
                }
            }
        }
        let nhpenttc = nhpenttc_acc.min(u64::MAX as u128) as u64;
        let nuso     = nuso_acc.min(u64::MAX as u128) as u64;

        (npenttc, nhpenttc, nuso, edge_count, nc)
    }

    pub fn graph_topo_indices50_inner(snap: &GraphTopologySnapshot) -> (u64, u64, u64, usize, usize) {
        let (adj, nc) = snapshot_compact_adjacency(snap);
        if nc == 0 { return (0, 0, 0, 0, 0); }
        let mut edge_count = 0usize;
        for ci in 0..nc { edge_count += adj[ci].count_ones() as usize; }
        edge_count /= 2;

        // 3. Degree array.
        let mut deg = [0u64; MAX_NODES];
        for ci in 0..nc { deg[ci] = adj[ci].count_ones() as u64; }

        // 4. Neighbor-degree sum S(v) = Σ_{w∈N(v)} deg(w).
        let mut sv = [0u64; MAX_NODES];
        for ci in 0..nc {
            let mut bits = adj[ci];
            while bits != 0 {
                let nb = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                sv[ci] += deg[nb];
            }
        }

        // 5. Vertex scan: NTETRTC (S-Tetracosic vertex sum = Σ_v S(v)^24).
        //
        //    NTETRTC(G) = Σ_v S(v)^24  (exact u128→u64; S-Tetracosic vertex sum)
        //
        //    Extends the S-power-vertex series:
        //      NM₁=Σ S² (topo18) → ... → NTRICTC=Σ S²³ (topo49) → NTETRTC=Σ S²⁴ (topo50)
        //    NTETRTC = n·S^24 for S-regular.
        //    Overflow: S^24 ≤ 16129^24 → saturating u128 accumulator, clamp to u64::MAX.
        //    Implementation: s^24 = s^16 × s^8.

        let mut ntetrtc_acc: u128 = 0;
        for ci in 0..nc {
            let s   = sv[ci] as u128;
            let s2  = s * s;
            let s4  = s2 * s2;
            let s8  = s4.saturating_mul(s4);
            let s16 = s8.saturating_mul(s8);
            let s24 = s16.saturating_mul(s8);
            ntetrtc_acc = ntetrtc_acc.saturating_add(s24);
        }
        let ntetrtc = ntetrtc_acc.min(u64::MAX as u128) as u64;

        // 6. Edge scan (a < b): NHTETRTC (S-Tricosic edge-sum) and NSSO (S-Hexatriacontyl Sombor).
        //
        //    NHTETRTC(G) = Σ_{uv∈E} (S_u+S_v)^23  (exact u128→u64; S-Tricosic edge-sum)
        //    Extends the S-power-edge series:
        //      NHM1=Σ(S+S)² (topo23) → ... → NHTRICTC=Σ(S+S)²² (topo49)
        //      → NHTETRTC=Σ(S+S)²³ (topo50)
        //    NHTETRTC = |E|·(2S)^23 = 8388608|E|·S^23 for S-regular.
        //    Overflow per edge: (2×16129)^23 → saturating u128 accumulator.
        //    Implementation: ss^23 = ss^16 × ss^4 × ss^2 × ss.
        //
        //    NSSO(G) = Σ_{uv∈E} (S_u²+S_v²)^18  (exact u128→u64; S-Hexatriacontyl Sombor α=36)
        //    S-variant generalised Sombor SO^α with α=36: exact integer (no isqrt).
        //    NSO(α=1,topo21), NCSO(α=3,topo33), NFSO(α=4,topo34),
        //    NHSO(α=6,topo35), NOSO(α=8,topo36), NTSO(α=10,topo37),
        //    NDSO(α=12,topo38), NESO(α=14,topo39), NGSO(α=16,topo40),
        //    NIOSO(α=18,topo41), NJSO(α=20,topo42), NKSO(α=22,topo43),
        //    NLSO(α=24,topo44), NMSO(α=26,topo45), NNSO(α=28,topo46),
        //    NPSO(α=30,topo47), NQSO(α=32,topo48), NRSO(α=34,topo49), NSSO(α=36,topo50).
        //    (S follows R; S not taken as middle letter in prior sequence)
        //    NSSO = |E|·(2S²)^18 = 262144|E|·S^36 for S-regular.
        //    Overflow per edge: (2×16129²)^18 → saturating u128 accumulator.
        //    Implementation: s2s^18 = s2s^16 × s2s^2.

        let mut nhtetrtc_acc: u128 = 0;
        let mut nsso_acc:     u128 = 0;
        for a in 0..nc {
            let sa  = sv[a] as u128;
            let mut bits = adj[a];
            while bits != 0 {
                let b = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if b > a {
                    let sb     = sv[b] as u128;
                    // NHTETRTC: (S_a + S_b)^23 = ss^16 × ss^4 × ss^2 × ss
                    let ss     = sa + sb;
                    let ss2    = ss * ss;
                    let ss4    = ss2 * ss2;
                    let ss8    = ss4.saturating_mul(ss4);
                    let ss16   = ss8.saturating_mul(ss8);
                    let ss23   = ss16.saturating_mul(ss4).saturating_mul(ss2).saturating_mul(ss);
                    nhtetrtc_acc = nhtetrtc_acc.saturating_add(ss23);
                    // NSSO: (S_a² + S_b²)^18 = s2s^16 × s2s^2
                    let s2s    = sa * sa + sb * sb;
                    let s2s2   = s2s * s2s;
                    let s2s4   = s2s2.saturating_mul(s2s2);
                    let s2s8   = s2s4.saturating_mul(s2s4);
                    let s2s16  = s2s8.saturating_mul(s2s8);
                    let s2s18  = s2s16.saturating_mul(s2s2);
                    nsso_acc = nsso_acc.saturating_add(s2s18);
                }
            }
        }
        let nhtetrtc = nhtetrtc_acc.min(u64::MAX as u128) as u64;
        let nsso     = nsso_acc.min(u64::MAX as u128) as u64;

        (ntetrtc, nhtetrtc, nsso, edge_count, nc)
    }
}

// ── Vertex-connectivity helper: max vertex-disjoint paths via node-split flow ──
//
// Builds the standard node-split network for the undirected graph given by
// `adj_und[ci]` bitmasks (compact-index space, n nodes).  Virtual node
// numbering: 2*ci = ci_in, 2*ci+1 = ci_out.  Internal edges (ci_in→ci_out,
// cap=1) are added for all non-terminal nodes.  Cross-edges (u_out→v_in and
// v_out→u_in, cap=INF) are added for every undirected edge {u,v}.  Runs
// Edmonds-Karp BFS augmentation; each augmenting path carries exactly 1 unit
// of flow (unit-capacity internal edges).  The final max-flow equals the
// maximum number of internally vertex-disjoint s-t paths (Menger 1927).
//
// Edge pairs are always added in order (forward at index 2k, backward at 2k+1)
// so the backward edge of any edge `ei` is always `ei ^ 1`.
fn vertex_conn_maxflow(
    adj_und: &[u128; MAX_NODES],
    n:       usize,
    s_ci:    usize,
    t_ci:    usize,
) -> u32 {
    const ME:  usize = 2560; // edge-list capacity (128 internal + 4×512 cross ≤ 2300)
    const MV:  usize = 256;  // virtual-node capacity (2 × MAX_NODES)
    const INF: u8    = 127;  // "infinite" cap; max flow ≤ n-2 ≤ 126 < 127

    let mut ef = [0u8; ME]; // edge from (virtual node)
    let mut et = [0u8; ME]; // edge to   (virtual node)
    let mut ec = [0u8; ME]; // residual capacity
    let mut ne = 0usize;    // edge count (always even: pairs)

    // Internal edges (cap=1) for non-terminal nodes
    for ci in 0..n {
        if ci == s_ci || ci == t_ci { continue; }
        if ne + 2 > ME { break; }
        ef[ne] = (2 * ci) as u8;     et[ne] = (2 * ci + 1) as u8; ec[ne] = 1;   ne += 1;
        ef[ne] = (2 * ci + 1) as u8; et[ne] = (2 * ci) as u8;     ec[ne] = 0;   ne += 1;
    }
    // Cross-edges from undirected adjacency (upper-triangle to avoid duplicates)
    for u_ci in 0..n {
        let u_adj = adj_und[u_ci];
        for v_ci in (u_ci + 1)..n {
            if (u_adj >> v_ci) & 1 == 0 { continue; }
            if ne + 4 > ME { break; }
            ef[ne] = (2 * u_ci + 1) as u8; et[ne] = (2 * v_ci) as u8;     ec[ne] = INF; ne += 1;
            ef[ne] = (2 * v_ci) as u8;     et[ne] = (2 * u_ci + 1) as u8; ec[ne] = 0;   ne += 1;
            ef[ne] = (2 * v_ci + 1) as u8; et[ne] = (2 * u_ci) as u8;     ec[ne] = INF; ne += 1;
            ef[ne] = (2 * u_ci) as u8;     et[ne] = (2 * v_ci + 1) as u8; ec[ne] = 0;   ne += 1;
        }
    }

    let src_vn = (2 * s_ci + 1) as u8; // s_out
    let snk_vn = (2 * t_ci) as u8;     // t_in
    let mut flow = 0u32;

    loop {
        // BFS to find an augmenting path
        let mut prev_e = [u16::MAX; MV];
        let mut vis    = [false;    MV];
        let mut q      = [0u8;      MV];
        let mut qh     = 0usize;
        let mut qt     = 0usize;

        vis[src_vn as usize] = true;
        q[qt] = src_vn;
        qt += 1;

        'bfs: while qh < qt {
            let u = q[qh]; qh += 1;
            for ei in 0..ne {
                if ef[ei] != u || ec[ei] == 0 { continue; }
                let v = et[ei];
                if vis[v as usize] { continue; }
                vis[v as usize]    = true;
                prev_e[v as usize] = ei as u16;
                if v == snk_vn { break 'bfs; }
                if qt < MV { q[qt] = v; qt += 1; }
            }
        }

        if !vis[snk_vn as usize] { break; }

        // Augment by 1 unit — backward edge always at ei ^ 1 (pairs)
        let mut cur = snk_vn;
        while cur != src_vn {
            let ei = prev_e[cur as usize] as usize;
            ec[ei]     -= 1;
            ec[ei ^ 1] += 1;
            cur         = ef[ei];
        }
        flow += 1;
    }

    flow
}
