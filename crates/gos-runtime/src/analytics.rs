//! Graph metrics on the live graph: copy the topology under the runtime lock,
//! release it, then compute.  The algorithms are in `gos-graph-analytics`.

use gos_graph_analytics::{Edge, EdgeKey, GraphTopology, Node, NodeKey};
pub use gos_graph_analytics::MetricSnapshot;
use gos_protocol::VectorAddress;
use spin::Mutex;

use crate::RUNTIME;

const _: () = assert!(
    crate::MAX_NODES == gos_graph_analytics::MAX_NODES
        && crate::MAX_EDGES == gos_graph_analytics::MAX_EDGES
);

fn topology() -> GraphTopology {
    let runtime = RUNTIME.lock();
    let mut topology = GraphTopology {
        nodes: [None; crate::MAX_NODES],
        edges: [None; crate::MAX_EDGES],
        graph_epoch: runtime.graph_epoch,
    };
    for (copy, slot) in topology.nodes.iter_mut().zip(&runtime.nodes) {
        *copy = slot.as_ref().map(|node| Node {
            vector: node.vector,
            spec: NodeKey { node_id: node.spec.node_id },
        });
    }
    for (copy, slot) in topology.edges.iter_mut().zip(&runtime.edges) {
        *copy = slot.as_ref().map(|edge| Edge {
            spec: EdgeKey {
                from_node: edge.spec.from_node,
                to_node: edge.spec.to_node,
                weight: edge.spec.weight,
                edge_type: edge.spec.edge_type,
            },
        });
    }
    topology
}

static METRIC_SNAPSHOT: Mutex<MetricSnapshot> = Mutex::new(MetricSnapshot {
    valid:       false,
    epoch:       0,
    node_count:  0,
    edge_count:  0,
    density_ppm: 0,
    trans_ppm:   0,
    avgcc_ppm:   0,
    geff_ppm:    0,
    leff_ppm:    0,
    sigma_ppm:   0,
    kappa_ppm:   0,
    gamma_ppm:   0,
});

/// V2.59: Graph density = E / (N*(N-1)) for a directed graph.
/// Returns (density_ppm, node_count, edge_count) where density_ppm is in
/// parts-per-million (0 = empty/undefined, 1_000_000 = complete graph).
pub fn graph_density() -> (u32, usize, usize) {
    topology().graph_density_inner()
}

/// V2.61: Global graph clustering coefficient (Watts-Strogatz style).
/// Returns (clustering_ppm, node_count) where clustering_ppm is in
/// parts-per-million (0 = no triplets/undefined, 1_000_000 = fully clustered).
pub fn graph_clustering() -> (u32, usize) {
    topology().graph_clustering_inner()
}

/// V2.63: Global graph transitivity (3 × triangles / open_triplets).
pub fn graph_transitivity() -> (u32, u64, u64, usize) {
    topology().graph_transitivity_inner()
}

/// V2.64: Graph k-core decomposition — coreness of each node.
/// Returns (vecs, coreness, n, max_coreness) sorted by coreness descending.
pub fn graph_kcore<const N: usize>() -> ([VectorAddress; N], [u8; N], usize, u8) {
    topology().graph_kcore_inner::<N>()
}

/// V2.65: Degree assortativity coefficient (Newman 2002).
/// Returns (assortativity_ppm, edge_count, node_count).
/// +1_000_000 = assortative; −1_000_000 = disassortative; 0 = uncorrelated/undefined.
pub fn graph_assortativity() -> (i32, usize, usize) {
    topology().graph_assortativity_inner()
}

/// V2.66: Graph reciprocity — fraction of directed edges that are mutual.
/// Returns (reciprocity_ppm, mutual_edges, total_edges).
/// 1_000_000 = fully reciprocal; 0 = no mutual edges or no edges.
pub fn graph_reciprocity() -> (u32, usize, usize) {
    topology().graph_reciprocity_inner()
}

/// V2.67: Graph modularity — quality of the LPA community partition (Newman–Girvan Q).
///
/// Runs LPA community detection (same algorithm as `graph_community`) then
/// evaluates Q = Σ_c [ L_c/m − (d_c/(2m))² ] over the resulting partition.
/// Directed edges treated as undirected; self-loops excluded.
///
/// Returns (modularity_ppm, community_count, undirected_edge_count, node_count).
///   modularity_ppm ∈ [0, 1_000_000] for LPA partitions of connected components.
///   0 → single community or no edges.
pub fn graph_modularity() -> (i32, usize, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_modularity_inner(&snap)
}

/// V2.68: Graph rich-club coefficient for degree threshold `k`.
///
/// Measures how densely the "rich" nodes (undirected degree > k) are interconnected.
///   ρ(k) = E_{>k} / [N_{>k} × (N_{>k} − 1) / 2]
/// Directed edges treated as undirected; self-loops excluded.
///
/// Returns (rich_club_ppm, rich_node_count, edges_among_rich).
///   1_000_000 → rich nodes form a clique; 0 → no rich nodes or no edges among them.
pub fn graph_rich_club(k: u8) -> (u32, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_rich_club_inner(&snap, k)
}

/// V2.69: Girth of the directed graph — length of the shortest directed cycle.
///
/// Returns (girth, is_acyclic, node_count).
///   girth = u32::MAX → acyclic directed graph (DAG); is_acyclic = true.
///   girth = 1        → self-loop present.
///   girth = k        → shortest directed k-cycle.
pub fn graph_girth() -> (u32, bool, usize) {
    topology().graph_girth_inner()
}

/// V2.70: Wiener index of the directed graph.
///
/// W(G) = Σ_{u≠v, d(u,v)<∞} d(u,v)  (BFS, unweighted).
///
/// Returns (wiener_index, reachable_pairs, node_count).
///   wiener_index    = sum of all finite directed pairwise distances
///   reachable_pairs = ordered pairs (u,v) with u≠v and a directed path
///   node_count      = live nodes
pub fn graph_wiener() -> (u64, usize, usize) {
    topology().graph_wiener_inner()
}

/// V2.33: Topological sort of the live node graph (Kahn's BFS algorithm).
///
/// Returns `(order, length, is_dag)`:
/// - `order[0..length]` — nodes in dependency order: sources (in-degree 0) first,
///   sinks last.  Analogous to the output of `tsort(1)` on POSIX systems, or the
///   build-order output of `cmake --build` / `cargo build` dependency resolution.
/// - `is_dag` — `true` when ALL live nodes appear in `order[0..length]`.
///   When `false`, at least one directed cycle prevents a complete ordering.
///
/// Self-loops are ignored in the in-degree calculation.
/// N controls the output buffer depth; cap at 128 (MAX_NODES) for full coverage.
pub fn graph_toposort<const N: usize>() -> ([VectorAddress; N], usize, bool) {
    topology().graph_toposort_inner()
}

/// V2.34: Strongly Connected Components of the live node graph (Kosaraju's algorithm).
///
/// Returns `(nodes, labels, total, scc_count)`:
/// - `nodes[0..total]` — all live nodes packed in component order (SCC 0 first,
///   then SCC 1, …).  Analogous to the component listing of `scc(1)` / Graphviz
///   `sccmap`, or the "dependency island" report from `cargo graph`.
/// - `labels[0..total]` — SCC index for the corresponding entry (monotone
///   non-decreasing, so label changes mark SCC boundaries).
/// - `total` — number of live nodes covered.
/// - `scc_count` — number of distinct strongly-connected components.
///
/// An SCC with more than one node contains a directed cycle.
/// When `scc_count == total` the graph is a DAG (no cycles).
/// N controls the output buffer depth; cap at 128 (MAX_NODES) for full coverage.
pub fn graph_scc<const N: usize>() -> ([VectorAddress; N], [u8; N], usize, usize) {
    topology().graph_scc_inner()
}

/// V2.35: Condensation DAG of the live node graph.
///
/// Returns `(nodes, labels, total, scc_count, adj, cond_edges)`:
/// - `nodes[0..total]` / `labels[0..total]` — same layout as `graph_scc`:
///   nodes packed by SCC ID (monotone non-decreasing labels).
/// - `total` — number of live nodes.
/// - `scc_count` — number of SCCs (super-nodes in the condensation DAG).
/// - `adj` — condensation adjacency matrix: `(adj[i] >> j) & 1 == 1` means
///   there is a condensation edge from SCC `i` to SCC `j`.
/// - `cond_edges` — count of distinct inter-SCC edges.
///
/// The condensation is always a DAG regardless of cycles in the source graph.
/// Analogous to `sccmap -F` (Graphviz) or the inter-package dependency view
/// from `cargo tree`.  N controls the node buffer depth (cap at 128).
pub fn graph_condensation<const N: usize>() -> ([VectorAddress; N], [u8; N], usize, usize, [u128; 128], usize) {
    topology().graph_condensation_inner()
}

/// V2.36: Transitive reachability — all nodes reachable from `from` via
/// directed edges in the live node graph, excluding `from` itself.
///
/// Returns `(out, len)` where `out[0..len]` are the reachable node vectors
/// sorted in ascending order.  Returns `(out, 0)` when `from` is not
/// registered or has no outbound paths to other registered nodes.
///
/// Algorithm: iterative DFS with a `[bool; MAX_NODES]` visited bitmap.
/// O(V+E), no_std safe, fixed-size stack arrays.
///
/// OS analogy: `systemctl list-dependencies --all <svc>`,
/// `cargo tree -p <crate>`, `ldd --recursive <bin>`.
/// N controls the output buffer depth (cap at MAX_NODES = 128).
pub fn graph_reachable<const N: usize>(from: VectorAddress) -> ([VectorAddress; N], usize) {
    topology().graph_reachable_inner(from)
}

/// V2.37: Bipartite check on the live directed graph (undirected projection).
///
/// Returns `(vecs, colors, total, is_bipartite)`:
/// - `vecs[0..total]`   — live node vectors in slot order.
/// - `colors[0..total]` — 0 = set A, 1 = set B (meaningful only when is_bipartite).
/// - `total`            — number of live nodes packed.
/// - `is_bipartite`     — true iff the graph admits a valid 2-colouring (no odd cycle).
///
/// Algorithm: BFS 2-colouring on the undirected projection, O(V+E).
/// OS analogy: checking whether a scheduling dependency graph can be split into
/// two non-conflicting groups — e.g. producer/consumer tier separation.
/// N controls the output buffer depth (cap at MAX_NODES = 128).
pub fn graph_bipartite<const N: usize>() -> ([VectorAddress; N], [u8; N], usize, bool) {
    topology().graph_bipartite_inner()
}

/// V2.38: In/out degree census for all live nodes, sorted by descending total degree.
///
/// Returns `(vecs, out_degrees, in_degrees, total)`:
/// - `vecs[0..total]`        — live node vectors, descending total-degree order.
/// - `out_degrees[0..total]` — directed out-degree (edges leaving each node).
/// - `in_degrees[0..total]`  — directed in-degree (edges entering each node).
/// - `total`                 — number of live nodes packed into the output arrays.
///
/// Algorithm: O(V × E) census, no_std safe, fixed-size stack arrays.
/// OS analogy: `ip -s link show` or `netstat -s` — per-interface TX/RX statistics.
/// N controls the output buffer depth (cap at MAX_NODES = 128).
pub fn graph_degree<const N: usize>() -> ([VectorAddress; N], [u16; N], [u16; N], usize) {
    topology().graph_degree_inner()
}

/// V2.39: Betweenness centrality for all live nodes (Brandes' algorithm, directed).
///
/// Returns `(vecs, bc, total)`:
/// - `vecs[0..total]` — live node vectors, descending betweenness order.
/// - `bc[0..total]`   — truncated betweenness score (raw_scaled / 1_000_000).
/// - `total`          — number of live nodes packed into the output arrays.
///
/// Algorithm: Brandes 2001, O(V × E) for unweighted directed graphs.
/// Fixed-point scaling (1_000_000) preserves fractional path ratios during
/// accumulation; output is the integer truncation of the exact value.
/// OS analogy: `traceroute` hop-popularity — which node sits on the most
/// shortest paths between other nodes in the kernel service graph?
/// N controls the output buffer depth (cap at MAX_NODES = 128).
pub fn graph_centrality<const N: usize>() -> ([VectorAddress; N], [u32; N], usize) {
    topology().graph_centrality_inner()
}

