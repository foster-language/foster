$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath("$PSScriptRoot/../../../target/research/taker-mimalloc")
$rows = @()
foreach ($fork in 0..4) {
    $order = if ($fork % 2) { @('mimalloc', 'system') } else { @('system', 'mimalloc') }
    foreach ($backend in $order) {
        $info = [Diagnostics.ProcessStartInfo]::new("$root/$backend/benchmark.exe")
        $info.UseShellExecute = $false
        $info.CreateNoWindow = $true
        $info.RedirectStandardOutput = $true
        $info.RedirectStandardError = $true
        $process = [Diagnostics.Process]::Start($info)
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        $peakWorking = 0L
        $peakPrivate = 0L
        while (-not $process.HasExited) {
            $process.Refresh()
            $peakWorking = [Math]::Max($peakWorking, $process.PeakWorkingSet64)
            $peakPrivate = [Math]::Max($peakPrivate, $process.PrivateMemorySize64)
            Start-Sleep -Milliseconds 10
        }
        $process.WaitForExit()
        if ($process.ExitCode -ne 0) { throw $stderr.Result }
        if (($stdout.Result -split "`n" | Where-Object { $_ -match '^[a-z0-9_]+,\d+,\d+,\d+' }).Count -ne 20) { throw 'Missing benchmark rows' }
        $row = [PSCustomObject]@{ backend=$backend; fork=$fork; peakWorkingSetBytes=$peakWorking; sampledPeakPrivateBytes=$peakPrivate }
        $rows += $row
        $row | ConvertTo-Json -Compress
        $rows | ConvertTo-Json | Set-Content "$root/memory.json"
        $process.Dispose()
    }
}
