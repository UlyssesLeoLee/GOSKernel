# GOSKernel 自动化测试系统 - 设置完成

## ✅ 已安装的自动化测试工具

### 1. 增强的测试运行器
**文件**: `tools/run_host_tests_with_evidence.ps1`

**功能**:
- ✓ 自动运行所有（或筛选的）GOSKernel host-test harnesses
- ✓ 捕获每个测试的完整输出和日志
- ✓ 记录测试执行时间
- ✓ 自动重试失败的测试
- ✓ 生成结构化的JSON报告
- ✓ 生成可视化的HTML报告
- ✓ 保留完整的执行证迹

**使用示例**:
```powershell
cd E:\GOSKernel

# 运行所有测试
pwsh -NoProfile -File tools/run_host_tests_with_evidence.ps1

# 运行特定测试（如所有图论相关的）
pwsh -NoProfile -File tools/run_host_tests_with_evidence.ps1 -Filter "graph"

# 不重试失败的测试
pwsh -NoProfile -File tools/run_host_tests_with_evidence.ps1 -NoRetry
```

### 2. 证迹查看工具
**文件**: `tools/view_test_evidence.ps1`

**功能**:
- ✓ 列出所有测试运行历史
- ✓ 显示测试运行摘要（通过/失败统计）
- ✓ 查看详细的测试结果
- ✓ 打开HTML报告
- ✓ 分析测试执行时间

**使用示例**:
```powershell
# 查看最新运行
pwsh -NoProfile -File tools/view_test_evidence.ps1 latest

# 打开最新运行的HTML报告
pwsh -NoProfile -File tools/view_test_evidence.ps1 latest -Open

# 列出所有历史运行
pwsh -NoProfile -File tools/view_test_evidence.ps1 all

# 查看特定的运行
pwsh -NoProfile -File tools/view_test_evidence.ps1 2026-07-08_074336
```

### 3. 完整的文档
**文件**: `docs/AUTOMATED_TESTING.md`

包含：
- 快速开始指南
- 所有脚本选项说明
- 证迹存储结构详解
- 各种使用场景示例
- 性能监控方法
- 故障排除指南

## 📁 证迹存储结构

所有测试结果保存在 `.test-evidence/` 目录中：

```
.test-evidence/
├── 2026-07-08_074336/
│   ├── test-report.json          # 结构化结果
│   ├── test-report.html          # 可视化报告
│   └── logs/
│       ├── gos-graph-topo13-harness.log
│       └── gos-graph-degree-harness.log
└── [更多运行时间戳]/
```

## 🎯 核心特性

### 1. 完整的证迹保留
- **时间戳**: 每个运行都有唯一的时间戳标识
- **结构化数据**: JSON格式便于自动分析
- **详细日志**: 每个测试的完整输出
- **执行时间**: 精确的测试耗时记录

### 2. 自动重试机制
- 失败的测试自动重试一次
- 可通过 `-NoRetry` 禁用
- 重试结果单独记录

### 3. 可视化报告
- HTML格式的易读报告
- 测试统计信息一目了然
- 可在浏览器中查看

### 4. 灵活的筛选
- `-Filter` 参数支持通配符匹配
- 快速运行特定类别的测试

## 📊 证迹内容示例

### test-report.json
```json
{
  "timestamp": "2026-07-08_074336",
  "filter": "topo13",
  "total": 1,
  "summary": {
    "passed": 1,
    "failed": 0,
    "retried": 0
  },
  "results": [
    {
      "name": "gos-graph-topo13-harness",
      "status": "PASS",
      "duration_seconds": 1.1521963,
      "exit_code": 0,
      "timestamp": "2026-07-08T07:43:36.3997223-04:00",
      "log_file": "logs/gos-graph-topo13-harness.log"
    }
  ]
}
```

### 日志文件示例
```
warning: value assigned to `depth` is never read
     --> E:\GOSKernel\crates\gos-runtime\src\lib.rs:10229:29

running 10 tests
..........
test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
```

## 🚀 快速开始

### 运行您的第一个自动化测试

```powershell
cd E:\GOSKernel

# 1. 运行单个测试（快速验证）
pwsh -NoProfile -File tools/run_host_tests_with_evidence.ps1 -Filter "topo13"

# 2. 查看结果
pwsh -NoProfile -File tools/view_test_evidence.ps1 latest -Open

# 3. 运行更多测试
pwsh -NoProfile -File tools/run_host_tests_with_evidence.ps1 -Filter "graph"
```

## 🔧 命令快速参考

```powershell
# 运行测试
pwsh tools/run_host_tests_with_evidence.ps1 [-Filter <string>] [-NoRetry] [-KeepLogs]

# 查看证迹
pwsh tools/view_test_evidence.ps1 [latest|all|<timestamp>] [-Open]

# 手动重试特定测试
cd host-tests/gos-graph-topo13-harness
cargo test
cd ../..
```

## 📈 监控和分析

### 查看测试性能趋势
```powershell
$allRuns = Get-ChildItem .test-evidence -Directory | Sort-Object Name -Descending

foreach ($run in $allRuns | Select-Object -First 5) {
    $report = Get-Content (Join-Path $run.FullName "test-report.json") | ConvertFrom-Json
    $totalTime = ($report.results | Measure-Object -Property duration_seconds -Sum).Sum
    Write-Host "$($run.Name): 总耗时 $totalTime 秒"
}
```

### 找到最慢的测试
```powershell
$lastRun = Get-ChildItem .test-evidence -Directory | Sort-Object Name -Descending | Select-Object -First 1
$report = Get-Content (Join-Path $lastRun.FullName "test-report.json") | ConvertFrom-Json
$report.results | Sort-Object duration_seconds -Descending | Select-Object name, duration_seconds | Select-Object -First 10
```

## 🔗 与flaUI-MCP集成

对于需要GUI自动化的测试场景，可以集成flaUI-MCP进行Windows应用自动化测试。

**下一步**: 
1. 安装 flaUI-MCP（https://github.com/shanselman/FlaUI-MCP）
2. 配置Claude Code MCP服务器
3. 创建UI自动化测试脚本

## 📝 文档

- 详细说明: [docs/AUTOMATED_TESTING.md](docs/AUTOMATED_TESTING.md)
- 使用场景: [docs/AUTOMATED_TESTING.md#使用场景](docs/AUTOMATED_TESTING.md#使用场景)
- 故障排除: [docs/AUTOMATED_TESTING.md#故障排除](docs/AUTOMATED_TESTING.md#故障排除)

## ✨ 特性总结

| 特性 | 状态 | 说明 |
|------|------|------|
| 自动化测试运行 | ✅ | 完整实现 |
| 证迹保留 | ✅ | JSON + HTML + 日志 |
| 自动重试 | ✅ | 可选 |
| 性能监控 | ✅ | 记录执行时间 |
| 批量运行 | ✅ | 支持筛选 |
| 可视化报告 | ✅ | HTML浏览器查看 |
| 历史追踪 | ✅ | 按时间戳保存 |
| CLI工具 | ✅ | PowerShell脚本 |

---

**设置完成时间**: 2026-07-08
**状态**: ✅ 已就绪
**下一步**: 运行 `pwsh -NoProfile -File tools/run_host_tests_with_evidence.ps1 -Filter "topo13"` 开始测试