/// V2.40: Outgoing closeness centrality for all live nodes (directed BFS).
///
/// Returns `(vecs, cc, total)`:
/// - `vecs[0..total]` — live node vectors, descending closeness order.
/// - `cc[0..total]`   — closeness score × 1_000_000 per node.
/// - `total`          — number of live nodes packed into the output arrays.
///
/// For each node v: CC[v] = r_v × 1_000_000 / Σ d(v,u) over reachable u≠v.
/// Isolated nodes (r_v = 0) → CC = 0.
/// Algorithm: one BFS per source, O(V × (V+E)).
/// OS analogy: `ping` RTT average — which kernel service can reach all others
/// in the fewest directed hops?
/// N controls the output buffer depth (cap at MAX_NODES = 128).
pub fn graph_closeness<const N: usize>() -> ([VectorAddress; N], [u32; N], usize) {
    topology().graph_closeness_inner()
}

/// V2.71: Harmonic centrality for all live nodes.
///
/// HC[v] = Σ_{u≠v, d(v,u)<∞} 1_000_000/d(v,u)  (sum of reciprocal BFS distances).
///
/// Handles disconnected graphs naturally: unreachable pairs contribute 0.
/// Isolated nodes → HC = 0.  Algorithm: one BFS per source, O(V × (V+E)).
/// N controls the output buffer depth (cap at MAX_NODES = 128).
pub fn graph_harmonic<const N: usize>() -> ([VectorAddress; N], [u32; N], usize) {
    topology().graph_harmonic_inner()
}

/// V2.72: Graph peripheral nodes — nodes with eccentricity equal to the diameter.
///
/// Returns `(vecs, ecc, peripheral_count, node_count, diameter)`:
/// - `vecs[0..peripheral_count]`  — peripheral node vectors, sorted ascending by address.
/// - `ecc[0..peripheral_count]`   — eccentricity per peripheral node (all == diameter).
/// - `peripheral_count`           — number of peripheral nodes (capped at N).
/// - `node_count`                 — total number of live nodes.
/// - `diameter`                   — graph diameter (0 if all nodes isolated).
///
/// Peripheral nodes have the maximum eccentricity — they are the boundary of the graph.
/// All-isolated graph → diameter=0, peripheral_count=0.
/// If radius == diameter every node is simultaneously centre and peripheral.
/// Algorithm: one BFS per source node, O(V × (V+E)).
pub fn graph_peripheral<const N: usize>() -> ([VectorAddress; N], [u32; N], usize, usize, u32) {
    topology().graph_peripheral_inner()
}

/// V2.73: Graph center nodes — nodes whose eccentricity equals the graph radius.
///
/// Returns `(vecs, ecc, center_count, node_count, radius)`.
///   vecs[0..center_count]  — centre node vectors, sorted ascending by VectorAddress.
///   ecc[0..center_count]   — eccentricity (all equal to radius).
///   center_count           — number of centre nodes (capped at N).
///   node_count             — total live nodes.
///   radius                 — min nonzero eccentricity; 0 if all nodes are isolated.
/// Algorithm: one BFS per source node, O(V × (V+E)).
pub fn graph_center<const N: usize>() -> ([VectorAddress; N], [u32; N], usize, usize, u32) {
    topology().graph_center_inner()
}

/// V2.74: Global efficiency of the directed graph.
///
/// E(G) = 1/(n*(n-1)) * Σ_{i≠j, d(i,j)<∞} 1/d(i,j)  (unweighted BFS).
///
/// Returns (efficiency_ppm, pairs_max, node_count).
///   efficiency_ppm = E(G) scaled by 1_000_000 (0 = fully disconnected, 1_000_000 = complete).
///   pairs_max      = n*(n-1), the normalisation denominator (0 when n < 2).
///   node_count     = live nodes.
pub fn graph_global_efficiency() -> (u64, usize, usize) {
    topology().graph_global_efficiency_inner()
}

/// V2.75: Graph average clustering coefficient (Watts-Strogatz per-node average).
///
/// Returns `(avg_ppm, nodes_computed, node_count)`:
/// - `avg_ppm`       — avg_CC × 1_000_000
/// - `nodes_computed` — nodes with undirected degree ≥ 2 that contributed to the sum
/// - `node_count`    — total alive nodes (denominator of the average)
///
/// Differs from `graph_clustering` (V2.61) which computes the global transitivity ratio.
pub fn graph_avg_clustering() -> (u32, usize, usize) {
    topology().graph_avg_clustering_inner()
}

/// V2.76: Graph local efficiency (Latora–Marchiori 2001).
///
/// E_loc(G) = (1/n) × Σ_v E(G_v)
///
/// where G_v is the directed subgraph induced by the undirected neighbours of v.
/// Nodes with undirected degree < 2 contribute 0.
///
/// Returns `(eloc_ppm, nodes_computed, node_count)`:
/// - `eloc_ppm`       — E_loc × 1_000_000
/// - `nodes_computed` — nodes with undirected degree ≥ 2
/// - `node_count`     — total alive nodes (denominator)
pub fn graph_local_efficiency() -> (u32, usize, usize) {
    topology().graph_local_efficiency_inner()
}

/// V2.77: Graph small-world coefficient σ (Humphries–Gurney 2008).
///
/// σ = (CC / CC_rand) / (L / L_rand)
///
/// CC_rand ≈ 2·m / (n·(n−1)) — Erdős–Rényi density baseline.
/// L_rand  ≈ ln(n) / ln(⟨k⟩) — E-R average path baseline.
///
/// Returns `(sigma_ppm, cc_ppm, l_ppm, l_rand_ppm, node_count, m_undir)`:
/// - `sigma_ppm`   — σ × 1_000_000 (0 when σ cannot be computed)
/// - `cc_ppm`      — average clustering coefficient × 1_000_000
/// - `l_ppm`       — average directed path length × 1_000_000
/// - `l_rand_ppm`  — L_rand estimate × 1_000_000
/// - `node_count`  — total alive nodes
/// - `m_undir`     — deduplicated undirected edge count
pub fn graph_small_world() -> (u32, u32, u64, u64, usize, usize) {
    topology().graph_small_world_inner()
}

/// V2.78: Degree heterogeneity index κ = ⟨k²⟩/⟨k⟩ for scale-free detection.
///
/// κ is the ratio of the second moment to the first moment of the undirected degree
/// distribution.  For a scale-free (power-law) network κ >> ⟨k⟩; for an Erdős–Rényi
/// random graph κ ≈ ⟨k⟩ + 1; for a k-regular graph κ = ⟨k⟩.
///
/// Returns `(kappa_ppm, max_degree, avg_degree_ppm, node_count, m_undir)`:
/// - `kappa_ppm`       — κ × 1_000_000  (0 when no edges exist)
/// - `max_degree`      — maximum undirected degree k_max
/// - `avg_degree_ppm`  — ⟨k⟩ × 1_000_000  (average undirected degree)
/// - `node_count`      — total alive nodes
/// - `m_undir`         — deduplicated undirected edge count
///
/// Heuristic classification (shell output):
///   kappa_ppm > 3 × avg_degree_ppm  →  "likely scale-free"
///   kappa_ppm > 2 × avg_degree_ppm  →  "heterogeneous"
///   otherwise                        →  "homogeneous (regular/random-like)"
pub fn graph_scale_free() -> (u32, u32, u32, usize, usize) {
    topology().graph_scale_free_inner()
}

/// V2.80: Power-law exponent MLE estimator (Clauset–Newman–Shalizi 2009).
///
/// Estimates the power-law exponent γ̂ from the undirected degree sequence
/// using the maximum-likelihood estimator with k_min = 1 (non-isolated nodes).
///
///   γ̂ = 1 + n_fit × [Σ_{k_i ≥ 1} ln(k_i)]^{-1}
///
/// Returns `(gamma_ppm, n_fit, node_count)`:
/// - `gamma_ppm`  — γ̂ × 1_000_000  (0 = undefined: all k=1 or no non-isolated nodes)
/// - `n_fit`      — nodes in the fit (non-isolated, k ≥ 1)
/// - `node_count` — total alive nodes
///
/// Typical power-law networks: γ ∈ [2, 3] (gamma_ppm ∈ [2_000_000, 3_000_000]).
/// Regular graphs: γ > 1 + n/ln(k)^{-1}; pure stars: γ >> 3.
pub fn graph_power_law() -> (u32, usize, usize) {
    topology().graph_power_law_inner()
}

/// V2.83: Save all current topology metrics into the persistent snapshot slot.
///
/// Call this before a topology change (e.g. after boot or a stable operation
/// point) to establish a baseline; then use `graph_snapshot_compare` to diff
/// the baseline against the live metrics at any later time.
///
/// All metrics are computed inside a single RUNTIME lock hold (consistent epoch).
/// Returns the `graph_epoch` at which the snapshot was captured.
pub fn graph_snapshot_save() -> u64 {
    let snap = topology().graph_snapshot_inner();
    let epoch = snap.epoch;
    *METRIC_SNAPSHOT.lock() = snap;
    epoch
}

/// V2.83: Compare the saved metric snapshot against the current live metrics.
///
/// Returns `(saved, current)`:
/// - `saved`   — the snapshot from the last `graph_snapshot_save` call;
///              `saved.valid == false` if no snapshot has been saved yet.
/// - `current` — metrics computed right now (always `valid == true`).
///
/// Both are computed / retrieved under separate lock acquisitions, so they
/// may differ by a race if the graph changes concurrently — but for the
/// interactive shell use-case this is fine.
pub fn graph_snapshot_compare() -> (MetricSnapshot, MetricSnapshot) {
    let saved   = *METRIC_SNAPSHOT.lock();
    let current = topology().graph_snapshot_inner();
    (saved, current)
}

/// V2.84: Link prediction metrics for node pair (u, v) — Common Neighbors, Jaccard,
/// Adamic-Adar, and Resource Allocation.
///
/// Returns `(cn, jaccard_ppm, aa_ppm, ra_ppm, node_count)`:
/// - `cn`           — common-neighbour count (integer)
/// - `jaccard_ppm`  — Jaccard coefficient × 1_000_000; 0 when union is empty
/// - `aa_ppm`       — Adamic-Adar index × 1_000_000; skips common neighbours with deg ≤ 1
/// - `ra_ppm`       — Resource Allocation index × 1_000_000
/// - `node_count`   — total live nodes
///
/// Score interpretation: higher → stronger prediction of a missing edge u→v.
/// Neighbourhood is undirected; u and v are excluded from each other's sets.
/// Returns all zeros when u == v or either vector is not registered.
///
/// OS analogy: `predict` in iproute2 or LLDP neighbor-table projection —
/// which kernel subsystems are likely to form a new dependency edge?
pub fn graph_link_predict(u: VectorAddress, v: VectorAddress) -> (usize, u32, u32, u32, usize) {
    topology().graph_link_predict_inner(u, v)
}

/// V2.41: Graph eccentricity and graph radius / diameter.
///
/// Returns `(vecs, ecc, total, radius, diameter)`.
///   ecc[v]   = max shortest-path distance from v to any reachable node (0 if isolated).
///   radius   = min(ecc[v]) for non-isolated nodes (0 if all isolated).
///   diameter = max(ecc[v]) (0 if all isolated).
/// Output sorted ascending so centre nodes (ecc == radius) appear first.
/// Algorithm: one BFS per source node, O(V × (V+E)).
pub fn graph_eccentricity<const N: usize>() -> ([VectorAddress; N], [u32; N], usize, u32, u32) {
    topology().graph_eccentricity_inner()
}

/// V2.42: Incoming Katz centrality for all live nodes (iterative power series).
///
/// Returns `(vecs, katz, total)`:
/// - `vecs[0..total]`  — live node vectors, descending Katz score order.
/// - `katz[0..total]`  — Katz score × 1_000_000 per node (capped at u32::MAX).
/// - `total`           — number of live nodes packed into the output arrays.
///
/// KC[v] = Σ_{k=1}^{∞} (1/8)^k × (directed walks of length k ending at v).
/// Isolated nodes → KC = 0.  Self-loops contribute α/(1-α) = 1/7 ≈ 142_857 × 10⁻⁶.
/// Algorithm: 20 fixed-point iterations, O(K × V × E).
/// OS analogy: `netstat -s` — which kernel service receives the most indirect
/// signal traffic summed across all path lengths?
/// N controls the output buffer depth (cap at MAX_NODES = 128).
pub fn graph_katz<const N: usize>() -> ([VectorAddress; N], [u32; N], usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_katz_inner::<N>(&snap)
}

