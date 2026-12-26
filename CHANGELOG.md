# Changelog

## 1.1.0

- Glass: every surface is frosted glass over one of six backdrops or your own picture, in four strengths. The tint adjusts itself so text stays readable.
- Nine spaces on Alt+1 to 9, each with its own layout. Alt+Shift+1 to 9 sends the focused tile to one.
- Command bar on Alt+K: find any tile, agent, app or command.
- The top bar names the agent that is waiting for you; click it to go there. Its tile glows amber.
- The overview shows the tiles on your other spaces.
- MCP: `go_to_space`, `move_to_space` and `set_look`.
- Uses less processor time while idle.
- Fixed: the shell could stop answering `ctl` and MCP commands after a missed beat.
- Security: the control files are readable only by you, administrators and the system.

## 1.0.0

First public release.

- Gap-free tiling of terminals, Windows apps and widgets, with real tile shapes and draggable seams.
- Instant terminals (WSL, PowerShell or cmd) with scrollback, selection and copy/paste.
- Widgets: Agents (Claude Code sessions), Viewfinder, Files, Monitor.
- 2.5D overview of every window with agent links.
- Dock with pins, open windows, minimized tiles, live agents and a day panel; right-click menus.
- Side rail, minimize, saved layouts, left apps panel with recents and Store apps.
- MCP server (`hyprshell mcp`) and `hyprshell ctl` command line.
