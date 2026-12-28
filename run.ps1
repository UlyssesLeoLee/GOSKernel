# GOS Graph Operating System - Launch Script
# ─────────────────────────────────────────────────────────────────────────────
param(
    [switch]$Clean,   # Use -Clean to force full rebuild
    [switch]$SkipGovernance,
    [switch]$ValidateOnly
)

$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

# 1. Clean if requested
if ($Clean) {
    Write-Host "[GOS] Full clean rebuild requested..." -ForegroundColor Yellow
    cargo clean 2>$null
}

# 2. Governance
if (-not $SkipGovernance) {
    Write-Host "[GOS] Verifying graph governance rules..." -ForegroundColor Cyan
    pwsh -File (Join-Path $PSScriptRoot "tools\verify-graph-architecture.ps1")
    if ($LASTEXITCODE -ne 0) {
        Write-Error "[GOS] Graph governance verification failed."
        exit $LASTEXITCODE
    }
}

if ($ValidateOnly) {
    Write-Host "[GOS] Governance verification completed." -ForegroundColor Green
    exit 0
}

# 3. Build the kernel, then boot it with tools/gos-vm on the hypervisor built
#    into Windows. No QEMU, firmware or disk image is involved.
#
# --release: the in-guest desktop is a software rasterizer; the plain `dev`
# profile draws several times slower and the mouse visibly stutters.
Write-Host "[GOS] Compiling kernel..." -ForegroundColor Green
cargo build -p gos-kernel --release
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $PSScriptRoot "target" }
$kernel = Join-Path $targetDir "x86_64-gos-kernel/release/gos-kernel"

Write-Host "[GOS] Launching gos-vm..." -ForegroundColor Green
Push-Location (Join-Path $PSScriptRoot "tools/gos-vm")
try {
    # COM2/COM3 on the ports the chat bridge and gos-vk-viewer expect.
    cargo run --release -- --kernel $kernel --com2 127.0.0.1:14444 --com3 127.0.0.1:14445
    $code = $LASTEXITCODE
}
finally {
    Pop-Location
}
exit $code
