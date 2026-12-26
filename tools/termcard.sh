#!/bin/bash
# Terminal test card: what the renderer must get right. Dev tool (tools/term-test.ps1).
e=$'\e'
printf '%s\n' "${e}[1mBOLD${e}[0m ${e}[3mitalic${e}[0m ${e}[2mdim${e}[0m ${e}[7m inverse ${e}[0m ${e}[9mstrike${e}[0m ${e}[4munder${e}[0m ${e}[4:3m${e}[58;5;203mcurly${e}[0m ${e}[21mdouble${e}[0m hidden:[${e}[8msecret${e}[0m]"
for i in 0 1 2 3 4 5 6 7; do printf "${e}[4${i}m  ${e}[0m"; done; for i in 0 1 2 3 4 5 6 7; do printf "${e}[10${i}m  ${e}[0m"; done
printf ' '; for i in $(seq 0 5 70); do printf "${e}[48;2;$((i*3));$((80+i*2));$((255-i*3))m ${e}[0m"; done; echo
echo '╭──────────┬──────────╮  ┏━━━━━┳━━━━━┓  ╔═════╦═════╗  ┌─┬─┐'
echo '│ rounded  │  light   │  ┃heavy┃     ┃  ║ dbl ║     ║  ├─┼─┤'
echo '├──────────┼──────────┤  ┣━━━━━╋━━━━━┫  ╠═════╬═════╣  └─┴─┘'
echo '╰──────────┴──────────╯  ┗━━━━━┻━━━━━┛  ╚═════╩═════╝  ╴╵╶╷'
echo '▁▂▃▄▅▆▇█ ▏▎▍▌▋▊▉█ ░▒▓█ ▀▄▌▐ ▖▗▘▙▚▛▜▝▞▟  ⣿⣷⣯⣟⡿⢿⣻⣽ ⠁⠂⠄⡀⢀⠠⠐⠈'
printf '%s\n' "${e}[38;5;214m████████████████${e}[38;5;240m░░░░░░░░${e}[0m 67%   ${e}[32m✔${e}[0m done  ${e}[31m✘${e}[0m fail  → ← ↑ ↓  λ ≠ ≤ ≥"
printf '%s\n' 'wide: 日本語 한글 中文  emoji: 🚀 ✨  accents: café naïve  combining: e'$'\u0301'' a'$'\u0308'
printf '%s\n' "link: https://github.com/wexloops/hyprshell (Ctrl+click)  != == -> => ligatures stay apart"
printf '%s' "prompt\$ ls -la "
sleep 120
