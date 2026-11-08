$ErrorActionPreference = 'Stop'
$root = (Get-Location).Path
$experiment = "$root/target/research/taker-mimalloc"
$env:RUSTC = "$experiment/system/release/rustc-allocator.exe"
$env:FOSTER_PROFILE_RUSTC = 'C:/Users/jason/.cargo/bin/rustc.exe'
$env:FOSTER_NATIVE_CACHE_DIR = "$root/target/research/taker-frame-context/runtime-cache"
Remove-Item Env:FOSTER_ALLOCATOR_OBJECT -ErrorAction SilentlyContinue
$compiler = "$root/target/research/taker-cursor-access-final/compiler.exe"
foreach ($backend in @('system', 'mimalloc')) {
    $env:FOSTER_ALLOCATOR_LIB = "$experiment/$backend/release/libfoster_allocator_experiment.rlib"
    $env:FOSTER_ALLOCATOR_DEPS = "$experiment/$backend/release/deps"
    foreach ($case in @('taker', 'actors')) {
        $source = if ($case -eq 'taker') { 'target/research/taker-cursor-access-final/correctness/consumer' } else { 'tests/fixtures/programs/native_virtual_threads.fos' }
        $directory = "$experiment/verification/$backend/$case"
        & $compiler build $source --native -o "$directory/test.exe"
        if ($LASTEXITCODE -ne 0) { throw "Build failed: $backend $case" }
        $result = & "$directory/test.exe"
        if ($LASTEXITCODE -ne 0 -or ($result -join "`n").Trim() -ne '42') { throw "Failed: $backend $case" }
        Write-Output "PASS $backend $case"
    }
}
