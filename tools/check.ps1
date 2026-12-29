param([ValidateSet('quick','full','bench')][string]$Mode='quick')
$ErrorActionPreference='Stop'
function Check-Cargo {
    $timer=[Diagnostics.Stopwatch]::StartNew()
    & cargo @args
    if ($LASTEXITCODE) { throw "cargo $args failed ($LASTEXITCODE)" }
    Write-Host "elapsed_ms=$($timer.ElapsedMilliseconds) cargo $args"
}
Push-Location (Join-Path $PSScriptRoot '..')
try {
    $base=@('--release','--locked','--target-dir','target/timeline-check','--message-format','short')
    $suite=$base+@('--workspace','--features','automation')
    switch ($Mode) {
        'quick' { Check-Cargo test @suite --lib --bins '--' headless reading_replay tool_patch_replay --quiet }
        'bench' {
            foreach ($i in 1..3) {
                Write-Host "sample=$i"
                Check-Cargo test @suite --lib --bins '--' baseline_ stream_cost --ignored --nocapture --test-threads=1
            }
        }
        'full' {
            Check-Cargo fmt --all '--' --check
            Check-Cargo check @base --workspace
            Check-Cargo clippy @suite --all-targets '--' -D warnings
            Check-Cargo test @suite --lib --bins --no-fail-fast '--' --quiet
            Check-Cargo test @base -p tedr-core --features automation --test workflow '--' --quiet
        }
    }
} finally {
    Pop-Location
}
