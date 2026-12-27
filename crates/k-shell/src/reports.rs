//! Output of the node, edge, plugin and topology commands.

use super::*;

/// Text-mode listing of all live graph nodes — the GOS equivalent of `ps`.
///
/// Prints each node's vector, plugin/key, and lifecycle to the scrolling console.
/// When `faulted_only` is true, only nodes in `NodeLifecycle::Faulted` are shown.
/// Color-codes lifecycle: green = ready/running, yellow = waiting/suspended,
/// red = faulted, gray = boot-phase (discovered/loaded/registered/allocated).
pub(super) fn dispatch_nodes_list(sink: &ConsoleSink, faulted_only: bool) {
    use gos_protocol::{GraphNodeSummary, NodeLifecycle};
    const PAGE: usize = 8;
    let mut items = [GraphNodeSummary::EMPTY; PAGE];
    let mut offset = 0usize;
    let mut printed = 0usize;

    set_color(sink, 11, 0);
    print_str(sink, if faulted_only { " faulted nodes\n" } else { " live nodes\n" });
    set_color(sink, 7, 0);

    loop {
        let (total, returned) = gos_runtime::node_page::<PAGE>(offset, &mut items);
        for item in items.iter().take(returned) {
            if faulted_only && item.lifecycle != NodeLifecycle::Faulted {
                continue;
            }
            let fg: u8 = match item.lifecycle {
                NodeLifecycle::Ready | NodeLifecycle::Running => 10,
                NodeLifecycle::Faulted => 12,
                NodeLifecycle::Waiting | NodeLifecycle::Suspended => 14,
                _ => 7,
            };
            set_color(sink, fg, 0);
            print_str(sink, "  ");
            let mut vec_buf = LineBuf::<20>::new();
            vec_buf.push_vector(item.vector);
            print_str(sink, core::str::from_utf8(vec_buf.as_slice()).unwrap_or("?.?.?.?"));
            set_color(sink, 7, 0);
            print_str(sink, "  ");
            print_str(sink, item.plugin_name);
            print_str(sink, "/");
            print_str(sink, item.local_node_key);
            print_str(sink, "  ");
            set_color(sink, 8, 0);
            print_str(sink, lifecycle_label(item.lifecycle));
            print_str(sink, "\n");
            set_color(sink, 7, 0);
            printed += 1;
        }
        offset += returned;
        if returned == 0 || offset >= total {
            break;
        }
    }
    if printed == 0 {
        set_color(sink, 8, 0);
        print_str(sink, if faulted_only { "  (no faulted nodes)\n" } else { "  (no nodes)\n" });
        set_color(sink, 7, 0);
    }
}

/// Lifecycle distribution summary — counts per state, coloured for quick triage.
/// Analogous to `ps aux | awk '{print $8}' | sort | uniq -c` in Linux.
pub(super) fn dispatch_lifecycle_summary(sink: &ConsoleSink) {
    use gos_protocol::{GraphNodeSummary, NodeLifecycle};
    const PAGE: usize = 8;
    let mut items = [GraphNodeSummary::EMPTY; PAGE];
    let mut offset = 0usize;
    let mut n_boot     = 0usize;  // Discovered | Loaded | Registered
    let mut n_alloc    = 0usize;
    let mut n_ready    = 0usize;
    let mut n_run      = 0usize;
    let mut n_wait     = 0usize;
    let mut n_suspend  = 0usize;
    let mut n_term     = 0usize;
    let mut n_fault    = 0usize;

    loop {
        let (total, returned) = gos_runtime::node_page::<PAGE>(offset, &mut items);
        for item in items.iter().take(returned) {
            match item.lifecycle {
                NodeLifecycle::Discovered
                | NodeLifecycle::Loaded
                | NodeLifecycle::Registered => n_boot += 1,
                NodeLifecycle::Allocated  => n_alloc += 1,
                NodeLifecycle::Ready      => n_ready += 1,
                NodeLifecycle::Running    => n_run += 1,
                NodeLifecycle::Waiting    => n_wait += 1,
                NodeLifecycle::Suspended  => n_suspend += 1,
                NodeLifecycle::Terminated => n_term += 1,
                NodeLifecycle::Faulted    => n_fault += 1,
            }
        }
        offset += returned;
        if returned == 0 || offset >= total {
            break;
        }
    }

    set_color(sink, 11, 0);
    print_str(sink, " node lifecycle summary\n");
    set_color(sink, 7, 0);

    let total_live = n_boot + n_alloc + n_ready + n_run + n_wait + n_suspend + n_term + n_fault;
    if total_live == 0 {
        set_color(sink, 8, 0);
        print_str(sink, "  (no nodes)\n");
        set_color(sink, 7, 0);
        return;
    }

    macro_rules! print_count {
        ($label:expr, $count:expr, $fg:expr) => {
            if $count > 0 {
                set_color(sink, $fg, 0);
                print_str(sink, "  ");
                print_str(sink, $label);
                print_str(sink, ": ");
                print_num_inline(sink, $count);
                print_str(sink, "\n");
            }
        };
    }
    print_count!("boot-phase", n_boot,    7);
    print_count!("alloc",      n_alloc,   7);
    print_count!("ready",      n_ready,  10);
    print_count!("running",    n_run,    10);
    print_count!("waiting",    n_wait,   14);
    print_count!("suspended",  n_suspend, 14);
    print_count!("terminated", n_term,    8);
    print_count!("faulted",    n_fault,  12);
    set_color(sink, 7, 0);
    print_str(sink, "  total: ");
    print_num_inline(sink, total_live);
    print_str(sink, "\n");
}

/// Display the boot manifest verification report stored by hypervisor at boot.
///
/// Reads the two atomic counters written by `gos_runtime::record_boot_manifest_report`
/// and formats them as a human-readable health check — the GOS equivalent of
/// `systemctl status` for the dependency graph.
pub(super) fn dispatch_boot_verify(sink: &ConsoleSink) {
    let rules  = gos_runtime::boot_manifest_rules_checked();
    let healed = gos_runtime::boot_manifest_edges_healed();
    set_color(sink, 11, 0);
    print_str(sink, " boot manifest\n");
    set_color(sink, 7, 0);
    print_str(sink, "  rules checked: ");
    print_num_inline(sink, rules);
    print_str(sink, "\n  edges healed:  ");
    print_num_inline(sink, healed);
    print_str(sink, "\n  status:        ");
    if rules == 0 {
        set_color(sink, 14, 0);
        print_str(sink, "pending (boot not yet completed)\n");
    } else if healed == 0 {
        set_color(sink, 10, 0);
        print_str(sink, "OK — all ");
        print_num_inline(sink, rules);
        print_str(sink, " depend edges present\n");
    } else {
        set_color(sink, 12, 0);
        print_str(sink, "WARNING — ");
        print_num_inline(sink, healed);
        print_str(sink, " edge(s) self-healed at boot (imperative pass missed edges)\n");
    }
    set_color(sink, 7, 0);
}

/// Output all runtime telemetry metrics as `key=value\n` lines.
///
/// Machine-parseable counterpart to the `metrics` graph-panel view.
/// Host-side serial scripts can collect these values without parsing TUI escape codes.
pub(super) fn dispatch_metrics_export(sink: &ConsoleSink) {
    let g_epoch = gos_runtime::graph_epoch();
    let r_epoch = gos_supervisor::render_epoch();
    let snap    = gos_runtime::snapshot();
    set_color(sink, 11, 0);
    print_str(sink, " telemetry export\n");
    set_color(sink, 7, 0);

    macro_rules! kv {
        ($key:expr, $val:expr) => {
            print_str(sink, "  ");
            print_str(sink, $key);
            print_str(sink, "=");
            print_num_inline(sink, $val as usize);
            print_str(sink, "\n");
        };
    }
    kv!("graph_epoch",          g_epoch);
    kv!("render_epoch",         r_epoch);
    kv!("idle_cycles",          gos_supervisor::idle_cycle_count());
    kv!("causal_depth_max",     gos_supervisor::causal_depth_max());
    kv!("subscribe_pairs",      gos_runtime::subscribe_pair_count());
    kv!("tick",                 snap.tick);
    kv!("plugins",              snap.plugin_count);
    kv!("nodes",                snap.node_count);
    kv!("edges",                snap.edge_count);
    kv!("domain_switches",      gos_runtime::domain_switch_count());
    kv!("preemptions",          gos_runtime::preempt_count());
    kv!("boot_fallback_allocs", gos_runtime::boot_fallback_alloc_count());
    kv!("boot_rules_checked",   gos_runtime::boot_manifest_rules_checked());
    kv!("boot_edges_healed",    gos_runtime::boot_manifest_edges_healed());
    set_color(sink, 7, 0);
}

/// Report gos-journal on-disk format constants and capability summary.
///
/// Analogous to `journalctl --version`: confirms the magic, version, and record
/// geometry that replay will expect.  Pure read — no runtime state is touched.
pub(super) fn dispatch_journal_info(sink: &ConsoleSink) {
    set_color(sink, 11, 0);
    print_str(sink, " journal format\n");
    set_color(sink, 7, 0);
    print_str(sink, "  envelope magic:      GOSJ\n");
    print_str(sink, "  envelope version:    ");
    print_num_inline(sink, gos_journal::JOURNAL_VERSION as usize);
    print_str(sink, "\n  header_bytes:        ");
    print_num_inline(sink, gos_journal::HEADER_BYTES);
    print_str(sink, "\n  envelope_record:     ");
    print_num_inline(sink, gos_journal::ENVELOPE_RECORD_BYTES);
    print_str(sink, " bytes (fixed)\n");
    print_str(sink, "  snapshot magic:      GOSS\n");
    print_str(sink, "  snapshot version:    ");
    print_num_inline(sink, gos_journal::SNAPSHOT_VERSION as usize);
    print_str(sink, "\n  snapshot_hdr:        ");
    print_num_inline(sink, gos_journal::SNAPSHOT_HEADER_BYTES);
    print_str(sink, " bytes\n  node_record:         ");
    print_num_inline(sink, gos_journal::SNAPSHOT_NODE_BYTES);
    print_str(sink, " bytes\n  edge_record:         ");
    print_num_inline(sink, gos_journal::SNAPSHOT_EDGE_BYTES);
    print_str(sink, " bytes\n");
    print_str(sink, "  kinds:               12 (Hello..SubscribeTriggered)\n");
    set_color(sink, 10, 0);
    print_str(sink, "  status:              F.4 control-plane journal -- replay-ready\n");
    set_color(sink, 7, 0);
}

