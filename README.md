# HYPRSHELL

A fast, tiling desktop for Windows, built around terminals, apps and AI agents.

HYPRSHELL takes over your monitor with a single gap-free layout of rounded tiles. A tile can hold a terminal, any Windows app, or a live widget. Tiles keep real shapes (16:9, 4:3, square, portrait, or stretchy), and the layout always fills the screen with nothing left empty. Agents get first-class treatment: you can watch your Claude Code sessions work as little pixel invaders, preview the media they make, and let Claude drive the desktop itself through the built-in MCP server.

It's written in Rust on [gpui](https://www.gpui.rs), the GPU UI framework behind the Zed editor.

**Made for ultrawide monitors.** HYPRSHELL shines on 32:9 and 21:9 screens. A 5120x1440 monitor holds a row of real 16:9 tiles side by side, with terminals, agents and media all live at once and no window ever stacked behind another. One wide screen does the work of a multi-monitor setup without the seams.

![HYPRSHELL on a 5120x1440 ultrawide](docs/images/ultrawide.png)

![HYPRSHELL](docs/images/hero.png)

## What it does

- **Tiles that never leave gaps.** Each tile can be fixed-shape or stretchy; stretchy tiles absorb the slack. Drag a tile's top bar to move it (drop in the middle to swap, on an edge to split), drag any seam to reshape, double-click a bar to fill the screen.
- **Real Windows apps in tiles.** Drag any window onto the desktop, open apps from the launcher, or let new windows tile themselves. Dialogs and alerts stay floating. Apps that can't shrink are trimmed to their tile.
- **Instant terminals.** A terminal is always pre-started in the background, so Ctrl+Alt+T is immediate from anywhere in Windows.
- **Tabs, any shell.** Every terminal tile takes tabs: `+` opens one in your usual shell, the arrow next to it picks WSL, PowerShell or cmd.
- **Terminals that outlive the shell.** Your terminals run in a small background host, so quitting, restarting or even a crash of HYPRSHELL leaves them (and whatever runs in them, like a long Claude Code session) running. They come back as tiles, output and all, the next time it starts.
- **Agents.** The Agents widget lists your Claude Code sessions with what each is doing, what you last asked, and whether it's waiting for you. Working agents march, waiting ones blink, idle ones sleep. Click one to jump to its terminal.
- **Viewfinder and Files.** A media browser with real thumbnails, hover-scrub video previews and metadata, and a Viewfinder tile that follows what your agents make.
- **Monitor.** GPU, VRAM, CPU per core, RAM, network, disk throughput, drive space and the busiest processes.
- **Spaces.** Nine of them on Alt+1 to 9, each with its own layout. Alt+Shift+1 to 9 sends the focused tile to one.
- **Find anything.** Alt+K finds any tile, agent, app or command by a few letters.
- **Agents that need you.** When an agent is waiting for an answer, the top bar says which one, its tile glows amber, and a click takes you to it.
- **Glass.** Every surface is frosted glass over one of six backdrops, or your own picture, in four strengths. The tint adjusts itself so text stays readable.
- **Overview.** Ctrl+Alt+O fans out every window in a 2.5D view, with lines from each agent to the window it runs in.
- **Side rail, minimize, layouts.** Park small live tiles in a rail on the right, minimize to the dock, and save and restore whole arrangements.
- **Dock and day panel.** Pinned apps, open windows, widgets, live agents, and an optional day panel with local weather, headlines and upcoming deadlines.
- **Claude can drive it.** `hyprshell mcp` is a Model Context Protocol server: Claude can open terminals, run commands you ask for, tile apps, change shapes, open folders, show media and restore layouts.

## Requirements

