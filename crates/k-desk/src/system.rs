//! Copies of the kernel graph for the desktop.

use alloc::vec::Vec;

use gos_desk::{SystemEdge, SystemNode};
use gos_protocol::{GraphEdgeSummary, GraphNodeSummary, NodeLifecycle, RuntimeEdgeType, RuntimeNodeType};

const PAGE: usize = 16;

/// `name_of` tells what program a node stands for.
pub fn snapshot<'a>(name_of: impl Fn(u64) -> Option<&'a str>) -> (Vec<SystemNode>, Vec<SystemEdge>) {
    let mut nodes = Vec::new();
    loop {
        let mut page = [GraphNodeSummary::EMPTY; PAGE];
        let (total, count) = gos_runtime::node_page::<PAGE>(nodes.len(), &mut page);
        nodes.extend(page[..count].iter().map(|n| SystemNode {
            vector: n.vector.as_u64(),
            name: match name_of(n.vector.as_u64()) {
                Some("") => "空闲程序节点".into(),
                Some(name) => name.into(),
                None => n.local_node_key.into(),
            },
            plugin: if name_of(n.vector.as_u64()).is_some() { "K_COMPAT".into() } else { n.plugin_name.into() },
            kind: kind(n.node_type),
            state: state(n.lifecycle),
            signals: n.signal_count,
        }));
        if count == 0 || nodes.len() >= total {
            break;
        }
    }
    let index = |vector: u64| nodes.iter().position(|n| n.vector == vector);
    let mut edges = Vec::new();
    let mut seen = 0;
    loop {
        let mut page = [GraphEdgeSummary::EMPTY; PAGE];
        let (total, count) = gos_runtime::edge_page::<PAGE>(seen, &mut page);
        for e in &page[..count] {
            if let (Some(from), Some(to)) = (index(e.from_vector.as_u64()), index(e.to_vector.as_u64())) {
                if from != to {
                    edges.push(SystemEdge { from, to, kind: edge(e.edge_type) });
                }
            }
        }
        seen += count;
        if count == 0 || seen >= total {
            break;
        }
    }
    (nodes, edges)
}

fn kind(node: RuntimeNodeType) -> &'static str {
    use RuntimeNodeType::*;
    match node {
        Hardware => "硬件",
        Driver => "驱动",
        Service => "服务",
        PluginEntry => "插件入口",
        Compute => "计算",
        Router => "路由",
        Aggregator => "聚合",
        Vector => "向量",
    }
}

fn state(lifecycle: NodeLifecycle) -> &'static str {
    use NodeLifecycle::*;
    match lifecycle {
        Discovered => "已发现",
        Loaded => "已载入",
        Registered => "已注册",
        Allocated => "已分配",
        Ready => "就绪",
        Running => "运行中",
        Waiting => "等待",
        Suspended => "挂起",
        Terminated => "已终止",
        Faulted => "故障",
    }
}

fn edge(edge: RuntimeEdgeType) -> &'static str {
    use RuntimeEdgeType::*;
    match edge {
        Call => "Call",
        Spawn => "Spawn",
        Depend => "Depend",
        Signal => "Signal",
        Return => "Return",
        Mount => "Mount",
        Sync => "Sync",
        Stream => "Stream",
        Use => "Use",
        #[allow(unreachable_patterns)]
        _ => "Link",
    }
}

/// The theme nodes' colours, or their defaults.
pub fn palette() -> [u32; 4] {
    const DEFAULT: [u32; 4] = [0xDB1C21, 0xEDEDF2, 0x00CCFF, 0xFFCC44];
    let nodes = [
        k_shell::THEME_WABI_NODE_VEC,
        k_shell::THEME_SHOJI_NODE_VEC,
        k_shell::PALETTE_CYAN_NODE_VEC,
        k_shell::PALETTE_GOLD_NODE_VEC,
    ];
    let mut palette = DEFAULT;
    for (color, node) in palette.iter_mut().zip(nodes) {
        if let Some(c) = gos_runtime::node_attr_get(node).filter(|&c| c != 0) {
            *color = c & 0xFF_FFFF;
        }
    }
    palette
}
