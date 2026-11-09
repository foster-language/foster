$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath("$PSScriptRoot/../../../target/research/taker-failure-scheduling")
foreach ($fork in 0..6) {
    pwsh -NoProfile -File benchmarks/harnesses/native_sample.ps1 -Executable "$root/diagnostic/benchmark.exe" -MapFile "$root/diagnostic/native.map" -Output "$root/diagnostic/profile-$fork.json" *> "$root/diagnostic/profile-$fork.log"
    if ($LASTEXITCODE -ne 0) { throw "Profile failed: $fork" }
}
