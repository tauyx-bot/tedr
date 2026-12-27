@echo off
setlocal
cd /d "%~dp0" || exit /b 1
set "CARGO_TARGET_DIR=%~dp0target"
cargo test --locked --workspace --features tedr-core/automation || exit /b 1
cargo build --locked -p tedr -p tedr-core --features automation || exit /b 1
cargo test --locked -p tedr-core --features automation --test window -- --ignored --nocapture --test-threads=1 || exit /b 1
