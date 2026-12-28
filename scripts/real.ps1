$ErrorActionPreference = 'Stop'
if (-not ('JavaMemory' -as [type])) {
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class JavaMemory {
    [DllImport("kernel32.dll", SetLastError=true)]
    static extern bool K32GetProcessMemoryInfo(IntPtr process, [In,Out] ulong[] counters, uint bytes);
    public static long PrivateWorkingSet(IntPtr process) {
        if(IntPtr.Size!=8) throw new PlatformNotSupportedException();
        // PROCESS_MEMORY_COUNTERS_EX2, x64. PrivateWorkingSetSize is at offset 80.
        var counters=new ulong[12];
        counters[0]=96;
        if(!K32GetProcessMemoryInfo(process,counters,96)) return -1;
        return (long)counters[10];
    }
}
"@
}
$rounds=foreach($project in 'mall','ruoyi'){
    $sha=if($project -eq 'mall'){'dcaa93b3150352e5044708d7211b5bed0af4509f'}else{'e7e155063cfd8d6993625835b5bd3910260cc981'}
    $folder=if($project -eq 'mall'){"mall-$sha"}else{"RuoYi-Vue-$sha"}
    $root=(Resolve-Path "target/real/$folder").Path
    foreach($round in 1..1){
        $info=[Diagnostics.ProcessStartInfo]::new((Resolve-Path "target/release/examples/$env:ENTRY.exe").Path)
        $info.UseShellExecute=$false
        $info.RedirectStandardOutput=$true
        $info.CreateNoWindow=$true
        $info.ArgumentList.Add($root)
        $info.ArgumentList.Add($project)
        $proc=[Diagnostics.Process]::Start($info)
        $output=$proc.StandardOutput.ReadToEndAsync()
        $watch=[Diagnostics.Stopwatch]::StartNew()
        $wsPeak=0L
        $samples=while(!$proc.HasExited){
            $proc.Refresh()
            $wsPeak=[Math]::Max($wsPeak,$proc.PeakWorkingSet64)
            $pws=[JavaMemory]::PrivateWorkingSet($proc.Handle)
            if($pws -gt 0){[ordered]@{ms=$watch.ElapsedMilliseconds;privateWorkingSet=$pws}}
            Start-Sleep -Milliseconds 12
        }
        $proc.WaitForExit()
        if($proc.ExitCode -ne 0){throw "navigation failure: $project"}
        $proc.Dispose()
        if(!$samples){throw 'PrivateWorkingSetSize unavailable'}
        $result=$output.Result | ConvertFrom-Json
        $sorted=@($result.queryUs | Sort-Object)
        $peak=($samples.privateWorkingSet | Measure-Object -Maximum).Maximum
        $p95=$sorted[[math]::Ceiling($sorted.Count * .95)-1]
        Write-Host "$project $round files=$($result.files) readIndexUs=$($result.readIndexUs) P95us=$p95 peakBytes=$peak"
        [ordered]@{sha=$sha;round=$round;results=$result;memory=@($samples);peakBytes=$peak;wsPeak=$wsPeak;p95Us=$p95}
    }
}
[ordered]@{commit=(git rev-parse HEAD);core=(Get-Content docs/CORE_REVISION -Raw).Trim();os=[Environment]::OSVersion.VersionString;cpu=(Get-CimInstance Win32_Processor | Select-Object -First 1).Name;rust=(rustc -V);binaryBytes=(Get-Item target/release/hyper-java-lsp.exe).Length;rounds=$rounds} | ConvertTo-Json -Depth 12 -Compress | Set-Content -Encoding utf8 docs/core-measurements.json
