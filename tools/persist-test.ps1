# Terminals survive the shell closing: open a test shell, type a marker, kill the shell hard,
# start it again, and check the terminal came back with its output. Uses the TEST host and test
# control file only, so real sessions are never touched. Dev tool.
param([string]$Exe = "$PSScriptRoot\..\app\target\debug\hyprshell.exe", [string]$OutDir = "$PSScriptRoot\persist")
$ErrorActionPreference = "Continue"
New-Item -ItemType Directory -Force $OutDir | Out-Null
$env:HYPRSHELL_CONTROL = "test"
$env:HYPRSHELL_HOST = "test"
$log = "$PSScriptRoot\hg.log"
$data = "$env:LOCALAPPDATA\HYPRGRPH\HYPRSHELL"

function Host-Pid { try { (Get-Content "$data\host-test.json" -Raw | ConvertFrom-Json).pid } catch { 0 } }
function Ctl($cmd, $json) { (& $Exe ctl $cmd $json | Out-String) }
function Wait-Window($p) { for ($i = 0; $i -lt 60; $i++) { $p.Refresh(); if ($p.MainWindowHandle -ne 0) { return }; Start-Sleep -Milliseconds 500 } }

$before = @(Get-Process OpenConsole -ErrorAction SilentlyContinue).Count
"OpenConsole before: $before"

# 1. First run: a terminal, a marker typed into it.
$p = Start-Process -FilePath $Exe -ArgumentList "--test-window --no-focus" -PassThru -RedirectStandardError $log
Wait-Window $p
Start-Sleep -Seconds 6
$tiles = Ctl list_tiles "{}" ; "tiles run 1: $tiles"
$tid = ([regex]::Match($tiles, '"tile_id":\s*(\d+)')).Groups[1].Value
Ctl send_to_terminal ('{\"tile_id\": ' + $tid + ', \"text\": \"echo PERSIST-MARK-4711\"}') | Out-Null
Start-Sleep -Seconds 2
& "$PSScriptRoot\shot.ps1" -Id $p.Id -Out "$OutDir\1-before.png"
$hostPid = Host-Pid
"host pid: $hostPid"

# 2. Kill the shell window hard (worst case: a crash).
Stop-Process -Id $p.Id -Force
Start-Sleep -Seconds 2
$alive = [bool](Get-Process -Id $hostPid -ErrorAction SilentlyContinue)
"host alive after shell killed: $alive"
"OpenConsole with shell gone: $(@(Get-Process OpenConsole -ErrorAction SilentlyContinue).Count)"

# 3. Second run: the terminal should come back with the marker on screen.
$p2 = Start-Process -FilePath $Exe -ArgumentList "--test-window --no-focus" -PassThru -RedirectStandardError $log
Wait-Window $p2
Start-Sleep -Seconds 6
"tiles run 2: $(Ctl list_tiles '{}')"
& "$PSScriptRoot\shot.ps1" -Id $p2.Id -Out "$OutDir\2-after.png"
"same host: $((Host-Pid) -eq $hostPid)"

# 4. Clean up: shell, then the test host (its job ends the terminals).
Stop-Process -Id $p2.Id -Force -ErrorAction SilentlyContinue
Stop-Process -Id (Host-Pid) -Force -ErrorAction SilentlyContinue
Start-Sleep -Seconds 2
"OpenConsole after cleanup: $(@(Get-Process OpenConsole -ErrorAction SilentlyContinue).Count) (before: $before)"
Get-Content "$data\host.log" -Tail 8 -ErrorAction SilentlyContinue
