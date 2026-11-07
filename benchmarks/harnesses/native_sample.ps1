param(
    [Parameter(Mandatory)][string]$Executable,
    [Parameter(Mandatory)][string]$Output,
    [Parameter(Mandatory)][string]$MapFile,
    [ValidateRange(1,1000)][int]$IntervalMilliseconds = 1
)
$ErrorActionPreference = 'Stop'
if (-not [Environment]::Is64BitProcess) { throw 'Run with 64-bit PowerShell' }
if ([System.Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture -ne [System.Runtime.InteropServices.Architecture]::X64) {
    throw 'This sampler requires Windows AMD64'
}
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text.RegularExpressions;
using System.Threading;

// Only instruction pointers are sampled: Cranelift code does not currently
// provide Windows unwind metadata, so inferred deeper stacks are unreliable.
public static class FosterNativeSampler {
    [DllImport("kernel32.dll", SetLastError=true)] static extern IntPtr OpenThread(uint access, bool inherit, uint id);
    [DllImport("kernel32.dll")] static extern uint SuspendThread(IntPtr thread);
    [DllImport("kernel32.dll")] static extern uint ResumeThread(IntPtr thread);
    [DllImport("kernel32.dll", SetLastError=true)] static extern bool GetThreadContext(IntPtr thread, IntPtr context);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
    [DllImport("dbghelp.dll", CharSet=CharSet.Ansi, SetLastError=true)] static extern bool SymInitialize(IntPtr process, string path, bool invade);
    [DllImport("dbghelp.dll")] static extern bool SymCleanup(IntPtr process);
    [DllImport("dbghelp.dll")] static extern uint SymSetOptions(uint options);
    [DllImport("dbghelp.dll", CharSet=CharSet.Ansi)] static extern bool SymFromAddr(IntPtr process, ulong address, out ulong displacement, IntPtr symbol);

    public class Profile {
        public string executable;
        public string mapFile;
        public int exitCode;
        public string stdout;
        public string stderr;
        public int requestedIntervalMilliseconds;
        public long elapsedMilliseconds;
        public long cpuMilliseconds;
        public int samples;
        public int contextFailures;
        public ulong imageBase;
        public int mapFunctionSymbols;
        public List<ulong> instructionPointers = new List<ulong>();
        public Dictionary<string,int> self = new Dictionary<string,int>();
        public List<string> symbols = new List<string>();
    }

    public static Profile Run(string executable, int interval, string mapFile) {
        var functions=new List<KeyValuePair<ulong,string>>();
        if(!String.IsNullOrEmpty(mapFile)) {
            var text=File.ReadAllText(mapFile);
            var preferred=Convert.ToUInt64(Regex.Match(text,@"Preferred load address is ([0-9a-f]+)",RegexOptions.IgnoreCase).Groups[1].Value,16);
            foreach(Match m in Regex.Matches(text,@"^\s*[0-9a-f]{4}:[0-9a-f]{8}\s+(\S+)\s+([0-9a-f]{16})\s+f\s",RegexOptions.IgnoreCase|RegexOptions.Multiline))
                functions.Add(new KeyValuePair<ulong,string>(Convert.ToUInt64(m.Groups[2].Value,16)-preferred,m.Groups[1].Value));
            functions=functions.OrderBy(x=>x.Key).ToList();
            if(functions.Count==0) throw new Exception("No function symbols found in linker map");
        }
        var start = new ProcessStartInfo(executable) {
            UseShellExecute=false, CreateNoWindow=true,
            RedirectStandardOutput=true, RedirectStandardError=true,
            WorkingDirectory=Path.GetDirectoryName(executable)
        };
        using(var process=Process.Start(start)) {
            var stdout=process.StandardOutput.ReadToEndAsync();
            var stderr=process.StandardError.ReadToEndAsync();
            Thread.Sleep(20);
            var handle=process.Handle;
            SymSetOptions(0x2 | 0x4 | 0x200 | 0x80000); // undecorate, deferred loading, fail-critical-errors, no prompts
            if(!SymInitialize(handle, Path.GetDirectoryName(executable), true)) throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());
            var threadId=(uint)process.Threads.Cast<ProcessThread>().OrderBy(t=>t.StartTime).First().Id;
            var thread=OpenThread(0x2 | 0x8 | 0x40, false, threadId);
            if(thread==IntPtr.Zero) throw new System.ComponentModel.Win32Exception(Marshal.GetLastWin32Error());
            var allocation=Marshal.AllocHGlobal(2048);
            var context=new IntPtr((allocation.ToInt64()+15)&~15L);
            var result=new Profile { executable=executable, mapFile=mapFile, requestedIntervalMilliseconds=interval,
                imageBase=(ulong)process.MainModule.BaseAddress.ToInt64(), mapFunctionSymbols=functions.Count };
            var imageSize=(ulong)process.MainModule.ModuleMemorySize;
            var watch=Stopwatch.StartNew();
            var zero=new byte[1232];
            try {
                while(!process.HasExited) {
                    if(SuspendThread(thread)!=uint.MaxValue) {
                        try {
                            Marshal.Copy(zero,0,context,zero.Length);
                            Marshal.WriteInt32(context,48,0x100003); // AMD64 CONTROL | INTEGER
                            if(GetThreadContext(thread,context)) result.instructionPointers.Add((ulong)Marshal.ReadInt64(context,248));
                            else result.contextFailures++;
                        } finally { ResumeThread(thread); }
                    }
                    Thread.Sleep(interval);
                    if(watch.ElapsedMilliseconds>60000) { process.Kill(); throw new Exception("Profile exceeded 60 seconds"); }
                }
                process.WaitForExit();
                result.elapsedMilliseconds=watch.ElapsedMilliseconds;
                result.cpuMilliseconds=(long)process.TotalProcessorTime.TotalMilliseconds;
                result.exitCode=process.ExitCode;
                result.stdout=stdout.GetAwaiter().GetResult();
                result.stderr=stderr.GetAwaiter().GetResult();
                result.samples=result.instructionPointers.Count;
                var buffer=Marshal.AllocHGlobal(2048);
                try {
                    foreach(var pc in result.instructionPointers) {
                        string name=null;
                        if(pc>=result.imageBase && pc<result.imageBase+imageSize && functions.Count>0) {
                            var rva=pc-result.imageBase;
                            int lo=0,hi=functions.Count;
                            while(lo<hi){int mid=(lo+hi)/2;if(functions[mid].Key<=rva)lo=mid+1;else hi=mid;}
                            if(lo>0) name=functions[lo-1].Value;
                        }
                        if(name==null) {
                            Marshal.WriteInt32(buffer,0,88);
                            Marshal.WriteInt32(buffer,80,1900);
                            ulong displacement;
                            name=SymFromAddr(handle,pc,out displacement,buffer)
                                ? Marshal.PtrToStringAnsi(new IntPtr(buffer.ToInt64()+84),Marshal.ReadInt32(buffer,76))
                                : "0x"+pc.ToString("x");
                            if(displacement>8192) name="unresolved+0x"+pc.ToString("x");
                        }
                        result.symbols.Add(name);
                        Increment(result.self,name);
                    }
                } finally { Marshal.FreeHGlobal(buffer); }
                return result;
            } finally {
                CloseHandle(thread);
                Marshal.FreeHGlobal(allocation);
                SymCleanup(handle);
                if(!process.HasExited) process.Kill();
            }
        }
    }
    static void Increment(Dictionary<string,int> counts,string key) { int n; counts.TryGetValue(key,out n); counts[key]=n+1; }
}
'@
$mapPath = if ($MapFile) { (Resolve-Path -LiteralPath $MapFile).Path } else { '' }
$profileResult = [FosterNativeSampler]::Run((Resolve-Path -LiteralPath $Executable).Path, $IntervalMilliseconds, $mapPath)
$profileResult | ConvertTo-Json -Depth 12 | Set-Content -LiteralPath $Output
if ($profileResult.exitCode -ne 0) { throw "Target failed: $($profileResult.stderr)" }
Write-Output "Samples: $($profileResult.samples); target CPU: $($profileResult.cpuMilliseconds) ms"
$profileResult.self.GetEnumerator() | Sort-Object Value -Descending | Select-Object -First 20 | ForEach-Object { '{0,6} {1}' -f $_.Value,$_.Key }