/// V2.43: PageRank centrality for all live nodes (random-walk stationary distribution).
///
/// Returns `(vecs, pr, total)`:
/// - `vecs[0..total]`  — live node vectors, descending PageRank order.
/// - `pr[0..total]`    — PageRank score × 1_000_000 per node (capped at u32::MAX).
/// - `total`           — number of live nodes packed into the output arrays.
///
/// Classical PageRank: PR[v] = (1-d)×SCALE + d × Σ_{u→v} PR[u]/outdeg(u),  d=0.85.
/// Dangling nodes (out-degree = 0) absorb rank (no redistribution — they are
/// signal drains, not relays).  20 fixed-point iterations; O(K × V × E).
///
/// Score interpretation (×10⁻⁶):
///   PR ≥ 1_000_000   → authority (disproportionate random-walk traffic)
///   300_000 < PR < 1M → relay    (above-floor link contribution)
///   PR ≤ 300_000      → sink     (≈ teleportation floor only, few inbound links)
///
/// OS analogy: `top` sorted by incoming-signal weight — which kernel nodes
/// dominate the random walk over the live graph topology?
pub fn graph_pagerank<const N: usize>() -> ([VectorAddress; N], [u32; N], usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_pagerank_inner::<N>(&snap)
}

/// V2.44: HITS hub and authority scores for all live nodes.
///
/// Returns `(vecs, hub, auth, total)`:
/// - `vecs[0..total]`  — node vectors, sorted descending by authority score.
/// - `hub[0..total]`   — hub score × 1_000_000 (how well node points to authorities).
/// - `auth[0..total]`  — authority score × 1_000_000 (how well node is cited by hubs).
/// - `total`           — number of live nodes packed into the arrays.
///
/// Algorithm: Kleinberg's HITS — 20 iterations of simultaneous update + L∞ normalisation.
///   new_a[v] = Σ_{u→v} h[u]  ;  new_h[v] = Σ_{v→w} a[w]  ;  then max-normalise both.
/// Isolated nodes converge to hub=0, auth=0.  Cyclic/mutual nodes converge to hub=auth=1M.
///
/// Role interpretation:
///   hub  ≥ 800_000  → top-hub       (excellent pointer to authorities)
///   auth ≥ 800_000  → top-authority  (cited by the best hubs)
///   both ≥ 800_000  → hub+authority  (symmetric role, e.g. nodes in cycles)
///   both < 200_000  → isolated       (no structural role in the bipartite HITS view)
///
/// OS analogy: `vmstat` + `top` bipartite — which kernel nodes are the best
/// signal-forwarders (hub) vs the most-cited destinations (authority)?
pub fn graph_hits<const N: usize>() -> ([VectorAddress; N], [u32; N], [u32; N], usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_hits_inner::<N>(&snap)
}

/// V2.45: Label Propagation community detection over the live kernel graph.
///
/// Treats directed edges as undirected; returns community assignments
/// for all live nodes.  See `RuntimeState::graph_community_inner` for the
/// full algorithm description.
///
/// Returns `(vecs, community_ids, node_count, community_count)`.
/// The arrays `vecs[0..node_count]` and `community_ids[0..node_count]`
/// are sorted so that all members of the same community are contiguous
/// and communities are ordered by size descending (largest = id 0).
pub fn graph_community<const N: usize>() -> ([VectorAddress; N], [u8; N], usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_community_inner::<N>(&snap)
}

/// V2.46: BFS spanning forest over the undirected projection of the live kernel graph.
///
/// Treats every directed edge as undirected so the forest covers all live nodes.
/// Roots are chosen in ascending slot order; each unvisited node starts a new tree.
///
/// Returns `(vecs, parents, depths, node_count, tree_count)`:
/// - `vecs[0..node_count]`    — node vectors in BFS order (tree 0 first).
/// - `parents[0..node_count]` — parent vector per node (same as vecs[i] for roots).
/// - `depths[0..node_count]`  — BFS depth (0 = root).
/// - `node_count`             — total live nodes packed into the arrays.
/// - `tree_count`             — number of BFS trees (= undirected connected components).
///
/// OS analogy: `ip route show` / spanning-tree protocol — the minimal backbone
/// that connects all kernel subsystems without redundant cross-links.
pub fn graph_spanning<const N: usize>(
) -> ([VectorAddress; N], [VectorAddress; N], [u8; N], usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_spanning_inner::<N>(&snap)
}

/// V2.47: Welsh-Powell greedy graph coloring.
///
/// Assigns each live node a color (u8) such that no two directly connected nodes
/// (undirected projection) share the same color.  Nodes are processed in
/// descending total-degree order (Welsh-Powell heuristic), then greedy
/// smallest-available-color is assigned.
///
/// Returns `(vecs, colors, node_count, chromatic_number)`:
/// - `vecs[0..node_count]`   — node vectors in descending total-degree order.
/// - `colors[0..node_count]` — color index (0-based).
/// - `node_count`            — total live nodes.
/// - `chromatic_number`      — number of distinct colors used.
///
/// OS analogy: colors = conflict-free scheduling domains / CPU-affinity groups.
pub fn graph_color<const N: usize>() -> ([VectorAddress; N], [u8; N], [u8; N], usize, u8) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_color_inner::<N>(&snap)
}

/// V2.48: Prim's MST spanning forest over the undirected projection of the live kernel graph.
///
/// Treats every directed edge as undirected with weight `edge.spec.weight`
/// (defaults to 1.0 when edges are registered without an explicit weight).
/// Disconnected components each receive their own MST root (forest).
///
/// Returns `(vecs, parents, weights, node_count, total_mst_w)`:
/// - `vecs[0..node_count]`    — node vectors in Prim visit order.
/// - `parents[0..node_count]` — parent vector (self for component roots).
/// - `weights[0..node_count]` — edge weight to parent × 1000 as u32 (0 for roots).
/// - `node_count`             — total live nodes.
/// - `total_mst_w`            — sum of all MST edge weights × 1000 as u32.
///
/// OS analogy: `ip route show metric` — the minimum-cost set of signal routes
/// that keeps all kernel sub-systems reachable, analogous to a routing table
/// built for minimum total latency/bandwidth cost.
pub fn graph_mst<const N: usize>(
) -> ([VectorAddress; N], [VectorAddress; N], [u32; N], usize, u32) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_mst_inner::<N>(&snap)
}

/// V2.49: Dijkstra single-source shortest-path tree from `source` over the
/// **directed** live kernel graph.
///
/// Uses directed edges only (unlike MST which treats edges as undirected).
/// Edge weights come from `edge.spec.weight` (default 1.0).
///
/// Returns `(vecs, parents, distances, node_count)`:
/// - `vecs[0..node_count]`      — all live nodes; source appears first.
/// - `parents[0..node_count]`   — parent in shortest-path tree (self for source,
///                                ZERO_VEC for unreachable nodes).
/// - `distances[0..node_count]` — distance from source × 1000 as u32
///                                (`u32::MAX` = unreachable).
/// - `node_count`               — total live nodes.
///
/// OS analogy: `ip route get <dst>` — the minimum-latency directed path from
/// one kernel sub-system to all reachable peers.
pub fn graph_shortest<const N: usize>(
    source: VectorAddress,
) -> ([VectorAddress; N], [VectorAddress; N], [u32; N], usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_shortest_inner::<N>(&snap, source)
}

/// V2.50: Maximum network flow between two nodes (Edmonds-Karp BFS Ford-Fulkerson).
///
/// Returns `(vecs, out_flow, in_flow, node_count, max_flow)`:
/// - `vecs[0..node_count]`     — all live nodes; source first, sink second.
/// - `out_flow[0..node_count]` — per-node total outgoing flow × 1000.
/// - `in_flow[0..node_count]`  — per-node total incoming flow × 1000.
/// - `node_count`              — total live nodes.
/// - `max_flow`                — maximum flow × 1000 as u32.
///
/// OS analogy: `tc -s qdisc show` — maximum achievable throughput from one
/// kernel sub-system to another given the edge capacity constraints.
pub fn graph_flow<const N: usize>(
    source: VectorAddress,
    sink:   VectorAddress,
) -> ([VectorAddress; N], [u32; N], [u32; N], usize, u32) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_flow_inner::<N>(&snap, source, sink)
}

/// V2.52: Random walk simulation over the live kernel graph.
///
/// Simulates at most `steps` (clamped to 256) random walk steps starting
/// from a random live node, sampling outgoing edges proportional to their
/// weight.  Dead-end nodes trigger a teleport to a uniformly random live
/// node.  `seed` is mixed with the graph epoch for varied-but-deterministic
/// output on consecutive calls.
///
/// Returns `(vecs, visits, node_count, actual_steps, stuck_steps)`:
/// - `vecs[0..node_count]`   — nodes sorted by visit count descending.
/// - `visits[0..node_count]` — raw visit count per node.
/// - `node_count`            — total live nodes.
/// - `actual_steps`          — steps that traversed an edge.
/// - `stuck_steps`           — steps that teleported (dead ends).
///
/// Invariant (non-empty graph, steps > 0):
///   `sum(visits) == 1 + actual_steps + stuck_steps == 1 + min(steps, 256)`
///
/// OS analogy: `strace -e trace=signal` — identifies which kernel
/// subsystems dominate signal traffic under simulated random load.
pub fn graph_sim<const N: usize>(
    steps: u32,
    seed:  u32,
) -> ([VectorAddress; N], [u32; N], usize, u32, u32) {
    let steps = steps.min(256);
    let snap  = topology().topology_snapshot();
    GraphTopology::graph_sim_inner::<N>(&snap, steps, seed)
}

/// V2.53: Weighted betweenness centrality for all live nodes (Brandes + Dijkstra).
///
/// Returns `(vecs, wbc, total)`:
/// - `vecs[0..total]` — live node vectors, descending WBC order.
/// - `wbc[0..total]`  — WBC score × 1_000_000 per node (truncated to u32).
/// - `total`          — number of live nodes packed into the output arrays.
///
/// Unlike `graph_centrality` (V2.39, BFS hop-count), uses `edge.spec.weight`
/// so minimum-weight paths are found via Dijkstra.  Uniform-weight graphs
/// produce identical results to `graph_centrality`.
/// Algorithm: O(V² × (V+E)), no heap (O(V²) Dijkstra per source).
/// N controls the output buffer depth (cap at MAX_NODES = 128).
pub fn graph_between<const N: usize>() -> ([VectorAddress; N], [u32; N], usize) {
    topology().graph_between_inner()
}

/// V2.54: Attractor-set classification of the live kernel graph.
///
/// Returns `(vecs, roles, total, attractor_count)`:
/// - `vecs[0..total]`  — live node vectors, sorted role-ascending (0 then 1 then 2).
/// - `roles[0..total]` — 0=attractor, 1=drain, 2=transient.
/// - `total`           — number of live nodes.
/// - `attractor_count` — count of nodes in bottom SCCs (role=0).
///
/// Role definitions (condensation DAG perspective):
///   0 attractor — bottom SCC: no condensation out-edges; signal/flow cannot escape.
///   1 drain     — SCC has a direct condensation edge to an attractor SCC.
///   2 transient — SCC has out-edges but none lead directly to an attractor SCC.
///
/// O(V+E) — Kosaraju SCC + two edge-scan passes.
/// N controls the output buffer depth (cap at MAX_NODES = 128).
pub fn graph_attractor<const N: usize>() -> ([VectorAddress; N], [u8; N], usize, usize) {
    topology().graph_attractor_inner()
}

