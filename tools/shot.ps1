# Captures the main window of a process to a PNG. Dev tool for checking UI without a human.
param([string]$Process = "hyprgrph-shell", [int]$Id = 0, [string]$Out = "$env:TEMP\hg-shot.png", [switch]$FromScreen)
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class W {
  [StructLayout(LayoutKind.Sequential)] public struct R { public int L, T, Ri, B; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
}
"@
[W]::SetProcessDPIAware() | Out-Null
$p = $(if ($Id) { Get-Process -Id $Id } else { Get-Process $Process }) | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
$r = New-Object W+R; [W]::GetWindowRect($p.MainWindowHandle, [ref]$r) | Out-Null
$w = $r.Ri - $r.L; $h = $r.B - $r.T
$bmp = New-Object System.Drawing.Bitmap $w, $h
$g = [System.Drawing.Graphics]::FromImage($bmp)
if ($FromScreen) {
  # Copies what's actually on screen in the window's rectangle: includes popups, menus and Mica.
  # No focus change here: it would close open menus.
  $g.CopyFromScreen($r.L, $r.T, 0, 0, $bmp.Size)
} else {
  $hdc = $g.GetHdc(); [W]::PrintWindow($p.MainWindowHandle, $hdc, 2) | Out-Null; $g.ReleaseHdc($hdc)
}
$bmp.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
"$w x $h -> $Out"
