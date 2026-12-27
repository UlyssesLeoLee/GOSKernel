//! Everything the shell paints: boot screen, header, side panels, graph views, footer.

use super::*;

pub(super) fn draw_byte(sink: &ConsoleSink, row: usize, col: usize, fg: u8, bg: u8, byte: u8) {
    set_color(sink, fg, bg);
    goto(sink, row, col);
    print_byte(sink, byte);
}

pub(super) fn draw_bytes(sink: &ConsoleSink, row: usize, col: usize, fg: u8, bg: u8, bytes: &[u8]) {
    set_color(sink, fg, bg);
    goto(sink, row, col);
    for byte in bytes {
        print_byte(sink, *byte);
    }
}

pub(super) fn draw_text(sink: &ConsoleSink, row: usize, col: usize, fg: u8, bg: u8, text: &str) {
    set_color(sink, fg, bg);
    goto(sink, row, col);
    print_str(sink, text);
}

pub(super) fn draw_center(sink: &ConsoleSink, row: usize, fg: u8, bg: u8, text: &str) {
    let col = if text.len() >= SCREEN_WIDTH {
        0
    } else {
        (SCREEN_WIDTH - text.len()) / 2
    };
    draw_text(sink, row, col, fg, bg, text);
}

pub(super) fn draw_repeat(sink: &ConsoleSink, row: usize, col: usize, fg: u8, bg: u8, ch: u8, count: usize) {
    set_color(sink, fg, bg);
    goto(sink, row, col);
    for _ in 0..count {
        print_byte(sink, ch);
    }
}

