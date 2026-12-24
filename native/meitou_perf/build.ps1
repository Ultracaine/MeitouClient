# Builds meitou_perf.dll (Windows) / libmeitou_perf.so|dylib and copies it
# beside the game output so the P/Invoke probe in NativePerf finds it.
# Usage: .\native\meitou_perf\build.ps1 [-OutputDir <dir>]
param(
    [string]$OutputDir = (Join-Path $PSScriptRoot 'dist')
)
$ErrorActionPreference = 'Stop'
# Minimum baseline x86-64-v3 (AVX2/BMI2/FMA/LZCNT/POPCNT) on x86-64 only;
# other architectures keep the compiler baseline (aarch64: NEON).
if ([Environment]::ProcessorArchitecture -eq 'X64') {
    $env:RUSTFLAGS = '-C target-cpu=x86-64-v3'
}
cargo build --release --manifest-path (Join-Path $PSScriptRoot 'Cargo.toml')
$target = Join-Path $PSScriptRoot 'target\release'
New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
foreach ($name in @('meitou_perf.dll', 'libmeitou_perf.so', 'libmeitou_perf.dylib')) {
    if (Test-Path (Join-Path $target $name)) {
        Copy-Item (Join-Path $target $name) (Join-Path $OutputDir $name) -Force
        Write-Host "Copied $name -> $OutputDir"
    }
}
