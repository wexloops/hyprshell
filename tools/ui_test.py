"""Spaces, the command bar and the glass, end to end in a test window. Dev tool.

usage: python tools/ui_test.py [SHOTS_DIR] [--exe PATH]
"""

import sys
import time
from pathlib import Path

from drive import EXE, Shell

args = sys.argv[1:]
exe = Path(args[args.index("--exe") + 1]) if "--exe" in args else EXE
shots = Path(args[0]) if args and not args[0].startswith("--") else None
bad = []


def check(name, ok, more=""):
    print(("ok    " if ok else "FAIL  ") + name + (f"   {more}" if not ok else ""))
    if not ok:
        bad.append(name)


with Shell("2560x1440", ("--showcase",), 120, exe) as s:

    def shot(n):
        if shots:
            shots.mkdir(parents=True, exist_ok=True)
            time.sleep(0.5)
            s.shot(shots / f"{n}.png")

    def state():
        return {t["tile_id"]: t for t in s.tiles()}

    before = state()
    print({i: (t.get("title"), t["where"], t.get("space")) for i, t in before.items()})
    shot("1-desk")
    ids = [i for i, t in before.items() if t["where"] == "main"]
    check("tiles start on space 1", len(ids) >= 3 and all(before[i]["space"] == 1 for i in ids), before)

    # Spaces.
    s("focus_tile", tile_id=ids[0])
    s.key("alt-shift-2")
    check("Alt+Shift+2 sends the tile to space 2", state()[ids[0]].get("space") == 2, state()[ids[0]])
    s("move_to_space", tile_id=ids[1], space=2)
    s.key("alt-2")
    check("Alt+2 goes there", s("ui")["space"] == 2)
    now = state()
    check("nothing is lost", set(now) == set(before))
    check("the others stay on space 1", all(now[i]["space"] == 1 for i in ids[2:]))
    shot("2-space2")
    s("focus_tile", tile_id=ids[2])
    r = s("ui")
    check("going to a tile goes to its space", r["space"] == 1 and r["focus"] == ids[2], r)
    s("minimize_tile", tile_id=ids[0])
    check("a tile on another space can be minimized", state()[ids[0]]["where"] == "minimized", state()[ids[0]])
    s("focus_tile", tile_id=ids[0])
    check("and comes back here", state()[ids[0]].get("space") == 1 and s("ui")["space"] == 1, state()[ids[0]])
    s("go_to_space", space=5)
    shot("3-empty-space")
    s("new_terminal")
    t = next(i for i in state() if i not in before)
    check("a new terminal opens on this space", state()[t]["space"] == 5)
    s("go_to_space", space=1)
    s("close_tile", tile_id=t)
    check("a tile on another space can be closed", t not in state())
    check("a bad space is refused", not s.raw("go_to_space", space=12).get("ok", False))

    # Fill the screen on one space, come back to it.
    s("focus_tile", tile_id=ids[2])
    s.key("alt-z")
    s.key("alt-3")
    s.key("alt-1")
    check("a filled tile stays filled", s("ui")["zoom"] == ids[2], s("ui"))
    s.key("alt-z")

    # The command bar.
    s.key("alt-k")
    check("Alt+K opens the command bar", s("ui")["palette"] == "")
    shot("4-palette")
    s("ui", palette="space 2")
    shot("5-palette-search")
    s.key("enter")
    r = s("ui")
    check("Enter runs the first match", r["space"] == 2 and r["palette"] is None, r)
    s("ui", palette="monitor")
    s.key("escape")
    check("Esc closes it", s("ui")["palette"] is None)
    s.key("alt-1")
    s("ui", palette="zzzzqq")
    s.key("enter")
    check("Enter on no match does nothing", s("ui")["palette"] == "zzzzqq")
    s.key("escape")

    # Looks.
    s("ui", panel="settings")
    shot("6-settings")
    s("ui", panel="none")
    for b in ("ember", "tide", "graphite"):
        s("set_look", backdrop=b)
        time.sleep(1.2)
        shot(f"7-{b}")
    s("set_look", backdrop="aurora", glass="clear")
    time.sleep(1.2)
    shot("8-clear")
    s("set_look", glass="off")
    shot("9-off")
    s("set_look", glass="frosted")
    s("ui", overview=True)
    time.sleep(1.5)
    shot("10-overview")
    s("ui", overview=True)
    time.sleep(1)
    check("still running", s.p.poll() is None)

print("FAILED: " + ", ".join(bad) if bad else "all good")
sys.exit(bool(bad))