pub(super) fn fill_band(sink: &ConsoleSink, row: usize, left: usize, width: usize, fg: u8, bg: u8) {
    draw_repeat(sink, row, left, fg, bg, b' ', width);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_box(
    sink: &ConsoleSink,
    top: usize,
    left: usize,
    width: usize,
    height: usize,
    title: &str,
    fg: u8,
    bg: u8,
) {
    if width < 2 || height < 2 {
        return;
    }

    draw_byte(sink, top, left, fg, bg, CP437_TL);
    draw_repeat(sink, top, left + 1, fg, bg, CP437_HLINE, width - 2);
    draw_byte(sink, top, left + width - 1, fg, bg, CP437_TR);

    for row in top + 1..top + height - 1 {
        draw_byte(sink, row, left, fg, bg, CP437_VLINE);
        draw_repeat(sink, row, left + 1, fg, bg, b' ', width - 2);
        draw_byte(sink, row, left + width - 1, fg, bg, CP437_VLINE);
    }

    draw_byte(sink, top + height - 1, left, fg, bg, CP437_BL);
    draw_repeat(sink, top + height - 1, left + 1, fg, bg, CP437_HLINE, width - 2);
    draw_byte(sink, top + height - 1, left + width - 1, fg, bg, CP437_BR);

    if !title.is_empty() && width > title.len() + 4 {
        draw_text(sink, top, left + 2, WABI_PAPER, bg, title);
    }
}

pub(super) fn draw_badge(sink: &ConsoleSink, row: usize, col: usize, fg: u8, bg: u8, text: &str) {
    let width = text.len() + 2;
    fill_band(sink, row, col, width, fg, bg);
    draw_text(sink, row, col + 1, fg, bg, text);
}

pub(super) fn draw_runtime_header(sink: &ConsoleSink, state: &ShellState, snapshot: gos_protocol::GraphSnapshot) {
    let phase = (state.sigil_frame as usize) / 2;
    let pulse_col = 38 + ((phase * 2) % 14);
    let mode_label = if state.menu_mode == MENU_MODE_AI_API {
        "api"
    } else {
        graph_mode_label(state.graph_mode)
    };

    fill_band(sink, 0, 0, SCREEN_WIDTH, WABI_INK, WABI_INDIGO);
    fill_band(sink, 1, 0, SCREEN_WIDTH, WABI_INK, WABI_INK);

    draw_badge(sink, 0, 2, WABI_MOON, WABI_TEA, "GOS v0.2");
    draw_text(sink, 0, 14, WABI_PAPER, WABI_INDIGO, "VECTOR MESH TERMINAL");
    draw_repeat(sink, 0, 37, WABI_STONE, WABI_INDIGO, CP437_LIGHT, 18);
    draw_repeat(
        sink,
        0,
        pulse_col,
        if gos_runtime::is_stable() {
            WABI_SAGE
        } else {
            WABI_TEA
        },
        WABI_INDIGO,
        CP437_MEDIUM,
        2,
    );
    draw_text(sink, 0, 58, WABI_STONE, WABI_INDIGO, "mode");
    draw_badge(
        sink,
        0,
        63,
        WABI_MOON,
        if state.menu_mode == MENU_MODE_AI_API {
            WABI_INDIGO
        } else {
            WABI_STONE
        },
        mode_label,
    );
    draw_badge(
        sink,
        0,
        74,
        WABI_MOON,
        if gos_runtime::is_stable() {
            WABI_MOSS
        } else {
            WABI_TEA
        },
        if gos_runtime::is_stable() { "SYNC" } else { "LIVE" },
    );

    draw_text(sink, 1, 2, WABI_STONE, WABI_INK, "mesh");
    let mut mesh = LineBuf::<24>::new();
    mesh.push_byte(b'p');
    mesh.push_dec(snapshot.plugin_count as u64);
    mesh.push_str(" n");
    mesh.push_dec(snapshot.node_count as u64);
    mesh.push_str(" e");
    mesh.push_dec(snapshot.edge_count as u64);
    mesh.push_str(" rq");
    mesh.push_dec(snapshot.ready_queue_len as u64);
    draw_linebuf(sink, 1, 7, WABI_PAPER, WABI_INK, &mesh);

    draw_repeat(sink, 1, 29, WABI_STONE, WABI_INK, CP437_LIGHT, 17);
    draw_repeat(sink, 1, 30 + ((phase * 2) % 12), WABI_TEA, WABI_INK, CP437_MEDIUM, 2);
    draw_byte(sink, 1, 45 + (phase % 3), WABI_STONE, WABI_INK, b'.');

    draw_badge(
        sink,
        1,
        50,
        if state.ai_target == 0 { WABI_STONE } else { WABI_MOON },
        if state.ai_target == 0 {
            WABI_INK
        } else {
            WABI_INDIGO
        },
        "AI",
    );
    draw_badge(
        sink,
        1,
        56,
        if state.cypher_target == 0 { WABI_STONE } else { WABI_MOON },
        if state.cypher_target == 0 {
            WABI_INK
        } else {
            WABI_STONE
        },
        "CY",
    );
    draw_badge(
        sink,
        1,
        62,
        if state.net_target == 0 { WABI_STONE } else { WABI_MOON },
        if state.net_target == 0 {
            WABI_INK
        } else {
            WABI_MOSS
        },
        "NET",
    );
    draw_badge(
        sink,
        1,
        69,
        if state.cuda_target == 0 { WABI_STONE } else { WABI_MOON },
        if state.cuda_target == 0 {
            WABI_INK
        } else {
            WABI_TEA
        },
        "CUDA",
    );
}

pub(super) fn draw_runtime_gap_flux(sink: &ConsoleSink, state: &ShellState) {
    let phase = (state.sigil_frame as usize) / 2;
    clear_rect(sink, 2, 49, 2, 12);
    for idx in 0..12 {
        let row = 2 + idx;
        let fg = match (idx + phase) % 3 {
            0 => WABI_STONE,
            1 => WABI_PAPER,
            _ => WABI_TEA,
        };
        let glyph = match (idx + phase) % 3 {
            0 => CP437_LIGHT,
            1 => CP437_MEDIUM,
            _ => CP437_DARK,
        };
        let col = 49 + ((idx + phase) % 2);
        draw_byte(sink, row, col, fg, WABI_INK, glyph);
        if (idx + phase).is_multiple_of(4) {
            draw_byte(sink, row, 50, WABI_STONE, WABI_INK, b'.');
        }
    }
    draw_byte(sink, 3 + (phase % 8), 50, WABI_PAPER, WABI_INK, b'.');
}

/// Render the VECTOR DECK panel in live proc watch mode (like `htop` or `watch -n1 proc`).
///
/// Shows the top 6 nodes sorted by vector address with cumulative signal count,
/// outbound edge count, and lifecycle state.  Updated on every heartbeat tick while
/// WATCH_PROC_MODE is set, giving a continuously-refreshing view without threads.
pub(super) fn draw_watch_proc_panel(sink: &ConsoleSink, snapshot: gos_protocol::GraphSnapshot) {
    use gos_protocol::NodeProcSummary;
    const WATCH_PAGE: usize = 6;
    let mut summaries = [NodeProcSummary::EMPTY; WATCH_PAGE];
    let (total, filled) = gos_runtime::proc_page::<WATCH_PAGE>(0, &mut summaries);

    draw_box(
        sink,
        COMMAND_DECK_TOP,
        COMMAND_DECK_LEFT,
        COMMAND_DECK_WIDTH,
        COMMAND_DECK_HEIGHT,
        " PROC WATCH ",
        WABI_TEA,
        WABI_INK,
    );

    // Row 3 — status line: tick + nodes + hint
    fill_band(sink, 3, COMMAND_DECK_LEFT + 1, COMMAND_DECK_WIDTH - 2, WABI_INK, WABI_INK);
    draw_text(sink, 3, 4, WABI_STONE, WABI_INK, "tick ");
    draw_usize(sink, 3, 9, WABI_MOON, WABI_INK, snapshot.tick as usize);
    draw_text(sink, 3, 20, WABI_STONE, WABI_INK, "nodes ");
    draw_usize(sink, 3, 26, WABI_PAPER, WABI_INK, total);
    draw_text(sink, 3, 33, WABI_STONE, WABI_INK, "any key stops");

    // Row 4 — column header
    fill_band(sink, 4, COMMAND_DECK_LEFT + 1, COMMAND_DECK_WIDTH - 2, WABI_INK, WABI_INK);
    draw_text(sink, 4, 4, WABI_STONE, WABI_INK, "vector           sig  out  lifecycle");

    // Rows 5-10 — node rows (up to 6)
    for i in 0..WATCH_PAGE {
        let row = 5 + i;
        fill_band(sink, row, COMMAND_DECK_LEFT + 1, COMMAND_DECK_WIDTH - 2, WABI_INK, WABI_INK);
        if i < filled {
            let summary = &summaries[i];
            let fg: u8 = match summary.lifecycle {
                gos_protocol::NodeLifecycle::Running   => WABI_SAGE,
                gos_protocol::NodeLifecycle::Faulted   => 12,
                gos_protocol::NodeLifecycle::Suspended => WABI_TEA,
                _                                      => WABI_STONE,
            };
            set_color(sink, fg, WABI_INK);
            goto(sink, row, 4);
            let mut vec_buf = LineBuf::<16>::new();
            vec_buf.push_vector(summary.vector);
            let vec_str = core::str::from_utf8(vec_buf.as_slice()).unwrap_or("?");
            print_str(sink, vec_str);
            let pad = 16usize.saturating_sub(vec_str.len());
            for _ in 0..pad { print_byte(sink, b' '); }
            set_color(sink, WABI_MOON, WABI_INK);
            print_num_right4(sink, summary.signal_count as usize);
            set_color(sink, WABI_STONE, WABI_INK);
            print_str(sink, " ");
            print_num_right4(sink, summary.edge_out_count as usize);
            set_color(sink, fg, WABI_INK);
            print_str(sink, "  ");
            print_str(sink, node_lifecycle_label(summary.lifecycle));
        } else if i == filled && total > WATCH_PAGE {
            set_color(sink, WABI_STONE, WABI_INK);
            goto(sink, row, 4);
            print_str(sink, "...");
            print_num_inline(sink, total - WATCH_PAGE);
            print_str(sink, " more");
        }
    }
}

pub(super) fn draw_command_deck_panel(
    sink: &ConsoleSink,
    state: &ShellState,
    snapshot: gos_protocol::GraphSnapshot,
) {
    if WATCH_PROC_MODE.load(Ordering::SeqCst) != 0 {
        draw_watch_proc_panel(sink, snapshot);
        return;
    }
    let phase = (state.sigil_frame as usize) / 2;
    draw_box(
        sink,
        COMMAND_DECK_TOP,
        COMMAND_DECK_LEFT,
        COMMAND_DECK_WIDTH,
        COMMAND_DECK_HEIGHT,
        " VECTOR DECK ",
        WABI_PAPER,
        WABI_INK,
    );
    draw_text(sink, 3, 4, WABI_STONE, WABI_INK, "graph-native shell // quiet vector core");
    draw_text(sink, 4, 4, WABI_STONE, WABI_INK, "plugins");
    draw_usize(sink, 4, 12, WABI_MOON, WABI_INK, snapshot.plugin_count);
    draw_text(sink, 4, 18, WABI_STONE, WABI_INK, "nodes");
    draw_usize(sink, 4, 24, WABI_PAPER, WABI_INK, snapshot.node_count);
    draw_text(sink, 4, 30, WABI_STONE, WABI_INK, "edges");
    draw_usize(sink, 4, 36, WABI_TEA, WABI_INK, snapshot.edge_count);

    draw_text(sink, 5, 4, WABI_STONE, WABI_INK, "stability");
    draw_badge(
        sink,
        5,
        14,
        WABI_MOON,
        if gos_runtime::is_stable() {
            WABI_MOSS
        } else {
            WABI_TEA
        },
        if gos_runtime::is_stable() { "locked" } else { "surge" },
    );
    draw_text(sink, 5, 24, WABI_STONE, WABI_INK, "focus");
    draw_badge(
        sink,
        5,
        31,
        WABI_MOON,
        if state.graph_context == GRAPH_CTX_NONE {
            WABI_STONE
        } else {
            WABI_INDIGO
        },
        graph_context_label(state.graph_context),
    );

    draw_text(sink, 6, 4, WABI_STONE, WABI_INK, "rq");
    draw_meter(
        sink,
        6,
        8,
        11,
        (snapshot.ready_queue_len * 2).min(11),
        WABI_PAPER,
        WABI_INK,
    );
    draw_text(sink, 6, 22, WABI_STONE, WABI_INK, "sig");
    draw_meter(
        sink,
        6,
        27,
        11,
        ((snapshot.signal_queue_len + snapshot.control_queue_len) * 2).min(11),
        WABI_TEA,
        WABI_INK,
    );

    draw_text(sink, 7, 4, WABI_STONE, WABI_INK, "quick");
    draw_badge(sink, 7, 10, WABI_MOON, WABI_STONE, "show");
    draw_badge(sink, 7, 17, WABI_MOON, WABI_INDIGO, "node");
    draw_badge(sink, 7, 24, WABI_MOON, WABI_TEA, "edge");
    draw_badge(sink, 7, 31, WABI_MOON, WABI_MOSS, "back");
    draw_badge(sink, 7, 38, WABI_MOON, WABI_STONE, "where");
    draw_badge(sink, 7, 46, WABI_MOON, WABI_STONE, "metrics");

    draw_text(sink, 8, 4, WABI_STONE, WABI_INK, "query");
    draw_text(sink, 8, 11, WABI_PAPER, WABI_INK, "cypher MATCH ...");
    draw_text(sink, 9, 4, WABI_STONE, WABI_INK, "lanes");
    draw_badge(
        sink,
        9,
        11,
        if state.ai_target == 0 { WABI_STONE } else { WABI_MOON },
        if state.ai_target == 0 { WABI_INK } else { WABI_INDIGO },
        "AI",
    );
    draw_badge(
        sink,
        9,
        17,
        if state.cuda_target == 0 { WABI_STONE } else { WABI_MOON },
        if state.cuda_target == 0 { WABI_INK } else { WABI_TEA },
        "CUDA",
    );
    draw_badge(
        sink,
        9,
        25,
        if state.net_target == 0 { WABI_STONE } else { WABI_MOON },
        if state.net_target == 0 { WABI_INK } else { WABI_MOSS },
        "NET",
    );
    draw_text(sink, 9, 32, WABI_STONE, WABI_INK, "ask / submit / probe");

    draw_text(sink, 10, 4, WABI_STONE, WABI_INK, "vector weave");
    draw_repeat(sink, 10, 18, WABI_STONE, WABI_INK, CP437_LIGHT, 22);
    draw_repeat(sink, 10, 18 + ((phase * 2) % 18), WABI_TEA, WABI_INK, CP437_MEDIUM, 2);
    draw_byte(sink, 10, 41, WABI_PAPER, WABI_INK, b'.');
}

pub(super) fn draw_operator_band(
    sink: &ConsoleSink,
    state: &ShellState,
    snapshot: gos_protocol::GraphSnapshot,
) {
    let phase = (state.sigil_frame as usize) / 2;
    fill_band(sink, 12, 2, 47, WABI_INK, WABI_INK);
    fill_band(sink, 13, 2, 47, WABI_INK, WABI_INK);

    draw_text(sink, 12, 4, WABI_STONE, WABI_INK, "operator");
    draw_badge(sink, 12, 13, WABI_MOON, WABI_STONE, "deck");
    draw_badge(
        sink,
        12,
        20,
        if state.ai_target == 0 { WABI_STONE } else { WABI_MOON },
        if state.ai_target == 0 { WABI_INK } else { WABI_INDIGO },
        "ai",
    );
    draw_badge(
        sink,
        12,
        25,
        if state.cuda_target == 0 { WABI_STONE } else { WABI_MOON },
        if state.cuda_target == 0 { WABI_INK } else { WABI_TEA },
        "cu",
    );
    draw_badge(
        sink,
        12,
        30,
        if state.net_target == 0 { WABI_STONE } else { WABI_MOON },
        if state.net_target == 0 { WABI_INK } else { WABI_MOSS },
        "net",
    );
    draw_repeat(sink, 12, 36, WABI_STONE, WABI_INK, CP437_LIGHT, 11);
    draw_repeat(sink, 12, 37 + ((phase * 2) % 7), WABI_PAPER, WABI_INK, CP437_MEDIUM, 2);
    draw_byte(sink, 12, 47, WABI_STONE, WABI_INK, b'.');

    draw_text(sink, 13, 4, WABI_STONE, WABI_INK, "route");
    let mut route = LineBuf::<34>::new();
    route.push_str(graph_mode_label(state.graph_mode));
    route.push_str(" :: ");
    route.push_str(graph_context_label(state.graph_context));
    route.push_str(" :: rq ");
    route.push_dec(snapshot.ready_queue_len as u64);
    route.push_str(" / sg ");
    route.push_dec(snapshot.signal_queue_len as u64);
    if snapshot.control_queue_len > 0 {
        route.push_str("+");
        route.push_dec(snapshot.control_queue_len as u64);
    }
    draw_linebuf(sink, 13, 11, WABI_PAPER, WABI_INK, &route);
}

pub(super) fn draw_ai_panel(sink: &ConsoleSink, state: &ShellState) {
    let snapshot = gos_runtime::snapshot();
    let phase = (state.sigil_frame as usize) / 2;
    draw_box(
        sink,
        AI_PANEL_TOP,
        AI_PANEL_LEFT,
        AI_PANEL_WIDTH,
        AI_PANEL_HEIGHT,
        " AI CONTROL ",
        WABI_PAPER,
        WABI_INK,
    );
    draw_badge(sink, AI_PANEL_TOP + 1, AI_PANEL_LEFT + 2, WABI_MOON, WABI_TEA, "NEURAL");
    draw_repeat(sink, AI_PANEL_TOP + 1, AI_PANEL_LEFT + 12, WABI_STONE, WABI_INK, CP437_LIGHT, 10);
    draw_repeat(
        sink,
        AI_PANEL_TOP + 1,
        AI_PANEL_LEFT + 12 + ((phase * 2) % 8),
        WABI_PAPER,
        WABI_INK,
        CP437_MEDIUM,
        2,
    );
    draw_byte(sink, AI_PANEL_TOP + 1, AI_PANEL_LEFT + 22, WABI_STONE, WABI_INK, b'.');

    draw_text(sink, AI_PANEL_TOP + 2, AI_PANEL_LEFT + 2, WABI_STONE, WABI_INK, "link");
    draw_badge(
        sink,
        AI_PANEL_TOP + 2,
        AI_PANEL_LEFT + 7,
        if state.ai_target == 0 { WABI_STONE } else { WABI_MOON },
        if state.ai_target == 0 { WABI_INK } else { WABI_INDIGO },
        if state.ai_target == 0 { "down" } else { "live" },
    );
    draw_text(sink, AI_PANEL_TOP + 2, AI_PANEL_LEFT + 15, WABI_STONE, WABI_INK, "api");
    draw_badge(
        sink,
        AI_PANEL_TOP + 2,
        AI_PANEL_LEFT + 19,
        if state.api_configured != 0 { WABI_MOON } else { WABI_STONE },
        if state.api_configured != 0 { WABI_TEA } else { WABI_INK },
        if state.api_configured != 0 { "key" } else { "void" },
    );

    draw_text(sink, AI_PANEL_TOP + 3, AI_PANEL_LEFT + 2, WABI_STONE, WABI_INK, "mesh");
    let mut mesh = LineBuf::<16>::new();
    mesh.push_byte(b'p');
    mesh.push_dec(snapshot.plugin_count as u64);
    mesh.push_str(" n");
    mesh.push_dec(snapshot.node_count as u64);
    mesh.push_str(" e");
    mesh.push_dec(snapshot.edge_count as u64);
    draw_linebuf(sink, AI_PANEL_TOP + 3, AI_PANEL_LEFT + 7, WABI_PAPER, WABI_INK, &mesh);

    draw_text(sink, AI_PANEL_TOP + 4, AI_PANEL_LEFT + 2, WABI_STONE, WABI_INK, "rq");
    draw_meter(
        sink,
        AI_PANEL_TOP + 4,
        AI_PANEL_LEFT + 5,
        6,
        (snapshot.ready_queue_len * 2).min(6),
        WABI_PAPER,
        WABI_INK,
    );
    draw_text(sink, AI_PANEL_TOP + 4, AI_PANEL_LEFT + 13, WABI_STONE, WABI_INK, "sg");
    draw_meter(
        sink,
        AI_PANEL_TOP + 4,
        AI_PANEL_LEFT + 16,
        6,
        ((snapshot.signal_queue_len + snapshot.control_queue_len) * 2).min(6),
        WABI_TEA,
        WABI_INK,
    );

    draw_text(sink, AI_PANEL_TOP + 5, AI_PANEL_LEFT + 2, WABI_STONE, WABI_INK, "focus");
    draw_badge(
        sink,
        AI_PANEL_TOP + 5,
        AI_PANEL_LEFT + 8,
        WABI_MOON,
        if state.graph_context == GRAPH_CTX_NONE {
            WABI_STONE
        } else {
            WABI_INDIGO
        },
        graph_context_label(state.graph_context),
    );
    let focus_label = if state.selected_node.is_some() {
        "N"
    } else if state.selected_edge.is_some() {
        "E"
    } else {
        "-"
    };
    draw_badge(sink, AI_PANEL_TOP + 5, AI_PANEL_LEFT + 19, WABI_MOON, WABI_TEA, focus_label);

    draw_text(sink, AI_PANEL_TOP + 6, AI_PANEL_LEFT + 2, WABI_STONE, WABI_INK, "ops");
    draw_badge(sink, AI_PANEL_TOP + 6, AI_PANEL_LEFT + 6, WABI_MOON, WABI_MOSS, "ask");
    draw_badge(
        sink,
        AI_PANEL_TOP + 6,
        AI_PANEL_LEFT + 12,
        if state.cypher_target == 0 { WABI_STONE } else { WABI_MOON },
        if state.cypher_target == 0 { WABI_INK } else { WABI_STONE },
        "cy",
    );
    draw_badge(
        sink,
        AI_PANEL_TOP + 6,
        AI_PANEL_LEFT + 17,
        if state.cuda_target == 0 { WABI_STONE } else { WABI_MOON },
        if state.cuda_target == 0 { WABI_INK } else { WABI_TEA },
        "cu",
    );
    draw_repeat(sink, AI_PANEL_TOP + 6, AI_PANEL_LEFT + 20, WABI_STONE, WABI_INK, CP437_LIGHT, 4);
    draw_repeat(
        sink,
        AI_PANEL_TOP + 6,
        AI_PANEL_LEFT + 20 + (phase % 3),
        WABI_PAPER,
        WABI_INK,
        CP437_MEDIUM,
        2,
    );
    draw_byte(sink, AI_PANEL_TOP + 6, AI_PANEL_LEFT + 23, WABI_STONE, WABI_INK, b'.');

    for row in 0..AI_PANEL_LINES {
        let line_row = AI_PANEL_TOP + 7 + row;
        fill_band(sink, line_row, AI_PANEL_LEFT + 2, AI_PANEL_WIDTH - 4, 0, 0);
        let len = state.ai_line_lens[row] as usize;
        if len == 0 {
            continue;
        }

        let fg = if len >= 4
            && state.ai_lines[row][0] == b'y'
            && state.ai_lines[row][1] == b'o'
            && state.ai_lines[row][2] == b'u'
            && state.ai_lines[row][3] == b'>'
        {
            WABI_TEA
        } else if len >= 4
            && state.ai_lines[row][0] == b's'
            && state.ai_lines[row][1] == b'y'
            && state.ai_lines[row][2] == b's'
            && state.ai_lines[row][3] == b'>'
        {
            WABI_STONE
        } else {
            WABI_PAPER
        };

        draw_bytes(
            sink,
            line_row,
            AI_PANEL_LEFT + 2,
            fg,
            WABI_INK,
            &state.ai_lines[row][..len],
        );
    }
}

pub(super) fn draw_usize(sink: &ConsoleSink, row: usize, col: usize, fg: u8, bg: u8, mut value: usize) {
    let mut buf = [0u8; 20];
    let mut len = 0usize;
    if value == 0 {
        buf[0] = b'0';
        len = 1;
    } else {
        while value > 0 {
            buf[len] = b'0' + (value % 10) as u8;
            value /= 10;
            len += 1;
        }
    }

    set_color(sink, fg, bg);
    goto(sink, row, col);
    while len > 0 {
        len -= 1;
        print_byte(sink, buf[len]);
    }
}

pub(super) fn frame_index(stage: usize, pulse: usize) -> usize {
    stage * PULSE_COUNT + pulse
}

pub(super) fn progress_percent(stage: usize, pulse: usize) -> usize {
    ((frame_index(stage, pulse) + 1) * 100) / FRAME_COUNT
}

pub(super) fn scaled_frame(total: usize, stage: usize, pulse: usize) -> usize {
    let value = total.saturating_mul(frame_index(stage, pulse) + 1) / FRAME_COUNT;
    if value == 0 && total > 0 {
        1
    } else {
        value.min(total)
    }
}

pub(super) fn glyph_palette(stage: usize, pulse: usize) -> (u8, u8, u8) {
    match (stage, pulse) {
        (0, _) => (8, 11, 15),
        (1, 0) => (9, 11, 15),
        (1, _) => (11, 15, 10),
        (2, _) => (15, 11, 3),
        (3, 0) => (13, 11, 15),
        (3, _) => (11, 13, 15),
        (_, 0) => (10, 11, 15),
        (_, _) => (11, 15, 10),
    }
}

pub(super) fn draw_meter(sink: &ConsoleSink, row: usize, left: usize, width: usize, filled: usize, fg: u8, bg: u8) {
    let clamped = filled.min(width);
    draw_repeat(sink, row, left, 8, bg, CP437_LIGHT, width);
    if clamped > 0 {
        draw_repeat(sink, row, left, fg, bg, CP437_BLOCK, clamped);
    }
    if clamped < width {
        draw_repeat(sink, row, left + clamped, 8, bg, CP437_MEDIUM, width - clamped);
    }
}

pub(super) fn draw_header_bar(sink: &ConsoleSink, stage: usize, pulse: usize) {
    let frame = frame_index(stage, pulse);
    fill_band(sink, 0, 0, SCREEN_WIDTH, 0, 1);
    draw_text(sink, 0, 2, 15, 1, " GOS v0.2 ");
    draw_text(sink, 0, 14, 11, 1, "NEXT-GEN GRAPH BOOT");
    draw_repeat(sink, 0, 41, 8, 1, CP437_MEDIUM, 14);
    draw_repeat(sink, 0, 41 + (frame * 3 % 11), 11, 1, CP437_BLOCK, 2);
    draw_text(sink, 0, 60, 10, 1, BOOT_PHASES[stage]);
}

pub(super) fn draw_backdrop(sink: &ConsoleSink, stage: usize, pulse: usize) {
    let frame = frame_index(stage, pulse);
    for (idx, (row, col)) in STARFIELD.iter().enumerate() {
        let phase = (frame + idx) % 5;
        let (byte, fg) = match phase {
            0 => (b'*', 15),
            1 => (CP437_LIGHT, 11),
            2 => (b'.', 8),
            3 => (b'+', 9),
            _ => (CP437_DARK, 8),
        };
        draw_byte(sink, *row, *col, fg, 0, byte);
    }

    let left_head = 24 + (frame % 3);
    let right_head = 53 + (frame % 3);
    draw_repeat(sink, 8, 23, 11, 0, CP437_LIGHT, 3);
    draw_byte(sink, 8, left_head, 10, 0, b'>');
    draw_repeat(sink, 8, 53, 11, 0, CP437_LIGHT, 3);
    draw_byte(sink, 8, right_head, 10, 0, b'>');
    draw_repeat(sink, 12, 23, 8, 0, CP437_MEDIUM, 3);
    draw_byte(sink, 12, 24 + ((frame + 1) % 3), 11, 0, b'>');
    draw_repeat(sink, 12, 53, 8, 0, CP437_MEDIUM, 3);
    draw_byte(sink, 12, 53 + ((frame + 2) % 3), 11, 0, b'>');

    let _ = stage;
}

pub(super) fn draw_phase_panel(sink: &ConsoleSink, stage: usize, pulse: usize) {
    draw_box(sink, 2, 2, 23, 14, " BOOT GRAPH ", 11, 0);
    draw_text(sink, 3, 4, 8, 0, "graph activation lane");

    for (idx, phase) in BOOT_PHASES.iter().enumerate() {
        let row = 5 + idx * 2;
        if idx < stage {
            draw_byte(sink, row, 4, 10, 0, CP437_BLOCK);
            draw_text(sink, row, 6, 10, 0, phase);
        } else if idx == stage {
            draw_byte(sink, row, 4, 11, 0, b'>');
            draw_byte(sink, row, 5 + pulse, 11, 0, CP437_BLOCK);
            draw_text(sink, row, 7, 15, 0, phase);
        } else {
            draw_byte(sink, row, 4, 8, 0, CP437_MEDIUM);
            draw_text(sink, row, 6, 8, 0, phase);
        }
    }

    draw_text(sink, 14, 4, 7, 0, "frame");
    draw_usize(sink, 14, 10, 15, 0, frame_index(stage, pulse) + 1);
    draw_text(sink, 14, 13, 7, 0, "/15");
    draw_meter(sink, 14, 17, 5, pulse + 1, 11, 0);
}

pub(super) fn draw_core_glyph(sink: &ConsoleSink, stage: usize, pulse: usize) {
    let frame = frame_index(stage, pulse);
    let (main_fg, edge_fg, spark_fg) = glyph_palette(stage, pulse);
    let wobble = frame % LIVE_SIGIL_FRAMES;
    let top = (4i32 + BOOT_WOBBLE_Y[wobble]).max(3) as usize;
    let left = (29i32 + BOOT_WOBBLE_X[wobble]).max(26) as usize;
    let height = 11usize;

    for y in 0..height {
        let mut row = [b' '; 23];
        let dy = y as i32 - 5;
        for (x, cell) in row.iter_mut().enumerate() {
            let dx = x as i32 - 11;
            let ax = dx * 2;
            let ay = dy * 3;
            let dist = ax * ax + ay * ay;

            let mut byte = if (250..=720).contains(&dist) {
                CP437_BLOCK
            } else if (180..=790).contains(&dist) {
                CP437_MEDIUM
            } else {
                b' '
            };

            if dx > 5 && dy < 0 {
                byte = b' ';
            }

            if (-1..=1).contains(&dy) && (0..=8).contains(&dx) {
                byte = CP437_BLOCK;
            }

            if dx >= 9 && dy == 0 {
                byte = CP437_LIGHT;
            }

            if byte != b' ' && (x + frame + y).is_multiple_of(9) {
                byte = CP437_LIGHT;
            }

            *cell = byte;
        }

        let fg = if y == 5 || y == 6 {
            spark_fg
        } else if y % 2 == 0 {
            main_fg
        } else {
            edge_fg
        };
        draw_bytes(sink, top + y, left, fg, 0, &row);
    }

    for (idx, (row, col)) in ORBIT_POINTS.iter().enumerate() {
        let phase = (idx + frame) % ORBIT_POINTS.len();
        let row = (*row as i32 + BOOT_WOBBLE_Y[wobble]).max(2) as usize;
        let col = (*col as i32 + BOOT_WOBBLE_X[wobble]).max(25) as usize;
        if phase == 0 || phase == 1 {
            draw_byte(sink, row, col, spark_fg, 0, b'*');
        } else if phase == 2 || phase == 3 {
            draw_byte(sink, row, col, edge_fg, 0, CP437_LIGHT);
        }
    }
}

pub(super) fn draw_sigil_panel(sink: &ConsoleSink, stage: usize, pulse: usize) {
    draw_box(sink, 2, 26, 29, 14, " SIGIL CORE ", 11, 0);
    draw_text(sink, 3, 31, 8, 0, "dynamic G resonance");
    draw_core_glyph(sink, stage, pulse);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_metric_line(
    sink: &ConsoleSink,
    row: usize,
    label: &str,
    value: usize,
    total: usize,
    stage: usize,
    pulse: usize,
    fg: u8,
) {
    draw_text(sink, row, 58, 7, 0, label);
    draw_usize(sink, row, 63, 15, 0, value);
    let scaled = scaled_frame(total, stage, pulse);
    let width = 8usize;
    let fill = if total == 0 {
        0
    } else {
        (scaled * width).div_ceil(total)
    };
    draw_meter(sink, row, 68, width, fill, fg, 0);
}

pub(super) fn draw_telemetry_panel(sink: &ConsoleSink, stage: usize, pulse: usize, snapshot: gos_protocol::GraphSnapshot) {
    draw_box(sink, 2, 56, 22, 8, " TELEMETRY ", 11, 0);
    draw_metric_line(sink, 3, "plg", snapshot.plugin_count, snapshot.plugin_count, stage, pulse, 11);
    draw_metric_line(sink, 4, "nod", snapshot.node_count, snapshot.node_count, stage, pulse, 15);
    draw_metric_line(sink, 5, "edg", snapshot.edge_count, snapshot.edge_count, stage, pulse, 14);
    draw_metric_line(sink, 6, "rq ", snapshot.ready_queue_len, snapshot.ready_queue_len.max(1), stage, pulse, 10);
    draw_metric_line(sink, 7, "sig", snapshot.signal_queue_len + snapshot.control_queue_len, (snapshot.signal_queue_len + snapshot.control_queue_len).max(1), stage, pulse, 12);
    draw_text(sink, 8, 58, 7, 0, "mesh");
    draw_text(
        sink,
        8,
        63,
        if stage + 1 == STAGE_COUNT && pulse + 1 == PULSE_COUNT && gos_runtime::is_stable() {
            10
        } else {
            14
        },
        0,
        if stage + 1 == STAGE_COUNT && pulse + 1 == PULSE_COUNT && gos_runtime::is_stable() {
            "stable"
        } else {
            "sync  "
        },
    );
    draw_text(sink, 8, 70, 7, 0, "tk");
    draw_usize(sink, 8, 73, 15, 0, (snapshot.tick as usize) + frame_index(stage, pulse));
}

pub(super) fn draw_event_panel(sink: &ConsoleSink, stage: usize, pulse: usize) {
    draw_box(sink, 10, 56, 22, 6, " EVENT BUS ", 11, 0);
    let active = (stage + pulse) % EVENT_LINES;
    for (idx, line) in BOOT_EVENTS[stage].iter().enumerate() {
        let row = 11 + idx;
        let fg = if idx == active { 15 } else { 8 + (idx as u8 % 3) };
        draw_text(sink, row, 58, fg, 0, line);
    }
}

pub(super) fn draw_boot_footer(sink: &ConsoleSink, stage: usize, pulse: usize) {
    let percent = progress_percent(stage, pulse);
    let fill = (52 * percent) / 100;
    draw_box(sink, 17, 2, 76, 6, " STARTUP FLOW ", 11, 0);
    draw_center(sink, 18, 11, 0, BOOT_COPY[stage]);
    draw_center(sink, 19, 8, 0, "graph-native bootstrap is compositing into a live command mesh");
    draw_repeat(sink, 20, 6, 8, 0, CP437_LIGHT, 52);
    if fill > 0 {
        draw_repeat(sink, 20, 6, 11, 0, CP437_BLOCK, fill.min(52));
    }
    draw_text(sink, 20, 60, 15, 0, "BOOT");
    draw_usize(sink, 20, 66, 11, 0, percent);
    draw_text(sink, 20, 69, 11, 0, "%");
    draw_text(sink, 21, 6, 11, 0, "stable ids");
    draw_text(sink, 21, 18, 15, 0, "vector mesh");
    draw_text(sink, 21, 33, 10, 0, "ai-native ctl");
    draw_text(sink, 21, 49, 11, 0, "sigil online");
}

pub(super) fn render_boot_frame(sink: &ConsoleSink, stage: usize, pulse: usize) {
    let snapshot = gos_runtime::snapshot();
    clear_canvas(sink);
    draw_header_bar(sink, stage, pulse);
    draw_backdrop(sink, stage, pulse);
    draw_phase_panel(sink, stage, pulse);
    draw_sigil_panel(sink, stage, pulse);
    draw_telemetry_panel(sink, stage, pulse, snapshot);
    draw_event_panel(sink, stage, pulse);
    draw_boot_footer(sink, stage, pulse);
    draw_center(sink, 23, 8, 0, "G-sigil boot cinema is rendered natively in VGA text mode");
}

pub(super) fn spin_delay(mut cycles: usize) {
    while cycles > 0 {
        core::hint::spin_loop();
        cycles -= 1;
    }
}

pub(super) fn play_boot_sequence(sink: &ConsoleSink) {
    for stage in 0..STAGE_COUNT {
        for pulse in 0..PULSE_COUNT {
            render_boot_frame(sink, stage, pulse);
            spin_delay(900_000);
        }
    }
}

pub(super) fn draw_linebuf<const N: usize>(
    sink: &ConsoleSink,
    row: usize,
    col: usize,
    fg: u8,
    bg: u8,
    buf: &LineBuf<N>,
) {
    draw_bytes(sink, row, col, fg, bg, buf.as_slice());
}

pub(super) fn clear_command_area(sink: &ConsoleSink) {
    for row in COMMAND_SCROLL_TOP..=COMMAND_SCROLL_BOTTOM {
        fill_band(sink, row, 0, SCREEN_WIDTH, 0, 0);
    }
}

pub(super) fn last_page_offset(total: usize) -> usize {
    if total == 0 {
        0
    } else {
        ((total - 1) / GRAPH_PAGE_ITEMS) * GRAPH_PAGE_ITEMS
    }
}

pub(super) fn normalize_page_offset(offset: usize, total: usize) -> usize {
    offset.min(last_page_offset(total))
}

pub(super) fn render_graph_footer(sink: &ConsoleSink, state: &ShellState, label: &str) {
    fill_band(sink, GRAPH_VIEW_FOOT_ROW, 0, SCREEN_WIDTH, 15, 0);
    draw_text(sink, GRAPH_VIEW_FOOT_ROW, 2, 8, 0, label);
    draw_ai_panel(sink, state);
    redraw_footer(sink, state, false);
    focus_footer_input(sink, state);
}

/// Phase H.1.x.4 — render the audited-mutation ring captured by the
/// supervisor `apply_cypher_mutation` gate.  Newest entries are shown
/// first; an empty ring renders a "no mutations yet" notice.
pub(super) fn render_mutations_overview(sink: &ConsoleSink, state: &mut ShellState) {
    use gos_protocol::ControlPlaneEnvelope;
    const ROWS: usize = 6;
    let mut buf: [Option<ControlPlaneEnvelope>; ROWS] = [None; ROWS];
    let returned = gos_runtime::snapshot_audit_ring(&mut buf);
    let lifetime = gos_runtime::audit_ring_total();

    state.graph_mode = GRAPH_MODE_INFO;
    state.graph_offset = 0;
    state.graph_total = returned;
    clear_command_area(sink);

    let mut title = LineBuf::<72>::new();
    title.push_str("AUDITED MUTATIONS  ring=");
    title.push_dec(returned as u64);
    title.push_str("  lifetime=");
    title.push_dec(lifetime);
    draw_linebuf(sink, GRAPH_VIEW_TITLE_ROW, 4, 11, 0, &title);

    if returned == 0 {
        draw_text(
            sink,
            GRAPH_VIEW_FIRST_ITEM_ROW,
            4,
            8,
            0,
            "no mutations yet",
        );
        draw_text(
            sink,
            GRAPH_VIEW_FIRST_ITEM_ROW + 1,
            4,
            8,
            0,
            "try: CREATE MOUNT 'V_from' -> 'V_to' (in cypher)",
        );
        render_graph_footer(sink, state, "audit ring");
        return;
    }

    for row in 0..ROWS {
        fill_band(sink, GRAPH_VIEW_FIRST_ITEM_ROW + row, 0, SCREEN_WIDTH, 0, 0);
        let Some(env) = buf[row] else { break };
        let mut line = LineBuf::<72>::new();
        line.push_str("src=");
        line.push_fixed_ascii(&env.subject);
        line.push_str("  arg0=");
        line.push_hex(env.arg0);
        line.push_str("  arg1=");
        line.push_hex(env.arg1);
        draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + row, 4, 7, 0, &line);
    }
    render_graph_footer(sink, state, "audit ring");
}

pub(super) fn render_graph_notice(sink: &ConsoleSink, state: &mut ShellState, title: &str, line1: &str, line2: &str, fg: u8) {
    state.graph_mode = GRAPH_MODE_INFO;
    state.graph_offset = 0;
    state.graph_total = 0;
    clear_command_area(sink);
    draw_text(sink, GRAPH_VIEW_TITLE_ROW, 4, 11, 0, title);
    draw_text(sink, GRAPH_VIEW_FIRST_ITEM_ROW, 4, fg, 0, line1);
    if !line2.is_empty() {
        draw_text(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 1, 4, 8, 0, line2);
    }
    render_graph_footer(sink, state, "graph notice");
}

#[allow(clippy::needless_range_loop)]
pub(super) fn render_graph_overview(sink: &ConsoleSink, state: &mut ShellState, requested_offset: usize) {
    let mut nodes = [GraphNodeSummary::EMPTY; GRAPH_OVERVIEW_ITEMS];
    let mut edges = [GraphEdgeSummary::EMPTY; GRAPH_OVERVIEW_ITEMS];
    let (node_total, _) = gos_runtime::node_page(0, &mut nodes);
    let (edge_total, _) = gos_runtime::edge_page(0, &mut edges);
    let total = node_total.max(edge_total);
    let offset = normalize_page_offset(requested_offset, total);
    let (_, node_returned) = gos_runtime::node_page(offset, &mut nodes);
    let (_, edge_returned) = gos_runtime::edge_page(offset, &mut edges);

    state.graph_mode = GRAPH_MODE_OVERVIEW;
    state.graph_context = GRAPH_CTX_OVERVIEW;
    state.graph_offset = offset;
    state.graph_total = total;
    clear_command_area(sink);
    draw_text(sink, GRAPH_VIEW_TITLE_ROW, 4, 11, 0, "GRAPH OVERVIEW  node <vec> / edge <vec>");

    for row in 0..GRAPH_OVERVIEW_ITEMS {
        fill_band(sink, GRAPH_VIEW_FIRST_ITEM_ROW + row, 0, SCREEN_WIDTH, 0, 0);
        if row < node_returned {
            let item = nodes[row];
            let mut line = LineBuf::<72>::new();
            line.push_str("N ");
            line.push_vector(item.vector);
            line.push_str("  ");
            line.push_str(item.plugin_name);
            line.push_byte(b'/');
            line.push_str(item.local_node_key);
            line.push_str("  ");
            line.push_str(node_type_label(item.node_type));
            draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + row, 4, 15, 0, &line);
        } else {
            draw_text(sink, GRAPH_VIEW_FIRST_ITEM_ROW + row, 4, 8, 0, "N -");
        }
    }

    for row in 0..GRAPH_OVERVIEW_ITEMS {
        let draw_row = GRAPH_VIEW_FIRST_ITEM_ROW + GRAPH_OVERVIEW_ITEMS + row;
        fill_band(sink, draw_row, 0, SCREEN_WIDTH, 0, 0);
        if row < edge_returned {
            let item = edges[row];
            let mut line = LineBuf::<72>::new();
            line.push_str("E ");
            line.push_edge_vector(item.edge_vector);
            line.push_str("  ");
            line.push_str(edge_type_label(item.edge_type));
            line.push_str("  ");
            line.push_vector(item.from_vector);
            line.push_str(" -> ");
            line.push_vector(item.to_vector);
            draw_linebuf(sink, draw_row, 4, 15, 0, &line);
        } else {
            draw_text(sink, draw_row, 4, 8, 0, "E -");
        }
    }

    let mut footer = LineBuf::<72>::new();
    footer.push_str("overview page ");
    footer.push_dec((offset / GRAPH_OVERVIEW_ITEMS + 1) as u64);
    footer.push_byte(b'/');
    footer.push_dec(total.div_ceil(GRAPH_OVERVIEW_ITEMS).max(1) as u64);
    footer.push_str("  nodes ");
    footer.push_dec((offset + node_returned).min(node_total) as u64);
    footer.push_byte(b'/');
    footer.push_dec(node_total as u64);
    footer.push_str("  edges ");
    footer.push_dec((offset + edge_returned).min(edge_total) as u64);
    footer.push_byte(b'/');
    footer.push_dec(edge_total as u64);
    render_graph_footer(
        sink,
        state,
        core::str::from_utf8(footer.as_slice()).unwrap_or("overview"),
    );
}

