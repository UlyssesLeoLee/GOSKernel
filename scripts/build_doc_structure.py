"""
GOS 文档重组 + Excel 生成脚本
按日系软件工程阶段分层：项目管理 / 需求定义 / 基本设计 / 详细设计 / 实施计划 / 测试验证 / 运维维护
"""

import os
import shutil
from pathlib import Path
from openpyxl import Workbook
from openpyxl.styles import (
    Font, PatternFill, Alignment, Border, Side, GradientFill
)
from openpyxl.utils import get_column_letter

# ──────────────────────────────────────────────
# 路径
# ──────────────────────────────────────────────
ROOT = Path(__file__).parent.parent
DOC  = ROOT / "doc"

DIRS = {
    "00_项目管理":  DOC / "00_项目管理",
    "01_需求定义":  DOC / "01_需求定义",
    "02_基本设计":  DOC / "02_基本设计",
    "03_详细设计":  DOC / "03_详细设计",
    "04_实施计划":  DOC / "04_实施计划",
    "05_测试验证":  DOC / "05_测试验证",
    "06_运维维护":  DOC / "06_运维维护",
    "06_运维维护/hardening": DOC / "06_运维维护" / "hardening",
}

# ──────────────────────────────────────────────
# 文件搬运映射
# ──────────────────────────────────────────────
MOVES = {
    "00_项目管理": [
        "GOS_GOVERNANCE_v0_2.md",
        "RULE_GRAPH_PRIME.md",
        "GITHUB_DESCRIPTION_020.md",
    ],
    "01_需求定义": [
        "GOS_RUNTIME_v0.1_SPEC.md",
    ],
    "02_基本设计": [
        "GOS_ARCH_v2.md",
        "design_v0_1_master_zh.md",
        "GRAPH_NATIVE_SCHEDULING_zh.md",
    ],
    "03_详细设计": [
        "ADR-001-edge-algebra-constitution.md",
        "ADR-004-mutation-visibility.md",
        "PHASE_B4_DOMAIN_ISOLATION.md",
        "CYPHER_NODE_zh.md",
        "NETWORK_NODE_zh.md",
        "GRAPH_CLI_COMMANDS_zh.md",
    ],
    "04_实施计划": [
        "implementation_plan_v0_1_zh.md",
        "task_v0_1_zh.md",
    ],
    "05_测试验证": [
        "SYSTEM_TEST_REPORT.md",
    ],
    "06_运维维护": [
        "INSTALL_BARE_METAL_zh.md",
    ],
}

HARDENING_LOGS = sorted(DOC.glob("HARDENING_LOG_*.md"))

# ──────────────────────────────────────────────
# 样式工具
# ──────────────────────────────────────────────
FONT_BODY  = "Arial"
FONT_HEAD  = "Arial"

C_NAVY   = "1F3864"   # 深蓝 — 顶级标题背景
C_BLUE   = "2E75B6"   # 中蓝 — 节标题背景
C_LBLUE  = "BDD7EE"   # 浅蓝 — 列标题背景
C_LGREY  = "F2F2F2"   # 浅灰 — 交替行
C_WHITE  = "FFFFFF"
C_GREEN  = "E2EFDA"   # 已完成
C_YELLOW = "FFF2CC"   # 进行中
C_RED    = "FCE4D6"   # 待处理 / 高风险
C_ORANGE = "FCE4D6"

def thin_border():
    s = Side(style="thin", color="BFBFBF")
    return Border(left=s, right=s, top=s, bottom=s)

def cell_style(ws, coord, value,
               bold=False, font_color="000000", font_size=10,
               bg=None, align="left", wrap=False, border=True):
    c = ws[coord]
    c.value = value
    c.font = Font(name=FONT_BODY, bold=bold, color=font_color, size=font_size)
    c.alignment = Alignment(horizontal=align, vertical="center", wrap_text=wrap)
    if bg:
        c.fill = PatternFill("solid", start_color=bg)
    if border:
        c.border = thin_border()
    return c

def header_row(ws, row, cols, bg=C_LBLUE, font_color="000000", font_size=10):
    for col, val in enumerate(cols, 1):
        c = ws.cell(row=row, column=col, value=val)
        c.font = Font(name=FONT_HEAD, bold=True, color=font_color, size=font_size)
        c.fill = PatternFill("solid", start_color=bg)
        c.alignment = Alignment(horizontal="center", vertical="center")
        c.border = thin_border()

def section_header(ws, row, title, ncols, bg=C_BLUE):
    ws.merge_cells(start_row=row, start_column=1, end_row=row, end_column=ncols)
    c = ws.cell(row=row, column=1, value=title)
    c.font = Font(name=FONT_HEAD, bold=True, color=C_WHITE, size=11)
    c.fill = PatternFill("solid", start_color=bg)
    c.alignment = Alignment(horizontal="left", vertical="center")
    c.border = thin_border()

def title_banner(ws, title, subtitle, ncols):
    ws.merge_cells(start_row=1, start_column=1, end_row=2, end_column=ncols)
    c = ws.cell(row=1, column=1, value=title)
    c.font = Font(name=FONT_HEAD, bold=True, color=C_WHITE, size=14)
    c.fill = PatternFill("solid", start_color=C_NAVY)
    c.alignment = Alignment(horizontal="center", vertical="center")
    ws.row_dimensions[1].height = 28
    ws.row_dimensions[2].height = 28

    ws.merge_cells(start_row=3, start_column=1, end_row=3, end_column=ncols)
    c2 = ws.cell(row=3, column=1, value=subtitle)
    c2.font = Font(name=FONT_HEAD, color="595959", size=9, italic=True)
    c2.fill = PatternFill("solid", start_color="D6E4F0")
    c2.alignment = Alignment(horizontal="left", vertical="center")

def set_col_widths(ws, widths):
    for i, w in enumerate(widths, 1):
        ws.column_dimensions[get_column_letter(i)].width = w

def zebra(ws, row):
    bg = C_LGREY if row % 2 == 0 else C_WHITE
    return bg