/// Text-mode listing of all live graph edges — the GOS equivalent of `ss -a` / `lsof`.
///
/// Prints each edge's from_vector, type, to_vector, and key to the scrolling console.
/// When `filter_type` is `Some(t)`, only edges of that type are shown.
/// Color-codes edge type: green = call, yellow = mount, cyan = use, blue = depend.
pub(super) fn dispatch_edges_list(sink: &ConsoleSink, filter_type: Option<RuntimeEdgeType>) {
    const PAGE: usize = 8;
    let mut items = [GraphEdgeSummary::EMPTY; PAGE];
    let mut offset = 0usize;
    let mut printed = 0usize;

    let title = match filter_type {
        None                           => " live edges\n",
        Some(RuntimeEdgeType::Call)    => " call edges\n",
        Some(RuntimeEdgeType::Spawn)   => " spawn edges\n",
        Some(RuntimeEdgeType::Depend)  => " depend edges\n",
        Some(RuntimeEdgeType::Signal)  => " signal edges\n",
        Some(RuntimeEdgeType::Return)  => " return edges\n",
        Some(RuntimeEdgeType::Mount)   => " mount edges\n",
        Some(RuntimeEdgeType::Sync)    => " sync edges\n",
        Some(RuntimeEdgeType::Stream)  => " stream edges\n",
        Some(RuntimeEdgeType::Use)     => " use edges\n",
        Some(RuntimeEdgeType::Link)    => " link edges\n",
    };
    set_color(sink, 11, 0);
    print_str(sink, title);
    set_color(sink, 7, 0);

    loop {
        let (total, returned) = gos_runtime::edge_page::<PAGE>(offset, &mut items);
        for item in items.iter().take(returned) {
            if let Some(ft) = filter_type {
                if item.edge_type != ft {
                    continue;
                }
            }
            let fg: u8 = match item.edge_type {
                RuntimeEdgeType::Call   => 10,
                RuntimeEdgeType::Spawn  => 10,
                RuntimeEdgeType::Mount  => 14,
                RuntimeEdgeType::Use    => 11,
                RuntimeEdgeType::Depend => 9,
                RuntimeEdgeType::Sync   => 13,
                RuntimeEdgeType::Signal => 12,
                RuntimeEdgeType::Stream => 6,
                RuntimeEdgeType::Return => 7,
                RuntimeEdgeType::Link   => 8,
            };
            set_color(sink, fg, 0);
            print_str(sink, "  ");
            let mut from_buf = LineBuf::<20>::new();
            from_buf.push_vector(item.from_vector);
            print_str(sink, core::str::from_utf8(from_buf.as_slice()).unwrap_or("?"));
            set_color(sink, 8, 0);
            print_str(sink, " -[");
            set_color(sink, fg, 0);
            print_str(sink, edge_type_label(item.edge_type));
            set_color(sink, 8, 0);
            print_str(sink, "]-> ");
            set_color(sink, 7, 0);
            let mut to_buf = LineBuf::<20>::new();
            to_buf.push_vector(item.to_vector);
            print_str(sink, core::str::from_utf8(to_buf.as_slice()).unwrap_or("?"));
            if !item.from_key.is_empty() {
                set_color(sink, 8, 0);
                print_str(sink, "  ");
                print_str(sink, item.from_key);
            }
            print_str(sink, "\n");
            set_color(sink, 7, 0);
            printed += 1;
        }
        offset += returned;
        if returned == 0 || offset >= total {
            break;
        }
    }

    if printed == 0 {
        set_color(sink, 8, 0);
        print_str(sink, if filter_type.is_some() { "  (no edges of that type)\n" } else { "  (no edges)\n" });
        set_color(sink, 7, 0);
    }
}

/// Report total edge count — lightweight `edges count` variant.
///
/// Reads only the total from `edge_page` without enumerating all summaries.
/// Analogous to `ss --summary` in Linux.
pub(super) fn dispatch_edge_count(sink: &ConsoleSink) {
    let mut items = [GraphEdgeSummary::EMPTY; 1];
    let (total, _) = gos_runtime::edge_page::<1>(0, &mut items);
    set_color(sink, 11, 0);
    print_str(sink, " edge count\n");
    set_color(sink, 7, 0);
    print_str(sink, "  total: ");
    print_num_inline(sink, total);
    print_str(sink, "\n  status: ");
    if total == 0 {
        set_color(sink, 14, 0);
        print_str(sink, "no edges (graph topology empty)\n");
    } else {
        set_color(sink, 10, 0);
        print_str(sink, "edges active\n");
    }
    set_color(sink, 7, 0);
}

/// Edge type distribution summary — counts per type, colour-coded for quick
/// triage. Analogous to `ss -s` / `netstat -s`: aggregated topology health
/// at a glance without walking every edge by hand.
pub(super) fn dispatch_edge_type_summary(sink: &ConsoleSink) {
    use gos_protocol::RuntimeEdgeType;
    const PAGE: usize = 8;
    let mut items = [GraphEdgeSummary::EMPTY; PAGE];
    let mut offset = 0usize;

    let mut n_call = 0usize;
    let mut n_spawn = 0usize;
    let mut n_depend = 0usize;
    let mut n_signal = 0usize;
    let mut n_return = 0usize;
    let mut n_mount = 0usize;
    let mut n_sync = 0usize;
    let mut n_stream = 0usize;
    let mut n_use = 0usize;
    let mut n_link = 0usize;

    loop {
        let (total, returned) = gos_runtime::edge_page::<PAGE>(offset, &mut items);
        for item in items.iter().take(returned) {
            match item.edge_type {
                RuntimeEdgeType::Call => n_call += 1,
                RuntimeEdgeType::Spawn => n_spawn += 1,
                RuntimeEdgeType::Depend => n_depend += 1,
                RuntimeEdgeType::Signal => n_signal += 1,
                RuntimeEdgeType::Return => n_return += 1,
                RuntimeEdgeType::Mount => n_mount += 1,
                RuntimeEdgeType::Sync => n_sync += 1,
                RuntimeEdgeType::Stream => n_stream += 1,
                RuntimeEdgeType::Use => n_use += 1,
                RuntimeEdgeType::Link => n_link += 1,
            }
        }
        offset += returned;
        if returned == 0 || offset >= total {
            break;
        }
    }

    set_color(sink, 11, 0);
    print_str(sink, " edge type summary\n");
    set_color(sink, 7, 0);

    let total_edges =
        n_call + n_spawn + n_depend + n_signal + n_return + n_mount + n_sync + n_stream + n_use + n_link;
    if total_edges == 0 {
        set_color(sink, 8, 0);
        print_str(sink, "  (no edges)\n");
        set_color(sink, 7, 0);
        return;
    }

    macro_rules! print_edge_count {
        ($label:expr, $count:expr, $fg:expr) => {
            if $count > 0 {
                set_color(sink, $fg, 0);
                print_str(sink, "  ");
                print_str(sink, $label);
                print_str(sink, ": ");
                print_num_inline(sink, $count);
                print_str(sink, "\n");
            }
        };
    }
    print_edge_count!("call", n_call, 14);
    print_edge_count!("spawn", n_spawn, 7);
    print_edge_count!("depend", n_depend, 10);
    print_edge_count!("signal", n_signal, 11);
    print_edge_count!("return", n_return, 7);
    print_edge_count!("mount", n_mount, 13);
    print_edge_count!("sync", n_sync, 7);
    print_edge_count!("stream", n_stream, 7);
    print_edge_count!("use", n_use, 13);
    print_edge_count!("link", n_link, 8);
    set_color(sink, 7, 0);
    print_str(sink, "  total: ");
    print_num_inline(sink, total_edges);
    print_str(sink, "\n");
}