#[allow(clippy::needless_range_loop)]
pub(super) fn render_node_list(sink: &ConsoleSink, state: &mut ShellState, requested_offset: usize) {
    let mut page = [GraphNodeSummary::EMPTY; GRAPH_PAGE_ITEMS];
    let (total, _) = gos_runtime::node_page(0, &mut page);
    let offset = normalize_page_offset(requested_offset, total);
    let (total, returned) = gos_runtime::node_page(offset, &mut page);
    state.graph_mode = GRAPH_MODE_NODE_LIST;
    state.graph_context = GRAPH_CTX_NODE;
    state.graph_offset = offset;
    state.graph_total = total;
    clear_command_area(sink);
    draw_text(sink, GRAPH_VIEW_TITLE_ROW, 4, 11, 0, "NODE LIST  node <vector> selects a node");
    for row in 0..GRAPH_PAGE_ITEMS {
        fill_band(sink, GRAPH_VIEW_FIRST_ITEM_ROW + row, 0, SCREEN_WIDTH, 0, 0);
        if row >= returned {
            continue;
        }
        let item = page[row];
        let mut line = LineBuf::<72>::new();
        line.push_vector(item.vector);
        line.push_str("  ");
        line.push_str(item.plugin_name);
        line.push_byte(b'/');
        line.push_str(item.local_node_key);
        line.push_str("  ");
        line.push_str(node_type_label(item.node_type));
        line.push_str("  ");
        line.push_str(lifecycle_label(item.lifecycle));
        let fg = if state.selected_node == Some(item.vector) { 14 } else { 15 };
        draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + row, 4, fg, 0, &line);
    }

    let mut footer = LineBuf::<44>::new();
    footer.push_str("nodes ");
    footer.push_dec((offset + 1).min(total) as u64);
    footer.push_byte(b'-');
    footer.push_dec((offset + returned).min(total) as u64);
    footer.push_byte(b'/');
    footer.push_dec(total as u64);
    footer.push_str("  page ");
    footer.push_dec((offset / GRAPH_PAGE_ITEMS + 1) as u64);
    footer.push_byte(b'/');
    footer.push_dec(total.div_ceil(GRAPH_PAGE_ITEMS).max(1) as u64);
    render_graph_footer(
        sink,
        state,
        core::str::from_utf8(footer.as_slice()).unwrap_or("nodes"),
    );
}