/// V2.85: Articulation points (cut vertices) of the live kernel graph.
///
/// Returns `(art_vecs, art_count, node_count)`:
/// - `art_vecs[0..art_count]` — cut-vertex vectors sorted ascending by as_u64().
/// - `art_count`              — number of articulation points found.
/// - `node_count`             — total live node count.
///
/// An articulation point is a node whose removal increases the number of
/// connected components in the undirected projection of the graph.
/// Equivalently: a node v is a cut vertex iff there exist s, t ≠ v such that
/// every undirected path from s to t passes through v.
///
/// Algorithm: iterative Tarjan disc/low-link DFS, O(V+E).
/// OS analogy: identifying single-point-of-failure kernel subsystems whose
/// removal would partition the dependency graph into disconnected islands.
/// N controls the output buffer depth (cap at MAX_NODES = 128).
pub fn graph_articulation<const N: usize>() -> ([VectorAddress; N], usize, usize) {
    topology().graph_articulation_inner()
}

/// V2.86: Find all bridge edges (cut edges) in the undirected projection of
/// the live kernel graph.
///
/// Returns (from_vecs, to_vecs, bridge_count, node_count).
/// Each bridge is reported as a canonicalized pair (smaller.as_u64() first).
/// Sorted ascending by (from.as_u64(), to.as_u64()).
///
/// A bridge is an edge whose removal increases connected components.
/// Algorithm: iterative Tarjan disc/low-link DFS, O(V+E).
/// Parent tracked by edge-index (not slot) to correctly handle anti-parallel
/// directed pairs (A→B + B→A) which are NOT bridges.
///
/// OS analogy: a network link whose failure partitions the routing fabric —
/// analogous to a single uplink between a leaf switch and the core.
/// N controls the output buffer depth (cap at MAX_EDGES = 512).
pub fn graph_bridges<const N: usize>() -> ([VectorAddress; N], [VectorAddress; N], usize, usize) {
    topology().graph_bridges_inner()
}

/// V2.87: Eulerian path/circuit detection for the live kernel graph.
///
/// Returns `(has_circuit, has_path, start_vec, end_vec, node_count)`.
///
/// `has_circuit`: closed walk traversing every edge exactly once exists.
///   Conditions: weakly connected (ignoring isolated nodes) AND every node
///   satisfies in_degree == out_degree.
///
/// `has_path`: open walk traversing every edge exactly once exists.
///   Conditions: weakly connected AND exactly one node has out−in=1 (start)
///   AND exactly one has in−out=1 (end).  Mutually exclusive with has_circuit.
///
/// `start_vec` / `end_vec`: vectors of path endpoints; zero when has_circuit
///   or neither.
///
/// Isolated nodes are excluded from the analysis.
/// Vacuous (no edges): has_circuit=true (empty closed walk).
///
/// Algorithm: O(V+E) — one edge-degree scan + one undirected BFS.
/// OS analogy: can a maintenance daemon visit every IPC channel exactly once
/// and return to base (circuit) or traverse the whole message bus end-to-end
/// (path)?  Equivalent to asking whether a network audit walk is possible.
pub fn graph_eulerian() -> (bool, bool, VectorAddress, VectorAddress, usize) {
    topology().graph_eulerian_inner()
}

/// V2.88: Longest directed path (critical path) in the graph's DAG projection.
///
/// Returns `(path_hops, is_dag, start_vec, end_vec, node_count)`:
///   - `path_hops`  — hop count of the longest directed path; 0 if no edges,
///                    no unique longest path, or if a directed cycle is present.
///   - `is_dag`     — true iff the graph has no directed cycles (self-loops
///                    included).  False means the graph is not a DAG.
///   - `start_vec`  — source end of a critical path (zero when no path found).
///   - `end_vec`    — sink end of a critical path (zero when no path found).
///   - `node_count` — total live nodes.
///
/// Algorithm: Kahn's BFS topological sort with simultaneous max-distance DP.
/// O(V+E), no_std safe.
///
/// OS analogy: `systemd-analyze critical-chain` — the minimum serial depth
/// that any parallel boot sequence must still traverse in a DAG of service
/// dependencies.
pub fn graph_dag_longest() -> (u32, bool, VectorAddress, VectorAddress, usize) {
    topology().graph_dag_longest_inner()
}

/// V2.89: DAG topological layer assignment — assigns each node its earliest
/// parallel-execution level in the DAG (Kahn BFS multi-source layering).
///
/// Returns `(vecs, layers, node_count, layer_count, is_dag)`:
///   - `vecs[0..node_count]`   — live node vectors, sorted ascending by layer then VectorAddress.
///   - `layers[0..node_count]` — layer number for each node (0 = source, 1 = one hop from source, …).
///   - `node_count`            — total live nodes.
///   - `layer_count`           — number of distinct layers (= max_layer + 1); 0 if cyclic.
///   - `is_dag`                — false iff the graph contains a directed cycle (layers undefined).
///
/// Algorithm: multi-source Kahn BFS with layer propagation, O(V+E), no_std safe.
/// All in-degree-0 nodes are seeded at layer 0; each subsequent layer is the max
/// predecessor layer + 1.  Unlike DAG longest path (V2.88) which finds a single
/// critical path, this assigns EVERY node its minimum possible depth.
///
/// OS analogy: `systemd --analyze` dependency levels — which services can boot in
/// parallel (same layer) and which must wait for the previous layer to complete.
/// N controls the output buffer depth (cap at MAX_NODES = 128).
pub fn graph_dag_layers<const N: usize>() -> ([VectorAddress; N], [u32; N], usize, u32, bool) {
    topology().graph_dag_layers_inner()
}

/// V2.90: Graph dominator tree — Cooper, Harvey & Kennedy 2001 simple iterative
/// algorithm.  For every node reachable from `start`, computes its immediate
/// dominator: the closest node that lies on every directed path from `start`.
///
/// Returns `(vecs, idoms, node_count, reachable_count)`:
///   - `vecs[0..reachable_count]`  — reachable nodes in RPO order.
///   - `idoms[0..reachable_count]` — immediate dominator vector per node.
///   - For `start`: `idoms[i] == vecs[i]` (start dominates itself).
///   - `node_count`      — total live nodes in the graph.
///   - `reachable_count` — nodes reachable from `start` (including start).
///
/// If `start` is not in the graph, returns `(_, _, node_count, 0)`.
/// Unreachable nodes (no directed path from `start`) are excluded from output.
///
/// OS analogy: compiler CFG dominator analysis — which kernel subsystem must
/// be initialised (with no alternative path) before this component can run.
/// Like `systemd-analyze critical-chain --all` but reports the single mandatory
/// predecessor for each service, not just the root chain.
/// N caps output depth (max MAX_NODES = 128).
pub fn graph_domtree<const N: usize>(
    start: VectorAddress,
) -> ([VectorAddress; N], [VectorAddress; N], usize, usize) {
    topology().graph_domtree_inner(start)
}

/// V2.91: Directed back-edges that form the feedback arc set (FAS) of the
/// live kernel graph.
///
/// Returns `(from_vecs, to_vecs, arc_count, node_count)`:
///   - `from_vecs[0..arc_count]` / `to_vecs[0..arc_count]` — feedback arcs,
///     sorted ascending by (from.as_u64(), to.as_u64()).
///   - `arc_count`  — number of feedback arcs found.
///   - `node_count` — total live nodes.
///
/// A feedback arc is a directed edge (u→v) whose removal (along with all such
/// arcs) leaves the graph acyclic.  Self-loops are included (trivially cyclic).
/// Removing all returned arcs yields a DAG (a valid topological-sort ordering
/// then exists).
///
/// Algorithm: iterative 3-colour DFS (UNVISITED → IN_STACK → DONE), O(V+E).
/// Each edge to an IN_STACK ("gray") node is a back-edge = feedback arc.
/// Cross/forward edges (neighbour is DONE) are not arcs and are skipped.
/// The result is a valid FAS; minimum-FAS is NP-hard and not claimed here.
///
/// OS analogy: `tsort --debug` or `systemd --show-environment` cycle report —
/// the exact dependency edges that introduce circular boot-order requirements.
/// Removing all returned arcs permits a clean topological initialisation of
/// every kernel subsystem, with no deadlocked wait cycles.
/// N controls the output buffer depth (cap at MAX_EDGES = 512).
pub fn graph_feedback_arc<const N: usize>(
) -> ([VectorAddress; N], [VectorAddress; N], usize, usize) {
    topology().graph_feedback_arc_inner()
}

/// V2.92: Maximum bipartite matching — Kuhn's iterative DFS, O(V·E).
///
/// Returns `(left_vecs, right_vecs, match_count, is_bipartite, node_count)`:
/// - `left_vecs[0..match_count]`  — matched side-A (color 0) nodes.
/// - `right_vecs[0..match_count]` — matched side-B (color 1) nodes.
/// - `match_count`                — maximum matching size; 0 if not bipartite.
/// - `is_bipartite`               — false if an odd-length cycle was detected.
/// - `node_count`                 — total live nodes.
///
/// Edges are treated as undirected; the bipartition is determined by BFS
/// 2-colouring.  For each free side-A node, an iterative DFS explores
/// alternating paths and augments the matching when a free side-B node is
/// reached.  Removing both the left_vecs and right_vecs arrays from the result
/// and cross-referencing by index gives the full matched pair list.
///
/// OS analogy: `taskset` / `numactl --cpunodebind` optimal CPU↔task assignment —
/// maximum number of tasks that can each be exclusively bound to a distinct CPU,
/// given a bipartite affinity graph of which task can run on which CPU.
/// N controls the output buffer depth (cap at MAX_NODES = 128).
pub fn graph_bipartite_match<const N: usize>(
) -> ([VectorAddress; N], [VectorAddress; N], usize, bool, usize) {
    topology().graph_bipartite_match_inner()
}

/// V2.93: 2-edge-connected components (2ECCs) of the live kernel graph.
///
/// Two nodes are in the same 2ECC iff no single edge removal can disconnect
/// them (∃ ≥2 edge-disjoint paths between them).  Every vertex belongs to
/// exactly one 2ECC.  Bridges are the boundary edges between components.
///
/// Returns `(vecs, comp_ids, node_count, comp_count)`:
///   - `vecs[0..node_count]`     — live nodes sorted by (comp_id, VectorAddress).
///   - `comp_ids[0..node_count]` — 0-indexed 2ECC ID for each node.
///   - `node_count`              — total live nodes.
///   - `comp_count`              — number of distinct 2ECCs.
///
/// Algorithm: Tarjan bridge-finding + BFS on non-bridge undirected edges,
/// O(V+E), no_std safe.
///
/// OS analogy: kernel subsystem clusters resilient to any single IPC link
/// failure — analogous to bonded NICs or RAID-1 paths in storage fabric.
pub fn graph_2ecc<const N: usize>() -> ([VectorAddress; N], [u8; N], usize, usize) {
    topology().graph_2ecc_inner()
}

/// V2.94: k-truss decomposition — edge-triangle cohesion.
///
/// Returns (vecs, trussness, node_count, max_trussness).
///   vecs[0..n]     — nodes sorted trussness-descending
///   trussness[i]   — max k such that node has an incident edge in the k-truss
///                    (0 = isolated; 2 = has edges but no triangles; ≥ 3 = in triangles)
///   max_trussness  — graph truss number (highest node trussness)
///
/// Strictly finer than k-core: a k-truss ⊆ (k−1)-core.
pub fn graph_truss<const N: usize>() -> ([VectorAddress; N], [u8; N], usize, u8) {
    topology().graph_truss_inner()
}

/// V2.95: Maximum clique — Bron-Kerbosch with Tomita pivot, O(3^{n/3}).
///
/// Returns `(clique_vecs, clique_size, clique_count, node_count)`:
///   - `clique_vecs[0..clique_size]` — a representative maximum clique,
///     sorted ascending by VectorAddress.
///   - `clique_size`  — ω(G), the clique number (0 if graph is empty).
///   - `clique_count` — number of distinct maximum-size cliques found.
///   - `node_count`   — total live nodes.
///
/// Works on the undirected projection (both A→B and B→A → edge A–B).
/// Self-loops excluded.
///
/// Density hierarchy: clique ⊇ truss ⊇ core:
///   ω(G) ≥ max_truss − 1  and  ω(G) ≥ max_kcore (not always tight).
///
/// OS analogy: the tightest cluster of kernel subsystems where every module
/// directly depends on every other — the hardest coupling to decouple for
/// hot-patching or fault isolation.
/// N controls the output buffer depth (cap at MAX_NODES = 128).
pub fn graph_clique<const N: usize>() -> ([VectorAddress; N], usize, usize, usize) {
    topology().graph_clique_inner()
}

