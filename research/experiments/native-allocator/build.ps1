param(
    [string]$Compiler = 'target/research/taker-cursor-access-final/compiler.exe',
    [string]$Consumer = 'target/research/taker-cursor-access-final/run/consumer'
)
$ErrorActionPreference = 'Stop'
$root = (Get-Location).Path
$manifest = "$PSScriptRoot/Cargo.toml"
$experiment = "$root/target/research/taker-mimalloc"
foreach ($backend in @('system', 'mimalloc')) {
    $features = if ($backend -eq 'mimalloc') { @('--features', 'mimalloc') } else { @() }
    cargo test --locked --manifest-path $manifest --release --lib --target-dir "$experiment/$backend" @features
    if ($LASTEXITCODE -ne 0) { throw 'Allocator tests failed' }
    cargo build --locked --manifest-path $manifest --release --target-dir "$experiment/$backend" @features
    if ($LASTEXITCODE -ne 0) { throw 'Allocator build failed' }
}
$env:RUSTC = "$experiment/system/release/rustc-allocator.exe"
$env:FOSTER_PROFILE_RUSTC = 'C:/Users/jason/.cargo/bin/rustc.exe'
$env:FOSTER_NATIVE_CACHE_DIR = "$root/target/research/taker-frame-context/runtime-cache"
Remove-Item Env:FOSTER_ALLOCATOR_OBJECT -ErrorAction SilentlyContinue
foreach ($backend in @('system', 'mimalloc')) {
    $env:FOSTER_ALLOCATOR_LIB = "$experiment/$backend/release/libfoster_allocator_experiment.rlib"
    $env:FOSTER_ALLOCATOR_DEPS = "$experiment/$backend/release/deps"
    & $Compiler build $Consumer --native -o "$experiment/$backend/benchmark.exe"
    if ($LASTEXITCODE -ne 0) { throw 'Native build failed' }
    $env:FOSTER_ALLOCATOR_OBJECT = "$experiment/system/generated-program.obj"
}