pub(super) fn render_node_detail(sink: &ConsoleSink, state: &mut ShellState, vector: VectorAddress) {
    let Some(summary) = gos_runtime::node_summary(vector) else {
        render_graph_notice(sink, state, "NODE DETAIL", "node not found", "try show first", 12);
        return;
    };
    state.selected_node = Some(vector);
    state.selected_edge = None;
    state.graph_mode = GRAPH_MODE_NODE_DETAIL;
    state.graph_context = GRAPH_CTX_NODE;
    state.graph_offset = 0;
    state.graph_total = 1;
    clear_command_area(sink);

    let mut title = LineBuf::<72>::new();
    title.push_str("NODE DETAIL ");
    title.push_vector(summary.vector);
    draw_linebuf(sink, GRAPH_VIEW_TITLE_ROW, 4, 11, 0, &title);

    let mut line = LineBuf::<72>::new();
    line.push_str("vector: ");
    line.push_vector(summary.vector);
    line.push_str("  state: ");
    line.push_str(lifecycle_label(summary.lifecycle));
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW, 4, 15, 0, &line);

    line = LineBuf::new();
    line.push_str("plugin: ");
    line.push_str(summary.plugin_name);
    line.push_str("  id: ");
    line.push_fixed_ascii(&summary.plugin_id.0);
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 1, 4, 15, 0, &line);

    line = LineBuf::new();
    line.push_str("local: ");
    line.push_str(summary.local_node_key);
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 2, 4, 15, 0, &line);

    line = LineBuf::new();
    line.push_str("type: ");
    line.push_str(node_type_label(summary.node_type));
    line.push_str("  entry: ");
    line.push_str(entry_policy_label(summary.entry_policy));
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 3, 4, 15, 0, &line);

    line = LineBuf::new();
    line.push_str("exec: ");
    line.push_fixed_ascii(&summary.executor_id.0);
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 4, 4, 15, 0, &line);

    line = LineBuf::new();
    line.push_str("exports: ");
    line.push_dec(summary.export_count as u64);
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 5, 4, 15, 0, &line);

    render_graph_footer(sink, state, "show toggles to related edges");
}