pub fn graph_independent_set<const N: usize>() -> ([VectorAddress; N], usize, usize, usize) {
    topology().graph_independent_set_inner()
}

/// V2.97: Minimum vertex cover of the live kernel graph.
///
/// Returns `(cover_vecs, cover_size, is_exact, node_count)`:
/// - `cover_vecs[0..cover_size]` — cover vertices sorted ascending by as_u64().
/// - `cover_size`                — |vertex cover|; exact for bipartite, ≤2× opt for general.
/// - `is_exact`                  — true iff bipartite (König exact); false = 2-approximation.
/// - `node_count`                — total live nodes.
///
/// Bipartite: Kuhn matching + König construction; |T| = ν(G) = τ(G).
/// General: greedy maximal matching (cover both endpoints of each selected edge).
/// Key invariants: Gallai α+τ=n (bipartite); König τ=ν (bipartite).
///
/// OS analogy: minimum set of kernel modules each supervising at least one side of
/// every IPC channel — the smallest possible audit-checkpoint set for all cross-module
/// communication in the system dependency graph.
pub fn graph_vertex_cover<const N: usize>() -> ([VectorAddress; N], usize, bool, usize) {
    topology().graph_vertex_cover_inner()
}

/// V2.98 — minimum dominating set (greedy ln(Δ)+1 approximation).
///
/// Returns (dom_vecs, dom_size, node_count).
/// dom_vecs[0..dom_size] = dominating set, sorted ascending by VectorAddress.as_u64().
pub fn graph_dominating_set<const N: usize>() -> ([VectorAddress; N], usize, usize) {
    topology().graph_dominating_set_inner()
}

/// V2.99: Minimum path cover (MPC) of the live kernel graph (DAG only).
///
/// Returns `(path_vecs, path_ids, path_count, is_dag, node_count)`:
/// - `path_vecs[0..node_count]` — all live nodes concatenated in path order.
/// - `path_ids[0..node_count]`  — 0-indexed path ID per node.
/// - `path_count`               — minimum number of vertex-disjoint directed paths
///                                covering every node; `path_count = n − ν(B(G))`
///                                (König / Dilworth theorem).
/// - `is_dag`                   — false if directed cycle detected (MPC undefined).
/// - `node_count`               — total live nodes.
///
/// Algorithm: Kahn BFS (DAG check + topo order) → bipartite expansion B(G)
/// (left_u → right_v for each directed edge u→v) → Kuhn augmenting-path
/// matching with u128 bitmasks, O(V·E).
///
/// OS analogy: the minimum number of sequential install/upgrade chains
/// needed to deploy a kernel patch across all modules in a dependency DAG —
/// like `make -j<path_count>` where each job is one ordered dependency chain.
pub fn graph_min_path_cover<const N: usize>(
) -> ([VectorAddress; N], [u8; N], usize, bool, usize) {
    topology().graph_min_path_cover_inner()
}

/// V3.00: Minimum spanning arborescence (directed MST) from `root`.
///
/// Uses the Chu-Liu / Edmonds 1967 algorithm: iteratively selects minimum
/// incoming edges per super-node and contracts directed cycles until no cycles
/// remain, giving the minimum total-weight spanning arborescence.
///
/// Returns `(vecs, parents, weights, node_count, total_w, is_connected)`:
///   `vecs[0..nc]`    — all live nodes, root first.
///   `parents[0..nc]` — parent in arborescence (self=root; zero=unreachable).
///   `weights[0..nc]` — edge weight×1000 to parent (0 for root).
///   `node_count`     — total live nodes.
///   `total_w`        — Σ arborescence edge weights × 1000.
///   `is_connected`   — true iff a spanning arborescence exists from `root`.
///
/// OS analogy: minimum total-latency directed dependency tree from a boot
/// controller — the cheapest way to propagate a startup signal from one kernel
/// module to every other module exactly once, following directed IPC edges.
/// Equivalent to `systemd-analyze critical-chain` but minimises total weight
/// rather than just depth.
///
/// Literature: Chu & Liu 1965; Edmonds 1967 ("Optimum branchings");
///             Tarjan 1977 (O(E log V) improvement).
pub fn graph_arborescence<const N: usize>(
    root: VectorAddress,
) -> ([VectorAddress; N], [VectorAddress; N], [u32; N], usize, u32, bool) {
    topology().graph_arborescence_inner(root)
}

/// V3.01: Feedback vertex set — greedy Kahn-based cycle-breaking.
///
/// Returns `(fvs_vecs, fvs_size, node_count)`.
/// `fvs_vecs[0..fvs_size]` = nodes to remove to make the graph acyclic,
/// sorted ascending by `VectorAddress.as_u64()`.
pub fn graph_fvs<const N: usize>() -> ([VectorAddress; N], usize, usize) {
    topology().graph_fvs_inner()
}

/// V3.02: Global minimum cut — Stoer-Wagner 1997.
///
/// Returns `(vecs, sides, node_count, min_cut, side_b_size)`:
/// - `vecs[0..node_count]` — all live nodes; side-A first (sides==0), then side-B (sides==1).
/// - `sides[0..node_count]` — 0=side A, 1=side B.
/// - `node_count` — total live nodes.
/// - `min_cut` — minimum undirected edge cut (edge connectivity κ'(G)).
/// - `side_b_size` — count of side-B nodes.
///
/// Undirected projection: A→B and B→A count as one edge.
/// Disconnected graphs return `min_cut = 0`.
pub fn graph_min_cut<const N: usize>() -> ([VectorAddress; N], [u8; N], usize, u32, usize) {
    topology().graph_min_cut_inner()
}

/// V3.03: Hamiltonian path/circuit detection.
///
/// Returns `(path_vecs, path_len, has_circuit, has_path, node_count)`:
/// - `path_vecs[0..path_len]` — nodes in the found Hamiltonian path/circuit order.
/// - `path_len` — equals `node_count` if found, 0 if not found.
/// - `has_circuit` — true iff a directed Hamiltonian circuit exists.
/// - `has_path` — true iff a directed Hamiltonian path exists (has_circuit ⇒ has_path).
/// - `node_count` — total live nodes.
///
/// Directed graph. Self-loops excluded. Single node: trivially Ham. circuit.
pub fn graph_hamiltonian<const N: usize>() -> ([VectorAddress; N], usize, bool, bool, usize) {
    topology().graph_hamiltonian_inner()
}

/// V3.04: Chordal graph recognition — LexBFS + PEO verification.
///
/// A graph is *chordal* iff every cycle of length ≥ 4 has a chord (an edge
/// connecting two non-adjacent cycle vertices).  Equivalently, it admits a
/// Perfect Elimination Ordering (PEO): an ordering v₁, …, vₙ where each vᵢ's
/// later neighbours form a clique.
///
/// Returns `(peo_vecs, is_chordal, node_count)`:
/// - `peo_vecs[0..node_count]` — LexBFS perfect elimination ordering.
/// - `is_chordal` — true iff the graph is chordal (the LexBFS PEO is valid).
/// - `node_count` — total live nodes.
///
/// Undirected projection: A→B and B→A together count as one undirected edge.
/// Self-loops are excluded.  Empty and ≤ 2-node graphs are trivially chordal.
///
/// Algorithm: LexBFS (Rose, Tarjan & Lueker 1976), O(V+E).
/// PEO check: N⁺(v) = earlier-numbered neighbours; N⁺(v)\{w} ⊆ N(w) where w
/// is the most-recently-numbered member of N⁺(v) (Fulkerson & Gross 1965).
///
/// OS analogy: a chordal dependency graph admits a perfect elimination order
/// for bringing subsystems online/offline — each removed subsystem sees its
/// remaining peers all mutually inter-operating, enabling zero-surprise isolation.
pub fn graph_chordal<const N: usize>() -> ([VectorAddress; N], bool, usize) {
    topology().graph_chordal_inner()
}

/// V3.05: Biconnected components (BCCs) of the live kernel graph's undirected
/// projection — iterative Tarjan edge-stack algorithm, O(V+E).
///
/// Returns `(vecs, bcc_ids, node_count, bcc_count)`:
///   - `vecs[0..node_count]`    — all live nodes, sorted (bcc_id asc, vec asc).
///   - `bcc_ids[0..node_count]` — biconnected component index per node.
///     Regular nodes carry their BCC index (0-based).
///     Articulation points — nodes that appear in 2+ BCCs — carry `255`.
///     Each isolated node gets its own singleton BCC.
///   - `node_count`  — total live nodes.
///   - `bcc_count`   — total BCCs (edge-BCCs + isolated-singletons).
///
/// A biconnected component is a maximal 2-vertex-connected subgraph: removing
/// any single vertex within it does not disconnect it.  Articulation points
/// (cut vertices from `graph_articulation`) are exactly the nodes with
/// `bcc_id == 255` in this output.
///
/// OS analogy: BCCs are the fault-isolation "blocks" of the kernel dependency
/// graph — within a block, any subsystem can crash without partitioning the
/// block's connectivity.  Articulation points (bcc_id=255) are the single
/// points-of-failure bridging two or more blocks.
///
/// Literature: Tarjan 1972 (low-link DFS), Hopcroft & Tarjan 1973.
pub fn graph_bcc<const N: usize>() -> ([VectorAddress; N], [u8; N], usize, usize) {
    topology().graph_bcc_inner()
}

/// V3.06: Edge Betweenness Centrality — Brandes (2001).
///
/// Returns `(from_vecs, to_vecs, scores, edge_count)`:
/// - `from_vecs[0..edge_count]` / `to_vecs[0..edge_count]` — directed edge endpoints.
/// - `scores[0..edge_count]` — betweenness count for each edge (# ordered source-target
///   pairs whose unique shortest path traverses this edge).
/// - `edge_count` — number of live non-self-loop directed edges.
///
/// Output is sorted descending by score; ties broken by (from.as_u64(), to.as_u64()) asc.
pub fn graph_betweenness_edge<const N: usize>(
) -> ([VectorAddress; N], [VectorAddress; N], [u32; N], usize) {
    topology().graph_betweenness_edge_inner()
}

/// V3.07: Vertex connectivity κ(G) — minimum vertex cut (Even 1975 / Menger 1927).
///
/// Returns `(vecs, node_count, kappa, min_degree)`:
/// - `vecs[0..node_count]`  — all live nodes sorted ascending by VectorAddress.
/// - `node_count`           — number of live nodes.
/// - `kappa`                — κ(G): minimum number of vertices whose removal
///                            disconnects (or trivialises) the graph.
/// - `min_degree`           — δ(G): minimum undirected degree.
///
/// Whitney invariant: κ(G) ≤ κ'(G) ≤ δ(G)
/// (vertex connectivity ≤ edge connectivity ≤ min degree).
///
/// Algorithm: undirected projection of the directed graph; BFS connectivity
/// check; complete-graph shortcut; then Even's reduction — fix the minimum-
/// degree vertex s, and for each non-neighbour t compute max vertex-disjoint
/// s-t paths via Edmonds-Karp on the node-split network.  O(δ · n · (n+m)).
///
/// Special cases:
/// - Disconnected or empty → κ=0.
/// - K_n → κ=n-1 (complete graph shortcut).
/// - Single node          → κ=0.
///
/// OS analogy: minimum kernel subsystems to disable/mask to split the
/// dependency graph into two isolated fault domains (compare min-cut V3.02,
/// which counts minimum edges).
pub fn graph_vertex_connectivity<const N: usize>() -> ([VectorAddress; N], usize, u32, u32) {
    topology().graph_vertex_connectivity_inner::<N>()
}