/// `graph diff` — structural topology changelog since pinned epoch.
///
/// Like `git log` for the kernel graph: shows every node/edge add or remove
/// recorded in the diff ring, color-coded green (+) / red (-) like a diff.
///
/// - `graph diff`        → show all mutations since the pinned epoch (or boot if never pinned)
/// - `graph diff pin`    → pin the current epoch as the diff baseline
/// - `graph diff reset`  → reset baseline to 0 (show all since boot)
pub(super) fn dispatch_graph_diff(sink: &ConsoleSink, since_epoch: u64) {
    use gos_protocol::GraphDiffEntry;
    const PAGE: usize = 16;
    let mut entries = [GraphDiffEntry::EMPTY; PAGE];
    let (total, filled) = gos_runtime::graph_diff_since::<PAGE>(since_epoch, &mut entries);
    let current_epoch = gos_runtime::graph_epoch();

    set_color(sink, 11, 0);
    print_str(sink, " graph diff");
    set_color(sink, 8, 0);
    print_str(sink, " (epoch ");
    print_num_inline(sink, since_epoch as usize);
    print_str(sink, " -> ");
    print_num_inline(sink, current_epoch as usize);
    print_str(sink, ")\n");
    set_color(sink, 7, 0);

    for entry in entries.iter().take(filled) {
        let (prefix, fg) = match entry.kind {
            GraphDiffKind::NodeAdded  | GraphDiffKind::EdgeAdded  => ("+", 10u8),
            GraphDiffKind::NodeRemoved | GraphDiffKind::EdgeRemoved => ("-", 12u8),
            GraphDiffKind::NodeCheckpoint => ("·", 14u8),
        };
        let kind_label = match entry.kind {
            GraphDiffKind::NodeAdded      => "node+ ",
            GraphDiffKind::NodeRemoved    => "node- ",
            GraphDiffKind::EdgeAdded      => "edge+ ",
            GraphDiffKind::EdgeRemoved    => "edge- ",
            GraphDiffKind::NodeCheckpoint => "ckpt  ",
        };
        set_color(sink, fg, 0);
        print_str(sink, " ");
        print_str(sink, prefix);
        print_str(sink, " [");
        print_str(sink, kind_label);
        print_str(sink, "] ");
        let mut vec_buf = LineBuf::<20>::new();
        vec_buf.push_vector(entry.from_vector);
        print_str(sink, core::str::from_utf8(vec_buf.as_slice()).unwrap_or("?"));
        if entry.kind.is_node() {
            set_color(sink, 8, 0);
            print_str(sink, "  ");
            print_str(sink, entry.label_str());
        } else {
            set_color(sink, 8, 0);
            print_str(sink, " -[");
            set_color(sink, fg, 0);
            print_str(sink, entry.label_str());
            set_color(sink, 8, 0);
            print_str(sink, "]-> ");
            set_color(sink, 7, 0);
            let mut to_buf = LineBuf::<20>::new();
            to_buf.push_vector(entry.to_vector);
            print_str(sink, core::str::from_utf8(to_buf.as_slice()).unwrap_or("?"));
        }
        set_color(sink, 8, 0);
        print_str(sink, "  @epoch ");
        print_num_inline(sink, entry.epoch as usize);
        print_str(sink, "\n");
        set_color(sink, 7, 0);
    }

    if filled == 0 {
        set_color(sink, 8, 0);
        print_str(sink, "  (no changes since epoch ");
        print_num_inline(sink, since_epoch as usize);
        print_str(sink, ")\n");
        set_color(sink, 7, 0);
    } else if total > filled {
        set_color(sink, 8, 0);
        print_str(sink, "  ... ");
        print_num_inline(sink, total - filled);
        print_str(sink, " more (ring capped at ");
        print_num_inline(sink, PAGE);
        print_str(sink, " per page)\n");
        set_color(sink, 7, 0);
    }

    set_color(sink, 8, 0);
    print_str(sink, "  total: ");
    print_num_inline(sink, total);
    print_str(sink, " change(s)");
    if total > 0 {
        print_str(sink, "  |  use 'graph diff pin' to update baseline\n");
    } else {
        print_str(sink, "\n");
    }
    set_color(sink, 7, 0);
}

/// Show a ps-style table of all live graph nodes with their cumulative signal
/// counts and outbound edge counts — analogous to `ps aux` on Linux.
pub(super) fn dispatch_proc_list(sink: &ConsoleSink) {
    use gos_protocol::NodeProcSummary;
    const PAGE: usize = 32;
    let mut summaries = [NodeProcSummary::EMPTY; PAGE];
    let (total, filled) = gos_runtime::proc_page::<PAGE>(0, &mut summaries);

    set_color(sink, 11, 0);
    print_str(sink, " proc");
    set_color(sink, 8, 0);
    print_str(sink, "  vector              sig    out  state       plugin/key\n");
    set_color(sink, 7, 0);

    for summary in summaries.iter().take(filled) {
        let fg: u8 = match summary.lifecycle {
            gos_protocol::NodeLifecycle::Running    => 10,
            gos_protocol::NodeLifecycle::Faulted    => 12,
            gos_protocol::NodeLifecycle::Suspended  => 14,
            _                                       => 7,
        };
        set_color(sink, fg, 0);
        print_str(sink, "  ");
        let mut vec_buf = LineBuf::<20>::new();
        vec_buf.push_vector(summary.vector);
        let vec_str = core::str::from_utf8(vec_buf.as_slice()).unwrap_or("?");
        print_str(sink, vec_str);
        // pad to 20 chars
        let pad = 20usize.saturating_sub(vec_str.len());
        for _ in 0..pad { print_str(sink, " "); }
        set_color(sink, 11, 0);
        print_num_right4(sink, summary.signal_count as usize);
        set_color(sink, 8, 0);
        print_str(sink, "  ");
        print_num_right4(sink, summary.edge_out_count as usize);
        print_str(sink, "  ");
        set_color(sink, fg, 0);
        let state_label = node_lifecycle_label(summary.lifecycle);
        print_str(sink, state_label);
        let state_pad = 12usize.saturating_sub(state_label.len());
        for _ in 0..state_pad { print_str(sink, " "); }
        set_color(sink, 8, 0);
        print_str(sink, summary.plugin_name);
        print_str(sink, "/");
        print_str(sink, summary.local_node_key);
        print_str(sink, "\n");
    }

    if filled == 0 {
        set_color(sink, 8, 0);
        print_str(sink, "  (no nodes registered)\n");
    } else if total > filled {
        set_color(sink, 8, 0);
        print_str(sink, "  ... ");
        print_num_inline(sink, total - filled);
        print_str(sink, " more (page capped at ");
        print_num_inline(sink, PAGE);
        print_str(sink, ")\n");
    }
    set_color(sink, 8, 0);
    print_str(sink, "  total: ");
    print_num_inline(sink, total);
    print_str(sink, " node(s)");
    if total > 0 {
        print_str(sink, "  |  sig = cumulative signal dispatches\n");
    } else {
        print_str(sink, "\n");
    }
    set_color(sink, 7, 0);
}

/// Show a detailed stat block for the single node at `vec` — analogous to
/// `cat /proc/<pid>/status` on Linux.  Shows vector, key, plugin, lifecycle,
/// signal count, and outbound edge count.  Prints an error if the vector is
/// not registered.
pub(super) fn dispatch_node_stat(sink: &ConsoleSink, vec: VectorAddress) {
    set_color(sink, 11, 0);
    print_str(sink, " node stat\n");
    set_color(sink, 7, 0);
    match gos_runtime::proc_stat_for_vector(vec) {
        None => {
            set_color(sink, 12, 0);
            print_str(sink, "  not found: ");
            let mut line = LineBuf::<20>::new();
            line.push_vector(vec);
            print_str(sink, core::str::from_utf8(line.as_slice()).unwrap_or("?"));
            print_str(sink, "\n");
            set_color(sink, 7, 0);
        }
        Some(s) => {
            let fg: u8 = match s.lifecycle {
                gos_protocol::NodeLifecycle::Running   => 10,
                gos_protocol::NodeLifecycle::Faulted   => 12,
                gos_protocol::NodeLifecycle::Suspended => 14,
                _                                      => 7,
            };
            print_str(sink, "  vector:        ");
            let mut vec_line = LineBuf::<20>::new();
            vec_line.push_vector(s.vector);
            set_color(sink, fg, 0);
            print_str(sink, core::str::from_utf8(vec_line.as_slice()).unwrap_or("?"));
            set_color(sink, 7, 0);
            print_str(sink, "\n  key:           ");
            print_str(sink, s.local_node_key);
            print_str(sink, "\n  plugin:        ");
            print_str(sink, s.plugin_name);
            print_str(sink, "\n  lifecycle:     ");
            set_color(sink, fg, 0);
            print_str(sink, node_lifecycle_label(s.lifecycle));
            set_color(sink, 7, 0);
            print_str(sink, "\n  signal_count:  ");
            set_color(sink, 11, 0);
            print_num_inline(sink, s.signal_count as usize);
            set_color(sink, 7, 0);
            print_str(sink, "\n  edge_out:      ");
            print_num_inline(sink, s.edge_out_count as usize);
            print_str(sink, "\n");
        }
    }
}

/// Forcibly fault the node at `vec` — the graph-OS equivalent of `kill -9`.
/// Reports the faulted vector on success (green) or "not found" (red) when the
/// vector is not registered.
pub(super) fn dispatch_node_kill(sink: &ConsoleSink, vec: VectorAddress) {
    let mut vec_line = LineBuf::<20>::new();
    vec_line.push_vector(vec);
    let vec_str = core::str::from_utf8(vec_line.as_slice()).unwrap_or("?");
    match gos_runtime::fault_node(vec) {
        Ok(()) => {
            set_color(sink, 10, 0);
            print_str(sink, " kill: node faulted\n");
            set_color(sink, 7, 0);
            print_str(sink, "  vector:   ");
            print_str(sink, vec_str);
            print_str(sink, "\n  lifecycle -> Faulted  |  fault queue enqueued\n");
            set_color(sink, 8, 0);
            print_str(sink, "  hint: use `nodes faulted` to list faulted nodes\n");
            set_color(sink, 7, 0);
        }
        Err(_) => {
            set_color(sink, 12, 0);
            print_str(sink, " kill: node not found: ");
            print_str(sink, vec_str);
            print_str(sink, "\n");
            set_color(sink, 7, 0);
        }
    }
}

/// Resume a faulted or suspended node at `vec` — graph-OS equivalent of
/// `systemctl restart`.  Sets the node's lifecycle to `Ready` so it can
/// receive signals again.  Reports success (green) or "not found" (red).
pub(super) fn dispatch_node_resume(sink: &ConsoleSink, vec: VectorAddress) {
    let mut vec_line = LineBuf::<20>::new();
    vec_line.push_vector(vec);
    let vec_str = core::str::from_utf8(vec_line.as_slice()).unwrap_or("?");
    match gos_runtime::resume_node(vec) {
        Ok(()) => {
            set_color(sink, 10, 0);
            print_str(sink, " resume: node ready\n");
            set_color(sink, 7, 0);
            print_str(sink, "  vector:   ");
            print_str(sink, vec_str);
            print_str(sink, "\n  lifecycle -> Ready  |  node may receive signals\n");
            set_color(sink, 8, 0);
            print_str(sink, "  hint: use `proc` to verify new lifecycle state\n");
            set_color(sink, 7, 0);
        }
        Err(_) => {
            set_color(sink, 12, 0);
            print_str(sink, " resume: node not found: ");
            print_str(sink, vec_str);
            print_str(sink, "\n");
            set_color(sink, 7, 0);
        }
    }
}

