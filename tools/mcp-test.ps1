# Starts a test shell, drives it through `ctl` and the MCP server over stdio, screenshots it. Dev tool.
param([string]$Out = "$PSScriptRoot\shot-mcp.png")
$exe = "$PSScriptRoot\..\app\target\debug\hyprshell.exe"
$env:HYPRSHELL_CONTROL = "test"
$p = Start-Process -FilePath $exe -ArgumentList "--test-window --no-focus --auto-exit 30" -PassThru
Start-Sleep -Seconds 5
"--- ctl ping"; & $exe ctl ping
"--- ctl new_terminal"; & $exe ctl new_terminal '{\"command\":\"echo hello from ctl\"}'
"--- ctl open_widget"; & $exe ctl open_widget '{\"widget\":\"monitor\"}'
"--- mcp"
$msgs = @(
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}',
  '{"jsonrpc":"2.0","method":"notifications/initialized"}',
  '{"jsonrpc":"2.0","id":2,"method":"tools/list"}',
  '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"list_tiles","arguments":{}}}',
  '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"notify","arguments":{"message":"Hello from MCP"}}}',
  '{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"set_shape","arguments":{"tile_id":999,"shape":"1:1"}}}'
)
$r = ($msgs -join "`n") | & $exe mcp
$r | ForEach-Object { if ($_.Length -gt 300) { $_.Substring(0,300) + "..." } else { $_ } }
Start-Sleep -Seconds 2
& "$PSScriptRoot\shot.ps1" -Id $p.Id -Out $Out
Stop-Process -Id $p.Id -ErrorAction SilentlyContinue