pub(super) fn selected_edge_direction(state: &ShellState, edge: &GraphEdgeSummary) -> GraphEdgeDirection {
    match state.selected_node {
        Some(vector) if vector == edge.to_vector && vector != edge.from_vector => GraphEdgeDirection::Inbound,
        _ => GraphEdgeDirection::Outbound,
    }
}

#[allow(clippy::needless_range_loop)]
pub(super) fn render_edge_list(sink: &ConsoleSink, state: &mut ShellState, requested_offset: usize) {
    let Some(node_vec) = state.selected_node else {
        render_graph_notice(sink, state, "EDGE LIST", "no node selected", "use node <vector> first", 12);
        return;
    };

    let mut page = [GraphEdgeSummary::EMPTY; GRAPH_PAGE_ITEMS];
    let (total, _) = match gos_runtime::edge_page_for_node(node_vec, 0, &mut page) {
        Ok(page) => page,
        Err(_) => {
            render_graph_notice(sink, state, "EDGE LIST", "node has no runtime entry", "", 12);
            return;
        }
    };
    let offset = normalize_page_offset(requested_offset, total);
    let (total, returned) = match gos_runtime::edge_page_for_node(node_vec, offset, &mut page) {
        Ok(page) => page,
        Err(_) => {
            render_graph_notice(sink, state, "EDGE LIST", "edge query failed", "", 12);
            return;
        }
    };

    state.graph_mode = GRAPH_MODE_EDGE_LIST;
    state.graph_context = GRAPH_CTX_EDGE;
    state.graph_offset = offset;
    state.graph_total = total;
    clear_command_area(sink);

    let mut title = LineBuf::<72>::new();
    title.push_str("EDGE LIST ");
    title.push_vector(node_vec);
    title.push_str("  edge <vector> selects an edge");
    draw_linebuf(sink, GRAPH_VIEW_TITLE_ROW, 4, 11, 0, &title);

    for row in 0..GRAPH_PAGE_ITEMS {
        fill_band(sink, GRAPH_VIEW_FIRST_ITEM_ROW + row, 0, SCREEN_WIDTH, 0, 0);
        if row >= returned {
            continue;
        }
        let item = page[row];
        let mut line = LineBuf::<72>::new();
        line.push_str(edge_direction_label(item.direction));
        line.push_byte(b' ');
        line.push_edge_vector(item.edge_vector);
        line.push_byte(b' ');
        line.push_str(edge_type_label(item.edge_type));
        line.push_byte(b' ');
        line.push_vector(item.from_vector);
        line.push_str(" -> ");
        line.push_vector(item.to_vector);
        if let (Some(namespace), Some(name)) = (item.capability_namespace, item.capability_binding) {
            line.push_str("  cap=");
            line.push_str(namespace);
            line.push_byte(b'/');
            line.push_str(name);
        }
        let fg = if state.selected_edge == Some(item.edge_vector) { 14 } else { 15 };
        draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + row, 4, fg, 0, &line);
    }

    let mut footer = LineBuf::<44>::new();
    footer.push_str("edges ");
    footer.push_dec((offset + 1).min(total) as u64);
    footer.push_byte(b'-');
    footer.push_dec((offset + returned).min(total) as u64);
    footer.push_byte(b'/');
    footer.push_dec(total as u64);
    footer.push_str("  page ");
    footer.push_dec((offset / GRAPH_PAGE_ITEMS + 1) as u64);
    footer.push_byte(b'/');
    footer.push_dec(total.div_ceil(GRAPH_PAGE_ITEMS).max(1) as u64);
    render_graph_footer(
        sink,
        state,
        core::str::from_utf8(footer.as_slice()).unwrap_or("edges"),
    );
}

