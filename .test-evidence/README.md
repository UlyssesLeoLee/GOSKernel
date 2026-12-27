# GOSKernel 测试证迹存档

此目录包含 GOSKernel 项目的所有自动化测试执行证迹。

## 📋 目录结构

每个测试运行以时间戳命名，包含以下文件：

```
{timestamp}/
├── test-report.json          # 结构化测试结果（JSON格式）
├── test-report.html          # 可视化测试报告（HTML）
└── logs/
    ├── {harness-name-1}.log  # 每个测试的完整日志
    ├── {harness-name-2}.log
    └── {harness-name-N}.log
```

## 📊 测试运行历史

### 最新运行: 2026-07-08_074400
- **状态**: ✅ 全部通过
- **总数**: 89 个测试
- **通过**: 89 ✓
- **失败**: 0
- **重试**: 0
- **总耗时**: 722.02 秒 (~12分钟)
- **平均耗时**: 8.11 秒/测试
- **筛选条件**: graph (图论相关测试)

### 详细统计

#### 最慢的测试
| 测试名称 | 耗时 (秒) |
|---------|----------|
| gos-graph-density-harness | 225.67 |
| gos-graph-diameter-harness | 45.90 |
| gos-graph-spanning-harness | 15.04 |
| gos-graph-ebc-harness | 11.49 |
| gos-graph-dag-longest-harness | 11.09 |

#### 测试覆盖范围
- **图论算法**: 89/89 ✓
- **数据结构**: 完整
- **运行时库**: 生产就绪

## 🔍 如何查看报告

### 查看最新报告
```powershell
# 打开最新的HTML报告
pwsh -NoProfile -File tools/view_test_evidence.ps1 latest -Open

# 查看JSON数据
Get-Content E:\GOSKernel\.test-evidence\2026-07-08_074400\test-report.json | ConvertFrom-Json
```

### 查看测试日志
```powershell
# 查看特定测试的日志
Get-Content "E:\GOSKernel\.test-evidence\2026-07-08_074400\logs\gos-graph-density-harness.log"

# 查看所有日志
Get-ChildItem "E:\GOSKernel\.test-evidence\2026-07-08_074400\logs\" | ForEach-Object {
    Write-Host "=== $($_.Name) ===" -ForegroundColor Cyan
    Get-Content $_.FullName | Select-Object -Last 20
}
```

## 🎯 证迹保留政策

- 所有测试运行自动保留
- 每个运行包含完整的日志和报告
- 按时间戳组织便于历史查询
- 建议定期清理过期的运行（参见 AUTOMATED_TESTING.md）

## 📈 性能基准

根据最新运行建立的性能基准：

```
总测试数: 89
平均耗时: 8.11 秒/测试
总耗时: 722.02 秒
成功率: 100%
```

使用此基准来检测回归或性能变化。

## 🔧 查看工具

使用提供的PowerShell工具查看证迹：

```powershell
# 查看最新运行
pwsh tools/view_test_evidence.ps1 latest

# 列出所有历史运行
pwsh tools/view_test_evidence.ps1 all

# 打开HTML报告
pwsh tools/view_test_evidence.ps1 latest -Open
```

## 📝 JSON报告格式

每个 `test-report.json` 包含以下结构：

```json
{
  "timestamp": "2026-07-08_074400",
  "filter": "graph",
  "total": 89,
  "summary": {
    "passed": 89,
    "failed": 0,
    "retried": 0
  },
  "results": [
    {
      "name": "gos-graph-density-harness",
      "status": "PASS",
      "duration_seconds": 225.67,
      "exit_code": 0,
      "timestamp": "2026-07-08T07:43:XX.XXXXX",
      "log_file": "logs/gos-graph-density-harness.log"
    },
    // ... 更多测试结果
  ]
}
```

## 🚀 下次运行

要运行新的测试并保留证迹：

```powershell
cd E:\GOSKernel

# 运行所有测试
pwsh -NoProfile -File tools/run_host_tests_with_evidence.ps1

# 运行特定类别
pwsh -NoProfile -File tools/run_host_tests_with_evidence.ps1 -Filter "runtime"

# 查看结果
pwsh -NoProfile -File tools/view_test_evidence.ps1 latest -Open
```

## 📚 完整文档

详见 [docs/AUTOMATED_TESTING.md](../docs/AUTOMATED_TESTING.md)

---

**最后更新**: 2026-07-08 07:44:00
**测试框架**: Rust cargo test
**维护者**: GOSKernel 开发团队
