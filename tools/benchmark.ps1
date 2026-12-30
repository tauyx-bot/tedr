# Called by check.ps1 in the workspace root. Only synthetic, numeric fixture output is retained.
function Read-Sample($lines) {
    $sample=[ordered]@{}
    foreach ($line in $lines) {
        if ("$line" -notmatch '^baseline (\w+(?:=\d+)?) (.+)$') { continue }
        $group=$Matches[1].Replace('=','_')
        foreach ($pair in $Matches[2].Split(' ')) {
            if ($pair -notmatch '^(\w+)=(\d+)$') { throw "Malformed sample: $group" }
            $sample.Add("$group.$($Matches[1])",[long]$Matches[2])
        }
    }
    foreach ($key in 'sessions_1000.switch_us','rich.parse_us','png.preview_bytes','sqlite.allocated_bytes','statements.locate','query_none.search_us','query_mixed.search_us','query_many.search_us','turns_1000.deltas_us','layout.first_us','lifecycle.subscribe_ns') {
        if (!$sample.Contains($key)) { throw "Missing metric: $key" }
    }
    foreach ($n in 100,10000,100000) {
        foreach ($key in "history_$n.search_us","projection_$n.load_us","projection_$n.ten_patches_us") {
            if (!$sample.Contains($key)) { throw "Missing metric: $key" }
        }
    }
    return $sample
}

function Measure-Suite {
    $values=[ordered]@{}
    foreach ($i in 0..5) {
        Write-Host "sample=$i (0=warmup)"
        $lines=Check-Cargo test @suite --lib --bins '--' baseline_ stream_cost --ignored --nocapture --test-threads=1 2>&1
        $sample=Read-Sample $lines
        if (!$i) {
            foreach ($key in $sample.Keys) { $values[$key]=@() }
            continue
        }
        if (Compare-Object @($values.Keys) @($sample.Keys)) { throw 'Inconsistent benchmark fields' }
        foreach ($key in $sample.Keys) { $values[$key]+=$sample[$key] }
    }
    $metrics=[ordered]@{}
    foreach ($key in $values.Keys) {
        $v=$values[$key] | Sort-Object
        $metrics[$key]=[ordered]@{min=$v[0];median=$v[2];max=$v[4]}
        if ($key -match '_(us|ns)$') { Write-Host "$key=$($v[2])" }
    }
    $cpu=if ($IsWindows) { (Get-ItemPropertyValue 'HKLM:\HARDWARE\DESCRIPTION\System\CentralProcessor\0' -Name ProcessorNameString).Trim() }
        elseif ($IsLinux) { ((Get-Content /proc/cpuinfo | Where-Object {$_ -match '^model name'} | Select-Object -First 1) -split ':')[-1].Trim() }
        else { sysctl -n machdep.cpu.brand_string }
    return [ordered]@{
        revision=(git rev-parse HEAD);dirty=[bool](git status --porcelain -- '*.rs' 'Cargo.lock' '*Cargo.toml')
        environment=[ordered]@{dataset=2;cpu=$cpu;os=[Runtime.InteropServices.RuntimeInformation]::OSDescription;rust=(rustc -V);profile='release automation';samples=5}
        metrics=$metrics
    }
}

function Compare-Suite($reference,$result) {
    $report=@{comparable=$true;retry=$false;warnings=@();delta_percent=[ordered]@{}}
    if (!$reference.environment -or !$reference.metrics) { throw 'Invalid baseline' }
    foreach ($key in $result.environment.Keys) {
        if ($result.environment[$key] -ne $reference.environment[$key]) {
            Write-Warning "Not comparable: $key changed"
            $report.comparable=$false
            return $report
        }
    }
    if (Compare-Object @($reference.metrics.Keys) @($result.metrics.Keys)) { throw 'Baseline metrics differ' }
    foreach ($key in $reference.metrics.Keys) {
        $old=$reference.metrics[$key].median
        $now=$result.metrics[$key].median
        if ($null -eq $old -or $null -eq $now) { throw "Missing median: $key" }
        if ($key -notmatch '_(us|ns)$') {
            if (!$key.EndsWith('_bytes') -and ($old -ne $now -or $result.metrics[$key].min -ne $old -or $result.metrics[$key].max -ne $old)) { throw "Invariant changed: $key" }
            continue
        }
        if ($old -le 0) { throw "Invalid baseline: $key" }
        $delta=100*($now-$old)/$old
        $report.delta_percent[$key]=[math]::Round($delta,2)
        if ($delta -gt 20) { $report.retry=$true }
        if ($delta -ge 10) {
            $report.warnings+=$key
            Write-Warning "$key $old -> $now (+$([math]::Round($delta,1))%)"
        }
    }
    return $report
}