# ──────────────────────────────────────────────
# Excel 1：项目管理台账
# ──────────────────────────────────────────────
def make_00_project():
    wb = Workbook()
    wb.remove(wb.active)

    # ── Sheet 1: 项目概要 ──
    ws = wb.create_sheet("项目概要")
    title_banner(ws, "GOS 项目管理台账", "版本：V2.13 · 更新：2026-07-01", 5)
    set_col_widths(ws, [18, 28, 18, 18, 28])

    section_header(ws, 4, "一、项目基本信息", 5)
    info = [
        ("项目名称",  "GOS — Graph-Native Operating System Kernel"),
        ("当前版本",  "V2.13"),
        ("文档日期",  "2026-07-01"),
        ("语言",      "Rust（no_std）"),
        ("目标平台",  "x86_64 / AArch64，QEMU + 裸机"),
        ("仓库根",    "E:\\GOSKernel"),
        ("核心理念",  "everything is a graph rewrite"),
    ]
    for i, (k, v) in enumerate(info, 5):
        bg = zebra(ws, i)
        cell_style(ws, f"A{i}", k, bold=True, bg=bg)
        ws.merge_cells(start_row=i, start_column=2, end_row=i, end_column=5)
        c = ws.cell(row=i, column=2, value=v)
        c.font = Font(name=FONT_BODY, size=10)
        c.fill = PatternFill("solid", start_color=bg)
        c.border = thin_border()
        c.alignment = Alignment(vertical="center")

    section_header(ws, 13, "二、里程碑状态", 5, bg=C_NAVY)
    header_row(ws, 14, ["阶段", "目标摘要", "开始日期", "完成日期", "状态"], bg=C_LBLUE)
    milestones = [
        ("Phase A",  "清零全部 legacy island（NodeCell/PluginEntry/try_mount_cell）",     "2026-04", "2026-04-25", "✅ 已完成"),
        ("Phase B",  "补齐原子化底座（domain/CR3/instance/claim/heap/fault）",              "2026-04", "2026-04-26", "✅ 已完成"),
        ("V2.1",     "MutationDispatcher 接入真实 runtime，Cypher 写路径上线",              "2026-06-30", "2026-06-30", "✅ 已完成"),
        ("V2.2",     "RewriteEngine match→guard→emit 骨架 + Supervisor 接入",              "2026-06-30", "2026-06-30", "✅ 已完成"),
        ("V2.3",     "Subscribe 反应式机制 + epoch-diff 空帧跳过",                          "2026-06-30", "2026-06-30", "✅ 已完成"),
        ("V2.6",     "metrics 命令 + Boot Manifest 静态图 + 27条 EdgeAbsent 自愈规则",     "2026-06-30", "2026-06-30", "✅ 已完成"),
        ("V2.8",     "nodes / nodes faulted / nodes summary 命令（ps 类比）",               "2026-07-01", "2026-07-01", "✅ 已完成"),
        ("V2.9",     "boot verify / boot status 命令（systemctl-status 类比）",             "2026-07-01", "2026-07-01", "✅ 已完成"),
        ("V2.10",    "metrics export 命令（机器可读遥测导出）",                             "2026-07-01", "2026-07-01", "✅ 已完成"),
        ("V2.11",    "journal 命令 + decode_kind 修复",                                     "2026-07-01", "2026-07-01", "✅ 已完成"),
        ("V2.12",    "edges 命令 + gos-edge-inspect-harness",                               "2026-07-01", "2026-07-01", "✅ 已完成"),
        ("V2.13",    "graph diff shell 命令 + 结构突变差分环 + 10测试套件",                  "2026-07-01", "2026-07-01", "✅ 已完成"),
        ("Phase C",  "shell/cypher/AI 彻底转为图客户端；CUDA bridge 绑定稳定资源模型",      "计划中", "—", "⏳ 待启动"),
    ]
    STATUS_BG = {"✅ 已完成": C_GREEN, "⏳ 待启动": C_YELLOW, "🔧 进行中": C_LBLUE}
    for i, (ph, goal, s, e, st) in enumerate(milestones, 15):
        bg = zebra(ws, i)
        sbg = STATUS_BG.get(st, bg)
        for col, val in enumerate([ph, goal, s, e, st], 1):
            cc = ws.cell(row=i, column=col, value=val)
            cc.font = Font(name=FONT_BODY, size=10)
            cc.border = thin_border()
            cc.alignment = Alignment(vertical="center", wrap_text=(col == 2))
            cc.fill = PatternFill("solid", start_color=sbg if col == 5 else bg)
    ws.row_dimensions[14].height = 18
    for r in range(15, 15+len(milestones)):
        ws.row_dimensions[r].height = 30

    # ── Sheet 2: Prime 规则台账 ──
    ws2 = wb.create_sheet("Prime规则台账")
    title_banner(ws2, "GOS Graph Prime Rules — 规则台账", "来源：RULE_GRAPH_PRIME.md v0.2", 6)
    set_col_widths(ws2, [8, 28, 40, 18, 10, 14])
    header_row(ws2, 4, ["规则编号", "规则名称", "核心约束", "机械执行器", "优先级", "合规状态"], bg=C_LBLUE)
    rules = [
        ("R-01", "Prime Directive",           "所有系统行为必须表达为 graph structure / execution / supervisor-owned control", "verify-graph-architecture.ps1", "宪法级", "✅"),
        ("R-02", "Bootstrap Rule",            "hypervisor 只做最小引导；steady-state 必须委托 gos_supervisor::service_system_cycle", "cargo check -p gos-kernel", "宪法级", "✅"),
        ("R-03", "Stable Identity Rule",      "每个 node 必须拥有由 plugin_id + local_node_key 派生的稳定 NodeId；VectorAddress 是位置不是身份", "verify-graph-architecture.ps1", "强制", "✅"),
        ("R-04", "Native-First Rule",         "所有新增插件必须是 manifest-native、executor-driven；不得引入新 NodeCell / PluginEntry", "verify-graph-architecture.ps1", "强制", "✅"),
        ("R-05", "Graph-Mediated Cooperation","节点不得直接写别的节点状态页；跨插件协作必须经过 edge / capability / supervisor", "代码评审", "强制", "✅"),
        ("R-06", "Vector-Carrying Graph Rule","所有 NodeSpec / EdgeSpec literal 必须显式声明 vector_ref；None 只用于明确说明的 glue 路径", "verify-graph-architecture.ps1", "强制", "✅"),
        ("R-07", "Public Semantics Rule",     "用户可见系统关系必须在图中真实存在；不能靠代码特判解释的行为 = 架构违规", "代码评审", "强制", "✅"),
        ("R-08", "Zero-New-Legacy Rule",      "不新增 legacy crate；不扩大 allowlist；legacy 路径不得写成推荐架构", "verify-graph-architecture.ps1", "强制", "✅"),
    ]
    for i, (no, name, desc, tool, pri, st) in enumerate(rules, 5):
        bg = zebra(ws2, i)
        for col, val in enumerate([no, name, desc, tool, pri, st], 1):
            cc = ws2.cell(row=i, column=col, value=val)
            cc.font = Font(name=FONT_BODY, size=10)
            cc.border = thin_border()
            cc.alignment = Alignment(vertical="center", wrap_text=(col == 3))
            cc.fill = PatternFill("solid", start_color=bg)
        ws2.row_dimensions[i].height = 36

    # ── Sheet 3: Governance 摘要 ──
    ws3 = wb.create_sheet("治理规则摘要")
    title_banner(ws3, "GOS 治理规则摘要", "来源：GOS_GOVERNANCE_v0_2.md", 4)
    set_col_widths(ws3, [22, 50, 16, 14])
    header_row(ws3, 4, ["治理领域", "规则摘要", "约束来源", "执行方式"], bg=C_LBLUE)
    gov = [
        ("代码口径",      "只描述当前已实现能力；未完成能力不得伪装成已完成",             "GOVERNANCE §1", "文档审查"),
        ("分支策略",      "main 分支为唯一稳定分支；每次 hardening 直接 commit 到 main",  "GOVERNANCE §2", "Git hook"),
        ("提交规范",      "feat/fix/chore/docs 前缀；版本号随 commit 递增",               "GOVERNANCE §3", "CI 检查"),
        ("图原生优先",    "任何新功能必须以 graph node + edge 表达，不得新增过程式逻辑",   "RULE_GRAPH_PRIME R-01", "代码评审"),
        ("Legacy 清零",   "allowlist 为零；不新增 legacy crate；旧路径只允许存量迁出",     "RULE_GRAPH_PRIME R-08", "verify-graph-architecture.ps1"),
        ("测试覆盖",      "每次 hardening 必须附带 host harness；新 shell 命令需 ≥3 测试", "GOVERNANCE §4", "cargo test"),
        ("文档同步",      "架构文档与实现必须实时对齐；术语在所有文档中保持统一",          "GOVERNANCE §5", "文档评审"),
        ("禁止旁路执行",  "禁止 kernel_main 绕过 supervisor 直接 pump / post_signal",     "RULE_GRAPH_PRIME R-02", "verify-graph-architecture.ps1"),
    ]
    for i, row in enumerate(gov, 5):
        bg = zebra(ws3, i)
        for col, val in enumerate(row, 1):
            cc = ws3.cell(row=i, column=col, value=val)
            cc.font = Font(name=FONT_BODY, size=10)
            cc.border = thin_border()
            cc.alignment = Alignment(vertical="center", wrap_text=(col == 2))
            cc.fill = PatternFill("solid", start_color=bg)
        ws3.row_dimensions[i].height = 32

    out = DIRS["00_项目管理"] / "GOS项目管理台账.xlsx"
    wb.save(out)
    print(f"[OK] {out.name}")


