param([int]$Id)
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class T2 {
  [DllImport("kernel32.dll")] public static extern IntPtr OpenThread(uint a, bool i, uint id);
  [DllImport("kernel32.dll")] public static extern int GetThreadDescription(IntPtr h, out IntPtr d);
  [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
  [DllImport("kernel32.dll")] public static extern IntPtr LocalFree(IntPtr p);
  [DllImport("user32.dll")] public static extern uint GetGuiResources(IntPtr h, uint f);
  public static string Name(uint id) { IntPtr h = OpenThread(0x0800, false, id); if (h == IntPtr.Zero) return "?"; IntPtr d; string s = "";
    if (GetThreadDescription(h, out d) >= 0 && d != IntPtr.Zero) { s = Marshal.PtrToStringUni(d); LocalFree(d); } CloseHandle(h); return s; }
}
"@
$p = Get-Process -Id $Id
$p.Threads | ForEach-Object { [pscustomobject]@{ name = ([T2]::Name([uint32]$_.Id) -replace '\d+','N'); state = "$($_.ThreadState)/$($_.WaitReason)"; start=$_.StartTime.ToString('MM-dd') } } | Group-Object name,start | Sort-Object Count -Descending | Select-Object Count,Name -First 30 | Format-Table -AutoSize | Out-String -Width 200
"GDI: $([T2]::GetGuiResources($p.Handle,0))  USER: $([T2]::GetGuiResources($p.Handle,1))"
