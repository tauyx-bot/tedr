param([switch]$Automation)
$ErrorActionPreference='Stop'
$root=(Resolve-Path "$PSScriptRoot/..").Path
$tools=Resolve-Path "$root/.test-artifacts/rust-tools/ziglang"
$sysroot=Resolve-Path "$root/.test-artifacts/rust-std"
$env:PATH="$tools;$env:PATH"
$env:CC_x86_64_unknown_linux_musl="$PSScriptRoot/zig-cc.cmd"
$env:AR_x86_64_unknown_linux_musl="$PSScriptRoot/zig-ar.cmd"
$env:CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="--sysroot=$sysroot -C linker=rust-lld"
$flags=if($Automation){@('--features','automation','--target-dir',"$root/target/isolated")}else{@()}
cargo --config 'source.crates-io.replace-with="ustc"' --config 'source.ustc.registry="sparse+https://mirrors.ustc.edu.cn/crates.io-index/"' build --manifest-path "$root/Cargo.toml" -p tedr-core --release --target x86_64-unknown-linux-musl --message-format short @flags
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
if (!$Automation) {
    New-Item -ItemType Directory -Force -Path "$root/target/release" | Out-Null
    Copy-Item -LiteralPath "$root/target/x86_64-unknown-linux-musl/release/tedr-core" -Destination "$root/target/release/tedr-core-linux" -Force
}
