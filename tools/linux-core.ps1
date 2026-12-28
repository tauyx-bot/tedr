param([switch]$Automation)
$ErrorActionPreference='Stop'
$root=(Resolve-Path "$PSScriptRoot/..").Path
if (!$Automation) { $null = & "$PSScriptRoot/build-commit.ps1" }
$target='x86_64-unknown-linux-musl'
$dir=if($Automation){"$root/target/isolated"}else{"$root/target"}
$zig=Get-Command zig.exe -CommandType Application -ErrorAction SilentlyContinue
if (!$zig) {
    $bin=if ($env:TEDR_ZIG_DIR){$env:TEDR_ZIG_DIR}else{"$root/.toolchains/ziglang"}
    if (!(Test-Path -LiteralPath "$bin/zig.exe" -PathType Leaf)) {throw 'Zig missing. Add zig.exe to PATH or set TEDR_ZIG_DIR.'}
    $env:PATH="$bin;$env:PATH"
}
$env:CC_x86_64_unknown_linux_musl="$PSScriptRoot/zig-cc.cmd"
$env:AR_x86_64_unknown_linux_musl="$PSScriptRoot/zig-ar.cmd"
$env:CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS='-C linker=rust-lld'
if ($target -notin @(rustup target list --installed)) {
    $sysroot=if($env:TEDR_MUSL_SYSROOT){$env:TEDR_MUSL_SYSROOT}else{"$root/.toolchains/rust-std"}
    if (!(Test-Path "$sysroot/lib/rustlib/$target/lib/libstd-*.rlib")) {throw "Missing Rust target. Run rustup target add $target or set TEDR_MUSL_SYSROOT."}
    $env:CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="--sysroot=$sysroot -C linker=rust-lld"
}
$flags=if($Automation){@('--features','automation')}else{@()}
Push-Location $root
try {
    cargo build --locked -p tedr-core --release --target $target --target-dir $dir --message-format short @flags
    if ($LASTEXITCODE -ne 0) {throw "Linux build failed: $LASTEXITCODE"}
    if (!$Automation) {
        New-Item -ItemType Directory -Force -Path "$dir/release" | Out-Null
        Copy-Item -LiteralPath "$dir/$target/release/tedr-core" -Destination "$dir/release/tedr-core-linux" -Force
    }
} finally {Pop-Location}
