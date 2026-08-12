@echo off
REM One-click Mac installer packaging. Double-click to run.
REM Builds the latest release UEFI image and packages it into dist\gos-installer
REM (+ dist\gos-installer-release.zip), the format tools/build-installer.ps1
REM already produces -- boot mode: hold Option on Mac hardware, pick EFI Boot.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0build-mac-installer.ps1" -Profile release
echo.
echo ============================================
echo Done. Press any key to close this window.
echo ============================================
pause >nul