/// `node info <vec>` — comprehensive single-node status view.
///
/// The graph-OS analogue of `systemctl status <unit>`: shows a node's
/// identity (vector, key, plugin), lifecycle, cumulative signal count, and
/// a full inline listing of every edge that touches this node — both
/// outbound (this node as source) and inbound (this node as target).
///
/// This is the single-pane-of-glass command: `stat` + `edges` for one node.
pub(super) fn dispatch_node_info(sink: &ConsoleSink, vec: VectorAddress) {
    use gos_protocol::GraphEdgeSummary;

    let mut vec_line = LineBuf::<20>::new();
    vec_line.push_vector(vec);
    let vec_str = core::str::from_utf8(vec_line.as_slice()).unwrap_or("?");

    set_color(sink, 11, 0);
    print_str(sink, " node info\n");
    set_color(sink, 7, 0);

    match gos_runtime::proc_stat_for_vector(vec) {
        None => {
            set_color(sink, 12, 0);
            print_str(sink, "  not found: ");
            print_str(sink, vec_str);
            print_str(sink, "\n");
            set_color(sink, 7, 0);
            return;
        }
        Some(s) => {
            let fg: u8 = match s.lifecycle {
                gos_protocol::NodeLifecycle::Running   => 10,
                gos_protocol::NodeLifecycle::Faulted   => 12,
                gos_protocol::NodeLifecycle::Suspended => 14,
                _                                      => 7,
            };
            print_str(sink, "  vector:        ");
            set_color(sink, fg, 0);
            print_str(sink, vec_str);
            set_color(sink, 7, 0);
            print_str(sink, "\n  key:           ");
            print_str(sink, s.local_node_key);
            print_str(sink, "\n  plugin:        ");
            print_str(sink, s.plugin_name);
            print_str(sink, "\n  lifecycle:     ");
            set_color(sink, fg, 0);
            print_str(sink, node_lifecycle_label(s.lifecycle));
            set_color(sink, 7, 0);
            print_str(sink, "\n  signal_count:  ");
            set_color(sink, 11, 0);
            print_num_inline(sink, s.signal_count as usize);
            set_color(sink, 7, 0);
            print_str(sink, "\n  edge_out:      ");
            print_num_inline(sink, s.edge_out_count as usize);
            print_str(sink, "\n");
        }
    }

    // Edge listing — all edges touching this node.
    const EDGE_PAGE: usize = 16;
    let mut edges = [GraphEdgeSummary::EMPTY; EDGE_PAGE];
    match gos_runtime::edge_page_for_node(vec, 0, &mut edges) {
        Err(_) => {
            set_color(sink, 8, 0);
            print_str(sink, "  edges:         (unavailable)\n");
            set_color(sink, 7, 0);
        }
        Ok((total, returned)) => {
            print_str(sink, "  edges (");
            print_num_inline(sink, total);
            print_str(sink, "):\n");
            if returned == 0 {
                set_color(sink, 8, 0);
                print_str(sink, "    (none)\n");
                set_color(sink, 7, 0);
            } else {
                for edge in edges.iter().take(returned) {
                    let is_out = edge.from_vector == vec;
                    let (dir_label, fg): (&str, u8) = if is_out {
                        ("out", 10)
                    } else {
                        ("in ", 13)
                    };
                    set_color(sink, fg, 0);
                    print_str(sink, "    ");
                    print_str(sink, dir_label);
                    set_color(sink, 8, 0);
                    print_str(sink, "  ");
                    if !is_out {
                        let mut from_buf = LineBuf::<20>::new();
                        from_buf.push_vector(edge.from_vector);
                        set_color(sink, 7, 0);
                        print_str(sink, core::str::from_utf8(from_buf.as_slice()).unwrap_or("?"));
                        set_color(sink, 8, 0);
                        print_str(sink, " -[");
                        set_color(sink, fg, 0);
                        print_str(sink, edge_type_label(edge.edge_type));
                        set_color(sink, 8, 0);
                        print_str(sink, "]-> ");
                        set_color(sink, 11, 0);
                        print_str(sink, vec_str);
                    } else {
                        set_color(sink, 11, 0);
                        print_str(sink, vec_str);
                        set_color(sink, 8, 0);
                        print_str(sink, " -[");
                        set_color(sink, fg, 0);
                        print_str(sink, edge_type_label(edge.edge_type));
                        set_color(sink, 8, 0);
                        print_str(sink, "]-> ");
                        set_color(sink, 7, 0);
                        let mut to_buf = LineBuf::<20>::new();
                        to_buf.push_vector(edge.to_vector);
                        print_str(sink, core::str::from_utf8(to_buf.as_slice()).unwrap_or("?"));
                    }
                    if !edge.from_key.is_empty() {
                        set_color(sink, 8, 0);
                        print_str(sink, "  ");
                        print_str(sink, edge.from_key);
                    }
                    print_str(sink, "\n");
                    set_color(sink, 7, 0);
                }
                if total > returned {
                    set_color(sink, 8, 0);
                    print_str(sink, "    ... ");
                    print_num_inline(sink, total - returned);
                    print_str(sink, " more edges\n");
                    set_color(sink, 7, 0);
                }
            }
        }
    }
    set_color(sink, 8, 0);
    print_str(sink, "  hint: stat <vec> for counters | edges <type> for type filter\n");
    set_color(sink, 7, 0);
}

/// `node trace <vec>` / `ntrace <vec>` — per-node signal dispatch history.
///
/// Analogous to `strace -p <pid>`: shows the most recent signals dispatched
/// to a single node, most recent first.  Each row: seq | kind | cmd | from.
pub(super) fn dispatch_node_trace(sink: &ConsoleSink, vec: VectorAddress) {
    let mut vec_line = LineBuf::<20>::new();
    vec_line.push_vector(vec);
    let vec_str = core::str::from_utf8(vec_line.as_slice()).unwrap_or("?");

    let mut ring = [gos_protocol::NodeTraceEntry::EMPTY; gos_runtime::MAX_NODE_TRACE];
    match gos_runtime::node_trace_page(vec, &mut ring) {
        Err(_) => {
            set_color(sink, 12, 0);
            print_str(sink, " node not found: ");
            print_str(sink, vec_str);
            print_str(sink, "\n");
            set_color(sink, 7, 0);
            return;
        }
        Ok((total, returned)) => {
            set_color(sink, 11, 0);
            print_str(sink, " node trace  ");
            set_color(sink, 8, 0);
            print_str(sink, vec_str);
            print_str(sink, "  total=");
            set_color(sink, 7, 0);
            print_num_inline(sink, total as usize);
            set_color(sink, 8, 0);
            print_str(sink, "  showing=");
            set_color(sink, 7, 0);
            print_num_inline(sink, returned);
            print_str(sink, "\n");
            set_color(sink, 8, 0);
            print_str(sink, "   seq  kind      cmd  from\n");
            set_color(sink, 7, 0);
            if returned == 0 {
                set_color(sink, 8, 0);
                print_str(sink, "   (no signals dispatched yet)\n");
                set_color(sink, 7, 0);
            }
            for i in 0..returned {
                let e = ring[i];
                if e.kind == 0 { continue; } // EMPTY sentinel
                print_num_right4(sink, e.serial as usize);
                print_str(sink, "  ");
                let (kind_label, kind_color) = signal_kind_entry(e.kind);
                set_color(sink, kind_color, 0);
                print_str(sink, kind_label);
                set_color(sink, 7, 0);
                print_str(sink, "  ");
                if e.cmd != 0 {
                    set_color(sink, 14, 0);
                    print_num_right4(sink, e.cmd as usize);
                    set_color(sink, 7, 0);
                } else {
                    print_str(sink, "   0");
                }
                print_str(sink, "  ");
                if e.from != 0 {
                    let from_vec = VectorAddress::from_u64(e.from);
                    let mut from_buf = LineBuf::<20>::new();
                    from_buf.push_vector(from_vec);
                    set_color(sink, 11, 0);
                    print_str(sink, core::str::from_utf8(from_buf.as_slice()).unwrap_or("?"));
                    set_color(sink, 7, 0);
                } else {
                    set_color(sink, 8, 0);
                    print_str(sink, "kernel");
                    set_color(sink, 7, 0);
                }
                print_str(sink, "\n");
            }
            set_color(sink, 8, 0);
            print_str(sink, "  hint: node info <vec> for static view | proc for all nodes\n");
            set_color(sink, 7, 0);
        }
    }
}

pub(super) fn signal_kind_entry(kind: u8) -> (&'static str, u8) {
    match kind {
        0x01 => ("call    ", 10),
        0x02 => ("spawn   ", 13),
        0x03 => ("irq     ", 9),
        0x04 => ("data    ", 7),
        0x05 => ("control ", 14),
        0xFF => ("term    ", 12),
        _    => ("?       ", 8),
    }
}

