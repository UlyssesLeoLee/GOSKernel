# GOS Graph Operating System - Mac Installer Packaging (root convenience wrapper)
# ─────────────────────────────────────────────────────────────────────────────
# Thin wrapper around tools/build-installer.ps1 -- that script already does
# everything correctly (ADR-018: UEFI-only image, the boot mode Mac hardware
# requires). This just makes it a discoverable root-level entry point, same
# spirit as run.ps1.
param(
    [ValidateSet("debug", "release")]
    [string]$Profile = "release",
    [switch]$SkipBuild
)

$RepoRoot = $PSScriptRoot
$InstallerScript = Join-Path $RepoRoot "tools/build-installer.ps1"

& $InstallerScript -Profile $Profile -SkipBuild:$SkipBuild
exit $LASTEXITCODE
