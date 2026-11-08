$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath("$PSScriptRoot/../../../target/research/taker-mimalloc")
foreach ($fork in 0..2) {
    foreach ($backend in @('system', 'mimalloc')) {
        pwsh -NoProfile -File benchmarks/harnesses/native_sample.ps1 -Executable "$root/$backend/benchmark.exe" -MapFile "$root/$backend/native.map" -Output "$root/$backend/profile-$fork.json"
        if ($LASTEXITCODE -ne 0) { throw "Profile failed: $backend $fork" }
    }
}