/// `node log <vec>` / `nlog <vec>` — per-node lifecycle event log.
///
/// Analogous to `journalctl -u <service>`: shows the most recent lifecycle
/// state transitions for one node, newest first.
/// Each row: tick | lifecycle state label.
pub(super) fn dispatch_node_log(sink: &ConsoleSink, vec: VectorAddress) {
    let mut vec_line = LineBuf::<20>::new();
    vec_line.push_vector(vec);
    let vec_str = core::str::from_utf8(vec_line.as_slice()).unwrap_or("?");

    let mut log = [gos_protocol::NodeLogEntry::EMPTY; gos_runtime::MAX_NODE_LOG];
    match gos_runtime::node_log_page(vec, &mut log) {
        Err(_) => {
            set_color(sink, 12, 0);
            print_str(sink, " node not found: ");
            print_str(sink, vec_str);
            print_str(sink, "\n");
            set_color(sink, 7, 0);
        }
        Ok((total, returned)) => {
            set_color(sink, 11, 0);
            print_str(sink, " node log  ");
            set_color(sink, 8, 0);
            print_str(sink, vec_str);
            print_str(sink, "  total=");
            set_color(sink, 7, 0);
            print_num_inline(sink, total);
            set_color(sink, 8, 0);
            print_str(sink, "  showing=");
            set_color(sink, 7, 0);
            print_num_inline(sink, returned);
            print_str(sink, "\n");
            set_color(sink, 8, 0);
            print_str(sink, "    tick  lifecycle\n");
            set_color(sink, 7, 0);
            if returned == 0 {
                set_color(sink, 8, 0);
                print_str(sink, "   (no lifecycle events recorded yet)\n");
                set_color(sink, 7, 0);
            }
            for i in 0..returned {
                let e = log[i];
                print_num_right4(sink, e.tick as usize);
                print_str(sink, "  ");
                let (label, color) = lifecycle_log_entry(e.lifecycle);
                set_color(sink, color, 0);
                print_str(sink, label);
                set_color(sink, 7, 0);
                print_str(sink, "\n");
            }
            set_color(sink, 8, 0);
            print_str(sink, "  hint: node trace <vec> for signal history | ninfo <vec> for full view\n");
            set_color(sink, 7, 0);
        }
    }
}

/// `node trace clear <vec>` / `ntrace clear <vec>` — clear per-node signal trace ring.
///
/// Analogous to `perf trace --no-inherit` reset or `truncate -s0 /var/log/strace.log`:
/// discards the buffered signal dispatch history for one node.  The cumulative
/// signal_count shown by `proc` is not affected — only the trace ring is cleared.
pub(super) fn dispatch_node_trace_clear(sink: &ConsoleSink, vec: VectorAddress) {
    let mut vec_line = LineBuf::<20>::new();
    vec_line.push_vector(vec);
    let vec_str = core::str::from_utf8(vec_line.as_slice()).unwrap_or("?");

    match gos_runtime::clear_node_trace(vec) {
        Err(_) => {
            set_color(sink, 12, 0);
            print_str(sink, " node not found: ");
            print_str(sink, vec_str);
            print_str(sink, "\n");
            set_color(sink, 7, 0);
        }
        Ok(()) => {
            set_color(sink, 10, 0);
            print_str(sink, " node trace cleared  ");
            set_color(sink, 8, 0);
            print_str(sink, vec_str);
            print_str(sink, "\n");
            set_color(sink, 7, 0);
        }
    }
}

/// `node stat clear <vec>` / `nstat clear <vec>` — reset per-node signal_count to zero.
///
/// Analogous to `perf stat reset` or `echo 0 > /proc/<pid>/clear_refs`:
/// zeroes the cumulative signal dispatch counter shown by `proc` and `stat`.
/// Useful after node recovery or when starting a fresh measurement window.
/// Does not affect the trace ring or lifecycle log.
pub(super) fn dispatch_node_stat_clear(sink: &ConsoleSink, vec: VectorAddress) {
    let mut vec_line = LineBuf::<20>::new();
    vec_line.push_vector(vec);
    let vec_str = core::str::from_utf8(vec_line.as_slice()).unwrap_or("?");

    match gos_runtime::reset_node_stat(vec) {
        Err(_) => {
            set_color(sink, 12, 0);
            print_str(sink, " node not found: ");
            print_str(sink, vec_str);
            print_str(sink, "\n");
            set_color(sink, 7, 0);
        }
        Ok(()) => {
            set_color(sink, 10, 0);
            print_str(sink, " node stat cleared  ");
            set_color(sink, 8, 0);
            print_str(sink, vec_str);
            print_str(sink, "\n");
            set_color(sink, 7, 0);
            print_str(sink, "  signal_count -> 0  (trace ring and log unaffected)\n");
        }
    }
}

/// V2.51: `node checkpoint <vec>` / `ncp <vec>` / `checkpoint <vec>` —
/// snapshot current node state into the structural diff ring.
///
/// Analogous to `perf record --event=mark` or `gdb checkpoint`: records the
/// node's vector address, key, signal_count, lifecycle, and edge_out_count as a
/// `GraphDiffKind::NodeCheckpoint` entry in the diff ring.  Graph epoch is NOT
/// bumped — only the diff ring is touched.  The captured state is displayed
/// immediately; `graph diff` will show it tagged as `[ckpt]`.
pub(super) fn dispatch_node_checkpoint(sink: &ConsoleSink, vec: VectorAddress) {
    let mut vec_line = LineBuf::<20>::new();
    vec_line.push_vector(vec);
    let vec_str = core::str::from_utf8(vec_line.as_slice()).unwrap_or("?");

    match gos_runtime::node_checkpoint(vec) {
        Err(_) => {
            set_color(sink, 12, 0);
            print_str(sink, " node not found: ");
            print_str(sink, vec_str);
            print_str(sink, "\n");
            set_color(sink, 7, 0);
        }
        Ok(s) => {
            let fg: u8 = match s.lifecycle {
                gos_protocol::NodeLifecycle::Running   => 10,
                gos_protocol::NodeLifecycle::Faulted   => 12,
                gos_protocol::NodeLifecycle::Suspended => 14,
                _                                      => 7,
            };
            set_color(sink, 11, 0);
            print_str(sink, " node checkpoint  ");
            set_color(sink, 8, 0);
            print_str(sink, vec_str);
            print_str(sink, "\n");
            set_color(sink, 7, 0);
            print_str(sink, "  key:          ");
            print_str(sink, s.local_node_key);
            print_str(sink, "\n  lifecycle:     ");
            set_color(sink, fg, 0);
            print_str(sink, node_lifecycle_label(s.lifecycle));
            set_color(sink, 7, 0);
            print_str(sink, "\n  signal_count:  ");
            set_color(sink, 11, 0);
            print_num_inline(sink, s.signal_count as usize);
            set_color(sink, 7, 0);
            print_str(sink, "\n  edge_out:      ");
            print_num_inline(sink, s.edge_out_count as usize);
            set_color(sink, 8, 0);
            print_str(sink, "\n  → recorded in diff ring as [ckpt]  (graph diff to view)\n");
            set_color(sink, 7, 0);
        }
    }
}

/// V2.55: `node attr set <vec> <hex>` / `nattr set <vec> <hex>` — store a u32 attribute on a node.
///
/// Stores an arbitrary u32 scalar (palette color, flag, counter) keyed by the node's
/// NodeId.  Analogous to `xattr -w` on macOS or `setfattr` on Linux: attaches metadata
/// to a graph node without touching the node's structural state or epoch.
pub(super) fn dispatch_node_attr_set(sink: &ConsoleSink, vec: VectorAddress, val: u32) {
    let mut vec_line = LineBuf::<20>::new();
    vec_line.push_vector(vec);
    let vec_str = core::str::from_utf8(vec_line.as_slice()).unwrap_or("?");

    match gos_runtime::node_attr_set(vec, val) {
        Err(gos_runtime::RuntimeError::NodeNotFound) => {
            set_color(sink, 12, 0);
            print_str(sink, " node not found: ");
            print_str(sink, vec_str);
            print_str(sink, "\n");
            set_color(sink, 7, 0);
        }
        Err(_) => {
            set_color(sink, 12, 0);
            print_str(sink, " node attr table full (max ");
            print_num_inline(sink, gos_runtime::MAX_NODE_PROPS_U32);
            print_str(sink, " entries)\n");
            set_color(sink, 7, 0);
        }
        Ok(()) => {
            set_color(sink, 11, 0);
            print_str(sink, " node attr set  ");
            set_color(sink, 8, 0);
            print_str(sink, vec_str);
            set_color(sink, 7, 0);
            print_str(sink, "  =  0x");
            print_hex32_inline(sink, val);
            print_str(sink, "\n");
        }
    }
}

/// V2.55: `node attr get <vec>` / `nattr get <vec>` — read the u32 attribute of a node.
///
/// Reads the u32 attribute stored on the node at `vec`.  Returns `none` when no
/// attribute has been set.  Useful for inspecting palette colors, flags, or other
/// graph-native scalar data attached to nodes.
pub(super) fn dispatch_node_attr_get(sink: &ConsoleSink, vec: VectorAddress) {
    let mut vec_line = LineBuf::<20>::new();
    vec_line.push_vector(vec);
    let vec_str = core::str::from_utf8(vec_line.as_slice()).unwrap_or("?");

    match gos_runtime::node_attr_get(vec) {
        None => {
            set_color(sink, 8, 0);
            print_str(sink, " node attr  ");
            print_str(sink, vec_str);
            print_str(sink, "  none\n");
            set_color(sink, 7, 0);
        }
        Some(val) => {
            set_color(sink, 10, 0);
            print_str(sink, " node attr  ");
            set_color(sink, 8, 0);
            print_str(sink, vec_str);
            set_color(sink, 7, 0);
            print_str(sink, "  =  0x");
            print_hex32_inline(sink, val);
            print_str(sink, "\n");
        }
    }
}

