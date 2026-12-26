"""Drive a HYPRSHELL test window: start it with fictional content, send it control commands,
take screenshots. Used by ui_test.py and the demo video. Dev tool.

It uses the test control file and test session host, so it never touches the real desktop, and
ends only what it started. Needs a build with debug assertions on.
"""

import ctypes
import json
import os
import socket
import subprocess
import time
from pathlib import Path

HERE = Path(__file__).parent
DATA = Path(os.environ["LOCALAPPDATA"]) / "HYPRGRPH" / "HYPRSHELL"
EXE = HERE.parent / "app" / "target-next" / "lab" / "release" / "hyprshell.exe"
PS1 = r"\[\e]0;alex@studio: \w\a\]\[\e[1;32m\]alex@studio\[\e[0m\]:\[\e[1;34m\]\w\[\e[0m\]$ "


class Shell:
    def __init__(self, size="2560x1440", args=("--showcase",), secs=120, exe=EXE, wait=6.0, prompt=True):
        env = dict(os.environ, HYPRSHELL_CONTROL="test", HYPRSHELL_HOST="test")
        if prompt:  # a fictional prompt, in place of whatever shell is asked for
            env.update(HG_SHELL="wsl.exe -e bash --noprofile --norc -i", HG_PS1=PS1)
        self.t0 = time.time()
        for f in ("control-test.json",):
            (DATA / f).unlink(missing_ok=True)
        self.err = open(Path(os.environ["TEMP"]) / "hyprshell-drive.log", "w")
        self.p = subprocess.Popen(
            [str(exe), "--test-window", "--no-focus", "--offscreen", "--size", size, "--auto-exit", str(secs), *args], env=env, stderr=self.err, stdout=self.err
        )
        info = None
        while time.time() - self.t0 < 20:
            try:
                info = json.loads((DATA / "control-test.json").read_text())
                if info["pid"] == self.p.pid:
                    break
            except (OSError, ValueError):
                pass
            time.sleep(0.05)
        assert info and info["pid"] == self.p.pid, "the test window did not start"
        self.token = info["token"]
        self.sock = socket.create_connection(("127.0.0.1", info["port"]), timeout=20)
        self.rd = self.sock.makefile("r", encoding="utf-8")
        time.sleep(wait)

    def raw(self, cmd, **args):
        self.sock.sendall((json.dumps({"token": self.token, "cmd": cmd, "args": args}) + "\n").encode())
        return json.loads(self.rd.readline())

    def __call__(self, cmd, **args):
        r = self.raw(cmd, **args)
        if not r.get("ok", True) or "error" in r:
            raise RuntimeError(f"{cmd}: {r}")
        return r.get("result", r)

    def key(self, k):
        self("ui", key=k)
        return self("ui")  # the key is handled right after the first call

    def tiles(self):
        r = self("list_tiles")
        return r["tiles"] if isinstance(r, dict) else r

    def shot(self, path):
        subprocess.run(["powershell", "-NoProfile", "-File", str(HERE / "shot.ps1"), "-Id", str(self.p.pid), "-Out", str(path)], check=True, stdout=subprocess.DEVNULL)

    def hwnd(self):
        u, found = ctypes.windll.user32, []

        @ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)
        def each(h, _):
            pid = ctypes.c_ulong()
            u.GetWindowThreadProcessId(ctypes.c_void_p(h), ctypes.byref(pid))
            if pid.value == self.p.pid and u.IsWindowVisible(ctypes.c_void_p(h)):
                found.append(h)
            return True

        u.EnumWindows(each, 0)
        return found[0]

    def close(self):
        self.p.kill()
        self.p.wait()
        self.err.close()
        # The test session host, if this run started it: its file is separate from the real one.
        try:
            pid = json.loads((DATA / "host-test.json").read_text())["pid"]
        except (OSError, ValueError, KeyError):
            return
        q = f"$h = Get-Process -Id {pid} -ErrorAction SilentlyContinue; if ($h -and $h.ProcessName -like 'hyprshell*' -and $h.StartTime -gt (Get-Date).AddSeconds(-{time.time() - self.t0 + 2:.0f})) {{ Stop-Process -Id {pid} -Force }}"
        subprocess.run(["powershell", "-NoProfile", "-Command", q])

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()