pub(super) fn render_edge_detail(sink: &ConsoleSink, state: &mut ShellState, edge_vector: EdgeVector) {
    let Some(summary) = gos_runtime::edge_summary(edge_vector) else {
        render_graph_notice(sink, state, "EDGE DETAIL", "edge not found", "run edge to browse edges", 12);
        return;
    };

    state.selected_edge = Some(edge_vector);
    if state.selected_node.is_none() {
        state.selected_node = Some(summary.from_vector);
    }
    state.graph_mode = GRAPH_MODE_EDGE_DETAIL;
    state.graph_context = GRAPH_CTX_EDGE;
    state.graph_offset = 0;
    state.graph_total = 1;
    clear_command_area(sink);

    let direction = selected_edge_direction(state, &summary);
    let mut title = LineBuf::<72>::new();
    title.push_str("EDGE DETAIL ");
    title.push_edge_vector(summary.edge_vector);
    draw_linebuf(sink, GRAPH_VIEW_TITLE_ROW, 4, 11, 0, &title);

    let mut line = LineBuf::<72>::new();
    line.push_str("dir: ");
    line.push_str(edge_direction_label(direction));
    line.push_str("  type: ");
    line.push_str(edge_type_label(summary.edge_type));
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW, 4, 15, 0, &line);

    line = LineBuf::new();
    line.push_str("from: ");
    line.push_vector(summary.from_vector);
    line.push_str("  ");
    line.push_str(summary.from_key);
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 1, 4, 15, 0, &line);

    line = LineBuf::new();
    line.push_str("to:   ");
    line.push_vector(summary.to_vector);
    line.push_str("  ");
    line.push_str(summary.to_key);
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 2, 4, 15, 0, &line);

    line = LineBuf::new();
    line.push_str("route: ");
    line.push_str(match summary.route_policy {
        gos_protocol::RoutePolicy::Direct => "direct",
        gos_protocol::RoutePolicy::Weighted => "weighted",
        gos_protocol::RoutePolicy::Broadcast => "broadcast",
        gos_protocol::RoutePolicy::FailFast => "failfast",
    });
    line.push_str("  weight: ");
    line.push_dec(summary.weight as u64);
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 3, 4, 15, 0, &line);

    line = LineBuf::new();
    line.push_str("acl: ");
    line.push_dec(summary.acl_mask);
    if let (Some(namespace), Some(name)) = (summary.capability_namespace, summary.capability_binding) {
        line.push_str("  cap=");
        line.push_str(namespace);
        line.push_byte(b'/');
        line.push_str(name);
    }
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 4, 4, 15, 0, &line);

    line = LineBuf::new();
    line.push_str("edge-id: ");
    line.push_fixed_ascii(&summary.edge_id.0);
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 5, 4, 15, 0, &line);

    render_graph_footer(sink, state, "show toggles to node view");
}

pub(super) fn render_nodes_for_selected_edge(sink: &ConsoleSink, state: &mut ShellState) {
    let Some(edge_vector) = state.selected_edge else {
        if let Some(vector) = state.selected_node {
            render_node_detail(sink, state, vector);
        } else {
            render_graph_overview(sink, state, 0);
        }
        return;
    };

    let Some(edge) = gos_runtime::edge_summary(edge_vector) else {
        render_graph_notice(sink, state, "EDGE NODES", "selected edge missing", "run show from overview again", 12);
        return;
    };
    let Some(from_node) = gos_runtime::node_summary(edge.from_vector) else {
        render_graph_notice(sink, state, "EDGE NODES", "from-node missing", "", 12);
        return;
    };
    let Some(to_node) = gos_runtime::node_summary(edge.to_vector) else {
        render_graph_notice(sink, state, "EDGE NODES", "to-node missing", "", 12);
        return;
    };

    state.graph_mode = GRAPH_MODE_NODE_DETAIL;
    state.graph_context = GRAPH_CTX_NODE;
    state.graph_offset = 0;
    state.graph_total = 2;
    if state.selected_node.is_none() {
        state.selected_node = Some(edge.from_vector);
    }
    clear_command_area(sink);

    let mut title = LineBuf::<72>::new();
    title.push_str("EDGE NODES ");
    title.push_edge_vector(edge.edge_vector);
    draw_linebuf(sink, GRAPH_VIEW_TITLE_ROW, 4, 11, 0, &title);

    let mut line = LineBuf::<72>::new();
    line.push_str("edge: ");
    line.push_str(edge_type_label(edge.edge_type));
    line.push_str("  ");
    line.push_vector(edge.from_vector);
    line.push_str(" -> ");
    line.push_vector(edge.to_vector);
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW, 4, 15, 0, &line);

    line = LineBuf::new();
    line.push_str("from: ");
    line.push_vector(from_node.vector);
    line.push_str("  ");
    line.push_str(from_node.plugin_name);
    line.push_byte(b'/');
    line.push_str(from_node.local_node_key);
    line.push_str("  ");
    line.push_str(lifecycle_label(from_node.lifecycle));
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 1, 4, 15, 0, &line);

    line = LineBuf::new();
    line.push_str("to:   ");
    line.push_vector(to_node.vector);
    line.push_str("  ");
    line.push_str(to_node.plugin_name);
    line.push_byte(b'/');
    line.push_str(to_node.local_node_key);
    line.push_str("  ");
    line.push_str(lifecycle_label(to_node.lifecycle));
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 2, 4, 15, 0, &line);

    render_graph_footer(sink, state, "show toggles back to edge view  node <vec> selects");
}

pub(super) fn render_metrics(sink: &ConsoleSink, state: &mut ShellState) {
    clear_command_area(sink);
    state.graph_mode = GRAPH_MODE_INFO;
    state.graph_context = GRAPH_CTX_METRICS;
    draw_text(sink, GRAPH_VIEW_TITLE_ROW, 4, 11, 0, "V2.3 RUNTIME METRICS  (refresh: metrics)");

    let g_epoch = gos_runtime::graph_epoch();
    let r_epoch = gos_supervisor::render_epoch();
    let mut line = LineBuf::<72>::new();
    line.push_str("graph_epoch: ");
    line.push_dec(g_epoch);
    line.push_str("  render_epoch: ");
    line.push_dec(r_epoch);
    let lag = g_epoch.saturating_sub(r_epoch);
    if lag > 0 {
        line.push_str("  lag: ");
        line.push_dec(lag);
    }
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW, 4, 15, 0, &line);

    line = LineBuf::new();
    line.push_str("idle_cycles: ");
    line.push_dec(gos_supervisor::idle_cycle_count());
    line.push_str("  (quiescent service cycles)");
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 1, 4, 15, 0, &line);

    line = LineBuf::new();
    line.push_str("causal_depth_max: ");
    line.push_dec(gos_supervisor::causal_depth_max());
    line.push_str("  cap=2048");
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 2, 4, 15, 0, &line);

    line = LineBuf::new();
    line.push_str("subscribe_pairs: ");
    line.push_dec(gos_runtime::subscribe_pair_count() as u64);
    line.push_byte(b'/');
    line.push_dec(gos_runtime::MAX_SUBSCRIBE_PAIRS as u64);
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 3, 4, 15, 0, &line);

    let snap = gos_runtime::snapshot();
    line = LineBuf::new();
    line.push_str("tick: ");
    line.push_dec(snap.tick);
    line.push_str("  plugins: ");
    line.push_dec(snap.plugin_count as u64);
    line.push_str("  nodes: ");
    line.push_dec(snap.node_count as u64);
    line.push_str("  edges: ");
    line.push_dec(snap.edge_count as u64);
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 4, 4, 15, 0, &line);

    line = LineBuf::new();
    line.push_str("domain_switches: ");
    line.push_dec(gos_runtime::domain_switch_count());
    line.push_str("  preemptions: ");
    line.push_dec(gos_runtime::preempt_count());
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 5, 4, 15, 0, &line);

    line = LineBuf::new();
    line.push_str("boot_fallback_allocs: ");
    line.push_dec(gos_runtime::boot_fallback_alloc_count());
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 6, 4, 8, 0, &line);

    render_graph_footer(sink, state, "metrics  back  where");
}

