@echo off
setlocal
cd /d "%~dp0" || exit /b 1
set "CARGO_TARGET_DIR=%~dp0target"
cargo build --locked --release -p tedr -p tedr-core || exit /b 1
start "" "%~dp0target\release\tedr.exe"
