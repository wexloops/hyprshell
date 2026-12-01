# Press images for HYPRSHELL: fictional agents, projects and media (debug build, --showcase).
# Media: python3 tools/demo_media.py "D:\HYPRSHELL Demo\Renders" first. Dev tool.
param([string]$Size = "5120x1440", [string]$Out = "$PSScriptRoot\..\..\docs\images\hero.png", [int]$Wait = 16, [string]$Extra = "")
$exe = "$PSScriptRoot\..\..\app\target\debug\hyprshell.exe"
$win = (Resolve-Path "$PSScriptRoot\setup-demo.sh").Path
$setup = '/mnt/' + $win.Substring(0, 1).ToLower() + ($win.Substring(2) -replace '\\', '/')
wsl.exe -e bash $setup | Out-Null
$env:HG_SHELL = "wsl.exe -e bash --noprofile --norc -i"
$env:HG_PS1 = '\[\e]0;alex@studio: \w\a\]\[\e[1;32m\]alex@studio\[\e[0m\]:\[\e[1;34m\]\w\[\e[0m\]$ '
$env:HYPRSHELL_CONTROL = "test"
New-Item -ItemType Directory -Force (Split-Path $Out) | Out-Null
$p = Start-Process -FilePath $exe -ArgumentList "--test-window --no-focus --showcase --size $Size --auto-exit $($Wait + 10) $Extra" -PassThru
Start-Sleep -Seconds $Wait
& "$PSScriptRoot\..\shot.ps1" -Id $p.Id -Out $Out
Stop-Process -Id $p.Id -ErrorAction SilentlyContinue