# ──────────────────────────────────────────────
# Excel 2：系统需求规格书
# ──────────────────────────────────────────────
def make_01_spec():
    wb = Workbook()
    wb.remove(wb.active)

    # ── Sheet 1: 需求总览 ──
    ws = wb.create_sheet("需求总览")
    title_banner(ws, "GOS 系统需求规格书", "来源：GOS_RUNTIME_v0.1_SPEC.md · RULE_GRAPH_PRIME.md", 7)
    set_col_widths(ws, [10, 24, 45, 12, 10, 12, 16])
    header_row(ws, 4, ["需求编号", "需求名称", "需求描述", "需求类型", "优先级", "实现阶段", "当前状态"], bg=C_LBLUE)
    reqs = [
        # 功能需求
        ("FR-001", "图统一执行语义",       "节点执行采用事件驱动+数据流可选的混合模型；node 是可调度执行单元，edge 是可授权通信与依赖关系", "功能", "P0", "Phase A", "✅ 已实现"),
        ("FR-002", "Hybrid 调度器",        "默认 Hybrid Scheduler：事件优先队列 + 数据就绪队列 + 批处理器；CPU 负责图控制面，GPU 负责批处理数据面", "功能", "P0", "Phase A", "✅ 已实现"),
        ("FR-003", "三层寻址内存模型",     "Physical / Logical / Vector 三层寻址；引用语义统一为 Capability Handle", "功能", "P0", "Phase B", "✅ 已实现"),
        ("FR-004", "capability 安全模型",  "以 capability 为唯一权能，edge ACL 为主要访问控制面；沙箱分层：WASM 为默认不可信执行容器", "功能", "P0", "Phase B", "✅ 已实现"),
        ("FR-005", "Boot 模型",            "root node → init graph → 基于证书验证的安全启动；hypervisor 只负责最小引导", "功能", "P0", "Phase A", "✅ 已实现"),
        ("FR-006", "Graph FS",             "内容寻址对象库（Merkle-DAG）+ CoW 快照/克隆 + 流式增量复制", "功能", "P1", "Phase C", "⏳ 计划中"),
        ("FR-007", "POSIX 兼容层",         "POSIX syscall 子集→图 syscalls 映射的可跑通路径", "功能", "P2", "Phase C", "⏳ 计划中"),
        ("FR-008", "Supervisor 控制面",    "ModuleDescriptor / ModuleDomain / NodeInstance / ResourceId / ClaimId / LeaseEpoch / HeapQuota 全套控制面对象", "功能", "P0", "Phase B", "✅ 已实现"),
        ("FR-009", "Plugin 热插拔",        "插件采用 manifest-native / executor-driven 模型；支持热替换，NodeId 在迁移中保持稳定", "功能", "P1", "Phase B", "✅ 已实现"),
        ("FR-010", "图控制 CLI",           "k-shell 提供 show / node / edge / back / where / activate / spawn 等图控制命令", "功能", "P0", "Phase A", "✅ 已实现"),
        ("FR-011", "Cypher 查询子集",      "k-cypher 提供受控 Cypher v1 子集用于浏览 node / edge / CALL activate / spawn / route", "功能", "P1", "Phase A", "✅ 已实现"),
        ("FR-012", "Subscribe 反应式机制", "Refer 边携带 reactive 属性；B 被 mutate 时 engine 自动向 A 传播 Send(changed)", "功能", "P1", "V2.3", "✅ 已实现"),
        ("FR-013", "Metrics 可观测性",     "metrics 命令输出图运行时指标；metrics export 输出机器可读格式", "功能", "P1", "V2.6/V2.10", "✅ 已实现"),
        ("FR-014", "图差分（graph diff）", "graph diff 命令检测结构突变；结构突变差分环持续监控图变化", "功能", "P1", "V2.13", "✅ 已实现"),
        ("FR-015", "journal 审计日志",     "journal 命令输出 Mutation / Fault / Epoch 事件日志，支持 decode_kind", "功能", "P1", "V2.11", "✅ 已实现"),
        # 非功能需求
        ("NFR-001", "实现语言",            "核心内核使用 Rust（no_std）；严格遵守 cargo clippy 零警告策略", "非功能", "P0", "全阶段", "✅ 持续"),
        ("NFR-002", "目标架构",            "x86_64 / AArch64；支持 IOMMU；QEMU + 裸机双目标", "非功能", "P0", "全阶段", "✅ 已验证"),
        ("NFR-003", "测试覆盖",            "每次硬化交付必须附带 host harness；关键路径需 host + QEMU smoke 双覆盖", "非功能", "P0", "全阶段", "✅ 持续"),
        ("NFR-004", "可观测性",            "所有关键状态变化必须通过 graph mutation 表达并可被 shell / cypher 浏览", "非功能", "P1", "全阶段", "✅ 持续"),
        ("NFR-005", "延后项：GPU 深度优化", "GPU 深度优化、分布式强一致数据面、Windows/ELF 二进制直接运行均为 v0.1 范围外", "非功能", "P3", "未来", "📋 延后"),
    ]
    STATUS_BG = {"✅ 已实现": C_GREEN, "⏳ 计划中": C_YELLOW, "✅ 持续": C_GREEN, "📋 延后": C_LGREY}
    PRI_BG = {"P0": "FCE4D6", "P1": C_YELLOW, "P2": C_GREEN, "P3": C_LGREY}
    for i, row in enumerate(reqs, 5):
        bg = zebra(ws, i)
        for col, val in enumerate(row, 1):
            cc = ws.cell(row=i, column=col, value=val)
            cc.font = Font(name=FONT_BODY, size=10)
            cc.border = thin_border()
            cc.alignment = Alignment(vertical="center", wrap_text=(col == 3))
            if col == 7:
                cc.fill = PatternFill("solid", start_color=STATUS_BG.get(val, bg))
            elif col == 5:
                cc.fill = PatternFill("solid", start_color=PRI_BG.get(val, bg))
            else:
                cc.fill = PatternFill("solid", start_color=bg)
        ws.row_dimensions[i].height = 36

    # ── Sheet 2: 关键设计决策 ──
    ws2 = wb.create_sheet("关键设计决策")
    title_banner(ws2, "GOS 关键设计决策清单", "来源：GOS_RUNTIME_v0.1_SPEC.md §决策", 5)
    set_col_widths(ws2, [12, 22, 50, 16, 12])
    header_row(ws2, 4, ["决策编号", "决策域", "决策内容", "决策日期", "状态"], bg=C_LBLUE)
    decisions = [
        ("D-01", "执行模型", "node 是可调度执行单元；edge 是可授权通信与依赖关系；统一采用事件驱动 + 可选数据流确定性层；node 以显式状态机执行，保证可暂停/可快照/可迁移", "v0.1 基线", "✅ 确定"),
        ("D-02", "调度器",   "混合调度：dataflow / event / priority 三队列；CPU 负责图控制面，GPU 负责批处理数据面；确定性分离", "v0.1 基线", "✅ 确定"),
        ("D-03", "内存模型", "三层寻址 Physical / Logical / Vector；Buffer 对象 + placement policy 表达数据位置；Capability Handle 统一引用语义；v0.1 不做全局追踪 GC，采用 RC + 弱引用", "v0.1 基线", "✅ 确定"),
        ("D-04", "安全模型", "capability 为唯一权能；edge ACL 为主访控面；沙箱分层：WASM 不可信容器 + 可选 eBPF 管控；策略框架 hooks + 策略插件（类 LSM）", "v0.1 基线", "✅ 确定"),
        ("D-05", "兼容层",   "建立 POSIX syscall → 图 syscalls 映射的可跑通路径；v0.1 提供子集", "v0.1 基线", "⏳ 计划中"),
        ("D-06", "Graph FS", "对象存储内容寻址；CoW 快照 + 克隆；Merkle-DAG；流式增量复制", "v0.1 基线", "⏳ 计划中"),
        ("D-07", "边代数",   "4 primitive（Refer / Send / Bind / Grant）+ 4 属性（persistent / exclusive / cardinality / reactive）；现有 9 条边全部降级为命名点；一旦批准不可向后兼容修改", "ADR-001 2026-06-08", "📋 提案"),
        ("D-08", "Mutation 可见性", "Cypher Mutation 采用 Epoch-Published 写后读一致性语义；同 Epoch 内写入在 Epoch 结束时统一可见", "ADR-004 2026-06-30", "✅ 已批准"),
    ]
    for i, row in enumerate(decisions, 5):
        bg = zebra(ws2, i)
        for col, val in enumerate(row, 1):
            cc = ws2.cell(row=i, column=col, value=val)
            cc.font = Font(name=FONT_BODY, size=10)
            cc.border = thin_border()
            cc.alignment = Alignment(vertical="center", wrap_text=(col == 3))
            cc.fill = PatternFill("solid", start_color=bg)
        ws2.row_dimensions[i].height = 40

    out = DIRS["01_需求定义"] / "GOS系统需求规格书.xlsx"
    wb.save(out)
    print(f"[OK] {out.name}")


