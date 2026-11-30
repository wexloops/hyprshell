# Tabs in a terminal tile, one per shell. Test host + test control file only. Dev tool.
param([string]$Exe = "$PSScriptRoot\..\app\target\debug\hyprshell.exe", [string]$Out = "$PSScriptRoot\persist\tabs.png")
$env:HYPRSHELL_CONTROL = "test"; $env:HYPRSHELL_HOST = "test"
$data = "$env:LOCALAPPDATA\HYPRGRPH\HYPRSHELL"
function Ctl($cmd, $json) { (& $Exe ctl $cmd $json | Out-String) }
$p = Start-Process -FilePath $Exe -ArgumentList "--test-window --no-focus" -PassThru -RedirectStandardError "$PSScriptRoot\hg.log"
for ($i = 0; $i -lt 60; $i++) { $p.Refresh(); if ($p.MainWindowHandle -ne 0) { break }; Start-Sleep -Milliseconds 500 }
Start-Sleep -Seconds 6
Ctl new_tab '{\"tile_id\": 1, \"shell\": \"pwsh\"}'
Ctl new_tab '{\"tile_id\": 1, \"shell\": \"cmd\"}'
Ctl new_tab '{\"tile_id\": 1, \"shell\": \"wsl\"}'
Start-Sleep -Seconds 4
Ctl list_tiles '{}'
Ctl list_sessions '{}'
& "$PSScriptRoot\shot.ps1" -Id $p.Id -Out $Out
Stop-Process -Id $p.Id -Force
try { Stop-Process -Id ((Get-Content "$data\host-test.json" -Raw | ConvertFrom-Json).pid) -Force } catch {}
