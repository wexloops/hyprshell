# CPU per named thread of a process over a few seconds. Dev tool.
param([int]$Id, [int]$Sec = 6)
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class T {
  [DllImport("kernel32.dll")] public static extern IntPtr OpenThread(uint a, bool i, uint id);
  [DllImport("kernel32.dll")] public static extern int GetThreadDescription(IntPtr h, out IntPtr d);
  [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
  [DllImport("kernel32.dll")] public static extern IntPtr LocalFree(IntPtr p);
  public static string Name(uint id) { IntPtr h = OpenThread(0x1000, false, id); if (h == IntPtr.Zero) return "?"; IntPtr d; string s = "";
    if (GetThreadDescription(h, out d) >= 0 && d != IntPtr.Zero) { s = Marshal.PtrToStringUni(d); LocalFree(d); } CloseHandle(h); return s; }
}
"@
$p = Get-Process -Id $Id
$a = @{}; foreach ($t in $p.Threads) { $a[$t.Id] = $t.TotalProcessorTime.TotalSeconds }
Start-Sleep $Sec
$p.Refresh()
$rows = foreach ($t in $p.Threads) { $d = $t.TotalProcessorTime.TotalSeconds - $(if ($a.ContainsKey($t.Id)) { $a[$t.Id] } else { 0 }); [pscustomobject]@{ cores = [math]::Round($d / $Sec, 3); id = $t.Id; name = [T]::Name([uint32]$t.Id) } }
$rows | Sort-Object cores -Descending | Select-Object -First 15 | Format-Table -AutoSize | Out-String -Width 200
"total threads: $($p.Threads.Count)"
