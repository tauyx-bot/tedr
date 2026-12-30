$ErrorActionPreference='Stop'
$WarningPreference='SilentlyContinue'
. "$PSScriptRoot/benchmark.ps1"
function Sample([int]$us) {
    @{environment=@{dataset=2};metrics=@{'test_us'=@{median=$us};active=@{min=1;median=1;max=1}}}
}
$base=Sample 100
foreach ($n in 99,109,110,120,121) {
    $r=Compare-Suite $base (Sample $n)
    if (!$r.comparable -or $r.retry -ne ($n -gt 120) -or [bool]$r.warnings.Count -ne ($n -ge 110)) { throw "Threshold failed: $n" }
}
$other=Sample 200
$other.environment.dataset=3
if ((Compare-Suite $base $other).comparable) { throw 'Mixed datasets' }
$bad=Sample 100
$bad.metrics.active.max=2
foreach ($case in { Compare-Suite $base $bad },{ Read-Sample @('baseline incomplete metric=1') }) {
    try { & $case } catch { continue }
    throw 'Invalid sample accepted'
}
