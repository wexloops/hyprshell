# CPU and memory of a test shell, off screen, with fictional content. Dev tool, for before/after.
# Only ever stops the processes it started. Needs a build with debug assertions on.
param([string]$Exe, [string]$Size = "5120x1440", [string]$Shot = "", [int]$Settle = 14, [int]$Secs = 15, [string]$Extra = "--showcase")
$env:HYPRSHELL_CONTROL = "test"; $env:HYPRSHELL_HOST = "test"
$env:HG_SHELL = "wsl.exe -e bash --noprofile --norc -i"
$env:HG_PS1 = '\[\e]0;alex@studio: \w\a\]\[\e[1;32m\]alex@studio\[\e[0m\]:\[\e[1;34m\]\w\[\e[0m\]$ '
$data = "$env:LOCALAPPDATA\HYPRGRPH\HYPRSHELL"
$p = Start-Process -FilePath $Exe -ArgumentList "--test-window --no-focus --offscreen --size $Size --auto-exit $($Settle + $Secs + 25) $Extra" -PassThru
Start-Sleep -Seconds $Settle
$p.Refresh(); $a = $p.TotalProcessorTime.TotalSeconds; $t0 = Get-Date
Start-Sleep -Seconds $Secs
$p.Refresh(); $cores = ($p.TotalProcessorTime.TotalSeconds - $a) / ((Get-Date) - $t0).TotalSeconds
"cpu cores: {0:N3}   memory: {1:N0} MB" -f $cores, ($p.PrivateMemorySize64 / 1MB)
if ($Shot) { & "$PSScriptRoot\shot.ps1" -Id $p.Id -Out $Shot }
$hostFile = "$data\host-test.json"
$hostPid = if (Test-Path $hostFile) { (Get-Content $hostFile -Raw | ConvertFrom-Json).pid } else { 0 }
Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
# The test host only: its file is separate from the real one, and its start time must be ours.
if ($hostPid) { $h = Get-Process -Id $hostPid -ErrorAction SilentlyContinue; if ($h -and $h.StartTime -gt $p.StartTime.AddSeconds(-2)) { Stop-Process -Id $hostPid -Force } }