/// V2.58: `node attr list` / `nattr list` — show all nodes with a u32 attribute set.
///
/// Prints a table of (VectorAddress, hex value) for every occupied slot in
/// node_props_u32, plus a slot-usage footer.  Useful for palette/flag audits.
pub(super) fn dispatch_node_attr_list(sink: &ConsoleSink) {
    let mut vecs = [VectorAddress::new(0, 0, 0, 0); gos_runtime::MAX_NODE_PROPS_U32];
    let mut vals = [0u32; gos_runtime::MAX_NODE_PROPS_U32];
    let count = gos_runtime::node_attr_list(&mut vecs, &mut vals);

    set_color(sink, 11, 0);
    print_str(sink, " node attr list\n");
    set_color(sink, 7, 0);

    if count == 0 {
        set_color(sink, 8, 0);
        print_str(sink, "  (no u32 attributes set)\n");
        set_color(sink, 7, 0);
    } else {
        let mut i = 0usize;
        while i < count {
            let mut vec_line = LineBuf::<20>::new();
            vec_line.push_vector(vecs[i]);
            let vec_str = core::str::from_utf8(vec_line.as_slice()).unwrap_or("?");
            set_color(sink, 10, 0);
            print_str(sink, "  ");
            print_str(sink, vec_str);
            set_color(sink, 7, 0);
            print_str(sink, "  0x");
            print_hex32_inline(sink, vals[i]);
            print_str(sink, "\n");
            i += 1;
        }
    }

    // Slot-usage footer.
    set_color(sink, 8, 0);
    print_str(sink, "  ");
    print_num_inline(sink, count);
    print_str(sink, " / ");
    print_num_inline(sink, gos_runtime::MAX_NODE_PROPS_U32);
    print_str(sink, " slots used\n");
    set_color(sink, 7, 0);
}

/// V2.60: `node attr list u8` / `nattr list u8` — show all nodes with a u8 attribute set.
///
/// Prints a table of (VectorAddress, decimal val) for every occupied slot in
/// node_props_u8, plus a slot-usage footer.  Useful for theme and signal-val audits.
pub(super) fn dispatch_node_attr_list_u8(sink: &ConsoleSink) {
    let mut vecs = [VectorAddress::new(0, 0, 0, 0); gos_runtime::MAX_NODE_PROPS_U8];
    let mut vals = [0u8; gos_runtime::MAX_NODE_PROPS_U8];
    let count = gos_runtime::node_attr_list_u8(&mut vecs, &mut vals);

    set_color(sink, 11, 0);
    print_str(sink, " node attr list u8\n");
    set_color(sink, 7, 0);

    if count == 0 {
        set_color(sink, 8, 0);
        print_str(sink, "  (no u8 attributes set)\n");
        set_color(sink, 7, 0);
    } else {
        let mut i = 0usize;
        while i < count {
            let mut vec_line = LineBuf::<20>::new();
            vec_line.push_vector(vecs[i]);
            let vec_str = core::str::from_utf8(vec_line.as_slice()).unwrap_or("?");
            set_color(sink, 10, 0);
            print_str(sink, "  ");
            print_str(sink, vec_str);
            set_color(sink, 7, 0);
            print_str(sink, "  val=");
            print_num_inline(sink, vals[i] as usize);
            print_str(sink, "\n");
            i += 1;
        }
    }

    set_color(sink, 8, 0);
    print_str(sink, "  ");
    print_num_inline(sink, count);
    print_str(sink, " / ");
    print_num_inline(sink, gos_runtime::MAX_NODE_PROPS_U8);
    print_str(sink, " slots used\n");
    set_color(sink, 7, 0);
}

/// `watch` / `graph watch` / `watch proc` / `watch nodes` — enter live proc watch mode.
///
/// Sets WATCH_PROC_MODE = 1 so the heartbeat repaints the VECTOR DECK panel with a
/// live proc table on every tick (like `watch -n1 proc`).  Any key press exits watch mode.
pub(super) fn dispatch_watch_proc(sink: &ConsoleSink) {
    WATCH_PROC_MODE.store(1, Ordering::SeqCst);
    set_color(sink, 11, 0);
    print_str(sink, " watch proc  (live view in VECTOR DECK — press any key to stop)\n");
    set_color(sink, 7, 0);
}

/// `watch stop` / `watch exit` — exit live proc watch mode explicitly.
pub(super) fn dispatch_watch_stop(sink: &ConsoleSink) {
    WATCH_PROC_MODE.store(0, Ordering::SeqCst);
    set_color(sink, 8, 0);
    print_str(sink, " watch stopped\n");
    set_color(sink, 7, 0);
}

/// `node log clear <vec>` / `nlog clear <vec>` — clear per-node lifecycle event log.
///
/// Analogous to `journalctl --vacuum-time` or `truncate -s0 /var/log/…`:
/// discards the stored lifecycle history for one node.  Useful after node
/// recovery to obtain a clean-slate log for subsequent monitoring.
pub(super) fn dispatch_node_log_clear(sink: &ConsoleSink, vec: VectorAddress) {
    let mut vec_line = LineBuf::<20>::new();
    vec_line.push_vector(vec);
    let vec_str = core::str::from_utf8(vec_line.as_slice()).unwrap_or("?");

    match gos_runtime::clear_node_log(vec) {
        Err(_) => {
            set_color(sink, 12, 0);
            print_str(sink, " node not found: ");
            print_str(sink, vec_str);
            print_str(sink, "\n");
            set_color(sink, 7, 0);
        }
        Ok(()) => {
            set_color(sink, 10, 0);
            print_str(sink, " node log cleared  ");
            set_color(sink, 8, 0);
            print_str(sink, vec_str);
            print_str(sink, "\n");
            set_color(sink, 7, 0);
        }
    }
}

pub(super) fn lifecycle_log_entry(lc: u8) -> (&'static str, u8) {
    use gos_protocol::NodeLifecycle;
    match lc {
        x if x == NodeLifecycle::Discovered  as u8 => ("Discovered ", 8),
        x if x == NodeLifecycle::Loaded      as u8 => ("Loaded     ", 7),
        x if x == NodeLifecycle::Registered  as u8 => ("Registered ", 10),
        x if x == NodeLifecycle::Allocated   as u8 => ("Allocated  ", 9),
        x if x == NodeLifecycle::Ready       as u8 => ("Ready      ", 10),
        x if x == NodeLifecycle::Running     as u8 => ("Running    ", 14),
        x if x == NodeLifecycle::Waiting     as u8 => ("Waiting    ", 13),
        x if x == NodeLifecycle::Suspended   as u8 => ("Suspended  ", 11),
        x if x == NodeLifecycle::Terminated  as u8 => ("Terminated ", 8),
        x if x == NodeLifecycle::Faulted     as u8 => ("Faulted    ", 12),
        _                                          => ("?          ", 8),
    }
}

/// `graph topo` — hierarchical L4-domain topology view.
///
/// Analogous to `ip route show` / `lshw -short`: reveals how live nodes are
/// distributed across the l4 domain layer of the vector address space.
///
/// - `graph topo`      → count per l4 domain (overview, like `ip route`)
/// - `graph topo <L4>` → list all nodes in that domain (like `ip link show`)
pub(super) fn dispatch_graph_topo(sink: &ConsoleSink, l4_filter: Option<u8>) {
    use gos_protocol::GraphNodeSummary;

    if let Some(l4) = l4_filter {
        // Filtered detail view for a specific l4 domain.
        const PAGE: usize = 16;
        let mut items = [GraphNodeSummary::EMPTY; PAGE];
        let mut offset = 0usize;
        let mut printed = 0usize;

        set_color(sink, 11, 0);
        print_str(sink, " graph topology  l4=");
        print_num_inline(sink, l4 as usize);
        print_str(sink, "\n");
        set_color(sink, 7, 0);

        loop {
            let (total, returned) = gos_runtime::node_page_l4::<PAGE>(l4, offset, &mut items);
            for item in items.iter().take(returned) {
                let fg: u8 = match item.lifecycle {
                    gos_protocol::NodeLifecycle::Ready | gos_protocol::NodeLifecycle::Running => 10,
                    gos_protocol::NodeLifecycle::Faulted => 12,
                    gos_protocol::NodeLifecycle::Waiting | gos_protocol::NodeLifecycle::Suspended => 14,
                    _ => 7,
                };
                set_color(sink, fg, 0);
                print_str(sink, "  ");
                let mut vec_buf = LineBuf::<20>::new();
                vec_buf.push_vector(item.vector);
                let vec_str = core::str::from_utf8(vec_buf.as_slice()).unwrap_or("?");
                print_str(sink, vec_str);
                let pad = 16usize.saturating_sub(vec_str.len());
                for _ in 0..pad { print_str(sink, " "); }
                set_color(sink, 8, 0);
                print_str(sink, lifecycle_label(item.lifecycle));
                print_str(sink, "  ");
                set_color(sink, 7, 0);
                print_str(sink, item.plugin_name);
                print_str(sink, "/");
                print_str(sink, item.local_node_key);
                print_str(sink, "\n");
                printed += 1;
            }
            offset += returned;
            if returned == 0 || offset >= total { break; }
        }

        if printed == 0 {
            set_color(sink, 8, 0);
            print_str(sink, "  (no nodes in l4=");
            print_num_inline(sink, l4 as usize);
            print_str(sink, ")\n");
        }
        set_color(sink, 8, 0);
        print_str(sink, "  total: ");
        print_num_inline(sink, gos_runtime::node_count_for_l4(l4));
        print_str(sink, " node(s) in l4=");
        print_num_inline(sink, l4 as usize);
        print_str(sink, "\n");
        set_color(sink, 7, 0);
    } else {
        // Overview: bucket all live nodes by l4 domain.
        set_color(sink, 11, 0);
        print_str(sink, " graph topology\n");
        set_color(sink, 7, 0);

        const MAX_DOMAINS: usize = 64;
        let mut domain_l4s    = [0u8;    MAX_DOMAINS];
        let mut domain_counts = [0usize; MAX_DOMAINS];
        let mut num_domains   = 0usize;
        let mut grand_total   = 0usize;

        const SCAN: usize = 16;
        let mut scan_items = [GraphNodeSummary::EMPTY; SCAN];
        let mut scan_off   = 0usize;
        loop {
            let (total, returned) = gos_runtime::node_page::<SCAN>(scan_off, &mut scan_items);
            for item in scan_items.iter().take(returned) {
                let l4 = item.vector.l4;
                let mut found = false;
                for d in 0..num_domains {
                    if domain_l4s[d] == l4 {
                        domain_counts[d] += 1;
                        found = true;
                        break;
                    }
                }
                if !found && num_domains < MAX_DOMAINS {
                    domain_l4s[num_domains] = l4;
                    domain_counts[num_domains] = 1;
                    num_domains += 1;
                }
                grand_total += 1;
            }
            scan_off += returned;
            if returned == 0 || scan_off >= total { break; }
        }

        // Insertion-sort domain_l4s/domain_counts by l4 value for stable output.
        let mut i = 1usize;
        while i < num_domains {
            let key_l4  = domain_l4s[i];
            let key_cnt = domain_counts[i];
            let mut j = i;
            while j > 0 && domain_l4s[j - 1] > key_l4 {
                domain_l4s[j]    = domain_l4s[j - 1];
                domain_counts[j] = domain_counts[j - 1];
                j -= 1;
            }
            domain_l4s[j]    = key_l4;
            domain_counts[j] = key_cnt;
            i += 1;
        }

        for d in 0..num_domains {
            let l4    = domain_l4s[d];
            let count = domain_counts[d];
            set_color(sink, 11, 0);
            print_str(sink, "  [l4=");
            print_num_inline(sink, l4 as usize);
            print_str(sink, "]");
            // Pad so node counts align at a consistent column.
            let digits = if l4 < 10 { 1usize } else if l4 < 100 { 2 } else { 3 };
            for _ in digits..3 { print_str(sink, " "); }
            set_color(sink, 7, 0);
            print_str(sink, "  ");
            print_num_inline(sink, count);
            print_str(sink, if count == 1 { " node\n" } else { " nodes\n" });
        }

        if num_domains == 0 {
            set_color(sink, 8, 0);
            print_str(sink, "  (no nodes)\n");
        }
        set_color(sink, 8, 0);
        print_str(sink, "  ");
        print_num_inline(sink, num_domains);
        print_str(sink, " domain(s)  |  ");
        print_num_inline(sink, grand_total);
        print_str(sink, " total node(s)");
        if num_domains > 0 {
            print_str(sink, "  |  use 'graph topo <l4>' to list a domain\n");
        } else {
            print_str(sink, "\n");
        }
        set_color(sink, 7, 0);
    }
}