# ──────────────────────────────────────────────
# Excel 3：基本设计书
# ──────────────────────────────────────────────
def make_02_arch():
    wb = Workbook()
    wb.remove(wb.active)

    # ── Sheet 1: 模块职责表 ──
    ws = wb.create_sheet("模块职责表")
    title_banner(ws, "GOS 基本设计书 — 模块职责表", "来源：GOS_ARCH_v2.md · design_v0_1_master_zh.md", 5)
    set_col_widths(ws, [18, 14, 50, 14, 12])
    header_row(ws, 4, ["Crate 名称", "分类", "当前职责", "依赖关系", "状态"], bg=C_LBLUE)

    section_header(ws, 5, "核心 Crate", 5)
    core = [
        ("hypervisor",    "引导核心", "最小引导、builtin graph bootstrap、steady-state handoff；禁止直接 pump / plugin_main",       "gos-protocol, gos-supervisor, gos-runtime", "✅ 稳定"),
        ("gos-protocol",  "公共 ABI",  "graph 类型公共定义；module / instance / resource / heap 协议；edge 代数 primitive 定义",     "无（基底）", "✅ 稳定"),
        ("gos-runtime",   "图执行引擎","node/edge 注册、节点激活、边路由、capability 解析、图摘要、Subscribe 反应式传播",             "gos-protocol", "✅ 稳定"),
        ("gos-supervisor","控制面",   "module descriptor / domain / instance lane / claim / heap grant / fault / system cycle",   "gos-protocol, gos-runtime", "✅ 稳定"),
        ("gos-hal",       "硬件抽象",  "向量地址（VectorAddress）与元数据空间；低层兼容性底层支持",                                 "无（基底）", "✅ 稳定"),
        ("gos-loader",    "加载器",   "保留在 workspace 但不在 kernel_main 主启动路径；为未来 ELF 模块装载准备",                    "gos-protocol", "🔧 待收口"),
    ]
    for i, row in enumerate(core, 6):
        bg = zebra(ws, i)
        for col, val in enumerate(row, 1):
            cc = ws.cell(row=i, column=col, value=val)
            cc.font = Font(name=FONT_BODY, size=10)
            cc.border = thin_border()
            cc.alignment = Alignment(vertical="center", wrap_text=(col == 3))
            cc.fill = PatternFill("solid", start_color=bg)
        ws.row_dimensions[i].height = 36

    section_header(ws, 12, "原生图节点 Crate", 5)
    nodes = [
        ("k-shell",     "图终端",   "图控制终端、graph CLI（show/node/edge/back/where/activate/spawn）、theme.current、clipboard.mount、输入历史", "gos-runtime, k-vga, k-cypher", "✅ 稳定"),
        ("k-cypher",    "查询客户端","受控 Cypher v1 子集：MATCH / CALL activate / CALL spawn / CALL route；不支持图写入或事务",  "gos-runtime", "✅ 稳定"),
        ("k-ai",        "AI 控制",  "AI supervisor client / control-plane consumer；走 supervisor 可审计路径",                   "gos-supervisor", "✅ 稳定"),
        ("k-cuda-host", "CUDA桥",   "host-backed CUDA bridge；submit / demo / reset / status",                                 "gos-protocol", "✅ 稳定"),
        ("k-net",       "网络节点", "原生 uplink driver node；net status / probe / reset；QEMU e1000 虚拟网卡接入",               "gos-protocol", "✅ 稳定"),
        ("k-vga",       "显示输出", "文本显示、调色板管理、终端输出；帧驱动由 PIT 中断 ~410 Hz 触发",                             "gos-runtime", "✅ 稳定"),
        ("k-ime",       "输入法",   "输入法控制 node；Ctrl+L 切换语言模式",                                                     "k-shell", "✅ 稳定"),
        ("k-mouse",     "指针输入", "指针与显示输入 node",                                                                      "gos-runtime", "✅ 稳定"),
    ]
    for i, row in enumerate(nodes, 13):
        bg = zebra(ws, i)
        for col, val in enumerate(row, 1):
            cc = ws.cell(row=i, column=col, value=val)
            cc.font = Font(name=FONT_BODY, size=10)
            cc.border = thin_border()
            cc.alignment = Alignment(vertical="center", wrap_text=(col == 3))
            cc.fill = PatternFill("solid", start_color=bg)
        ws.row_dimensions[i].height = 36

    # ── Sheet 2: 启动序列 ──
    ws2 = wb.create_sheet("启动序列")
    title_banner(ws2, "GOS 启动序列设计", "来源：GOS_ARCH_v2.md §二", 5)
    set_col_widths(ws2, [8, 22, 48, 20, 14])
    header_row(ws2, 4, ["步骤", "调用入口", "执行内容", "前置条件", "状态"], bg=C_LBLUE)
    boot = [
        ("1", "hypervisor::kernel_main",             "开启 CPU 必要特性；初始化 gos-hal::vaddr 与 gos-hal::meta",                              "—",                            "✅"),
        ("2", "gos_supervisor::bootstrap()",         "建立 supervisor 控制面；安装 builtin module descriptors",                                 "步骤1完成",                    "✅"),
        ("3", "builtin_bundle::boot_builtin_graph()", "发现 builtin plugins（21个）；注册 manifest / node / edge / capability import/export；启动引导节点", "步骤2完成", "✅"),
        ("4", "gos_supervisor::realize_boot_modules()","为模块准备 domain / capability / control-plane 视角",                                   "步骤3完成",                    "✅"),
        ("5", "init_kernel_tier_drivers()",           "k_gdt → k_idt → k_pic 同步 init；activate_kernel_tier_nodes() 激活 Kernel-tier 节点",    "步骤4完成，中断未启用",        "✅"),
        ("6", "interrupts::enable()",                "开启硬件中断；PIT ~410 Hz 开始驱动 k-shell 周期重绘",                                      "步骤5完成",                    "✅"),
        ("7", "gos_supervisor::service_system_cycle()","成为 steady-state 统一服务入口；App-tier 节点在此 lazy 激活",                           "步骤6完成",                    "✅"),
    ]
    for i, row in enumerate(boot, 5):
        bg = zebra(ws2, i)
        for col, val in enumerate(row, 1):
            cc = ws2.cell(row=i, column=col, value=val)
            cc.font = Font(name=("Courier New" if col == 2 else FONT_BODY), size=10)
            cc.border = thin_border()
            cc.alignment = Alignment(vertical="center", wrap_text=(col in (3,4)))
            cc.fill = PatternFill("solid", start_color=bg)
        ws2.row_dimensions[i].height = 42

    # ── Sheet 3: 边语义表 ──
    ws3 = wb.create_sheet("边语义表")
    title_banner(ws3, "GOS 边语义设计表", "来源：GOS_ARCH_v2.md §3.2 · ADR-001", 7)
    set_col_widths(ws3, [14, 14, 14, 14, 18, 38, 12])
    header_row(ws3, 4, ["边名称", "Refer", "Send", "Bind", "Grant/属性", "语义说明", "实现状态"], bg=C_LBLUE)
    edges = [
        ("Depend",    "✓", "—", "—", "—",              "A 依赖 B 就绪才 fire；依赖语义在 A 的 fire-guard，engine 维护反向 readiness 索引", "✅"),
        ("Signal",    "✓", "✓", "—", "cardinality=one", "最弱因果边，fire-and-forget；A 发送一次信号给 B",                                 "✅"),
        ("Stream",    "✓", "✓", "—", "cardinality=many","时间维度展开的 Signal；持续数据流",                                               "✅"),
        ("Call",      "✓", "✓", "—", "Grant(reply-cap)", "Grant 给被调方一次性 reply-cap；Return 走 reply-cap 回来",                        "✅"),
        ("Return",    "✓", "✓", "—", "cardinality=one", "在 Call 的 reply-cap 上反向 Send；与 Signal 同 form，差异在 node role",           "✅"),
        ("Spawn",     "✓", "✓", "✓", "cardinality=one", "Send(create-intent) + Bind(parent→child)；父节点消亡时影响子节点",               "✅"),
        ("Sync",      "✓", "✓", "—", "双向 one",        "屏障语义在双方 fire-guard（rendezvous predicate），不在边上",                    "✅"),
        ("Mount",     "✓", "—", "✓", "exclusive=false", "非排他生命周期挂载；clipboard.mount 即此；多个 node 可同时挂载",                  "✅"),
        ("Use",       "✓", "—", "✓", "exclusive=true,Grant", "排他 + 授权 + 生命周期；theme.current -[Use]-> theme.wabi 即此",           "✅"),
        ("Subscribe", "✓", "—", "—", "reactive=region", "不需新 primitive：带 reactive 属性的 Refer；B mutate 时自动向 A 传播 Send(changed)", "✅"),
    ]
    for i, row in enumerate(edges, 5):
        bg = zebra(ws3, i)
        for col, val in enumerate(row, 1):
            cc = ws3.cell(row=i, column=col, value=val)
            cc.font = Font(name=FONT_BODY, size=10)
            cc.border = thin_border()
            cc.alignment = Alignment(vertical="center", wrap_text=(col == 6), horizontal="center" if col in (2,3,4,7) else "left")
            cc.fill = PatternFill("solid", start_color=bg)
        ws3.row_dimensions[i].height = 36

    out = DIRS["02_基本设计"] / "GOS基本设计书.xlsx"
    wb.save(out)
    print(f"[OK] {out.name}")


