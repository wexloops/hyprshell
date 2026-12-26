# Start a test shell off screen, let it settle, then list CPU per thread. Dev tool.
param([string]$Exe = "$PSScriptRoot\..\app\target\debug\hyprshell.exe", [string]$Extra = "--offscreen", [int]$Settle = 20, [int]$Sec = 8)
$env:HYPRSHELL_CONTROL = "test"; $env:HYPRSHELL_HOST = "test"
$p = Start-Process -FilePath $Exe -ArgumentList "--test-window --no-focus $Extra" -PassThru -RedirectStandardError "$PSScriptRoot\hg.log"
Start-Sleep -Seconds $Settle
& "$PSScriptRoot\threads.ps1" -Id $p.Id -Sec $Sec
$p.Refresh(); $a = $p.TotalProcessorTime.TotalSeconds; Start-Sleep 5; $p.Refresh()
"cores now: $([math]::Round(($p.TotalProcessorTime.TotalSeconds - $a) / 5, 3))"
Stop-Process -Id $p.Id -Force
try { Stop-Process -Id ((Get-Content "$env:LOCALAPPDATA\HYPRGRPH\HYPRSHELL\host-test.json" -Raw | ConvertFrom-Json).pid) -Force } catch {}
