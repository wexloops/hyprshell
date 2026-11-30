# Idle CPU of a test shell: visible, then hidden (desktop mode via the control channel). Dev tool.
param([string]$Exe = "$PSScriptRoot\..\app\target\debug\hyprshell.exe", [string]$Extra = "")
$env:HYPRSHELL_CONTROL = "test"; $env:HYPRSHELL_HOST = "test"
$data = "$env:LOCALAPPDATA\HYPRGRPH\HYPRSHELL"
$p = Start-Process -FilePath $Exe -ArgumentList "--test-window --no-focus $Extra" -PassThru -RedirectStandardError "$PSScriptRoot\hg.log"
for ($i = 0; $i -lt 60; $i++) { $p.Refresh(); if ($p.MainWindowHandle -ne 0) { break }; Start-Sleep -Milliseconds 500 }
Start-Sleep -Seconds 8
function Cores($sec) { $p.Refresh(); $a = $p.TotalProcessorTime.TotalSeconds; Start-Sleep $sec; $p.Refresh(); [math]::Round(($p.TotalProcessorTime.TotalSeconds - $a) / $sec, 3) }
"visible idle cores: $(Cores 8)"
$t = $p.Threads | Sort-Object { $_.TotalProcessorTime } -Descending | Select-Object -First 5 | ForEach-Object { "$($_.Id):$([math]::Round($_.TotalProcessorTime.TotalSeconds,1))s" }
"top threads: $($t -join ' ')"
Stop-Process -Id $p.Id -Force
try { Stop-Process -Id ((Get-Content "$data\host-test.json" -Raw | ConvertFrom-Json).pid) -Force } catch {}