pub(super) fn render_where(sink: &ConsoleSink, state: &mut ShellState) {
    clear_command_area(sink);
    state.graph_mode = GRAPH_MODE_INFO;
    draw_text(sink, GRAPH_VIEW_TITLE_ROW, 4, 11, 0, "GRAPH SELECTION");
    let mut line = LineBuf::<72>::new();
    line.push_str("context: ");
    line.push_str(graph_context_label(state.graph_context));
    line.push_str("  view: ");
    line.push_str(graph_mode_label(state.graph_mode));
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW, 4, 15, 0, &line);

    line = LineBuf::new();
    line.push_str("node: ");
    match state.selected_node {
        Some(vector) => line.push_vector(vector),
        None => line.push_str("none"),
    }
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 1, 4, 15, 0, &line);

    line = LineBuf::new();
    line.push_str("edge: ");
    match state.selected_edge {
        Some(vector) => line.push_edge_vector(vector),
        None => line.push_str("none"),
    }
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 2, 4, 15, 0, &line);

    // Surface supervisor instance + heap quota state for the selected
    // node when one is present.  Reads through the B.2/B.3 bridges:
    //   selected_node -> runtime instance binding -> supervisor quota.
    if let Some(vector) = state.selected_node {
        let mut quota_line = LineBuf::<72>::new();
        quota_line.push_str("quota: ");
        match gos_runtime::instance_id_for_vec(vector) {
            Some(instance_id) if instance_id.0 != 0 => {
                match gos_supervisor::instance_heap_usage(instance_id) {
                    Some((used, max)) => {
                        quota_line.push_dec(used as u64);
                        quota_line.push_byte(b'/');
                        quota_line.push_dec(max as u64);
                        quota_line.push_str(" pages  inst#");
                        quota_line.push_dec(instance_id.0);
                        if let Some(restart_gen) =
                            gos_supervisor::instance_restart_generation(instance_id)
                        {
                            quota_line.push_str("  restarts=");
                            quota_line.push_dec(restart_gen as u64);
                        }
                        if gos_supervisor::instance_is_degraded(instance_id) {
                            quota_line.push_str("  DEGRADED");
                        }
                    }
                    None => quota_line.push_str("instance not registered"),
                }
            }
            _ => quota_line.push_str("unbound (boot fallback)"),
        }
        draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 3, 4, 15, 0, &quota_line);
    }

    // Boot-fallback audit: any non-zero count after realize_boot_modules
    // indicates a builtin that escaped B.3.3's rebind sweep.  Useful as a
    // boot-conformance check from the live shell.
    let mut audit = LineBuf::<72>::new();
    audit.push_str("audit: boot-fallback allocs ");
    audit.push_dec(gos_runtime::boot_fallback_alloc_count());
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 4, 4, 15, 0, &audit);

    // Phase B.4.1: domain PML4 root.  Non-zero confirms map_module ->
    // build_domain -> k_vmm::create_isolated_address_space ran for this
    // instance's owning module.
    if let Some(vector) = state.selected_node
        && let Some(instance_id) = gos_runtime::instance_id_for_vec(vector)
        && instance_id.0 != 0
        && let Some(root) = gos_supervisor::instance_domain_root(instance_id)
    {
        let mut domain_line = LineBuf::<72>::new();
        domain_line.push_str("domain root_phys=0x");
        domain_line.push_hex(root);
        if root == 0 {
            domain_line.push_str("  (UNMAPPED)");
        }
        draw_linebuf(
            sink,
            GRAPH_VIEW_FIRST_ITEM_ROW + 5,
            4,
            15,
            0,
            &domain_line,
        );
    }

    // V2.3 epoch/idle/causal/subscribe telemetry — row +6 (last row in command area)
    let mut v23 = LineBuf::<72>::new();
    v23.push_str("ep:");
    v23.push_dec(gos_runtime::graph_epoch());
    v23.push_str("  idle:");
    v23.push_dec(gos_supervisor::idle_cycle_count());
    v23.push_str("  depth:");
    v23.push_dec(gos_supervisor::causal_depth_max());
    v23.push_str("  subs:");
    v23.push_dec(gos_runtime::subscribe_pair_count() as u64);
    draw_linebuf(sink, GRAPH_VIEW_FIRST_ITEM_ROW + 6, 4, 8, 0, &v23);

    render_graph_footer(sink, state, "where  select clear  metrics");
}

pub(super) fn render_graph_next_page(sink: &ConsoleSink, state: &mut ShellState) {
    let offset = graph_page_offset_for_next(state);
    match state.graph_mode {
        GRAPH_MODE_OVERVIEW => render_graph_overview(sink, state, offset),
        GRAPH_MODE_NODE_LIST => render_node_list(sink, state, offset),
        GRAPH_MODE_EDGE_LIST => render_edge_list(sink, state, offset),
        _ => {}
    }
}

pub(super) fn render_graph_prev_page(sink: &ConsoleSink, state: &mut ShellState) {
    let offset = graph_page_offset_for_prev(state);
    match state.graph_mode {
        GRAPH_MODE_OVERVIEW => render_graph_overview(sink, state, offset),
        GRAPH_MODE_NODE_LIST => render_node_list(sink, state, offset),
        GRAPH_MODE_EDGE_LIST => render_edge_list(sink, state, offset),
        _ => {}
    }
}

pub(super) fn draw_footer_shortcuts(sink: &ConsoleSink, state: &ShellState) {
    let phase = (state.sigil_frame as usize) / 2;
    fill_band(sink, FOOTER_SHORTCUT_ROW, 0, SCREEN_WIDTH, WABI_INK, WABI_INDIGO);
    draw_badge(
        sink,
        FOOTER_SHORTCUT_ROW,
        1,
        WABI_MOON,
        if state.menu_mode == MENU_MODE_AI_API {
            WABI_INDIGO
        } else {
            WABI_TEA
        },
        if state.menu_mode == MENU_MODE_AI_API { "API" } else { "CMD" },
    );
    if state.menu_mode == MENU_MODE_AI_API {
        draw_badge(sink, FOOTER_SHORTCUT_ROW, 9, WABI_MOON, WABI_STONE, "^S");
        draw_text(sink, FOOTER_SHORTCUT_ROW, 14, WABI_PAPER, WABI_INDIGO, "save");
        draw_badge(sink, FOOTER_SHORTCUT_ROW, 21, WABI_MOON, WABI_MOSS, "ENT");
        draw_text(sink, FOOTER_SHORTCUT_ROW, 27, WABI_PAPER, WABI_INDIGO, "apply");
        draw_badge(sink, FOOTER_SHORTCUT_ROW, 35, WABI_MOON, WABI_TEA, "ESC");
        draw_text(sink, FOOTER_SHORTCUT_ROW, 41, WABI_PAPER, WABI_INDIGO, "cancel");
        draw_badge(sink, FOOTER_SHORTCUT_ROW, 51, WABI_MOON, WABI_STONE, "DEL");
        draw_text(sink, FOOTER_SHORTCUT_ROW, 57, WABI_PAPER, WABI_INDIGO, "erase");
    } else {
        draw_badge(sink, FOOTER_SHORTCUT_ROW, 9, WABI_MOON, WABI_STONE, "^A");
        draw_text(sink, FOOTER_SHORTCUT_ROW, 14, WABI_PAPER, WABI_INDIGO, "ai-key");
        draw_badge(sink, FOOTER_SHORTCUT_ROW, 23, WABI_MOON, WABI_STONE, "^L");
        draw_text(sink, FOOTER_SHORTCUT_ROW, 28, WABI_PAPER, WABI_INDIGO, "ime");
        draw_badge(sink, FOOTER_SHORTCUT_ROW, 34, WABI_MOON, WABI_STONE, "^C");
        draw_text(sink, FOOTER_SHORTCUT_ROW, 39, WABI_PAPER, WABI_INDIGO, "copy");
        draw_badge(sink, FOOTER_SHORTCUT_ROW, 46, WABI_MOON, WABI_TEA, "^X");
        draw_text(sink, FOOTER_SHORTCUT_ROW, 51, WABI_PAPER, WABI_INDIGO, "cut");
        draw_badge(sink, FOOTER_SHORTCUT_ROW, 57, WABI_MOON, WABI_MOSS, "^V");
        draw_text(sink, FOOTER_SHORTCUT_ROW, 62, WABI_PAPER, WABI_INDIGO, "paste");
    }
    draw_repeat(sink, FOOTER_SHORTCUT_ROW, 69, WABI_STONE, WABI_INDIGO, CP437_LIGHT, 8);
    draw_repeat(
        sink,
        FOOTER_SHORTCUT_ROW,
        69 + ((phase * 2) % 6),
        WABI_PAPER,
        WABI_INDIGO,
        CP437_MEDIUM,
        2,
    );
    draw_byte(sink, FOOTER_SHORTCUT_ROW, 78, WABI_STONE, WABI_INDIGO, b'.');
}