# ──────────────────────────────────────────────
# Excel 4：详细设计书
# ──────────────────────────────────────────────
def make_03_detail():
    wb = Workbook()
    wb.remove(wb.active)

    # ── Sheet 1: ADR 决策记录 ──
    ws = wb.create_sheet("ADR决策记录")
    title_banner(ws, "GOS 架构决策记录（ADR）台账", "来源：ADR-001 · ADR-004", 7)
    set_col_widths(ws, [10, 24, 12, 12, 48, 14, 10])
    header_row(ws, 4, ["ADR编号", "决策标题", "决策日期", "决策层级", "核心决策内容", "影响范围", "状态"], bg=C_LBLUE)
    adrs = [
        ("ADR-001", "边代数宪法（Edge Algebra Constitution）",
         "2026-06-08", "宪法级",
         "定义 GOS V2 最小正交边代数：4 primitive（Refer/Send/Bind/Grant）+ 4 属性（persistent/exclusive/cardinality/reactive）；现有 9 条边全部降级为命名点；批准后不可向后兼容修改",
         "gos-protocol, runtime, verifier", "📋 提案"),
        ("ADR-004", "Cypher Mutation 可见性语义（Epoch-Published）",
         "2026-06-30", "架构级",
         "Cypher Mutation 采用 Epoch-Published 写后读一致性模型；同 Epoch 内写入在 Epoch 结束时统一发布可见；runtime 不提供行内写后读保证；property test 8/8 全绿",
         "k-cypher, gos-runtime, MutationDispatcher", "✅ 已批准"),
    ]
    for i, row in enumerate(adrs, 5):
        bg = zebra(ws, i)
        for col, val in enumerate(row, 1):
            cc = ws.cell(row=i, column=col, value=val)
            cc.font = Font(name=FONT_BODY, size=10)
            cc.border = thin_border()
            cc.alignment = Alignment(vertical="center", wrap_text=(col == 5))
            cc.fill = PatternFill("solid", start_color=bg)
        ws.row_dimensions[i].height = 60

    # ── Sheet 2: CLI 命令规格 ──
    ws2 = wb.create_sheet("CLI命令规格")
    title_banner(ws2, "GOS k-shell CLI 命令规格表", "来源：GRAPH_CLI_COMMANDS_zh.md", 6)
    set_col_widths(ws2, [30, 40, 14, 14, 10, 12])
    header_row(ws2, 4, ["命令语法", "功能说明", "命令分类", "前置上下文", "副作用", "实现状态"], bg=C_LBLUE)
    cmds = [
        # 图导航
        ("show",                   "初始时进入 overview；在 node/edge 上下文里切换另一侧视图",    "图导航", "任意",           "无", "✅"),
        ("show next",              "当前 overview/list 下一页",                                  "图导航", "overview/list",  "无", "✅"),
        ("show prev",              "当前 overview/list 上一页",                                  "图导航", "overview/list",  "无", "✅"),
        ("node <vector>",          "选中并显示一个 node；进入 node 上下文",                      "图导航", "任意",           "无", "✅"),
        ("edge <vector>",          "选中并显示一个 edge；进入 edge 上下文",                      "图导航", "任意",           "无", "✅"),
        ("node",                   "显示当前已选 node 详情",                                     "图导航", "node 上下文",    "无", "✅"),
        ("edge",                   "显示当前已选 edge 详情",                                     "图导航", "edge 上下文",    "无", "✅"),
        ("where",                  "显示当前 node/edge 选择状态；显示 DEGRADED/restarts 信息",   "图导航", "任意",           "无", "✅"),
        ("back",                   "返回上一层 graph 视图",                                      "图导航", "任意",           "无", "✅"),
        ("select clear",           "清空选择与图上下文",                                         "图导航", "任意",           "清空", "✅"),
        # 图操作
        ("activate",               "激活当前选中 node",                                          "图操作", "node 已选",      "触发 node", "✅"),
        ("spawn",                  "向当前选中 node 发送 Spawn { payload: 0 }",                  "图操作", "node 已选",      "创建实例", "✅"),
        # 可观测性
        ("nodes",                  "列出所有 node（ps 类比）",                                   "可观测", "任意",           "无", "✅"),
        ("nodes faulted",          "列出 faulted 状态 node",                                    "可观测", "任意",           "无", "✅"),
        ("nodes summary",          "输出 node 统计摘要",                                         "可观测", "任意",           "无", "✅"),
        ("edges",                  "列出所有 edge 及其类型",                                     "可观测", "任意",           "无", "✅"),
        ("metrics",                "输出图运行时指标（node数/edge数/信号队列/epoch）",            "可观测", "任意",           "无", "✅"),
        ("metrics export",         "机器可读格式导出遥测数据",                                   "可观测", "任意",           "无", "✅"),
        ("journal",                "输出 Mutation/Fault/Epoch 审计日志",                         "可观测", "任意",           "无", "✅"),
        ("graph diff",             "检测图结构突变；与上次快照对比输出差异",                      "可观测", "任意",           "无", "✅"),
        # Boot 管理
        ("boot verify",            "验证 Boot Manifest 静态图完整性；检查 EdgeAbsent 自愈规则",  "Boot",   "任意",           "无", "✅"),
        ("boot status",            "输出 boot manifest 报告（systemctl-status 类比）",           "Boot",   "任意",           "无", "✅"),
        # 主题
        ("theme",                  "显示当前主题状态与主题节点",                                 "主题",   "任意",           "无", "✅"),
        ("theme wabi",             "令 theme.current -[use]-> theme.wabi",                      "主题",   "任意",           "切换调色板", "✅"),
        ("theme shoji",            "令 theme.current -[use]-> theme.shoji",                     "主题",   "任意",           "切换调色板", "✅"),
        # 剪贴板
        ("clipboard",              "显示 clipboard.mount 状态和当前挂载边",                      "剪贴板", "任意",           "无", "✅"),
        ("clipboard clear",        "清空共享剪贴板内容",                                         "剪贴板", "任意",           "清空内容", "✅"),
        ("clipboard mount <vec>",  "给某 node 增加 -[mount]-> clipboard.mount",                 "剪贴板", "任意",           "新增边", "✅"),
        ("clipboard unmount <vec>","删除某 node 到 clipboard.mount 的挂载边",                   "剪贴板", "任意",           "删除边", "✅"),
        # 网络
        ("net / net status",       "查看 k-net 当前 uplink 状态",                               "网络",   "任意",           "无", "✅"),
        ("net probe",              "重新扫描 PCI 并刷新网卡状态",                                "网络",   "任意",           "触发探测", "✅"),
        ("net reset",              "重新初始化网卡寄存器并打印状态",                              "网络",   "任意",           "重置硬件", "✅"),
        # Cypher
        ("cypher <query>",         "把受控 Cypher v1 查询发给 k-cypher",                        "Cypher", "任意",           "可能触发路由", "✅"),
        ("MATCH ...",              "直接输入 Cypher 语句，无需前缀",                              "Cypher", "任意",           "可能触发路由", "✅"),
        # CUDA / AI
        ("cuda / cuda status",     "查看 host-backed CUDA bridge 状态",                         "CUDA",   "任意",           "无", "✅"),
        ("cuda submit <job>",      "提交一条 host-backed job",                                   "CUDA",   "任意",           "提交作业", "✅"),
        ("ai / ask <prompt>",      "进入 AI API 编辑器 / 发送 prompt 到 AI chat lane",           "AI",     "任意",           "发送 API 请求", "✅"),
    ]
    for i, row in enumerate(cmds, 5):
        bg = zebra(ws2, i)
        for col, val in enumerate(row, 1):
            cc = ws2.cell(row=i, column=col, value=val)
            cc.font = Font(name=("Courier New" if col == 1 else FONT_BODY), size=10)
            cc.border = thin_border()
            cc.alignment = Alignment(vertical="center", wrap_text=(col == 2))
            cc.fill = PatternFill("solid", start_color=bg)
        ws2.row_dimensions[i].height = 28

    # ── Sheet 3: 节点规格 ──
    ws3 = wb.create_sheet("节点规格")
    title_banner(ws3, "GOS 原生图节点规格表", "来源：CYPHER_NODE_zh.md · NETWORK_NODE_zh.md · GOS_ARCH_v2.md", 7)
    set_col_widths(ws3, [16, 14, 16, 36, 24, 14, 12])
    header_row(ws3, 4, ["节点名称", "向量地址", "插件 Crate", "主要职责", "导出 Capability", "实现模型", "状态"], bg=C_LBLUE)
    nodes_spec = [
        ("shell.entry",       "6.0.0.0",  "k-shell",      "图控制终端入口；接收键盘输入；渲染图视图；路由图命令",         "graph-cli, clipboard, theme-client", "manifest-native", "✅"),
        ("theme.wabi",        "6.1.1.0",  "k-shell",      "wabi 主题调色板定义节点",                                  "theme-palette", "manifest-native", "✅"),
        ("theme.shoji",       "6.1.2.0",  "k-shell",      "shoji 主题调色板定义节点",                                 "theme-palette", "manifest-native", "✅"),
        ("theme.current",     "6.1.3.0",  "k-shell",      "当前主题状态持有者；排他 Use edge 指向 wabi 或 shoji",       "theme-current", "manifest-native", "✅"),
        ("clipboard.mount",   "6.1.4.0",  "k-shell",      "共享剪贴板挂载节点；非排他 Mount；支持 Ctrl+C/X/V",          "clipboard", "manifest-native", "✅"),
        ("cypher.query",      "（动态）", "k-cypher",     "受控 Cypher v1 子集；MATCH / CALL activate / spawn / route；不支持事务写入", "cypher-query", "manifest-native", "✅"),
        ("ai.supervisor",     "（动态）", "k-ai",         "AI supervisor client；走 supervisor 可审计路径；接受 ask 命令", "ai-chat", "manifest-native", "✅"),
        ("cuda.bridge",       "6.7.0.0",  "k-cuda-host",  "host-backed CUDA bridge；submit / demo / reset / status", "cuda-host", "manifest-native", "✅"),
        ("net.uplink",        "（动态）", "k-net",        "原生网络 driver node；QEMU e1000 虚拟网卡；net probe/reset", "net-uplink", "manifest-native", "✅"),
        ("vga.output",        "（动态）", "k-vga",        "文本显示 + 调色板管理；帧驱动由 PIT ~410 Hz 触发",           "vga-frame", "manifest-native", "✅"),
        ("ime.controller",    "（动态）", "k-ime",        "输入法控制；Ctrl+L 切换语言",                              "ime-switch", "manifest-native", "✅"),
        ("mouse.input",       "（动态）", "k-mouse",      "指针与显示输入节点",                                       "mouse-event", "manifest-native", "✅"),
    ]
    for i, row in enumerate(nodes_spec, 5):
        bg = zebra(ws3, i)
        for col, val in enumerate(row, 1):
            cc = ws3.cell(row=i, column=col, value=val)
            cc.font = Font(name=FONT_BODY, size=10)
            cc.border = thin_border()
            cc.alignment = Alignment(vertical="center", wrap_text=(col == 4))
            cc.fill = PatternFill("solid", start_color=bg)
        ws3.row_dimensions[i].height = 36

    # ── Sheet 4: 地址空间隔离设计 ──
    ws4 = wb.create_sheet("地址空间隔离设计")
    title_banner(ws4, "Phase B.4 地址空间隔离设计摘要", "来源：PHASE_B4_DOMAIN_ISOLATION.md", 5)
    set_col_widths(ws4, [12, 28, 48, 14, 12])
    header_row(ws4, 4, ["子阶段", "设计目标", "技术要点", "交付物", "状态"], bg=C_LBLUE)
    b4 = [
        ("B.4.1", "Domain PML4 构造 + 可观察性",         "每个 ModuleDomain 持有独立 PML4 页表；supervisor 可查询 domain 内存布局",                  "DomainPml4 struct + inspect API", "✅"),
        ("B.4.2", "Domain-aware 页面映射",               "模块镜像映射进入各自 domain PML4；内核共享区通过 PML4 entry 复制",                          "map_into_domain() + kernel_shared_map()", "✅"),
        ("B.4.3", "IST stacks + CPU-fault dispatch hook","每个 domain 拥有独立 IST stack；CPU fault 通过 hook 转发给 supervisor fault_module",        "IST stack allocator + fault_dispatch_hook", "✅"),
        ("B.4.4", "CR3 trampoline + native dispatch RAII","CR3 切换封装为 RAII guard；native dispatch 自动保存/恢复 CR3；tramploine 最小汇编存根",    "Cr3Guard + dispatch_native_raii()", "✅"),
        ("B.4.5", "跨域 capability invocation",          "跨 domain 调用必须通过 Grant 边路径；capability token 传递经过 supervisor 校验",            "cross_domain_cap_invoke() + Grant路径验证", "✅（结构已具备，端到端验证待 B.4.6.x）"),
        ("B.4.6", "ELF loader 最小切片（解析）",         "解析 ELF header / program header；支持 PT_LOAD segment；relocation / symbol 加载在后续切片", "elf_parse() + segment_load_plan()", "✅（relocation/symbol/loading 后续独立切片）"),
    ]
    for i, row in enumerate(b4, 5):
        bg = zebra(ws4, i)
        for col, val in enumerate(row, 1):
            cc = ws4.cell(row=i, column=col, value=val)
            cc.font = Font(name=FONT_BODY, size=10)
            cc.border = thin_border()
            cc.alignment = Alignment(vertical="center", wrap_text=(col in (3,4)))
            cc.fill = PatternFill("solid", start_color=bg)
        ws4.row_dimensions[i].height = 42

    out = DIRS["03_详细设计"] / "GOS详细设计书.xlsx"
    wb.save(out)
    print(f"[OK] {out.name}")


