# GOSKernel 自动化测试与证迹系统

本文档介绍如何运行 GOSKernel 的自动化测试并保留完整的执行证迹。

## 快速开始

### 运行所有测试（保留证迹）

```powershell
cd E:\GOSKernel
pwsh -NoProfile -File tools/run_host_tests_with_evidence.ps1
```

### 运行特定类别的测试

```powershell
# 运行所有图论相关测试
pwsh -NoProfile -File tools/run_host_tests_with_evidence.ps1 -Filter "graph"

# 运行 topological 相关测试
pwsh -NoProfile -File tools/run_host_tests_with_evidence.ps1 -Filter "topo"

# 运行运行时测试
pwsh -NoProfile -File tools/run_host_tests_with_evidence.ps1 -Filter "runtime"
```

## 脚本选项

### run_host_tests_with_evidence.ps1

完整的自动化测试运行器，支持以下选项：

| 选项 | 说明 | 示例 |
|------|------|------|
| `-Filter <string>` | 只运行名称包含此字符串的测试 | `-Filter "graph"` |
| `-NoRetry` | 不重试失败的测试 | `-NoRetry` |
| `-KeepLogs` | 保留所有中间日志 | `-KeepLogs` |

### view_test_evidence.ps1

查看和分析测试证迹的工具。

```powershell
# 查看最新的测试运行
pwsh -NoProfile -File tools/view_test_evidence.ps1 latest

# 查看所有测试运行
pwsh -NoProfile -File tools/view_test_evidence.ps1 all

# 查看特定的测试运行
pwsh -NoProfile -File tools/view_test_evidence.ps1 2026-07-08_074336

# 打开HTML报告
pwsh -NoProfile -File tools/view_test_evidence.ps1 latest -Open
```

## 证迹存储结构

所有测试证迹保存在 `.test-evidence/` 目录中，按时间戳组织：

```
.test-evidence/
├── 2026-07-08_074336/          # 测试运行时间戳
│   ├── test-report.json        # 结构化测试结果
│   ├── test-report.html        # HTML格式的可视化报告
│   └── logs/
│       ├── gos-graph-topo13-harness.log
│       ├── gos-graph-degree-harness.log
│       └── ...                 # 每个测试的详细日志
├── 2026-07-08_060000/
│   ├── test-report.json
│   ├── test-report.html
│   └── logs/
└── ...
```

## 证迹内容说明

### test-report.json

结构化的测试结果，包含：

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
      "duration_seconds": 1.15,
      "exit_code": 0,
      "timestamp": "2026-07-08T07:43:36.3997223-04:00",
      "log_file": "logs/gos-graph-topo13-harness.log"
    }
  ]
}
```

### test-report.html

可视化的HTML报告，包含：
- 测试摘要（通过/失败/重试统计）
- 所有测试的状态一览表
- 每个测试的执行时间
- 链接到详细日志文件

### logs/{harness-name}.log

每个测试的完整日志输出，包含：
- 编译警告和错误
- 运行的测试数量
- 测试结果
- 任何运行时消息或错误

## 使用场景

### 1. 持续集成 (CI)

自动运行测试并保留证迹用于审计：

```powershell
# 在 CI 流程中
pwsh -NoProfile -File tools/run_host_tests_with_evidence.ps1
$exitCode = $LASTEXITCODE

# 上传证迹到 CI 制品存储
if (Test-Path ".test-evidence") {
    # 复制到制品目录
}

exit $exitCode
```

### 2. 开发调试

快速定位失败的测试：

```powershell
# 运行特定类别的测试
pwsh -NoProfile -File tools/run_host_tests_with_evidence.ps1 -Filter "bcc"

# 查看结果
pwsh -NoProfile -File tools/view_test_evidence.ps1 latest -Open
```

### 3. 性能监控

跟踪测试执行时间的变化：

```powershell
# 查看所有历史运行
pwsh -NoProfile -File tools/view_test_evidence.ps1 all

# 比较不同运行的执行时间
# (可以分析 test-report.json 中的 duration_seconds)
```

### 4. 回归测试

在不同分支之间对比测试结果：

```powershell
# 在 main 分支运行测试
git checkout main
pwsh -NoProfile -File tools/run_host_tests_with_evidence.ps1

# 在 feature 分支运行测试
git checkout feat/my-feature
pwsh -NoProfile -File tools/run_host_tests_with_evidence.ps1

# 对比两个运行的证迹
```

## 证迹分析

### 查看失败原因

```powershell
# 找到最新的失败运行
$lastRun = Get-ChildItem .test-evidence -Directory | Sort-Object Name -Descending | Select-Object -First 1
$report = Get-Content (Join-Path $lastRun.FullName "test-report.json") | ConvertFrom-Json

# 查看失败的测试
$report.results | Where-Object { $_.status -eq "FAIL" } | Select-Object name, exit_code

# 查看失败测试的日志
$failedTest = $report.results | Where-Object { $_.status -eq "FAIL" } | Select-Object -First 1
Get-Content (Join-Path $lastRun.FullName $failedTest.log_file) | Select-Object -Last 50
```

### 性能对比

```powershell
# 获取最新两次运行的时间统计
$runs = Get-ChildItem .test-evidence -Directory | Sort-Object Name -Descending | Select-Object -First 2
foreach ($run in $runs) {
    $report = Get-Content (Join-Path $run.FullName "test-report.json") | ConvertFrom-Json
    $avgDuration = ($report.results | Measure-Object -Property duration_seconds -Average).Average
    Write-Host "$($run.Name): 平均耗时 $avgDuration 秒"
}
```

## 高级用法

### 与flaUI-MCP集成

对于需要GUI自动化测试的场景，可以集成 flaUI-MCP：

```powershell
# 在测试中添加 flaUI-MCP 工具调用
# 示例：自动化 k-shell 或其他 Windows 应用的测试
```

### 自动上传证迹

创建自定义脚本上传证迹到日志服务：

```powershell
$runDir = Get-ChildItem .test-evidence -Directory | Sort-Object Name -Descending | Select-Object -First 1
$reportFile = Join-Path $runDir.FullName "test-report.json"

# 上传到 Log Analytics、S3、或其他服务
# $report = Get-Content $reportFile | ConvertFrom-Json
# Send-LogEvent -TestReport $report
```

## 故障排除

### 测试超时

如果测试运行很长，可以增加超时时间：

```powershell
pwsh -NoProfile -File tools/run_host_tests_with_evidence.ps1 -Filter "slow-test"
```

### 日志文件很大

如果日志文件变得很大，可以清理旧的证迹：

```powershell
# 保留最近30天的证迹
Get-ChildItem .test-evidence -Directory |
    Where-Object { $_.LastWriteTime -lt (Get-Date).AddDays(-30) } |
    Remove-Item -Recurse -Force
```

### 部分测试失败

查看具体的日志文件：

```powershell
$runDir = Get-ChildItem .test-evidence -Directory | Sort-Object Name -Descending | Select-Object -First 1
$logFile = Get-ChildItem $runDir.FullName -Filter "*.log" -Recurse | Where-Object { $_.Length -gt 10KB } | Select-Object -First 1

# 查看最后100行
Get-Content $logFile.FullName -Tail 100
```

## 参考

- 测试脚本位置：`tools/run_host_tests_with_evidence.ps1`
- 查看脚本位置：`tools/view_test_evidence.ps1`
- 证迹存储位置：`.test-evidence/`
- 原始运行脚本：`tools/run_host_tests.ps1`