/// Holistic system health report — the GOS equivalent of `systemctl status`
/// combined with `dmesg --level=err,warn`.
///
/// Aggregates node fault counts, diff ring saturation, subscription pairs,
/// runtime preemptions, domain switches, and boot manifest results into a
/// single colour-coded health banner + detail table.
pub(super) fn dispatch_graph_health(sink: &ConsoleSink) {
    let total        = gos_runtime::proc_count();
    let faulted      = gos_runtime::faulted_node_count();
    let epoch        = gos_runtime::graph_epoch();
    let diff_fill    = gos_runtime::diff_ring_fill();
    let diff_tot     = gos_runtime::diff_total();
    let sub_pairs    = gos_runtime::subscribe_pair_count();
    let preempts     = gos_runtime::preempt_count();
    let dom_sw       = gos_runtime::domain_switch_count();
    let rules        = gos_runtime::boot_manifest_rules_checked();
    let healed       = gos_runtime::boot_manifest_edges_healed();
    let edge_count   = gos_runtime::snapshot().edge_count;

    // Health classification: DEGRADED > WARNING > OK
    // DEGRADED: faulted nodes exceed 25 % of total (or any fault when total < 4)
    // WARNING:  any faulted node, or diff ring > 93 % full (>= 120/128)
    let degraded = faulted > 0 && (total < 4 || faulted * 4 >= total);
    let warning  = faulted > 0 || diff_fill >= 120;

    // Banner
    if degraded {
        set_color(sink, 15, 4); // white on red
        print_str(sink, " graph health  DEGRADED                                                     ");
    } else if warning {
        set_color(sink, 0, 14); // black on yellow
        print_str(sink, " graph health  WARNING                                                      ");
    } else {
        set_color(sink, 0, 10); // black on green
        print_str(sink, " graph health  OK                                                           ");
    }
    set_color(sink, 7, 0);
    print_str(sink, "\n");

    // Nodes
    set_color(sink, 11, 0);
    print_str(sink, "  nodes\n");
    set_color(sink, 7, 0);
    print_str(sink, "    total:    ");
    print_num_inline(sink, total);
    print_str(sink, "\n");
    print_str(sink, "    faulted:  ");
    if faulted > 0 { set_color(sink, 12, 0); }
    print_num_inline(sink, faulted);
    if faulted > 0 {
        print_str(sink, "  (!!)");
        set_color(sink, 7, 0);
    }
    print_str(sink, "\n");
    print_str(sink, "    edges:    ");
    print_num_inline(sink, edge_count);
    print_str(sink, "\n");
    print_str(sink, "    subs:     ");
    print_num_inline(sink, sub_pairs);
    print_str(sink, "  subscribe pairs\n");

    // Graph mutation activity
    set_color(sink, 11, 0);
    print_str(sink, "  mutations\n");
    set_color(sink, 7, 0);
    print_str(sink, "    epoch:    ");
    print_num_inline(sink, epoch as usize);
    print_str(sink, "\n");
    print_str(sink, "    total:    ");
    print_num_inline(sink, diff_tot as usize);
    print_str(sink, "  structural diffs ever pushed\n");
    print_str(sink, "    ring:     ");
    if diff_fill >= 120 { set_color(sink, 12, 0); }
    print_num_inline(sink, diff_fill);
    print_str(sink, " / 128");
    if diff_fill >= 120 {
        print_str(sink, "  (near full — oldest entries being overwritten)");
        set_color(sink, 7, 0);
    }
    print_str(sink, "\n");

    // Runtime metrics
    set_color(sink, 11, 0);
    print_str(sink, "  runtime\n");
    set_color(sink, 7, 0);
    print_str(sink, "    preempts: ");
    print_num_inline(sink, preempts as usize);
    print_str(sink, "  scheduler preemptions\n");
    print_str(sink, "    dom-sw:   ");
    print_num_inline(sink, dom_sw as usize);
    print_str(sink, "  l4 domain switches\n");

    // Boot manifest
    set_color(sink, 11, 0);
    print_str(sink, "  boot\n");
    set_color(sink, 7, 0);
    print_str(sink, "    rules:    ");
    print_num_inline(sink, rules);
    print_str(sink, "  manifest rules checked\n");
    print_str(sink, "    healed:   ");
    if healed > 0 { set_color(sink, 14, 0); }
    print_num_inline(sink, healed);
    if healed > 0 {
        print_str(sink, "  edges auto-healed at boot");
        set_color(sink, 7, 0);
    }
    print_str(sink, "\n");

    // Advisory if not OK
    if degraded {
        set_color(sink, 12, 0);
        print_str(sink, "  action: run 'nodes faulted' to inspect faulted nodes\n");
        set_color(sink, 7, 0);
    } else if faulted > 0 {
        set_color(sink, 14, 0);
        print_str(sink, "  hint: run 'nodes faulted' for fault details\n");
        set_color(sink, 7, 0);
    }
}

/// V2.31: `graph path <from> <to>` — BFS shortest-path trace between two nodes.
///
/// Analogous to `traceroute` on Linux / `pathping` on Windows: shows the sequence
/// of graph hops from one node vector to another, following directed edges.
/// Prints each hop's vector and node key so operators can trace data-flow paths
/// through the graph topology at a glance.
pub(super) fn dispatch_graph_path(sink: &ConsoleSink, from: VectorAddress, to: VectorAddress) {
    const MAX_PATH: usize = 32;
    let mut path = [VectorAddress::new(0, 0, 0, 0); MAX_PATH];
    let (filled_path, path_len) = gos_runtime::find_graph_path::<MAX_PATH>(from, to);
    for i in 0..MAX_PATH {
        path[i] = filled_path[i];
    }

    // Header banner
    set_color(sink, 0, 11); // black on cyan
    print_str(sink, " GRAPH PATH ");
    set_color(sink, 11, 0);
    let mut from_buf = LineBuf::<20>::new();
    from_buf.push_vector(from);
    print_str(sink, core::str::from_utf8(from_buf.as_slice()).unwrap_or("?"));
    print_str(sink, " \u{2192} "); // →
    let mut to_buf = LineBuf::<20>::new();
    to_buf.push_vector(to);
    print_str(sink, core::str::from_utf8(to_buf.as_slice()).unwrap_or("?"));
    print_str(sink, "\n");
    set_color(sink, 7, 0);

    if path_len == 0 {
        set_color(sink, 12, 0);
        print_str(sink, "  no path found (nodes unreachable or not registered)\n");
        set_color(sink, 7, 0);
        return;
    }

    // Hop list
    print_str(sink, "\n");
    for i in 0..path_len {
        let vec = path[i];
        // hop number
        print_str(sink, "  hop ");
        if i + 1 < 10 {
            print_str(sink, " ");
        }
        print_num_inline(sink, i + 1);
        print_str(sink, "   ");

        // vector address
        let mut vbuf = LineBuf::<20>::new();
        vbuf.push_vector(vec);
        let vstr = core::str::from_utf8(vbuf.as_slice()).unwrap_or("?");
        print_str(sink, vstr);
        // pad to 12 chars
        let pad = 12usize.saturating_sub(vstr.len());
        for _ in 0..pad {
            print_str(sink, " ");
        }
        print_str(sink, "  ");

        // node key + plugin name
        if let Some(summary) = gos_runtime::node_summary(vec) {
            // colour: first hop and last hop get accent colour
            if i == 0 || i + 1 == path_len {
                set_color(sink, 10, 0); // green = endpoints
            } else {
                set_color(sink, 14, 0); // yellow = intermediate
            }
            print_str(sink, summary.local_node_key);
            set_color(sink, 8, 0);
            print_str(sink, "  (");
            print_str(sink, summary.plugin_name);
            print_str(sink, ")");
            set_color(sink, 7, 0);
        } else {
            set_color(sink, 8, 0);
            print_str(sink, "(unregistered)");
            set_color(sink, 7, 0);
        }
        print_str(sink, "\n");
    }

    // Footer
    print_str(sink, "\n");
    set_color(sink, 11, 0);
    print_num_inline(sink, path_len);
    print_str(sink, " hop");
    if path_len != 1 { print_str(sink, "s"); }
    set_color(sink, 7, 0);
    print_str(sink, "  |  from: ");
    let mut fb2 = LineBuf::<20>::new();
    fb2.push_vector(from);
    print_str(sink, core::str::from_utf8(fb2.as_slice()).unwrap_or("?"));
    print_str(sink, "  |  to: ");
    let mut tb2 = LineBuf::<20>::new();
    tb2.push_vector(to);
    print_str(sink, core::str::from_utf8(tb2.as_slice()).unwrap_or("?"));
    print_str(sink, "\n");
}

