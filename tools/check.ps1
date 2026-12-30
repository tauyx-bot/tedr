param([ValidateSet('quick','full','bench','compare','upstream','trace')][string]$Mode='quick', [string]$Sheprd='../tedr-study/sheprd')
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
        'trace' {
            $previous=$env:TEDR_TRACE_SEND
            try {
                $env:TEDR_TRACE_SEND='1'
                $events = Check-Cargo test @base -p tedr-core --features automation --test workflow all_protocols_preserve_turns_across_restart '--' --nocapture 2>&1 | ForEach-Object {
                    if ("$_" -match '^tedr\.send ts_ms=(\d+) request=([0-9a-f]{12}) stage=([a-z.]+)$') {
                        [pscustomobject]@{time=[long]$Matches[1]; request=$Matches[2]; stage=$Matches[3]}
                    }
                }
                $groups=@($events | Group-Object request)
                # Four agents, each with an initial prompt and two follow-ups.
                if ($groups.Count -ne 12) { throw "Expected 12 mock send traces, got $($groups.Count)" }
                foreach ($group in $groups) {
                    $steps=$group.Group.stage -join ','
                    if ($steps -cne 'core.received,provider.prompt,provider.returned,storage.saved,timeline.published') { throw "Unexpected send stages: $steps" }
                    Write-Host "request=$($group.Name) elapsed_ms=$($group.Group[-1].time - $group.Group[0].time)"
                }
            } finally { $env:TEDR_TRACE_SEND=$previous }
        }
        'upstream' {
            $pin='c0c291e3be4d9d6949743f0d832c0537f51be43d'
            $original = git -C $Sheprd show "${pin}:crates/sheprd-gpui/src/chat/glide.rs"
            if ($LASTEXITCODE) { throw "Missing Sheprd $pin" }
            $local = Get-Content -Raw app/vendor/chat-list/src/glide.rs
            $local = $local.Replace('Instant::now()', 'motion::now()')
            $local = $local -creplace '(?ms)^    pub\(super\) fn scroll_signal\(&self\) -> Rc<Cell<bool>> \{\s+self.scrolled.clone\(\)\s+\}\r?\n',''
            $local = $local -creplace '(?ms)^    /// Read-only for the prompt rail;[^\n]*\n    pub fn scroll_pending\(&self\) -> bool \{\s+self.scrolled.get\(\)\s+\}\r?\n\r?\n',''
            $expected = ($original -join "`n").Replace('pub(crate) ', 'pub ').Replace('pub(super) ', 'pub ') -creplace '(?m)^fn behind\(', 'pub fn behind('
            if ($expected.TrimEnd() -cne $local.Replace("`r`n","`n").TrimEnd()) {
                Compare-Object ($expected -split "`n") ($local -split '\r?\n') -CaseSensitive
                throw 'Glide differs from the reviewed port'
            }
            Write-Host "Glide matches reviewed adaptations of $pin"
        }
        'quick' { Check-Cargo test @suite --lib --bins '--' headless reading_replay tool_patch_replay --quiet }
        {$_ -in 'bench','compare'} {
            . "$PSScriptRoot/benchmark.ps1"
            $result=Measure-Suite
            $result | ConvertTo-Json -Depth 6 | Set-Content target/timeline-check/current.json -Encoding utf8
            if ($Mode -eq 'compare') {
                $reference=Get-Content -Raw tools/baseline.json | ConvertFrom-Json -AsHashtable
                $report=Compare-Suite $reference $result
                if ($report.retry) {
                    $retry=Measure-Suite
                    $retry | ConvertTo-Json -Depth 6 | Set-Content target/timeline-check/retry.json -Encoding utf8
                    $report.retryResult=Compare-Suite $reference $retry
                }
                $report | ConvertTo-Json -Depth 6 | Set-Content target/timeline-check/comparison.json -Encoding utf8
            }
        }
        'full' {
            & "$PSScriptRoot/benchmark.tests.ps1"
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
