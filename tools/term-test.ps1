# Terminal test card in an off-screen test window, captured to a PNG. Dev tool.
param([string]$Exe = "$PSScriptRoot\..\app\target\debug\hyprshell.exe", [string]$Out = "$PSScriptRoot\shot-term.png", [int]$Wait = 8, [string]$Extra = "")
$win = (Resolve-Path "$PSScriptRoot\termcard.sh").Path
$card = '/mnt/' + $win.Substring(0, 1).ToLower() + ($win.Substring(2) -replace '\\', '/')
$env:HG_SHELL = "wsl.exe -e bash $card"
$env:HYPRSHELL_HOST = "test"
$env:HYPRSHELL_CONTROL = "test"
$p = Start-Process -FilePath $Exe -ArgumentList "--test-window --offscreen --no-focus --auto-exit $($Wait + 6) $Extra" -PassThru -RedirectStandardError "$PSScriptRoot\hg.log"
Start-Sleep -Seconds $Wait
& "$PSScriptRoot\shot.ps1" -Id $p.Id -Out $Out
$p.WaitForExit(15000) | Out-Null
"exited: $($p.HasExited) code: $($p.ExitCode)"
try { Stop-Process -Id ((Get-Content "$env:LOCALAPPDATA\HYPRGRPH\HYPRSHELL\host-test.json" -Raw | ConvertFrom-Json).pid) -Force -ErrorAction Stop } catch {}
Get-Content "$PSScriptRoot\hg.log" -Tail 8 -ErrorAction SilentlyContinue