pub(super) fn draw_footer_status(sink: &ConsoleSink, state: &ShellState) {
    let shown_len = if state.menu_mode == MENU_MODE_AI_API {
        state.api_edit_len
    } else {
        state.api_len
    };
    fill_band(sink, FOOTER_STATUS_ROW, 0, SCREEN_WIDTH, WABI_INK, WABI_INK);
    draw_badge(
        sink,
        FOOTER_STATUS_ROW,
        1,
        WABI_MOON,
        if state.input_lang == IME_MODE_ZH_PINYIN {
            WABI_MOSS
        } else {
            WABI_STONE
        },
        ime_mode_label(state.input_lang),
    );
    draw_badge(
        sink,
        FOOTER_STATUS_ROW,
        9,
        if state.ai_target == 0 { WABI_STONE } else { WABI_MOON },
        if state.ai_target == 0 { WABI_INK } else { WABI_INDIGO },
        "AI",
    );
    draw_badge(
        sink,
        FOOTER_STATUS_ROW,
        14,
        if state.cypher_target == 0 { WABI_STONE } else { WABI_MOON },
        if state.cypher_target == 0 { WABI_INK } else { WABI_STONE },
        "CY",
    );
    draw_badge(
        sink,
        FOOTER_STATUS_ROW,
        19,
        if state.net_target == 0 { WABI_STONE } else { WABI_MOON },
        if state.net_target == 0 { WABI_INK } else { WABI_MOSS },
        "NET",
    );
    draw_badge(
        sink,
        FOOTER_STATUS_ROW,
        25,
        if state.cuda_target == 0 { WABI_STONE } else { WABI_MOON },
        if state.cuda_target == 0 { WABI_INK } else { WABI_TEA },
        "CUDA",
    );
    draw_badge(
        sink,
        FOOTER_STATUS_ROW,
        32,
        if clipboard_mounted(NODE_VEC) { WABI_MOON } else { WABI_STONE },
        if clipboard_mounted(NODE_VEC) { WABI_MOSS } else { WABI_INK },
        "CLIP",
    );
    draw_text(sink, FOOTER_STATUS_ROW, 39, WABI_PAPER, WABI_INK, "buf");
    draw_usize(sink, FOOTER_STATUS_ROW, 43, WABI_PAPER, WABI_INK, shown_len);
    draw_text(sink, FOOTER_STATUS_ROW, 48, WABI_PAPER, WABI_INK, "mode");
    draw_badge(
        sink,
        FOOTER_STATUS_ROW,
        53,
        WABI_MOON,
        WABI_STONE,
        if state.menu_mode == MENU_MODE_AI_API {
            "api"
        } else {
            graph_mode_label(state.graph_mode)
        },
    );
    draw_text(sink, FOOTER_STATUS_ROW, 63, WABI_PAPER, WABI_INK, "ctx");
    draw_badge(
        sink,
        FOOTER_STATUS_ROW,
        67,
        WABI_MOON,
        if state.graph_context == GRAPH_CTX_NONE {
            WABI_STONE
        } else {
            WABI_INDIGO
        },
        graph_context_label(state.graph_context),
    );
}

pub(super) fn draw_footer_input(sink: &ConsoleSink, state: &ShellState) {
    let phase = (state.sigil_frame as usize) / 2;
    fill_band(sink, FOOTER_INPUT_ROW, 0, SCREEN_WIDTH, WABI_PAPER, WABI_INK);
    draw_badge(
        sink,
        FOOTER_INPUT_ROW,
        0,
        WABI_MOON,
        if state.menu_mode == MENU_MODE_AI_API {
            WABI_INDIGO
        } else {
            WABI_STONE
        },
        if state.menu_mode == MENU_MODE_AI_API { "API" } else { "RUN" },
    );
    if state.menu_mode == MENU_MODE_AI_API {
        draw_text(sink, FOOTER_INPUT_ROW, 6, WABI_TEA, WABI_INK, "AI API KEY >");
        if state.api_edit_len == 0 {
            draw_text(
                sink,
                FOOTER_INPUT_ROW,
                20,
                WABI_STONE,
                WABI_INK,
                "type token for this boot session",
            );
        } else {
            let visible_width = SCREEN_WIDTH.saturating_sub(22);
            let start = state.api_edit_len.saturating_sub(visible_width);
            if start > 0 {
                draw_text(sink, FOOTER_INPUT_ROW, 20, WABI_STONE, WABI_INK, "...");
            }
            let col = if start > 0 { 23 } else { 20 };
            draw_bytes(
                sink,
                FOOTER_INPUT_ROW,
                col,
                WABI_MOON,
                WABI_INK,
                &state.api_buffer[start..state.api_edit_len],
            );
        }
    } else {
        let mut visible = [0u8; 128];
        let visible_len = command_display_bytes(state, &mut visible);
        draw_text(sink, FOOTER_INPUT_ROW, 6, WABI_TEA, WABI_INK, ">");

        let available = SCREEN_WIDTH.saturating_sub(9);
        if visible_len == 0 {
            draw_text(
                sink,
                FOOTER_INPUT_ROW,
                8,
                WABI_STONE,
                WABI_INK,
                "show / back / node <vec> / edge <vec> / ask <prompt>",
            );
        } else {
            let start = visible_len.saturating_sub(available);
            draw_bytes(
                sink,
                FOOTER_INPUT_ROW,
                8,
                WABI_MOON,
                WABI_INK,
                &visible[start..visible_len],
            );
        }

        if state.input_lang == IME_MODE_ZH_PINYIN && state.ime_preview_len > 0 {
            let preview_col = 58usize;
            if preview_col < SCREEN_WIDTH {
                draw_text(sink, FOOTER_INPUT_ROW, preview_col, WABI_SAGE, WABI_INK, "py:");
                let remaining = SCREEN_WIDTH.saturating_sub(preview_col + 3);
                let preview_len = state.ime_preview_len.min(remaining);
                draw_bytes(
                    sink,
                    FOOTER_INPUT_ROW,
                    preview_col + 3,
                    WABI_PAPER,
                    WABI_INK,
                    &state.ime_preview[..preview_len],
                );
            }
        }
    }
    draw_repeat(sink, FOOTER_INPUT_ROW, 70, WABI_STONE, WABI_INK, CP437_LIGHT, 8);
    draw_repeat(
        sink,
        FOOTER_INPUT_ROW,
        70 + ((phase * 2) % 6),
        WABI_PAPER,
        WABI_INK,
        CP437_MEDIUM,
        2,
    );
    draw_byte(sink, FOOTER_INPUT_ROW, 79, WABI_STONE, WABI_INK, b'.');
}

pub(super) fn redraw_footer(sink: &ConsoleSink, state: &ShellState, preserve_cursor: bool) {
    if preserve_cursor {
        save_cursor(sink, 0);
    }
    draw_footer_shortcuts(sink, state);
    draw_footer_status(sink, state);
    draw_footer_input(sink, state);
    let _ = preserve_cursor;
    focus_footer_input(sink, state);
}

pub(super) fn clear_rect(sink: &ConsoleSink, top: usize, left: usize, width: usize, height: usize) {
    for row in 0..height {
        fill_band(sink, top + row, left, width, 0, 0);
    }
}

pub(super) fn draw_sigil_layer(sink: &ConsoleSink, top: i32, left: i32, primary_fg: u8, secondary_fg: u8) {
    let top = top.clamp(4, 8) as usize;
    let left = left.clamp(49, 50) as usize;
    for (idx, row) in LIVE_SIGIL_ROWS.iter().enumerate() {
        let fg = if idx % 2 == 0 { primary_fg } else { secondary_fg };
        draw_bytes(sink, top + idx, left, fg, 0, row);
    }
}

pub(super) fn draw_console_sigil(sink: &ConsoleSink, frame: usize) {
    let phase = frame % LIVE_SIGIL_FRAMES;
    let current_x = LIVE_SHAKE_X[phase] as i32;
    let current_y = LIVE_SHAKE_Y[phase] as i32;
    let prev_phase = if phase == 0 { LIVE_SIGIL_FRAMES - 1 } else { phase - 1 };
    let velocity_x = current_x - LIVE_SHAKE_X[prev_phase] as i32;
    let velocity_y = current_y - LIVE_SHAKE_Y[prev_phase] as i32;
    let base_top = LIVE_SIGIL_TOP as i32 + current_y;
    let base_left = LIVE_SIGIL_LEFT as i32 + current_x;
    let primary_fg = match phase {
        0 | 4 => WABI_PAPER,
        1 | 2 => WABI_STONE,
        3 => WABI_MOON,
        5 | 6 => WABI_TEA,
        _ => WABI_SAGE,
    };
    let secondary_fg = match phase {
        0 | 1 => WABI_STONE,
        2 | 3 => WABI_PAPER,
        4 | 5 => WABI_SAGE,
        _ => WABI_TEA,
    };

    clear_rect(
        sink,
        LIVE_SIGIL_TOP.saturating_sub(1),
        LIVE_SIGIL_LEFT.saturating_sub(1),
        LIVE_SIGIL_WIDTH,
        LIVE_SIGIL_HEIGHT,
    );

    draw_sigil_layer(
        sink,
        base_top - velocity_y,
        base_left - velocity_x,
        WABI_STONE,
        WABI_INDIGO,
    );
    draw_sigil_layer(
        sink,
        base_top - velocity_y,
        base_left - velocity_x,
        WABI_STONE,
        WABI_MOSS,
    );
    draw_sigil_layer(sink, base_top, base_left, primary_fg, secondary_fg);

    for (idx, (dy, dx)) in LIVE_SPARKS[phase].iter().enumerate() {
        let row = (base_top + *dy as i32).clamp(4, 9) as usize;
        let col = (base_left + *dx as i32).clamp(49, 51) as usize;
        let (fg, byte) = if idx % 2 == 0 {
            (WABI_PAPER, b'.')
        } else {
            (WABI_STONE, CP437_LIGHT)
        };
        draw_byte(sink, row, col, fg, WABI_INK, byte);
        if velocity_x != 0 || velocity_y != 0 {
            let trail_row = (row as i32 - velocity_y).clamp(4, 9) as usize;
            let trail_col = (col as i32 - velocity_x).clamp(49, 51) as usize;
            draw_byte(sink, trail_row, trail_col, WABI_STONE, WABI_INK, CP437_LIGHT);
        }
    }
}

pub(super) fn redraw_ai_panel(sink: &ConsoleSink, state: &ShellState, preserve_cursor: bool) {
    if preserve_cursor {
        save_cursor(sink, 0);
    }
    draw_ai_panel(sink, state);
    if preserve_cursor {
        restore_cursor(sink, 0);
    }
}

pub(super) fn redraw_console(sink: &ConsoleSink, state: &ShellState) {
    let snapshot = gos_runtime::snapshot();
    clear_canvas(sink);
    set_scroll_top(sink, COMMAND_SCROLL_TOP);
    set_scroll_bottom(sink, COMMAND_SCROLL_BOTTOM);
    draw_runtime_header(sink, state, snapshot);
    draw_command_deck_panel(sink, state, snapshot);
    draw_runtime_gap_flux(sink, state);
    draw_console_sigil(sink, state.sigil_frame as usize);
    draw_ai_panel(sink, state);
    draw_operator_band(sink, state, snapshot);
    goto(sink, COMMAND_SCROLL_TOP, 4);
    save_cursor(sink, 1);
    redraw_footer(sink, state, false);
    focus_footer_input(sink, state);
}
