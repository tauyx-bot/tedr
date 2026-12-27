@echo off
setlocal
cd /d "%~dp0" || exit /b 1
pwsh -NoProfile -File "%~dp0tools\build-desktop.ps1"