# ──────────────────────────────────────────────
# Excel 5：实施计划书
# ──────────────────────────────────────────────
def make_04_impl():
    wb = Workbook()
    wb.remove(wb.active)

    # ── Sheet 1: 阶段路线图 ──
    ws = wb.create_sheet("阶段路线图")
    title_banner(ws, "GOS 实施计划书 — 阶段路线图", "来源：implementation_plan_v0_1_zh.md", 7)
    set_col_widths(ws, [10, 22, 52, 14, 14, 10, 12])
    header_row(ws, 4, ["阶段", "子目标", "具体交付物", "开始", "完成", "优先级", "状态"], bg=C_LBLUE)

    section_header(ws, 5, "Phase A — 清零 legacy island", 7)
    phase_a = [
        ("A.1", "迁移全部 legacy crate",
         "k-panic / k-serial / k-gdt / k-cpuid / k-pic → manifest-native/executor-driven",
         "2026-04", "2026-04-25", "P0", "✅"),
        ("A.2", "清零 allowlist",
         "k-pit / k-ps2 / k-idt / k-pmm / k-vmm / k-heap 全部迁出；BuiltinModule 仅剩 Native 变体；allowlist 为零",
         "2026-04", "2026-04-25", "P0", "✅"),
        ("A.3", "文档更新",
         "架构文档不再将 legacy 作为推荐路径；RULE_GRAPH_PRIME 更新为零新增 legacy 口径",
         "2026-04", "2026-04-25", "P1", "✅"),
    ]
    for i, row in enumerate(phase_a, 6):
        bg = zebra(ws, i)
        for col, val in enumerate(row, 1):
            cc = ws.cell(row=i, column=col, value=val)
            cc.font = Font(name=FONT_BODY, size=10)
            cc.border = thin_border()
            cc.alignment = Alignment(vertical="center", wrap_text=(col == 3))
            cc.fill = PatternFill("solid", start_color=C_GREEN)
        ws.row_dimensions[i].height = 36

    section_header(ws, 9, "Phase B — 补齐原子化底座", 7)
    phase_b = [
        ("B.1", "Fault attribution bridge",   "runtime ExecStatus::Fault → supervisor fault_module 路径打通",                                     "2026-04", "2026-04-26", "P0", "✅"),
        ("B.2", "Instance 调度模型",           "NodeTemplate → NodeInstance 绑定；supervisor lane-class 调度 → runtime pump",                     "2026-04", "2026-04-26", "P0", "✅"),
        ("B.3", "Per-instance HeapQuota",      "每实例私有 heap + k-heap backend + 不变式扫描",                                                    "2026-04", "2026-04-26", "P0", "✅"),
        ("B.4", "地址空间隔离（B.4.1~B.4.6）", "Domain PML4 / page mapping / IST stacks / CR3 trampoline / cap invocation / ELF loader（见详细设计）", "2026-04", "2026-04-26", "P0", "✅"),
        ("B.5", "Degraded mode + fault telemetry","FaultKernelDegraded 真实路径；Restart/RestartAlways 连续重启自动降级；fault envelope 遥测",   "2026-04", "2026-04-25", "P0", "✅"),
    ]
    for i, row in enumerate(phase_b, 10):
        bg = zebra(ws, i)
        for col, val in enumerate(row, 1):
            cc = ws.cell(row=i, column=col, value=val)
            cc.font = Font(name=FONT_BODY, size=10)
            cc.border = thin_border()
            cc.alignment = Alignment(vertical="center", wrap_text=(col == 3))
            cc.fill = PatternFill("solid", start_color=C_GREEN)
        ws.row_dimensions[i].height = 36

    section_header(ws, 15, "Phase C — 图原生控制面（待启动）", 7)
    phase_c = [
        ("C.1", "shell 纯图客户端化",  "shell 只保留图客户端与控制职责；移除所有过程式旁路逻辑",                      "计划中", "—", "P1", "⏳"),
        ("C.2", "Cypher 严格子集",     "cypher 行为继续严格限制在受控子集；文档与实现保持对齐",                       "计划中", "—", "P1", "⏳"),
        ("C.3", "AI 可审计路径",       "AI 控制面统一走 supervisor / runtime 可审计路径",                           "计划中", "—", "P2", "⏳"),
        ("C.4", "CUDA bridge 绑定底座","CUDA bridge 绑定稳定的 resource / instance 模型",                          "计划中", "—", "P2", "⏳"),
        ("C.5", "开发者体验增强",      "观测、可视化、开发工作流、查询体验在底座稳定后推进；不为 UI/AI/GPU 绕开底座", "计划中", "—", "P3", "⏳"),
    ]
    for i, row in enumerate(phase_c, 16):
        bg = zebra(ws, i)
        for col, val in enumerate(row, 1):
            cc = ws.cell(row=i, column=col, value=val)
            cc.font = Font(name=FONT_BODY, size=10)
            cc.border = thin_border()
            cc.alignment = Alignment(vertical="center", wrap_text=(col == 3))
            cc.fill = PatternFill("solid", start_color=C_YELLOW)
        ws.row_dimensions[i].height = 36

    # ── Sheet 2: 任务 Backlog ──
    ws2 = wb.create_sheet("任务Backlog")
    title_banner(ws2, "GOS 执行任务 Backlog", "来源：task_v0_1_zh.md · 2026-07-01 快照", 6)
    set_col_widths(ws2, [28, 14, 36, 12, 10, 12])
    header_row(ws2, 4, ["任务名称", "所属阶段", "说明", "类型", "优先级", "状态"], bg=C_LBLUE)
    tasks = [
        # 已完成
        ("hypervisor 切换到 minimal bootstrap",       "Phase A", "hypervisor 只保留最小引导职责",                           "架构", "P0", "✅"),
        ("builtin graph 启动链接管主启动路径",         "Phase A", "boot_builtin_graph + service_system_cycle 成为唯一主链",   "架构", "P0", "✅"),
        ("k-shell 图 CLI / theme / clipboard",        "Phase A", "graph CLI / theme.current / clipboard.mount / 输入历史",   "功能", "P0", "✅"),
        ("k-cypher 受控 Cypher v1 子集",               "Phase A", "MATCH / CALL activate / spawn / route；禁止图写入事务",    "功能", "P0", "✅"),
        ("全部 legacy crate 迁移至 manifest-native",   "Phase A", "k-pit/ps2/idt/pmm/vmm/heap 全部迁出；allowlist 为零",     "架构", "P0", "✅"),
        ("Domain PML4 / CR3 / IST / cap invocation",  "Phase B", "B.4.1~B.4.5 地址空间隔离骨架",                            "底座", "P0", "✅"),
        ("ELF loader 解析切片",                        "Phase B", "header / PT_LOAD 解析；relocation 后续切片",               "底座", "P0", "✅"),
        ("Fault / Restart / Degraded mode",            "Phase B", "FaultKernelDegraded 真实路径；5次连续重启自动降级",        "底座", "P0", "✅"),
        # V2.x 硬化已完成
        ("MutationDispatcher 接入 runtime (V2.1)",    "V2.1", "Cypher 写路径上线",                                          "功能", "P1", "✅"),
        ("RewriteEngine + Supervisor 接入 (V2.2-V2.4)","V2.2~V2.4", "match→guard→emit + Quiescence 集成",                  "功能", "P1", "✅"),
        ("Subscribe 反应式机制 (V2.3/V2.5)",           "V2.3", "fire_subscribers + epoch-diff idle tracking",                "功能", "P1", "✅"),
        ("metrics / metrics export 命令 (V2.6/V2.10)", "V2.6", "可观测性命令 + 机器可读遥测导出",                            "可观测","P1", "✅"),
        ("Boot Manifest + 27条 EdgeAbsent 规则 (V2.7)","V2.7", "启动时静态图自愈规则注册",                                  "可靠性","P1", "✅"),
        ("nodes / nodes faulted / nodes summary (V2.8)","V2.8","ps 类比节点巡检命令",                                       "可观测","P1", "✅"),
        ("boot verify / boot status (V2.9)",           "V2.9", "systemctl-status 类比启动验证命令",                          "可观测","P1", "✅"),
        ("journal + decode_kind 修复 (V2.11)",         "V2.11", "审计日志命令 + decode_kind bug 修复",                       "可观测","P1", "✅"),
        ("edges 命令 (V2.12)",                         "V2.12", "gos-edge-inspect-harness 10测试",                          "可观测","P1", "✅"),
        ("graph diff + 差分环 (V2.13)",                "V2.13", "结构突变检测 + 10测试套件",                                 "可观测","P1", "✅"),
        # 待办
        ("shell 纯图客户端化",                         "Phase C", "移除所有过程式旁路逻辑",                                  "架构", "P1", "⏳"),
        ("ELF relocation / symbol / loading 完整切片", "Phase C", "B.4.6 后续切片",                                         "底座", "P0", "⏳"),
        ("每 crate 迁完后收紧 verifier allowlist",     "Phase A", "机械执行残留 legacy 清零",                               "治理", "P1", "⏳"),
        ("AI 走 supervisor 可审计路径",                "Phase C", "禁止 AI 旁路 supervisor",                                 "架构", "P2", "⏳"),
        ("VGA dirty-line 优化",                        "Phase C", "只重绘变化行",                                            "性能", "P2", "⏳"),
    ]
    STATUS_BG2 = {"✅": C_GREEN, "⏳": C_YELLOW}
    for i, row in enumerate(tasks, 5):
        bg = zebra(ws2, i)
        for col, val in enumerate(row, 1):
            cc = ws2.cell(row=i, column=col, value=val)
            cc.font = Font(name=FONT_BODY, size=10)
            cc.border = thin_border()
            cc.alignment = Alignment(vertical="center", wrap_text=(col == 3))
            sbg = STATUS_BG2.get(val, bg) if col == 6 else bg
            cc.fill = PatternFill("solid", start_color=sbg)
        ws2.row_dimensions[i].height = 28

    out = DIRS["04_实施计划"] / "GOS实施计划书.xlsx"
    wb.save(out)
    print(f"[OK] {out.name}")


