# View and analyze GOSKernel test evidence archives
# Usage: pwsh -NoProfile -File tools/view_test_evidence.ps1 [latest|<timestamp>|all] [-Open]
# Examples:
#   - view latest test run: view_test_evidence.ps1 latest
#   - view specific run: view_test_evidence.ps1 2026-07-08_074336
#   - list all runs: view_test_evidence.ps1 all
#   - open HTML report: view_test_evidence.ps1 latest -Open

param(
    [string]$RunId = "latest",
    [switch]$Open = $false
)

$root = Split-Path $PSScriptRoot -Parent
$evidenceDir = Join-Path $root ".test-evidence"

if (!(Test-Path $evidenceDir)) {
    Write-Host "No test evidence directory found at: $evidenceDir" -ForegroundColor Red
    exit 1
}

$runs = Get-ChildItem $evidenceDir -Directory | Sort-Object Name -Descending

if ($runs.Count -eq 0) {
    Write-Host "No test runs found in: $evidenceDir" -ForegroundColor Yellow
    exit 0
}

if ($RunId -eq "all") {
    Write-Host "Test Evidence Archive:" -ForegroundColor Cyan
    Write-Host ""
    foreach ($run in $runs) {
        $reportFile = Join-Path $run.FullName "test-report.json"
        if (Test-Path $reportFile) {
            $report = Get-Content $reportFile | ConvertFrom-Json
            $status = if ($report.summary.failed -eq 0) { "✓ PASS" } else { "✗ FAIL" }
            $statusColor = if ($report.summary.failed -eq 0) { "Green" } else { "Red" }
            Write-Host "$($run.Name)" -ForegroundColor Cyan
            Write-Host "  Status: " -NoNewline
            Write-Host $status -ForegroundColor $statusColor
            Write-Host "  Passed: $($report.summary.passed) | Failed: $($report.summary.failed) | Retried: $($report.summary.retried)"
            Write-Host "  Tests: $($report.results.Count)"
            Write-Host ""
        }
    }
    exit 0
}

# Get specific run
$selectedRun = if ($RunId -eq "latest") {
    $runs[0]
} else {
    $runs | Where-Object { $_.Name -like "*$RunId*" } | Select-Object -First 1
}

if (!$selectedRun) {
    Write-Host "Test run not found: $RunId" -ForegroundColor Red
    exit 1
}

$reportFile = Join-Path $selectedRun.FullName "test-report.json"
$htmlReportFile = Join-Path $selectedRun.FullName "test-report.html"
$logsDir = Join-Path $selectedRun.FullName "logs"

Write-Host "Test Run: " -NoNewline
Write-Host $selectedRun.Name -ForegroundColor Cyan
Write-Host ""

if (Test-Path $reportFile) {
    $report = Get-Content $reportFile | ConvertFrom-Json

    Write-Host "Summary:" -ForegroundColor Cyan
    Write-Host "  Timestamp: $($report.timestamp)"
    Write-Host "  Filter: $($report.filter)"
    Write-Host "  Total: $($report.total)"
    Write-Host ""

    Write-Host "Results:" -ForegroundColor Cyan
    Write-Host "  Passed:  $($report.summary.passed)" -ForegroundColor Green
    Write-Host "  Failed:  $($report.summary.failed)" -ForegroundColor $(if ($report.summary.failed -eq 0) { "Green" } else { "Red" })
    Write-Host "  Retried: $($report.summary.retried)" -ForegroundColor Yellow
    Write-Host ""

    if ($report.summary.failed -gt 0) {
        Write-Host "Failed Tests:" -ForegroundColor Red
        $report.results | Where-Object { $_.status -eq "FAIL" } |
            ForEach-Object { Write-Host "  - $($_.name)" }
        Write-Host ""
    }

    Write-Host "Test Details:" -ForegroundColor Cyan
    $report.results | ForEach-Object {
        $statusColor = if ($_.status -eq "PASS") { "Green" } else { "Red" }
        Write-Host "  $($_.name)" -NoNewline
        Write-Host " [$($_.status)]" -ForegroundColor $statusColor -NoNewline
        Write-Host " ($($_.duration_seconds)s)"

        $logPath = Join-Path $selectedRun.FullName $_.log_file
        if (Test-Path $logPath) {
            Write-Host "    Log: $($_.log_file)"
        }
    }
}

Write-Host ""
Write-Host "Files:" -ForegroundColor Cyan
if (Test-Path $reportFile) {
    Write-Host "  JSON Report: test-report.json"
}
if (Test-Path $htmlReportFile) {
    Write-Host "  HTML Report: test-report.html"
}
if (Test-Path $logsDir) {
    Write-Host "  Logs Directory: logs/"
    $logCount = (Get-ChildItem $logsDir -File).Count
    Write-Host "    ($logCount log file(s))"
}

if ($Open -and (Test-Path $htmlReportFile)) {
    Write-Host ""
    Write-Host "Opening HTML report..." -ForegroundColor Yellow
    Start-Process $htmlReportFile
}

Write-Host ""
Write-Host "Evidence Directory: $($selectedRun.FullName)" -ForegroundColor Gray