/// V3.08: Graph edge colouring — greedy χ'(G) (Vizing 1964).
///
/// Assigns a colour to every undirected edge so that no two edges sharing
/// a common endpoint receive the same colour.  By Vizing's theorem (1964),
/// the chromatic index χ'(G) is either Δ(G) or Δ(G)+1.  König (1916) shows
/// that bipartite graphs always achieve χ'(G) = Δ(G) (class 1).
///
/// Returns `(from_vecs, to_vecs, edge_colors, edge_count, chromatic_index)`:
/// - `from_vecs[0..edge_count]`   — canonical "from" vector for each edge.
/// - `to_vecs[0..edge_count]`     — canonical "to" vector.
/// - `edge_colors[0..edge_count]` — 0-indexed colour assigned to each edge.
/// - `edge_count`                 — total undirected edges (self-loops excluded).
/// - `chromatic_index`            — χ'(G) = max colour used + 1; 0 if no edges.
///
/// Sort: ascending (colour, from.as_u64(), to.as_u64()).
///
/// Algorithm: greedy — for each edge (a,b) assign the lowest colour not
/// already used by any edge incident to a or b.  Uses a u128 bitmask per
/// node; `trailing_ones(node_colors[a] | node_colors[b])` gives the lowest
/// free colour in O(1).  O(E) time, O(V+E) space.
///
/// OS analogy: minimum number of non-conflicting time-slots to schedule all
/// IPC channels so no two channels sharing a kernel-subsystem endpoint are
/// active in the same slot — the epoch width for contention-free round-robin
/// syscall dispatch (analogous to O_DIRECT I/O slot multiplexing or NIC
/// transmit-queue striping without head-of-line blocking).
pub fn graph_edge_color<const N: usize>(
) -> ([VectorAddress; N], [VectorAddress; N], [u8; N], usize, u8) {
    topology().graph_edge_color_inner()
}

/// V3.09: Spectral radius ρ(A) and algebraic connectivity λ₂(L).
///
/// Returns `(spectral_radius_ppm, algebraic_connectivity_ppm, node_count)`:
/// - `spectral_radius_ppm`        — ρ(A) × 1_000_000: largest eigenvalue of the
///   undirected adjacency matrix, computed via 60-step power iteration.
/// - `algebraic_connectivity_ppm` — λ₂(L) × 1_000_000: second-smallest eigenvalue of
///   the Laplacian L = D − A.  Zero for disconnected graphs.
/// - `node_count`                 — number of live nodes.
///
/// OS analogy: ρ(A) is the signal-amplification factor in the kernel event graph;
/// 1/ρ is the epidemic threshold — if a fault cascades with rate β > 1/ρ it will
/// saturate the kernel.  λ₂(L) is the mixing speed of supervisor broadcasts;
/// low λ₂ signals a bottleneck (single-bridge topology) in the dependency graph,
/// analogous to a slow convergence in BGP or a poorly-connected NUMA topology.
///
/// Literature: Fiedler 1973 (algebraic connectivity), Anderson & Morley 1985,
/// Wang et al. 2003 (epidemic threshold), Mohar 1991 (Cheeger: h ≥ λ₂/2).
pub fn graph_spectral() -> (u32, u32, usize) {
    topology().graph_spectral_inner()
}

/// V3.10: Shannon entropy of the undirected degree distribution.
///
/// Returns `(entropy_ppm, normalized_ppm, node_count)`:
/// - `entropy_ppm`    = H × 10^6  where H = −Σ p(d) ln p(d)  (nats)
/// - `normalized_ppm` = H/ln(n) × 10^6  ∈ [0, 1_000_000]  (1_000_000 = max diversity)
/// - `node_count`     = number of alive nodes
///
/// H = 0 for regular graphs (all same degree); H = ln(n) when all degrees distinct.
/// Algorithm: undirected degree histogram → integer LN_TABLE accumulation, O(V+E).
pub fn graph_entropy() -> (u32, u32, usize) {
    topology().graph_entropy_inner()
}

/// V3.11: Zagreb indices M1/M2, Randić connectivity R(G), and Albertson irregularity I(G).
///
/// Returns `(m1, m2, randic_ppm, irregularity, edge_count, node_count)`:
/// - m1            = Σ_v deg(v)²  (first Zagreb index; Gutman & Trinajstić 1972)
/// - m2            = Σ_{uv∈E} deg(u)×deg(v)  (second Zagreb index)
/// - randic_ppm    = R(G) × 10^6 where R = Σ_{uv∈E} 1/√(deg(u)×deg(v))  (Randić 1975)
/// - irregularity  = I(G) = Σ_{uv∈E} |deg(u)−deg(v)|  (Albertson 1997; 0 iff regular)
/// - edge_count    = undirected edge count (directed→undirected dedup, self-loops excluded)
/// - node_count    = live node count
pub fn graph_zagreb() -> (u64, u64, u32, u32, usize, usize) {
    topology().graph_zagreb_inner()
}

/// V3.12: Sum-connectivity (SC), geometric-arithmetic (GA), and augmented Zagreb (AZI) indices.
///
/// Returns `(sc_ppm, ga_ppm, azi_milli, edge_count, node_count)`:
/// - `sc_ppm`    = SC × 10^6  (Zhou & Trinajstić 2009; SC = Σ 1/√(deg(u)+deg(v)))
/// - `ga_ppm`    = GA × 10^6  (Vukičević & Furtula 2009; GA = Σ 2√(deg(u)·deg(v))/(deg(u)+deg(v)))
/// - `azi_milli` = AZI × 1000 (Furtula, Graovac & Vukičević 2010; AZI = Σ (deg·deg/(deg+deg−2))³)
/// - `edge_count` = undirected edge count
/// - `node_count` = alive node count
///
/// GA = |E| iff the graph is regular (all nodes have the same degree).
/// AZI skips pendant-pendant edges (both endpoints have degree 1, denominator = 0).
/// All indices use integer Newton-Raphson isqrt for ppm/milli precision, O(V+E).
pub fn graph_topo_indices() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices_inner(&snap)
}

/// V3.13: H + ABC + F degree-based topological indices.
///
/// Returns (h_ppm, abc_ppm, f_index, edge_count, node_count).
///   h_ppm   = H(G) × 10^6   where H   = Σ_{uv∈E} 2/(deg(u)+deg(v))         (Zhong 2012)
///   abc_ppm = ABC(G) × 10^6 where ABC = Σ_{uv∈E} √((s−2)/p), s=deg-sum, p=deg-product
///                                                                              (Estrada et al. 2008)
///   f_index = F(G) = Σ_v deg(v)³  (exact integer)                            (Furtula & Gutman 2015)
///   edge_count = undirected non-self-loop edges
///   node_count = alive nodes
pub fn graph_topo_indices2() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices2_inner(&snap)
}

/// V3.14: SDD + ISI + Nirmala degree-based topological indices.
///
/// Returns (sdd_ppm, isi_ppm, ni_ppm, edge_count, node_count).
///   sdd_ppm = SDD × 10^6 where SDD = Σ_{uv∈E} (da²+db²)/(da·db)  (Vasilyev 2014)
///   isi_ppm = ISI × 10^6 where ISI = Σ_{uv∈E} da·db/(da+db)       (Sedlar et al. 2011)
///   ni_ppm  = NI  × 10^6 where NI  = Σ_{uv∈E} √(da+db)            (Rather et al. 2021)
pub fn graph_topo_indices3() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices3_inner(&snap)
}

/// V3.15: Sombor + Reduced Second Zagreb + Sigma degree-based topological indices.
///
/// Returns (so_ppm, rm2, sigma, edge_count, node_count).
///   so_ppm = SO × 10^6 where SO  = Σ_{uv∈E} √(da²+db²)      (Gutman 2021)
///   rm2    = RM₂        where RM₂ = Σ_{uv∈E} (da-1)·(db-1)   (Furtula, Gutman & Ediz 2014)
///   sigma  = σ(G)       where σ   = Σ_{uv∈E} (da-db)²        (Gutman et al. 2014)
pub fn graph_topo_indices4() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices4_inner(&snap)
}

/// V3.16: Hyper-Zagreb HM₁ + HM₂ + Arithmetic-Geometric AG degree-based indices.
///
/// Returns (hm1, hm2, ag_ppm, edge_count, node_count).
///   hm1    = HM₁(G)    where HM₁ = Σ_{uv∈E} (da+db)²                    (Shirdel et al. 2013)
///   hm2    = HM₂(G)    where HM₂ = Σ_{uv∈E} (da·db)²                    (Das & Trinajstić 2011)
///   ag_ppm = AG × 10^6 where AG  = Σ_{uv∈E} (da+db)/(2√(da·db))         (Zheng et al. 2020)
pub fn graph_topo_indices5() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices5_inner(&snap)
}

/// V3.17: `graph topo6` — EM₁ + ABS + RRR degree-based topological indices (undirected projection).
///   em1    = EM₁(G)    where EM₁ = Σ_{uv∈E} (da+db-2)²               (Milićević et al. 2004)
///   abs_ppm = ABS×10^6  where ABS = Σ_{uv∈E} √((da+db-2)/(da+db))    (Chen et al. 2022)
///   rrr_ppm = RRR×10^6  where RRR = Σ_{uv∈E} √((da-1)·(db-1))        (Li & Shi 2008)
pub fn graph_topo_indices6() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices6_inner(&snap)
}

/// V3.18: `graph topo7` — Wiener W + Harary H + Hyper-Wiener WW distance-based topological indices.
///   wiener       = W(G)       = Σ_{u<v} d(u,v)                             (Wiener 1947)
///   harary_ppm   = H(G)×10^6 = Σ_{u<v} 1/d(u,v) × 10^6                   (Plavšić et al. 1993)
///   hyper_wiener = WW(G)      = (1/2) Σ_{u<v} [d(u,v) + d(u,v)²]          (Klein & Randić 1993)
/// Disconnected pairs are excluded (d=∞ contributes 0). BFS on undirected projection.
pub fn graph_topo_indices7() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices7_inner(&snap)
}

/// V3.19: `graph topo8` — eccentricity-based topological indices.
///
/// Returns (eci, avg_ecc_ppm, diameter, radius, edge_count, node_count).
///   eci         = ξ(G) = Σ_v deg(v) × ecc(v)          (exact u64; Sharma, Goswami & Madan 1997)
///   avg_ecc_ppm = (Σ_v ecc(v)) / n × 10^6             (floor ppm; Buckley & Harary 1990)
///   diameter    = D(G) = max_{v} ecc(v)                (exact u32; 0 if nc≤1 or all isolated)
///   radius      = R(G) = min{ecc(v) | ecc(v)>0}       (exact u32; 0 if no connected pairs)
///
/// ecc(v) = max BFS distance from v to any reachable node (0 for isolated or single node).
/// BFS on undirected projection, O(n·(n+m)).
pub fn graph_topo_indices8() -> (u64, u64, u32, u32, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices8_inner(&snap)
}

/// V3.20: `graph topo9` — Schultz MTI + Gutman Index + Connective Eccentric Index (degree-distance hybrid).
///
/// Returns (ws, wg, cxe_ppm, edge_count, node_count).
///   ws      = W_S(G) = Σ_{u<v} (deg(u)+deg(v))×d(u,v)    (exact u64; Schultz 1989)
///   wg      = W_G(G) = Σ_{u<v} deg(u)×deg(v)×d(u,v)      (exact u64; Gutman 1994)
///   cxe_ppm = CξE(G)×10^6 = Σ_v deg(v)/ecc(v) × 10^6     (floor ppm; Gupta et al. 2000)
/// Disconnected pairs (d=∞) contribute 0. Isolated nodes (ecc=0) contribute 0 to CξE.
/// BFS on undirected projection, O(n·(n+m)).
pub fn graph_topo_indices9() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices9_inner(&snap)
}

/// V3.21: `graph topo10` — Szeged Sz + Revised Szeged rSz + Mostar Mo (edge-partition distance).
///
/// Returns (sz, rsz_ppm, mo, edge_count, node_count).
///   sz      = Sz(G)  = Σ_{uv∈E} n_u(uv)·n_v(uv)                    (exact u64; Gutman & Klavžar 1995)
///   rsz_ppm = rSz(G)×10^6 = Σ_{uv∈E} (n_u+n₀/2)·(n_v+n₀/2)×10^6  (floor ppm; Pisanski & Randić 2010)
///   mo      = Mo(G)  = Σ_{uv∈E} |n_u − n_v|                         (exact u64; Doslić et al. 2018)
/// For each edge {u,v}: n_u=#{w:d(w,u)<d(w,v)}, n_v=#{w:d(w,u)>d(w,v)}, n₀=equidistant count.
/// Tree invariant: n₀=0 for all tree edges → Sz = rSz = Wiener index.
/// BFS on undirected projection, O(n·(n+m)).
pub fn graph_topo_indices10() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices10_inner(&snap)
}

