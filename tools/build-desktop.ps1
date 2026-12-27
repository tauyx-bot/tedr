$ErrorActionPreference='Stop'
$root=(Resolve-Path "$PSScriptRoot/..").Path
Push-Location $root
try {
    $release=Join-Path $root 'target/release'
    $running=Get-Process -Name tedr,tedr-core -ErrorAction SilentlyContinue | Where-Object { $_.Path -and (Split-Path $_.Path) -eq $release.Replace('/','\') }
    $build=if($running){'target/next'}else{'target'}
    if($running -and (Test-Path -LiteralPath 'target/next/release/ready')) { (Get-Item -LiteralPath 'target/next/release/ready').Delete() }
    cargo build --locked --release --target-dir $build -p tedr -p tedr-core
    if($LASTEXITCODE){throw 'Release build failed'}
    if($running){
        New-Item -ItemType File -Path 'target/next/release/ready' -Force | Out-Null
        Write-Host '更新已就绪。请在 设置 → 关于 中选择重启并应用更新。'
    }else{Start-Process -FilePath "$release/tedr.exe" -WorkingDirectory $root}
} finally { Pop-Location }
