"""CPU of two builds, alternating so background load hits both alike. Dev tool.

usage: python tools/perf.py EXE [EXE ...] [--rounds N] [--secs N]
"""

import ctypes
import sys
import time
from ctypes import wintypes
from pathlib import Path

from drive import Shell

a = sys.argv[1:]


def opt(name, default):
    return int(a.pop(a.index(name) + 1)) if name in a else default


rounds, secs = opt("--rounds", 2), opt("--secs", 8)
exes = [str(Path(x).resolve()) for x in a if not x.startswith("--")]
k = ctypes.windll.kernel32
k.GetCurrentProcess.restype = wintypes.HANDLE


def cpu(p):
    t = [wintypes.FILETIME() for _ in range(4)]
    k.GetProcessTimes(wintypes.HANDLE(int(p._handle)), *(ctypes.byref(x) for x in t))
    return sum((x.dwHighDateTime << 32 | x.dwLowDateTime) for x in t[2:]) / 1e7


for r in range(rounds):
    for e in exes:
        with Shell("5120x1440", ("--showcase",), 60, e, wait=0) as s:
            time.sleep(9)
            c, t = cpu(s.p), time.time()
            time.sleep(secs)
            print(f"{(cpu(s.p) - c) / (time.time() - t):.3f}  {Path(e).name}", flush=True)
