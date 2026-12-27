# Run all GOSKernel host-test harnesses with detailed evidence and tracing.
# Usage: pwsh -NoProfile -File tools/run_host_tests_with_evidence.ps1 [filter] [-NoRetry] [-KeepLogs]
# Optional filter: only run harnesses whose name contains the filter string.
# -NoRetry: don't retry failed tests
# -KeepLogs: keep intermediate logs after run

param(
    [string]$Filter = "",
    [switch]$NoRetry = $false,
    [switch]$KeepLogs = $false
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Continue"

$root     = Split-Path $PSScriptRoot -Parent
$testDir  = Join-Path $root "host-tests"
$evidenceDir = Join-Path $root ".test-evidence"
$timestamp = Get-Date -Format "yyyy-MM-dd_HHmmss"
$runDir   = Join-Path $evidenceDir $timestamp
$logsDir  = Join-Path $runDir "logs"
$reportFile = Join-Path $runDir "test-report.json"

# Create evidence directory
if (!(Test-Path $runDir)) {
    New-Item -ItemType Directory -Path $runDir -Force | Out-Null
    New-Item -ItemType Directory -Path $logsDir -Force | Out-Null
}

Write-Host "Test Evidence Directory: $runDir" -ForegroundColor Cyan
Write-Host ""

$harnesses = @(Get-ChildItem $testDir -Directory |
    Where-Object { $_.Name -like "gos-*-harness" } |
    Where-Object { $Filter -eq "" -or $_.Name -like "*$Filter*" } |
    Sort-Object Name)

$pass   = @()
$fail   = @()
$retry  = @()
$total  = if ($harnesses -is [array]) { $harnesses.Count } else { 1 }
$idx    = 0

$width = ($harnesses | ForEach-Object { $_.Name.Length } | Measure-Object -Maximum).Maximum

# Summary object for JSON report
$testResults = @{
    timestamp = $timestamp
    filter = $Filter
    total = $total
    results = @()
    summary = @{
        passed = 0
        failed = 0
        retried = 0
    }
}

Write-Host "Running $total test harness(es)..." -ForegroundColor Cyan
Write-Host ("=" * 70)

foreach ($h in $harnesses) {
    $idx++
    $label = $h.Name.PadRight($width)
    $logFile = Join-Path $logsDir "$($h.Name).log"
    $startTime = Get-Date

    Write-Host "[$idx/$total] $label " -NoNewline

    Push-Location $h.FullName
    try {
        # Run test and capture all output
        $result = & cargo test --quiet 2>&1 | Tee-Object -FilePath $logFile
        $exitCode = $LASTEXITCODE
        $duration = ((Get-Date) - $startTime).TotalSeconds

        $testResult = @{
            name = $h.Name
            status = if ($exitCode -eq 0) { "PASS" } else { "FAIL" }
            duration_seconds = $duration
            exit_code = $exitCode
            log_file = "logs/$($h.Name).log"
            timestamp = $startTime.ToString("o")
        }

        if ($exitCode -eq 0) {
            Write-Host "PASS" -ForegroundColor Green
            $pass += $h.Name
            $testResults.summary.passed++
        } else {
            Write-Host "FAIL" -ForegroundColor Red
            $fail += $h.Name
            $testResults.summary.failed++

            # Show error summary
            $result | Where-Object { $_ -match "error|failed|ERROR|FAILED" } |
                Select-Object -First 10 |
                ForEach-Object { Write-Host "    $_" -ForegroundColor Yellow }
        }

        $testResults.results += $testResult
    }
    finally {
        Pop-Location
    }
}

Write-Host ""
Write-Host ("=" * 70)

# Retry failed tests if not disabled
if ($fail.Count -gt 0 -and -not $NoRetry) {
    Write-Host ""
    Write-Host "Retrying $($fail.Count) failed test(s)..." -ForegroundColor Yellow
    Write-Host ("=" * 70)

    $retryResults = @()
    foreach ($failedName in $fail) {
        $h = Get-ChildItem $testDir -Directory | Where-Object { $_.Name -eq $failedName }
        $label = $h.Name.PadRight($width)
        $retryLogFile = Join-Path $logsDir "$($h.Name)_retry.log"
        $startTime = Get-Date

        Write-Host "Retry: $label " -NoNewline

        Push-Location $h.FullName
        try {
            $result = & cargo test --quiet 2>&1 | Tee-Object -FilePath $retryLogFile
            $exitCode = $LASTEXITCODE
            $duration = ((Get-Date) - $startTime).TotalSeconds

            if ($exitCode -eq 0) {
                Write-Host "PASS (retry)" -ForegroundColor Green
                $pass += $h.Name
                $retry += $h.Name
                $fail = $fail | Where-Object { $_ -ne $failedName }
                $testResults.summary.passed++
                $testResults.summary.failed--
                $testResults.summary.retried++

                # Update result
                $testResults.results | Where-Object { $_.name -eq $h.Name } |
                    ForEach-Object {
                        $_.status = "PASS"
                        $_.retry_log_file = "logs/$($h.Name)_retry.log"
                        $_.retry_duration_seconds = $duration
                    }
            } else {
                Write-Host "FAIL (retry)" -ForegroundColor Red
            }
        }
        finally {
            Pop-Location
        }
    }
}

# Generate summary
Write-Host ""
Write-Host ("=" * 70)
$passCount = $pass.Count
$failCount = $fail.Count
$totalRun = $passCount + $failCount

Write-Host "Summary:" -ForegroundColor Cyan
Write-Host "  Passed:  $passCount" -ForegroundColor Green
Write-Host "  Failed:  $failCount" -ForegroundColor $(if ($failCount -eq 0) { "Green" } else { "Red" })
Write-Host "  Retried: $($retry.Count)" -ForegroundColor Yellow
Write-Host ""

if ($failCount -gt 0) {
    Write-Host "Failed tests:" -ForegroundColor Red
    $fail | ForEach-Object { Write-Host "  - $_" }
}

# Save JSON report
$testResults | ConvertTo-Json -Depth 10 | Out-File -FilePath $reportFile -Encoding UTF8
Write-Host ""
Write-Host "Test report saved: $reportFile" -ForegroundColor Cyan
Write-Host "Full logs saved in: $logsDir" -ForegroundColor Cyan

# Generate HTML report for easy viewing
$htmlReport = Join-Path $runDir "test-report.html"
$htmlContent = @"
<!DOCTYPE html>
<html>
<head>
    <meta charset="UTF-8">
    <title>GOSKernel Test Report - $timestamp</title>
    <style>
        body { font-family: Consolas, monospace; margin: 20px; background: #f5f5f5; }
        .header { background: #333; color: white; padding: 15px; border-radius: 5px; }
        .summary { display: flex; gap: 20px; margin: 20px 0; }
        .stat { background: white; padding: 15px; border-radius: 5px; flex: 1; }
        .stat-value { font-size: 24px; font-weight: bold; }
        .stat-label { color: #666; margin-top: 5px; }
        .pass { color: #28a745; }
        .fail { color: #dc3545; }
        .retry { color: #ffc107; }
        .test-results { background: white; border-radius: 5px; padding: 20px; margin: 20px 0; }
        .test-item { padding: 10px; border-bottom: 1px solid #eee; display: flex; justify-content: space-between; }
        .test-item:last-child { border-bottom: none; }
        .test-name { flex: 1; }
        .test-status { padding: 5px 15px; border-radius: 3px; }
        .status-pass { background: #d4edda; color: #155724; }
        .status-fail { background: #f8d7da; color: #721c24; }
        .duration { color: #999; font-size: 12px; }
        .footer { text-align: center; color: #999; margin-top: 30px; }
    </style>
</head>
<body>
    <div class="header">
        <h1>GOSKernel Automated Test Report</h1>
        <p>Timestamp: $timestamp</p>
    </div>

    <div class="summary">
        <div class="stat">
            <div class="stat-value pass">$passCount</div>
            <div class="stat-label">Tests Passed</div>
        </div>
        <div class="stat">
            <div class="stat-value fail">$failCount</div>
            <div class="stat-label">Tests Failed</div>
        </div>
        <div class="stat">
            <div class="stat-value retry">$($retry.Count)</div>
            <div class="stat-label">Tests Retried</div>
        </div>
        <div class="stat">
            <div class="stat-value">$totalRun/$total</div>
            <div class="stat-label">Total Coverage</div>
        </div>
    </div>

    <div class="test-results">
        <h2>Test Results</h2>
"@

foreach ($result in $testResults.results | Sort-Object name) {
    $statusClass = if ($result.status -eq "PASS") { "status-pass" } else { "status-fail" }
    $statusColor = if ($result.status -eq "PASS") { "pass" } else { "fail" }
    $htmlContent += @"
        <div class="test-item">
            <div class="test-name">$($result.name)<br><span class="duration">$($result.duration_seconds)s</span></div>
            <div class="test-status $statusClass">$($result.status)</div>
        </div>
"@
}

$htmlContent += @"
    </div>

    <div class="footer">
        <p>Full logs available in ./logs/ directory</p>
        <p>Generated: $(Get-Date -Format "yyyy-MM-dd HH:mm:ss")</p>
    </div>
</body>
</html>
"@

$htmlContent | Out-File -FilePath $htmlReport -Encoding UTF8
Write-Host "HTML report saved: $htmlReport" -ForegroundColor Cyan

Write-Host ""
Write-Host ("=" * 70)

if ($failCount -gt 0) {
    Write-Host "RESULT: FAILED" -ForegroundColor Red
    exit 1
} else {
    Write-Host "RESULT: ALL TESTS PASSED" -ForegroundColor Green
    exit 0
}
