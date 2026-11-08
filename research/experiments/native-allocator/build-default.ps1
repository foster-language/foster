param(
    [string]$Compiler = 'target/research/mimalloc-default/compiler.exe',
    [string]$BeforeCompiler = 'target/research/taker-cursor-access-final/compiler.exe'
)
$ErrorActionPreference = 'Stop'
$root = (Get-Location).Path
$output = "$root/target/research/mimalloc-default/comparison"
$env:RUSTC = 'C:/Users/jason/.cargo/bin/rustc.exe'
$env:FOSTER_NATIVE_CACHE_DIR = "$root/target/research/taker-frame-context/runtime-cache"
New-Item -ItemType Directory -Force "$output/classes" | Out-Null
$sources = @(Get-ChildItem ../taker/taker/src/main/java -Recurse -Filter '*.java' | ForEach-Object FullName)
& 'C:/Program Files/Java/jdk-21/bin/javac.exe' --release 21 -d "$output/classes" @sources benchmarks/taker/TakerSpeed.java
if ($LASTEXITCODE -ne 0) { throw 'Java compilation failed' }
foreach ($variant in @(@('system', $BeforeCompiler), @('mimalloc', $Compiler))) {
    & $variant[1] build target/research/taker-cursor-access-final/run/consumer --native -o "$output/$($variant[0])/benchmark.exe"
    if ($LASTEXITCODE -ne 0) { throw "Native compilation failed: $($variant[0])" }
}