/// V3.22 transmission-based topological indices on the current graph.
///
/// Returns `(j_ppm, ti, piv, edge_count, node_count)`:
///   j_ppm = J(G) × 10^6  (floor ppm; Balaban 1982)
///           J = (m/μ) × Σ_{uv∈E} 1/√(T_u·T_v)
///           μ = max(1, m−n+2); T_v = Σ_{w reachable} d(v,w)
///   ti    = TI(G) = Σ_{uv∈E} |T_u − T_v|  (exact u64; Abdo & Dimitrov 2014)
///   piv   = PI_v(G) = Σ_{uv∈E} (T_u + T_v)  (exact u64; Khalifeh et al. 2008)
/// BFS on undirected projection, O(n·(n+m)).
pub fn graph_topo_indices11() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices11_inner(&snap)
}

/// V3.23 Zagreb eccentricity indices on the current graph.
///
/// Returns `(m1e, m2e, m3e, edge_count, node_count)`:
///   m1e = M1*(G) = Σ_v ecc(v)²                 (exact u64; Vukičević & Graovac 2010)
///   m2e = M2*(G) = Σ_{uv∈E} ecc(u)×ecc(v)      (exact u64; Das et al. 2013)
///   m3e = M3*(G) = Σ_{uv∈E} |ecc(u)−ecc(v)|    (exact u64; Farooq & Ali 2021)
/// ecc(v) = max BFS distance from v to any reachable node (0 for isolated nodes).
/// M3* = 0 iff self-centered (all ecc equal, e.g. complete graphs, even cycles).
/// BFS on undirected projection, O(n·(n+m)).
pub fn graph_topo_indices12() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices12_inner(&snap)
}

/// V3.24: Transmission Zagreb indices.
///   Returns (tm1, tm2, ga_t_ppm, edge_count, node_count)
///   tm1     = TM₁(G) = Σ_v T_v²                                (exact u64)
///   tm2     = TM₂(G) = Σ_{uv∈E} T_u·T_v                       (exact u64)
///   ga_t    = GA_t(G) × 10^6 = Σ_{uv∈E} 2√(T_u·T_v)/(T_u+T_v) (floor ppm)
/// T_v = vertex transmission = Σ_{w reachable,w≠v} d(v,w).
/// GA_t = |E|×10^6 iff all nodes have equal transmission.
pub fn graph_topo_indices13() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices13_inner(&snap)
}

/// V3.25: Eccentricity-based topological indices — TE + EDS + GEA.
///   Returns (te, eds, gea_ppm, edge_count, node_count)
///   te      = TE(G)  = Σ_v ecc(v)                                    (exact u64; Dankelmann et al. 2004)
///   eds     = EDS(G) = Σ_v ecc(v)·T_v                                (exact u64; Gupta et al. 2008)
///   gea_ppm = GEA(G) × 10^6 = Σ_{uv∈E} 2√(ecc(u)·ecc(v))/(ecc(u)+ecc(v)) (floor ppm)
/// ecc(v)=max BFS distance from v (0 for isolated). T_v=vertex transmission.
/// GEA = |E|×10^6 iff graph is self-centered (all ecc equal).
pub fn graph_topo_indices14() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices14_inner(&snap)
}

/// V3.26: Leap Zagreb indices — LM₁ + LM₂ + LM₃.
///   Returns (lm1, lm2, lm3, edge_count, node_count)
///   lm1 = LM₁(G) = Σ_v d₂(v)²                          (exact u64; Naji et al. 2017)
///   lm2 = LM₂(G) = Σ_{uv∈E} d₂(u)·d₂(v)               (exact u64)
///   lm3 = LM₃(G) = Σ_{uv∈E} (d₂(u)+d₂(v))             (exact u64)
/// d₂(v) = |{w : d(v,w) = 2}| = 2-distance degree.
/// LM₁=LM₂=LM₃=0 for complete graphs (d₂=0 everywhere; all pairs adjacent).
/// BFS on undirected projection, O(n·(n+m)).
pub fn graph_topo_indices15() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices15_inner(&snap)
}

/// V3.27: Generalized Randić family — R_{1/2} + R_{-1} + Lanzhou Lz.
///   Returns (ir_ppm, rr_ppm, lz, edge_count, node_count)
///   ir_ppm = R_{1/2}(G)×10^6 = Σ_{uv∈E} √(d_u·d_v)×10^6  (floor ppm; Bollobás & Erdős 1998)
///   rr_ppm = R_{-1}(G)×10^6  = Σ_{uv∈E} ⌊10^6/(d_u·d_v)⌋ (floor ppm; Bollobás & Erdős 1998)
///   lz     = Lz(G) = Σ_v d_v²·(n−1−d_v)                   (exact u64; Xia et al. 2019)
/// R_{1/2} (Product Connectivity) ≥ m always; = m·Δ for Δ-regular (ppm = m·Δ·10^6).
/// R_{-1} (Reciprocal Randić) ≤ m always; = m/Δ² for Δ-regular.
/// Lz = 0 for complete graphs (n−1−d=0); = 0 for empty graphs.
/// Algorithm: O(V+E) degree scan; no BFS needed.
pub fn graph_topo_indices16() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices16_inner(&snap)
}

/// V3.28: `graph topo17` — Zagreb coindices M̄₁ + M̄₂ + forgotten coindex F̄.
///
///   Returns (mbar1, mbar2, fbar, edge_count, node_count).
///   M̄₁(G) = Σ_{uv∉E} (d_u + d_v)   = 2m(n−1) − M₁  (Ashrafi, Došlić & Hamzeh 2010)
///   M̄₂(G) = Σ_{uv∉E} d_u · d_v    = 2m² − M₁/2 − M₂ (Ashrafi, Došlić & Hamzeh 2010)
///   F̄(G)  = Σ_{uv∉E} (d_u²+d_v²)  = (n−1)·M₁ − F    (forgotten coindex; De 2016)
/// All three computed analytically from Zagreb indices — no complement scan.
/// M̄₁=M̄₂=F̄=0 for complete graphs (no non-edges).
/// Algorithm: O(V+E) degree scan; no BFS needed.
pub fn graph_topo_indices17() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices17_inner(&snap)
}

/// V3.29: `graph topo18` — NM₁ + NM₂ + GA₂ Neighborhood Zagreb indices.
///
///   Returns (nm1, nm2, ga2_ppm, edge_count, node_count).
///   Let S(v) = Σ_{u∈N(v)} deg(u)  (neighbor-degree sum; "2nd-order degree").
///   NM₁(G) = Σ_v S(v)²                                       (Mondal et al. 2019)
///   NM₂(G) = Σ_{uv∈E} S(u)·S(v)                             (Mondal et al. 2019)
///   GA₂(G) × 10^6 = Σ_{uv∈E} floor(2√(S(u)·S(v))/(S(u)+S(v)) × 10^6)
/// GA₂ = |E| × 10^6 when all S(v) are equal (S-uniform: K_n, K_{r,s}, K_{1,k}).
/// Algorithm: O(V+E) — neighbor-degree-sum pass then edge scan; no BFS needed.
pub fn graph_topo_indices18() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices18_inner(&snap)
}

/// V3.30: `graph topo19` — Reverse Wiener Λ + Reciprocal Complementary Wiener RCW + Terminal Wiener TW.
///
///   Returns (rw, rcw_ppm, tw, edge_count, node_count).
///   Λ(G)   = Σ_c [C(n_c,2) × D_c − W_c]                     (exact u64; Randić et al. 2000)
///   RCW(G) × 10^6 = Σ_{u<v,conn} floor(10^6/(D_c+1−d(u,v))) (floor ppm; Vukičević 2010)
///   TW(G)  = Σ_{u<v, both pendant} d(u,v)                    (exact u64; Gutman et al. 2004)
/// Λ=0 iff all components have D=1 (complete blocks) or are singletons.
/// TW=0 iff fewer than 2 pendant nodes (deg=1) in the entire graph.
/// Algorithm: O(n(n+m)) — 2 BFS phases; component detection O(V+E).
pub fn graph_topo_indices19() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices19_inner(&snap)
}

/// V3.31: `graph topo20` — Sombor-family variants: SO* + RSO + rSO.
///
///   Returns (so_star_ppm, rso_ppm, rso_red_ppm, edge_count, node_count).
///   SO*(G)  × 10^6 = Σ_{uv∈E} d_u·d_v/√(d_u²+d_v²) × 10^6   (floor ppm; Ghanbari & Rajabi-Parsa 2021)
///   RSO(G)  × 10^6 = Σ_{uv∈E} 10^6/√(d_u²+d_v²)              (floor ppm; Gutman 2022)
///   rSO(G)  × 10^6 = Σ_{uv∈E} √((d_u−1)²+(d_v−1)²)×10^6     (floor ppm; Doslic et al. 2022)
/// rSO=0 iff all edges are pendant-pendant (d_u=d_v=1).
/// Algorithm: O(V+E) degree scan only — no BFS needed.
pub fn graph_topo_indices20() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices20_inner(&snap)
}

/// V3.32: `graph topo21` — ABC₄ + Neighborhood Harmonic NH + Neighborhood Sombor NSO.
///
///   Returns (abc4_ppm, nh_ppm, nso_ppm, edge_count, node_count).
///   All indices use S(v) = Σ_{w∈N(v)} deg(w) (neighbor-degree sum, "S-variant").
///   ABC₄(G) × 10^6 = Σ_{uv∈E} √((S_u+S_v−2)/(S_u·S_v)) × 10^6   (floor ppm; Ghorbani & Hosseinzadeh 2010)
///   NH(G)   × 10^6 = Σ_{uv∈E} 2/(S_u+S_v) × 10^6                  (floor ppm; S-analogue of Harmonic)
///   NSO(G)  × 10^6 = Σ_{uv∈E} √(S_u²+S_v²) × 10^6                 (floor ppm; S-analogue of Sombor)
/// ABC₄=0 when S_u+S_v=2 for all edges (only K₂: S=1).
/// S-uniform invariant: K₃ and K_{1,4} share S=4 everywhere → identical per-edge values.
/// Algorithm: O(V+E) S-scan — degree pass then edge pass; no BFS needed.
pub fn graph_topo_indices21() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices21_inner(&snap)
}

/// V3.33: `graph topo22` — NR + NF + NSC (Neighborhood Randić, Forgotten, Sum Connectivity).
///
///   Returns (nr_ppm, nf, nsc_ppm, edge_count, node_count).
///   All indices use S(v) = Σ_{w∈N(v)} deg(w) (neighbor-degree sum, "S-variant").
///   NR(G)  × 10^6 = Σ_{uv∈E} 1/√(S_u·S_v) × 10^6   (floor ppm; S-analogue of Randić R)
///   NF(G)          = Σ_v S(v)³                        (exact u64; S-analogue of Forgotten F)
///   NSC(G) × 10^6 = Σ_{uv∈E} 1/√(S_u+S_v) × 10^6   (floor ppm; S-analogue of Sum Connectivity SC)
/// NR=NSC for S=2 uniform graphs (S_u×S_v=S_u+S_v=4 when S=2).
/// For S-uniform graphs with S=c: NR=m×floor(10^6/c), NSC=m×isqrt64(10^12/(2c)).
/// Algorithm: O(V+E) S-scan — degree pass then S-pass then node+edge pass; no BFS needed.
pub fn graph_topo_indices22() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices22_inner(&snap)
}

