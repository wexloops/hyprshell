# Launch a short test window, screenshot it, let it exit on its own. Dev tool.
param([string]$Shell = "", [string]$Exe = "$PSScriptRoot\..\app\target\debug\hyprshell.exe", [string]$Out = "$PSScriptRoot\shot1.png", [int]$Wait = 7, [string]$Extra = "--demo")
$log = "$PSScriptRoot\hg.log"
if ($Shell) { $env:HG_SHELL = $Shell }
$env:HG_DEBUG = "1"
$env:HYPRSHELL_HOST = "test"
$p = Start-Process -FilePath $Exe -ArgumentList "--test-window --no-focus --auto-exit $($Wait + 6) $Extra" -PassThru -RedirectStandardError $log
Start-Sleep -Seconds $Wait
& "$PSScriptRoot\shot.ps1" -Id $p.Id -Out $Out
$p.WaitForExit(15000) | Out-Null
"exited: $($p.HasExited) code: $($p.ExitCode)"
# The test window's terminals live in the test session host: end it too.
try { Stop-Process -Id ((Get-Content "$env:LOCALAPPDATA\HYPRGRPH\HYPRSHELL\host-test.json" -Raw | ConvertFrom-Json).pid) -Force -ErrorAction Stop } catch {}
Get-Content $log -Tail 20 -ErrorAction SilentlyContinue
