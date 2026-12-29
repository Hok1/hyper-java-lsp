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