/// V3.34: `graph topo23` — NHM1 + NSDD + NM3 (Neighborhood S-variant HM₁, SDD, M₃).
///
///   Returns (nhm1, nsdd_ppm, nm3, edge_count, node_count).
///   All indices use S(v) = Σ_{w∈N(v)} deg(w) (neighbor-degree sum, "S-variant").
///   NHM1(G) = Σ_{uv∈E} (S_u+S_v)²               (exact u64; S-analogue of HM₁, Shirdel et al. 2013)
///   NSDD(G) × 10^6 = Σ_{uv∈E} (S_u²+S_v²)/(S_u·S_v) × 10^6 (floor ppm; S-analogue of SDD; ≥2|E|×10^6)
///   NM3(G)  = Σ_{uv∈E} |S_u−S_v|                (exact u64; S-analogue of M₃ irregularity; =0 iff S-regular)
/// NSDD invariant: NSDD=2|E|×10^6 iff S-regular (AM-GM: (S²_u+S²_v)/(S_u·S_v)≥2; equality when S_u=S_v).
/// NM3 invariant: NM3=0 iff S-regular (all S values equal).
/// Algorithm: O(V+E) S-scan — degree pass then S-pass then edge scan; no BFS needed.
pub fn graph_topo_indices23() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices23_inner(&snap)
}

pub fn graph_topo_indices24() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices24_inner(&snap)
}

pub fn graph_topo_indices25() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices25_inner(&snap)
}

pub fn graph_topo_indices26() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices26_inner(&snap)
}

pub fn graph_topo_indices27() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices27_inner(&snap)
}

pub fn graph_topo_indices28() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices28_inner(&snap)
}

pub fn graph_topo_indices29() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices29_inner(&snap)
}

pub fn graph_topo_indices30() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices30_inner(&snap)
}

/// V3.42: `graph topo31` — NSig + NHQS + NPS (S-variant irregularity and power-sum family).
///
///   Returns (nsig, nhqs, nps, edge_count, node_count).
///   All indices use S(v) = Σ_{w∈N(v)} deg(w) (neighbor-degree sum, "S-variant").
///   NSig(G) = Σ_{uv∈E} (S_u−S_v)²                (exact u64; S-Sigma irregularity; =0 iff S-regular)
///   NHQS(G) = Σ_{uv∈E} (S_u+S_v)^4               (u128→u64; S-quartic edge-sum; extends NHCS Σ(S+S)³)
///   NPS(G)  = Σ_v S(v)^5                          (u128→u64; S-penta vertex sum; extends NVQ Σ S⁴)
/// NSig=0 iff S-regular (all neighbor-degree sums equal across each edge).
/// NHQS = n·(2S)^4 = 16n·S^4 for S-regular; NPS = n·S^5 for S-regular.
/// Algorithm: O(V+E) S-scan — degree pass then S-pass then vertex+edge scan; no BFS needed.
pub fn graph_topo_indices31() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices31_inner(&snap)
}

/// V3.43: `graph topo32` — NSH + NHPS + NWSO (S-variant power-series and weighted Sombor).
///
///   Returns (nsh, nhps, nwso_ppm, edge_count, node_count).
///   All indices use S(v) = Σ_{w∈N(v)} deg(w) (neighbor-degree sum, "S-variant").
///   NSH(G)  = Σ_v S(v)^6                            (u128→u64; S-hextic vertex sum; extends NPS Σ S⁵)
///   NHPS(G) = Σ_{uv∈E} (S_u+S_v)^5                 (u128→u64; S-quintic edge-sum; extends NHQS Σ(S+S)⁴)
///   NWSO(G) × 10^6 = Σ_{uv∈E} S_u·S_v·√(S_u²+S_v²)·10^6 (floor ppm; S-Weighted Sombor)
/// NSH = n·S^6 for S-regular; NHPS = |E|·(2S)^5 = 32|E|S^5 for S-regular.
/// NWSO = |E|·S³·√2·10^6 for S-regular (= S²·NSO_per_edge).
/// NSO(topo21) = Σ√(S²+S²); NWSO adds S_u·S_v weight: = Σ S_u·S_v·√(S_u²+S_v²).
/// Algorithm: O(V+E) S-scan — degree pass then S-pass then vertex+edge scan; no BFS needed.
pub fn graph_topo_indices32() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices32_inner(&snap)
}

/// Compute S-variant topo33 indices: NSHP + NHSE + NCSO.
///
/// Returns `(nshp, nhse, ncso_ppm, edge_count, node_count)`.
///   NSHP(G) = Σ_v S(v)^7                              (exact u64; S-heptic vertex sum)
///   NHSE(G) = Σ_{uv∈E} (S_u+S_v)^6                   (exact u64; S-sextic edge-sum)
///   NCSO(G) × 10^6 = Σ_{uv∈E} (S_u²+S_v²)^{3/2}·10^6 (floor ppm; S-Cubic Sombor)
/// where S(v) = Σ_{w∈N(v)} deg(w) is the neighbor-degree sum.
/// NSHP extends NSH=Σ S⁶ (topo32) to 7th power; NHSE extends NHPS=Σ(S+S)⁵ to 6th power.
/// NCSO = S-variant of the generalized Sombor index SO^3 (α=3).
/// Algorithm: O(V+E) S-scan — degree pass then S-pass then vertex+edge scan; no BFS needed.
pub fn graph_topo_indices33() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices33_inner(&snap)
}

/// Compute S-variant topo34 indices: NOC + NHHS + NFSO.
///
/// Returns `(noc, nhhs, nfso, edge_count, node_count)`.
///   NOC(G)  = Σ_v S(v)^8                          (exact u64; S-octic vertex sum)
///   NHHS(G) = Σ_{uv∈E} (S_u+S_v)^7               (exact u64; S-septic/hepta edge-sum)
///   NFSO(G) = Σ_{uv∈E} (S_u²+S_v²)²              (exact u64; S-Fourth Sombor, α=4)
/// where S(v) = Σ_{w∈N(v)} deg(w) is the neighbor-degree sum.
/// NOC extends NSHP=Σ S^7 (topo33) to 8th power; NHHS extends NHSE=Σ(S+S)^6 to 7th power.
/// NFSO = S-variant of generalised Sombor SO^α with α=4: (S²+S²)^2 — exact integer, no isqrt.
/// All three use u128 accumulators for overflow safety; no isqrt required.
/// Algorithm: O(V+E) S-scan — degree pass then S-pass then vertex+edge scan; no BFS needed.
pub fn graph_topo_indices34() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices34_inner(&snap)
}

pub fn graph_topo_indices35() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices35_inner(&snap)
}

pub fn graph_topo_indices36() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices36_inner(&snap)
}

pub fn graph_topo_indices37() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices37_inner(&snap)
}

pub fn graph_topo_indices38() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices38_inner(&snap)
}

pub fn graph_topo_indices39() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices39_inner(&snap)
}

pub fn graph_topo_indices40() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices40_inner(&snap)
}

pub fn graph_topo_indices41() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices41_inner(&snap)
}

pub fn graph_topo_indices42() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices42_inner(&snap)
}

pub fn graph_topo_indices43() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices43_inner(&snap)
}

pub fn graph_topo_indices44() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices44_inner(&snap)
}

pub fn graph_topo_indices45() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices45_inner(&snap)
}

pub fn graph_topo_indices46() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices46_inner(&snap)
}

pub fn graph_topo_indices47() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices47_inner(&snap)
}

pub fn graph_topo_indices48() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices48_inner(&snap)
}

pub fn graph_topo_indices49() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices49_inner(&snap)
}

pub fn graph_topo_indices65() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices65_inner(&snap)
}

pub fn graph_topo_indices66() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices66_inner(&snap)
}

pub fn graph_topo_indices67() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices67_inner(&snap)
}

pub fn graph_topo_indices68() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices68_inner(&snap)
}

pub fn graph_topo_indices69() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices69_inner(&snap)
}

pub fn graph_topo_indices70() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices70_inner(&snap)
}

pub fn graph_topo_indices71() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices71_inner(&snap)
}

pub fn graph_topo_indices72() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices72_inner(&snap)
}

pub fn graph_topo_indices73() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices73_inner(&snap)
}

pub fn graph_topo_indices74() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices74_inner(&snap)
}

pub fn graph_topo_indices75() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices75_inner(&snap)
}

pub fn graph_topo_indices77() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices77_inner(&snap)
}

pub fn graph_topo_indices76() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices76_inner(&snap)
}

pub fn graph_topo_indices64() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices64_inner(&snap)
}

pub fn graph_topo_indices63() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices63_inner(&snap)
}

pub fn graph_topo_indices62() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices62_inner(&snap)
}

pub fn graph_topo_indices61() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices61_inner(&snap)
}

pub fn graph_topo_indices60() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices60_inner(&snap)
}

pub fn graph_topo_indices59() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices59_inner(&snap)
}

pub fn graph_topo_indices58() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices58_inner(&snap)
}

pub fn graph_topo_indices57() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices57_inner(&snap)
}

pub fn graph_topo_indices56() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices56_inner(&snap)
}

pub fn graph_topo_indices55() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices55_inner(&snap)
}

pub fn graph_topo_indices54() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices54_inner(&snap)
}

pub fn graph_topo_indices53() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices53_inner(&snap)
}

pub fn graph_topo_indices52() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices52_inner(&snap)
}

pub fn graph_topo_indices51() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices51_inner(&snap)
}

pub fn graph_topo_indices50() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices50_inner(&snap)
}

pub fn graph_topo_indices78() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices78_inner(&snap)
}

pub fn graph_topo_indices79() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices79_inner(&snap)
}

pub fn graph_topo_indices80() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices80_inner(&snap)
}

pub fn graph_topo_indices81() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices81_inner(&snap)
}

pub fn graph_topo_indices82() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices82_inner(&snap)
}

pub fn graph_topo_indices83() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices83_inner(&snap)
}

pub fn graph_topo_indices84() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices84_inner(&snap)
}

pub fn graph_topo_indices85() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices85_inner(&snap)
}

pub fn graph_topo_indices86() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices86_inner(&snap)
}

pub fn graph_topo_indices87() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices87_inner(&snap)
}

pub fn graph_topo_indices88() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices88_inner(&snap)
}

pub fn graph_topo_indices89() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices89_inner(&snap)
}

pub fn graph_topo_indices90() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices90_inner(&snap)
}

pub fn graph_topo_indices91() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices91_inner(&snap)
}

pub fn graph_topo_indices92() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices92_inner(&snap)
}

pub fn graph_topo_indices93() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices93_inner(&snap)
}

pub fn graph_topo_indices94() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices94_inner(&snap)
}

pub fn graph_topo_indices95() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices95_inner(&snap)
}

pub fn graph_topo_indices96() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices96_inner(&snap)
}

pub fn graph_topo_indices97() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices97_inner(&snap)
}

pub fn graph_topo_indices98() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices98_inner(&snap)
}

pub fn graph_topo_indices99() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices99_inner(&snap)
}

pub fn graph_topo_indices100() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices100_inner(&snap)
}

pub fn graph_topo_indices101() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices101_inner(&snap)
}

pub fn graph_topo_indices117() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices117_inner(&snap)
}

pub fn graph_topo_indices116() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices116_inner(&snap)
}

pub fn graph_topo_indices115() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices115_inner(&snap)
}

pub fn graph_topo_indices114() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices114_inner(&snap)
}

pub fn graph_topo_indices113() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices113_inner(&snap)
}

pub fn graph_topo_indices112() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices112_inner(&snap)
}

pub fn graph_topo_indices111() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices111_inner(&snap)
}

pub fn graph_topo_indices110() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices110_inner(&snap)
}

pub fn graph_topo_indices109() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices109_inner(&snap)
}

pub fn graph_topo_indices108() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices108_inner(&snap)
}

pub fn graph_topo_indices107() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices107_inner(&snap)
}

pub fn graph_topo_indices106() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices106_inner(&snap)
}

pub fn graph_topo_indices105() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices105_inner(&snap)
}

pub fn graph_topo_indices104() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices104_inner(&snap)
}

pub fn graph_topo_indices103() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices103_inner(&snap)
}

pub fn graph_topo_indices102() -> (u64, u64, u64, usize, usize) {
    let snap = topology().topology_snapshot();
    GraphTopology::graph_topo_indices102_inner(&snap)
}
