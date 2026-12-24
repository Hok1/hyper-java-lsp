$ErrorActionPreference = 'Stop'
$rounds = foreach ($n in 1000,10000) {
    foreach ($round in 1..3) {
        $info = [Diagnostics.ProcessStartInfo]::new((Resolve-Path 'target/release/examples/measure.exe').Path, "$n")
        $info.UseShellExecute = $false
        $info.RedirectStandardOutput = $true
        $info.CreateNoWindow = $true
        $proc = [Diagnostics.Process]::Start($info)
        $output = $proc.StandardOutput.ReadToEndAsync()
        $watch = [Diagnostics.Stopwatch]::StartNew()
        $samples = while (!$proc.HasExited) {
            $proc.Refresh()
            try {
                [ordered]@{ ms = $watch.ElapsedMilliseconds; workingSet = $proc.WorkingSet64; privateBytes = $proc.PrivateMemorySize64 }
            } catch [InvalidOperationException] { break }
            Start-Sleep -Milliseconds 10
        }
        $proc.WaitForExit()
        if ($proc.ExitCode -ne 0) { throw 'benchmark failed' }
        $proc.Dispose()
        [ordered]@{ round = $round; results = ($output.Result | ConvertFrom-Json); memory = @($samples) }
    }
}
[ordered]@{
    commit = (git rev-parse HEAD)
    os = [Environment]::OSVersion.VersionString
    cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name
    rust = (rustc -V)
    binaryBytes = (Get-Item target/release/hyper-java-lsp.exe).Length
    rounds = $rounds
} | ConvertTo-Json -Depth 8 -Compress | Set-Content -Encoding utf8 docs/measurements.json