# ──────────────────────────────────────────────
# Excel 6：测试报告书
# ──────────────────────────────────────────────
def make_05_test():
    wb = Workbook()
    wb.remove(wb.active)

    # ── Sheet 1: 测试结果总览 ──
    ws = wb.create_sheet("测试结果总览")
    title_banner(ws, "GOS 系统测试报告书", "来源：SYSTEM_TEST_REPORT.md · 测试日期：2026-04-28", 6)
    set_col_widths(ws, [14, 42, 14, 20, 14, 20])
    header_row(ws, 4, ["测试项目", "测试内容", "测试类型", "证据", "结果", "备注"], bg=C_LBLUE)
    tests = [
        ("Boot 全流程",       "17 个 boot milestone 全部到达；21 模块 Running；21 domains 建立",      "集成测试", "qemu-serial.log",               "✅ 通过", "—"),
        ("Shell 渲染",        "GOS v0.2 VECTOR MESH TERMINAL 标题栏；wabi 主题色板；状态栏 p21 n23 e1","VGA验证",  "frame-1-idle.png",              "✅ 通过", "—"),
        ("PIT 中断驱动",      "IRQ 0 计数单调递增：33799 → 51985 → 53219 → 61510，~410 Hz",           "中断测试", "QEMU monitor IRQ statistics",   "✅ 通过", "—"),
        ("PIT 驱动重绘",      "2秒间隔两帧字节级不同；差异限定在 bbox(0,349,9,351) 状态栏底部",        "VGA验证",  "frame-t0.png vs frame-t2.png",  "✅ 通过", "—"),
        ("键盘 IRQ 路由",     "IRQ 1 路径：i8042 → IDT vector 33 → gos_runtime → k-ps2 → k-shell",   "中断测试", "架构验证",                      "⚠️ 待验证", "QEMU monitor sendkey 在 -vga std + GTK 构型下不注入 IRQ；需用户在 QEMU 窗口直接键入"),
        ("Host 测试套件",     "14 supervisor + 21 runtime host harness 全绿；cargo clippy 零警告",     "单元测试", "cargo test 输出",               "✅ 通过", "—"),
        ("PluginGroup 架构",  "Kernel-tier 14个（pre-interrupts 同步）+ App-tier 7个（lazy）正确分离",  "架构验证", "MODULE_FLAG_APP 编码验证",      "✅ 通过", "—"),
        ("PIC 初始化",        "imr=0xF8(主片) / imr=0xEF(从片)；Timer/Keyboard/Cascade/Mouse 全部 unmask","寄存器验证","QEMU monitor info pic",     "✅ 通过", "—"),
    ]
    RES_BG = {"✅ 通过": C_GREEN, "⚠️ 待验证": C_YELLOW, "❌ 失败": C_RED}
    for i, row in enumerate(tests, 5):
        bg = zebra(ws, i)
        for col, val in enumerate(row, 1):
            cc = ws.cell(row=i, column=col, value=val)
            cc.font = Font(name=FONT_BODY, size=10)
            cc.border = thin_border()
            cc.alignment = Alignment(vertical="center", wrap_text=(col in (2,6)))
            cc.fill = PatternFill("solid", start_color=RES_BG.get(val, bg) if col == 5 else bg)
        ws.row_dimensions[i].height = 36

    # ── Sheet 2: Boot 序列详单 ──
    ws2 = wb.create_sheet("Boot序列详单")
    title_banner(ws2, "GOS Boot 序列 — 17 个 Milestone 详单", "QEMU 串口日志 qemu-serial.log", 4)
    set_col_widths(ws2, [8, 56, 16, 16])
    header_row(ws2, 4, ["序号", "Milestone 日志内容", "所属模块", "状态"], bg=C_LBLUE)
    milestones_boot = [
        ("1",  "boot: kernel_main entered",                             "hypervisor",    "✅"),
        ("2",  "boot: cpu features enabled",                            "hypervisor",    "✅"),
        ("3",  "boot: vaddr/meta initialized, phys_offset=0x18000000000","gos-hal",     "✅"),
        ("4",  "boot: staging supervisor domains",                      "gos-supervisor","✅"),
        ("5",  "boot: supervisor registered module descriptors",        "gos-supervisor","✅"),
        ("6",  "boot: bootstrapping builtin graph",                     "builtin_bundle","✅"),
        ("7",  "@gos.cuda hello vector=6.7.0.0 transport=serial",       "k-cuda-host",  "✅"),
        ("8",  "boot: builtin graph booted",                            "builtin_bundle","✅"),
        ("9",  "boot: supervisor staged isolated domains",              "gos-supervisor","✅"),
        ("10", "supervisor modules=21 running=21 domains=21 caps=15",   "gos-supervisor","✅"),
        ("11", "=== GOS v0.2 BUNDLE LOAD === plugins=21 stable=true",   "builtin_bundle","✅"),
        ("12", "runtime nodes=25 edges=50 ready=0 signals=0",           "gos-runtime",  "✅"),
        ("13", "boot: kernel-tier drivers init",                        "hypervisor",   "✅"),
        ("14", "boot: kernel-tier drivers ready (GDT/IDT/PIC)",         "k-gdt/idt/pic","✅"),
        ("15", "boot: arming ring3 syscall surface",                    "hypervisor",   "✅"),
        ("16", "boot: ring3 syscall surface armed",                     "hypervisor",   "✅"),
        ("17", "boot: enabling interrupts; entering steady-state",      "hypervisor",   "✅"),
    ]
    for i, row in enumerate(milestones_boot, 5):
        bg = zebra(ws2, i)
        for col, val in enumerate(row, 1):
            cc = ws2.cell(row=i, column=col, value=val)
            cc.font = Font(name=FONT_BODY if col != 2 else "Courier New", size=10)
            cc.border = thin_border()
            cc.alignment = Alignment(vertical="center")
            cc.fill = PatternFill("solid", start_color=C_GREEN if col == 4 else bg)
        ws2.row_dimensions[i].height = 22

    # ── Sheet 3: 测试环境 ──
    ws3 = wb.create_sheet("测试环境")
    title_banner(ws3, "GOS 测试环境配置", "来源：SYSTEM_TEST_REPORT.md §环境", 3)
    set_col_widths(ws3, [22, 50, 20])
    header_row(ws3, 4, ["配置项", "值", "备注"], bg=C_LBLUE)
    env = [
        ("QEMU 版本",    "10.2.92 (qemu-system-x86_64.exe)", "—"),
        ("镜像",         "bootimage-gos-kernel.bin (~2 MB, cargo bootimage)", "—"),
        ("内存",         "256 MB", "—"),
        ("显示",         "-vga std (GTK 窗口)", "sendkey 注入限制见测试备注"),
        ("串口",         "-serial file:qemu-serial.log", "Boot 序列日志来源"),
        ("Monitor",      "-monitor tcp:127.0.0.1:55556,server,nowait", "IRQ 统计数据来源"),
        ("网络",         "-netdev user + e1000", "k-net 网卡测试"),
        ("测试框架",     "cargo test (host harness)", "supervisor 14 + runtime 21"),
    ]
    for i, row in enumerate(env, 5):
        bg = zebra(ws3, i)
        for col, val in enumerate(row, 1):
            cc = ws3.cell(row=i, column=col, value=val)
            cc.font = Font(name=FONT_BODY, size=10)
            cc.border = thin_border()
            cc.alignment = Alignment(vertical="center", wrap_text=(col == 3))
            cc.fill = PatternFill("solid", start_color=bg)
        ws3.row_dimensions[i].height = 26

    out = DIRS["05_测试验证"] / "GOS测试报告书.xlsx"
    wb.save(out)
    print(f"[OK] {out.name}")