- Windows 10 or 11, 64-bit.
- Optional: [WSL](https://learn.microsoft.com/windows/wsl/install) for Linux terminals (PowerShell is used when no distro is installed).
- Optional: [ffmpeg](https://ffmpeg.org) on PATH for video thumbnails and scrubbing.
- Optional: an NVIDIA GPU for GPU stats in Monitor.
- Optional: [Claude Code](https://claude.com/claude-code) for the Agents widget.

## Install

1. Download `hyprshell-1.1.0-windows-x64.zip` from [Releases](../../releases) and unzip it anywhere.
2. Run `hyprshell.exe`. The program isn't code-signed, so Windows may ask before the first start: choose **More info**, then **Run anyway**.

It opens fullscreen on your largest monitor. Nothing is installed and nothing changes outside its own settings folders. To remove it, quit and delete the folder.

**Getting out:** Ctrl+Alt+Esc switches between HYPRSHELL and the normal Windows desktop. Ctrl+Alt+Q quits and hands every window back exactly where it was; your terminals keep running and come back next time. To end them too, use **Quit and end all terminals** in the HYPRSHELL menu. The top menu bar is always there. Starting `hyprshell.exe` while it's already running brings the running one forward.

The Windows taskbar stays visible by default. Turn on "Hide the Windows taskbar" in Settings for a full takeover; it comes back whenever HYPRSHELL quits.

## Shortcuts

| Keys | Does |
|---|---|
| Ctrl+Alt+T | New terminal, from anywhere in Windows |
| Ctrl+Alt+O | Overview of every window and agent |
| Ctrl+Alt+Esc | Switch between HYPRSHELL and the Windows desktop |
| Ctrl+Alt+Q | Quit, handing every window and the taskbar back (terminals keep running) |
| Alt+Enter | New terminal beside the focused tile |
| Alt+K | Find any tile, agent, app or command |
| Alt+1 to 9 | Go to a space |
| Alt+Shift+1 to 9 | Send the tile to a space |
| Alt+Space | Open an app into a tile |
| Alt+W | Close the tile and the app in it |
| Alt+B | Send an app back to Windows, still open |
| Alt+Z, or double-click a top bar | Fill the screen, and back |
| Alt+S | Change shape |
| Alt+H | Minimize to the dock |
| Alt+R | Send to the side rail, and back |
| Alt+L / Alt+Shift+L | Save the layout / saved layouts |
| Alt+Arrows, Alt+Shift+Arrows | Move focus, swap with the neighbor |
| Alt+G / V / M / P | Agents, Viewfinder, Files, Monitor |
| Alt+D | Hide or keep the dock |
| Ctrl+C / Ctrl+V | Copy a selection / paste in terminals. With no selection, Ctrl+C interrupts the running command. |
| Shift+PageUp / Shift+PageDown | Scroll terminal history one page at a time |
| Shift+Home / Shift+End | Jump to the oldest output / return to the live prompt. Full-screen alternate-screen apps keep their navigation keys. |
| Ctrl+Shift+T / Ctrl+Shift+W | New tab / close tab |
| Ctrl+Tab, Ctrl+Shift+Tab, Ctrl+1-9 | Next, previous, or a given tab |
| Ctrl+= / Ctrl+- | Terminal text size |
| Ctrl+, | Settings |

Right-click anything in the dock for its menu: keep in dock, remove, close, force quit.

## Let Claude drive it (MCP)

HYPRSHELL ships an MCP server in the same executable.

**One click:** Settings (Ctrl+,) > **Connect to Claude**. It checks that the server answers, then registers it with every Claude it finds: Claude Code on Windows, Claude Code inside WSL, and Claude Desktop (restart Desktop afterwards). From a terminal the same thing is:

```
hyprshell connect | Out-String          # register
hyprshell connect --check | Out-String  # only test the server
hyprshell connect --remove | Out-String # unregister
```

Registration points at the `hyprshell.exe` you ran it from, so connect again if you move the folder.

**By hand, Claude Code:**

```
claude mcp add hyprshell -- "C:\path\to\hyprshell.exe" mcp
```

**By hand, Claude Desktop** (`%APPDATA%\Claude\claude_desktop_config.json`):

```json
{
  "mcpServers": {
    "hyprshell": { "command": "C:\\path\\to\\hyprshell.exe", "args": ["mcp"] }
  }
}
```

Tools: `list_tiles`, `new_terminal`, `new_tab`, `list_sessions`, `send_to_terminal`, `open_app`, `focus_tile`, `close_tile`, `minimize_tile`, `restore_tile`, `set_shape`, `fill_screen`, `side_rail`, `open_widget`, `show_media`, `open_folder`, `list_agents`, `list_windows`, `tile_window`, `save_layout`, `list_layouts`, `restore_layout`, `go_to_space`, `move_to_space`, `set_look`, `notify`.

`send_to_terminal` types into your shell, so Claude can run commands there; your MCP client asks before each tool call unless you allow it.

The same commands work from PowerShell (HYPRSHELL is a windowed app, so pipe its output to see it):

```
hyprshell ctl list_tiles | Out-String
hyprshell ctl new_terminal '{"cwd": "C:\\work", "command": "git status"}' | Out-String
```

The control channel listens on 127.0.0.1 only and requires a random key stored in your user folder.

## Settings and files

- Settings and saved layouts: `%APPDATA%\HYPRGRPH\HYPRSHELL\`
- Logs and caches: `%LOCALAPPDATA%\HYPRGRPH\HYPRSHELL\`
- The terminal host runs from its own copy of the exe in `%LOCALAPPDATA%\HYPRGRPH\HYPRSHELL\host\` (so you can replace or rebuild `hyprshell.exe` while terminals run). It quits on its own when no terminals are left. If it can't start, terminals run inside HYPRSHELL as before and close with it.

Most options are in Settings (Ctrl+,). A few live only in `config.json`:

- `files_places`: extra folders for the Files sidebar, e.g. `["D:\\Footage"]`.
- `news_feed`: the headlines RSS feed. Empty hides headlines.
- `schedule_file`: a text file of deadlines for the day panel, one per line:

  ```
  PROJECT-NAME | 2026-12-02 | deliverable | What's due | open
  ```

  Rows marked `done` or `cancelled` are skipped. Only dates in the next 60 days show.

Weather uses the US National Weather Service for US locations and Open-Meteo elsewhere. Set the place in Settings by city name or `lat, lon`.

## Build from source

You need Rust (stable, MSVC toolchain) on Windows.

```
cd app
cargo build --release
target\release\hyprshell.exe
```

`cargo test` runs the layout and window tests.

## License

MIT. See [LICENSE](LICENSE). Third-party components and their licenses are listed in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).

Made by [HYPRGRPH](https://hyprgrph.pages.dev).