/// V2.32: `graph cycles` / `cycles` — directed cycle detection in the live graph.
///
/// Analogous to `tsort` detecting circular dependencies, or `cargo`'s
/// dependency-cycle error: scans every directed edge via iterative 3-color DFS and
/// reports the first back-edge-closed cycle found.  If the graph is acyclic (a DAG)
/// the command confirms this — useful for verifying that plugin dependency graphs,
/// signal routing graphs, and causal chains remain deadlock-free.
///
/// Output shows each node on the cycle path from the entry node back to itself, so
/// operators can see which plugins/nodes form the ring.
pub(super) fn dispatch_graph_cycles(sink: &ConsoleSink) {
    const MAX_CYCLE: usize = 32;
    let (cycle, cycle_len) = gos_runtime::find_graph_cycle::<MAX_CYCLE>();

    set_color(sink, 0, 11); // black on cyan
    print_str(sink, " GRAPH CYCLES ");
    set_color(sink, 7, 0);
    print_str(sink, "\n");

    if cycle_len == 0 {
        set_color(sink, 10, 0);
        print_str(sink, "  no cycles detected");
        set_color(sink, 8, 0);
        print_str(sink, "  (directed acyclic graph)\n");
        set_color(sink, 7, 0);
        return;
    }

    set_color(sink, 12, 0);
    print_str(sink, "  CYCLE DETECTED  ");
    set_color(sink, 8, 0);
    print_num_inline(sink, cycle_len);
    print_str(sink, " nodes\n");
    set_color(sink, 7, 0);
    print_str(sink, "\n");

    for i in 0..cycle_len {
        let vec = cycle[i];
        let is_closing = i + 1 == cycle_len;

        // Indent + hop label
        print_str(sink, "  ");
        if is_closing {
            set_color(sink, 12, 0);
            print_str(sink, "\u{21A9} "); // ↩ (back to cycle start)
        } else {
            set_color(sink, 14, 0);
            print_str(sink, "  ");
        }

        let mut vbuf = LineBuf::<20>::new();
        vbuf.push_vector(vec);
        let vstr = core::str::from_utf8(vbuf.as_slice()).unwrap_or("?");
        set_color(sink, if is_closing { 12 } else { 11 }, 0);
        print_str(sink, vstr);

        // Pad vector to 12 chars
        let pad = 12usize.saturating_sub(vstr.len());
        for _ in 0..pad { print_str(sink, " "); }
        print_str(sink, "  ");

        if let Some(summary) = gos_runtime::node_summary(vec) {
            set_color(sink, if is_closing { 12 } else { 14 }, 0);
            print_str(sink, summary.local_node_key);
            set_color(sink, 8, 0);
            print_str(sink, "  (");
            print_str(sink, summary.plugin_name);
            print_str(sink, ")");
        } else {
            set_color(sink, 8, 0);
            print_str(sink, "(unregistered)");
        }

        if !is_closing && i + 2 < cycle_len {
            // Arrow pointing to next
            set_color(sink, 8, 0);
            print_str(sink, "  \u{2193}"); // ↓
        }

        set_color(sink, 7, 0);
        print_str(sink, "\n");
    }

    print_str(sink, "\n");
    set_color(sink, 12, 0);
    print_num_inline(sink, cycle_len - 1);
    print_str(sink, "-node cycle");
    set_color(sink, 8, 0);
    print_str(sink, "  |  hint: graph path <from> <to> to trace a specific route\n");
    set_color(sink, 7, 0);
}

/// V2.28: `uname` — kernel version and capacity limits.
/// Analogous to `uname -a` + `sysctl kern.*` on Linux/BSD.
/// Shows GOS version, ABI, capacity limits, and queue/ring depths.
pub(super) fn dispatch_uname(sink: &ConsoleSink) {
    let cap = gos_runtime::runtime_capacity();
    let snapshot = gos_runtime::snapshot();
    set_color(sink, 11, 0);
    print_str(sink, " kernel info\n");
    set_color(sink, 7, 0);
    print_str(sink, "  GOS v2.28 (graph-kernel)  abi: ");
    print_num_inline(sink, cap.abi_major as usize);
    print_str(sink, ".");
    print_num_inline(sink, cap.abi_minor as usize);
    print_str(sink, ".");
    print_num_inline(sink, cap.abi_patch as usize);
    print_str(sink, "  protocol: ");
    print_num_inline(sink, cap.protocol_version as usize);
    print_str(sink, "\n  capacity");
    set_color(sink, 11, 0);
    print_str(sink, "\n");
    set_color(sink, 7, 0);
    print_str(sink, "    nodes:          ");
    print_num_inline(sink, snapshot.node_count);
    print_str(sink, " / ");
    print_num_inline(sink, cap.max_nodes);
    print_str(sink, "\n    edges:          ");
    print_num_inline(sink, snapshot.edge_count);
    print_str(sink, " / ");
    print_num_inline(sink, cap.max_edges);
    print_str(sink, "\n    plugins:        ");
    print_num_inline(sink, snapshot.plugin_count);
    print_str(sink, " / ");
    print_num_inline(sink, cap.max_plugins);
    print_str(sink, "\n    ready-queue:    ");
    print_num_inline(sink, cap.max_ready_queue);
    print_str(sink, "  signal-queue: ");
    print_num_inline(sink, cap.max_signal_queue);
    print_str(sink, "  fault-queue: ");
    print_num_inline(sink, cap.max_fault_queue);
    print_str(sink, "\n    diff-ring:      ");
    print_num_inline(sink, cap.max_diff_ring);
    print_str(sink, "  subscribe-pairs: ");
    print_num_inline(sink, cap.max_subscribe_pairs);
    print_str(sink, "\n    node-trace:     ");
    print_num_inline(sink, cap.max_node_trace);
    print_str(sink, " (ring depth per node)");
    print_str(sink, "\n    node-log:       ");
    print_num_inline(sink, cap.max_node_log);
    print_str(sink, " (ring depth per node)");
    print_str(sink, "\n  arch: x86_64  no_std  tick: ");
    print_num_inline(sink, snapshot.tick as usize);
    print_str(sink, "\n");
}

/// Right-align a number in 4 columns (spaces then digits).
pub(super) fn print_num_right4(sink: &ConsoleSink, n: usize) {
    if n >= 1000 {
        print_num_inline(sink, n);
    } else if n >= 100 {
        print_str(sink, " ");
        print_num_inline(sink, n);
    } else if n >= 10 {
        print_str(sink, "  ");
        print_num_inline(sink, n);
    } else {
        print_str(sink, "   ");
        print_num_inline(sink, n);
    }
}

/// List all registered plugins — `lsmod`-style inventory.
/// Shows name, version, load state, and node count per plugin.
pub(super) fn dispatch_plugin_list(sink: &ConsoleSink) {
    use gos_protocol::PluginSummary;
    const PAGE: usize = 32;
    let mut summaries = [PluginSummary::EMPTY; PAGE];
    let (total, filled) = gos_runtime::plugin_page::<PAGE>(0, &mut summaries);

    set_color(sink, 11, 0);
    print_str(sink, " plugins");
    set_color(sink, 8, 0);
    print_str(sink, "  name                 ver   state       nodes\n");
    set_color(sink, 7, 0);

    for summary in summaries.iter().take(filled) {
        let fg: u8 = match summary.state {
            gos_protocol::PluginState::Loaded     => 10,
            gos_protocol::PluginState::Faulted    => 12,
            gos_protocol::PluginState::Discovered => 8,
        };
        set_color(sink, fg, 0);
        print_str(sink, "  ");
        let name = summary.name;
        print_str(sink, name);
        let pad = 22usize.saturating_sub(name.len());
        for _ in 0..pad { print_str(sink, " "); }
        print_num_right4(sink, summary.version as usize);
        print_str(sink, "  ");
        let state_str = summary.state.as_str();
        print_str(sink, state_str);
        let state_pad = 12usize.saturating_sub(state_str.len());
        for _ in 0..state_pad { print_str(sink, " "); }
        print_num_right4(sink, summary.node_count);
        print_str(sink, "\n");
    }

    if filled == 0 {
        set_color(sink, 8, 0);
        print_str(sink, "  (no plugins registered)\n");
    }
    set_color(sink, 8, 0);
    print_str(sink, "  total: ");
    print_num_inline(sink, total);
    print_str(sink, " plugin(s)\n");
    set_color(sink, 7, 0);
}