# ──────────────────────────────────────────────
# Excel 7：运维日志汇总
# ──────────────────────────────────────────────
def make_06_ops():
    wb = Workbook()
    wb.remove(wb.active)

    # ── Sheet 1: 硬化日志汇总 ──
    ws = wb.create_sheet("硬化日志汇总")
    title_banner(ws, "GOS 自动硬化日志汇总表", "来源：HARDENING_LOG_*.md · 2026-06-30 ~ 2026-07-01", 8)
    set_col_widths(ws, [8, 12, 14, 52, 24, 10, 12, 12])
    header_row(ws, 4, ["版本", "日期", "类型", "交付摘要", "Commit 摘要", "测试数", "Clippy", "状态"], bg=C_LBLUE)
    logs = [
        ("V2.0",  "2026-06-30", "Lint 清零",   "消除全工作区 23 个 crate 的所有 clippy 警告；产品级代码质量基线",                           "chore(lint): eliminate all clippy warnings across 23 crates",    "—",   "✅ 零警告", "✅"),
        ("V2.1",  "2026-06-30", "功能",        "MutationDispatcher 接入真实 runtime；Cypher 写路径上线；fault attribution audit 路径",       "feat(v2.1): wire MutationDispatcher to GraphRuntime",             "—",   "✅", "✅"),
        ("V2.2",  "2026-06-30", "功能",        "ADR-004 Epoch-Published 语义批准；MutationAudit envelope；causal overflow telemetry 前置",   "feat(v2.1): audit path live — ADR-004 epoch semantics",           "—",   "✅", "✅"),
        ("V2.3",  "2026-06-30", "功能",        "RewriteEngine match→guard→emit 骨架；协议层 RuleApplied 遥测行；全测试套件绿灯",             "feat(v2.2): gos-rewrite crate — match→guard→emit skeleton",       "—",   "✅", "✅"),
        ("V2.4",  "2026-06-30", "功能",        "Supervisor 接入 RewriteEngine；RuntimeGraphView 桥接；Quiescence 集成测试套件（6测试）",      "feat(v2.2): supervisor rewrite pass — quiescence harness (6)",    "6",   "✅", "✅"),
        ("V2.5",  "2026-06-30", "功能",        "Subscribe 触发语义；fire_subscribers；epoch-diff 空帧跳过基础",                              "feat(v2.3): Subscribe reactive mechanism + epoch-diff tracking",   "—",   "✅", "✅"),
        ("V2.6",  "2026-06-30", "可观测",      "metrics shell 命令；epoch-diff idle skip；V2.3 遥测行",                                      "feat(v2.6): metrics shell command + epoch-diff idle skip",        "—",   "✅", "✅"),
        ("V2.7",  "2026-06-30", "可靠性",      "Boot Manifest 静态图；27条 EdgeAbsent 自愈规则；ReceptiveEdgeKind::Depend；gos-boot-harness","feat(v2.6): boot manifest static graph — 27 EdgeAbsent rules",    "—",   "✅", "✅"),
        ("V2.8",  "2026-07-01", "可观测",      "nodes / nodes faulted / nodes summary 命令（ps 类比）；gos-node-inspect-harness",            "feat(v2.8): nodes shell commands + gos-node-inspect-harness",     "—",   "✅", "✅"),
        ("V2.9",  "2026-07-01", "可观测",      "boot verify / boot status 命令（systemctl-status 类比）；boot manifest report API",          "feat(v2.9): boot verify shell command + boot manifest report",    "—",   "✅", "✅"),
        ("V2.10", "2026-07-01", "可观测",      "metrics export shell 命令；机器可读遥测导出；3个 telemetry API harness 测试",                  "feat(v2.10): metrics export shell command + 3 harness tests",     "3",   "✅", "✅"),
        ("V2.11", "2026-07-01", "可观测+修复", "journal shell 命令；decode_kind bug 修复；14测试套件",                                        "feat(v2.11): journal shell command + decode_kind bug fix",        "14",  "✅", "✅"),
        ("V2.12", "2026-07-01", "可观测",      "edges shell 命令；gos-edge-inspect-harness；10测试",                                         "feat(v2.12): edges shell command + gos-edge-inspect-harness",     "10",  "✅", "✅"),
        ("V2.13", "2026-07-01", "功能",        "graph diff shell 命令；结构突变差分环；10测试套件",                                           "feat(v2.13): graph diff shell command + structural mutation ring", "10",  "✅", "✅"),
    ]
    for i, row in enumerate(logs, 5):
        bg = zebra(ws, i)
        for col, val in enumerate(row, 1):
            cc = ws.cell(row=i, column=col, value=val)
            cc.font = Font(name=("Courier New" if col == 5 else FONT_BODY), size=10)
            cc.border = thin_border()
            cc.alignment = Alignment(vertical="center", wrap_text=(col == 4))
            cc.fill = PatternFill("solid", start_color=C_GREEN if col == 8 else bg)
        ws.row_dimensions[i].height = 36

    # ── Sheet 2: 安装操作规程 ──
    ws2 = wb.create_sheet("安装操作规程")
    title_banner(ws2, "GOS 裸机安装操作规程", "来源：INSTALL_BARE_METAL_zh.md", 4)
    set_col_widths(ws2, [8, 20, 50, 16])
    header_row(ws2, 4, ["步骤", "操作名称", "操作内容", "注意事项"], bg=C_LBLUE)
    install = [
        ("1", "前置条件确认",    "确认目标机器：x86_64 / AArch64 架构；≥256MB RAM；具备可引导 USB 或 PXE 网络引导", "无需 Rust/Cargo/QEMU 开发环境"),
        ("2", "获取镜像",        "从 CI 或 cargo bootimage 编译获取 bootimage-gos-kernel.bin（~2MB）",             "需要 Rust nightly + bootimage crate 在构建机上"),
        ("3", "写入引导介质",    "使用 dd 或 Rufus 将 .bin 镜像写入 USB 闪存驱动器",                              "注意目标设备地址，避免覆盖系统盘"),
        ("4", "BIOS 设置",       "设置 USB 为第一启动项；关闭 Secure Boot（当前 v0.2 不支持 Secure Boot）",        "不同 BIOS 界面进入方式不同（F2/Del/F12）"),
        ("5", "引导启动",        "从 USB 引导；观察串口输出（需串口线）或 VGA 显示器；等待 17 个 boot milestone 到达", "VGA 显示 GOS v0.2 VECTOR MESH TERMINAL 即启动成功"),
        ("6", "功能验证",        "在 VGA 终端输入 show / where / metrics 验证图运行时正常；输入 net status 验证网卡", "键盘需直接在物理机键入，sendkey 不适用于裸机"),
        ("7", "序列日志采集",    "如配置串口，连接后查看 boot 序列及 IRQ 统计，可用 -serial file 在 QEMU 测试中预采集", "QEMU 测试构型：-serial file:qemu-serial.log"),
    ]
    for i, row in enumerate(install, 5):
        bg = zebra(ws2, i)
        for col, val in enumerate(row, 1):
            cc = ws2.cell(row=i, column=col, value=val)
            cc.font = Font(name=FONT_BODY, size=10)
            cc.border = thin_border()
            cc.alignment = Alignment(vertical="center", wrap_text=(col in (3,4)))
            cc.fill = PatternFill("solid", start_color=bg)
        ws2.row_dimensions[i].height = 38

    out = DIRS["06_运维维护"] / "GOS运维日志汇总.xlsx"
    wb.save(out)
    print(f"[OK] {out.name}")


# ──────────────────────────────────────────────
# 主流程
# ──────────────────────────────────────────────
def reorganize_files():
    # 创建目录
    for d in DIRS.values():
        d.mkdir(parents=True, exist_ok=True)

    # 搬运 MD 文件
    for folder, files in MOVES.items():
        dest = DIRS[folder]
        for fname in files:
            src = DOC / fname
            if src.exists():
                shutil.move(str(src), str(dest / fname))
                print(f"  mv {fname} → {folder}/")
            else:
                print(f"  ⚠️  未找到 {fname}")

    # 搬运 hardening logs
    dest_h = DIRS["06_运维维护/hardening"]
    for log in HARDENING_LOGS:
        shutil.move(str(log), str(dest_h / log.name))
        print(f"  mv {log.name} → 06_运维维护/hardening/")


def main():
    # 目录已重组，只生成 Excel
    print("=== Generating Excel files ===")
    make_00_project()
    make_01_spec()
    make_02_arch()
    make_03_detail()
    make_04_impl()
    make_05_test()
    make_06_ops()

    print("\n═══ 完成 ═══")
    print("目录结构：")
    for p in sorted(DOC.rglob("*")):
        indent = "  " * (len(p.relative_to(DOC).parts) - 1)
        print(f"  {indent}{p.name}")


if __name__ == "__main__":
    main()
