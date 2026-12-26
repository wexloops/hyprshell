"""The HYPRSHELL demo video: records a test window full of made-up content, then sets it on a dark
stage with captions. Nothing from the machine it runs on is shown (see app/src/showcase.rs).

usage: python tools/showcase/video.py record WORK_DIR
       python tools/showcase/video.py edit WORK_DIR OUT.mp4
"""

import json
import math
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent.parent))
W, H = 1920, 1080
FPS = 30


def record(work):
    from drive import Shell

    work.mkdir(parents=True, exist_ok=True)
    home = "export HOME=/tmp/hyprshell-demo; cd ~/{}; clear; {}"
    with Shell(f"{W}x{H}", ("--showcase",), 150, wait=5) as s:
        t = {x["title"].split("/")[-1]: x["tile_id"] for x in s.tiles()}
        neb, spo, files = t["nebula-renderer"], t["spore-sim"], t["Files"]
        for i in (neb, spo):
            s("move_to_space", tile_id=i, space=2)
        s("side_rail", tile_id=t["Agents"], on=True)
        s("move_to_space", tile_id=files, space=3)
        s("go_to_space", space=4)
        s("new_terminal")
        time.sleep(2.5)
        atlas = next(x["tile_id"] for x in s.tiles() if x.get("space") == 4)
        s("send_to_terminal", tile_id=atlas, text=home.format("atlas-api", "bash ~/agent.sh"))
        s("go_to_space", space=2)
        time.sleep(1)
        s("send_to_terminal", tile_id=neb, text="clear; bash ~/render.sh")
        s("send_to_terminal", tile_id=spo, text="clear; git log --graph --oneline --decorate -14 --color=always | cat; echo; git status -sb")
        time.sleep(1)
        s("focus_tile", tile_id=neb)
        s("go_to_space", space=1)
        time.sleep(7)  # toasts gone, monitor graphs full

        cap = subprocess.Popen(
            ["ffmpeg", "-loglevel", "error", "-y", "-filter_complex", f"gfxcapture=hwnd={s.hwnd()}:capture_cursor=false:max_framerate=60,hwdownload,format=bgra,fps=60[v]",
             "-map", "[v]", "-c:v", "h264_nvenc", "-preset", "p4", "-qp", "12", "-pix_fmt", "yuv444p", str(work / "take.mkv")],
            stdin=subprocess.PIPE,
        )
        time.sleep(1.5)
        t0, marks = time.time(), []

        def at(sec, name=None):
            time.sleep(max(0, t0 + sec - time.time()))
            if name:
                marks.append((name, time.time() - t0))

        at(0, "desk")
        for k, b in enumerate(("ember", "tide", "graphite", "aurora")):
            at(4.5 + 1.7 * k, "looks" if k == 0 else None)
            s("set_look", backdrop=b)
        at(12.2, "spaces")
        s.key("alt-2")
        at(15.4)
        s.key("alt-3")
        at(18.4)
        s.key("alt-1")
        at(20.0, "palette")
        s.key("alt-k")
        for k, c in enumerate("spore"):
            at(21.6 + 0.22 * k)
            s("ui", palette=c)
        at(24.0)
        s.key("enter")
        at(26.4, "waiting")
        at(28.4)
        s("ui", waiting=True)
        at(32.4, "overview")
        s.key("alt-1")
        at(32.9)
        s("ui", overview=True)
        t1 = 34.4
        for k in range(int(5.0 * 30)):
            at(t1 + k / 30)
            a = k / 150
            env = math.sin(math.pi * min(1, a)) ** 2
            s("ui", look=[0.42 * env * math.sin(a * 2 * math.pi), 0.03 * env])
        at(40.0)
        s("ui", overview=True)
        at(41.2, "fast")
        at(45.5, "end")
        time.sleep(0.5)
        # Ctrl+C equivalent: lets ffmpeg finish the file.
        cap.communicate(b"q", timeout=30)
        (work / "marks.json").write_text(json.dumps(dict(marks)))
        s("go_to_space", space=9)
        time.sleep(1)
        s.shot(work / "empty.png")
        print(marks)


def edit(work, out):
    from PIL import Image, ImageChops, ImageDraw, ImageFilter, ImageFont

    m = json.loads((work / "marks.json").read_text())
    dur = float(subprocess.check_output(["ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", str(work / "take.mkv")]))
    lead = dur - m["end"] - 0.5  # seconds of take before the first mark
    font = lambda size, name="segoeuil.ttf": ImageFont.truetype(rf"C:\Windows\Fonts\{name}", size)

    # The stage: the empty desktop, blurred and dimmed.
    stage = Image.open(work / "empty.png").convert("RGB").resize((W, H)).crop((0, 60, W, H - 160)).resize((W, H)).filter(ImageFilter.GaussianBlur(70))
    stage = Image.eval(stage, lambda v: int(v * 0.55))

    sw, sh = 1632, 918
    sx, sy = (W - sw) // 2, 34
    mask = Image.new("L", (sw * 2, sh * 2), 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, sw * 2 - 1, sh * 2 - 1), 28, fill=255)
    mask = mask.resize((sw, sh), Image.LANCZOS)
    shadow = Image.new("L", (W, H), 0)
    shadow.paste(mask, (sx, sy + 14))
    shadow = shadow.filter(ImageFilter.GaussianBlur(34))
    bed = Image.composite(Image.eval(stage, lambda v: int(v * 0.35)), stage, shadow)
    edge = Image.new("RGBA", (W, H))
    ImageDraw.Draw(edge).rounded_rectangle((sx, sy, sx + sw - 1, sy + sh - 1), 14, outline=(255, 255, 255, 44))

    def spaced(text, f, gap):
        w = int(sum(f.getlength(c) + gap for c in text) - gap)
        im = Image.new("RGBA", (w + 8, f.size * 2))
        d, x = ImageDraw.Draw(im), 4
        for c in text:
            d.text((x, 0), c, font=f, fill=(235, 232, 226, 255))
            x += f.getlength(c) + gap
        return im

    def card(sub, foot=None):
        im = Image.new("RGBA", (W, H))
        t = spaced("HYPRSHELL", font(104), 30)
        im.alpha_composite(t, ((W - t.width) // 2, 400))
        d = ImageDraw.Draw(im)
        d.text((W / 2, 588), sub, font=font(36, "segoeuil.ttf"), fill=(169, 184, 255, 255), anchor="mm")
        if foot:
            d.text((W / 2, 676), foot, font=font(26, "segoeuil.ttf"), fill=(140, 144, 154, 255), anchor="mm")
        return im

    def caption(keys, text):
        im = Image.new("RGBA", (W, H))
        d = ImageDraw.Draw(im)
        f, kf = font(33, "segoeui.ttf"), font(23, "seguisb.ttf")
        ws = [kf.getlength(k) + 28 for k in keys]
        total = sum(ws) + 10 * len(ws) + (8 if keys else 0) + f.getlength(text)
        x, y = (W - total) / 2, 1013
        for k, w in zip(keys, ws):
            d.rounded_rectangle((x, y - 21, x + w, y + 21), 9, fill=(255, 255, 255, 22), outline=(255, 255, 255, 90))
            d.text((x + w / 2, y), k, font=kf, fill=(169, 184, 255, 255), anchor="mm")
            x += w + 10
        d.text((x + (8 if keys else 0), y), text, font=f, fill=(235, 232, 226, 255), anchor="lm")
        return im

    names = ["desk", "looks", "spaces", "palette", "waiting", "overview", "fast", "end"]
    caps = {
        "desk": ([], "Your agents, terminals and renders, on one sheet of glass"),
        "looks": ([], "Change the light. The text stays readable."),
        "spaces": (["Alt", "1-9"], "Nine spaces, each with its own layout"),
        "palette": (["Alt", "K"], "Find any tile, agent, app or command"),
        "waiting": ([], "An agent needs you? One click takes you there."),
        "overview": (["Ctrl", "Alt", "O"], "Step back and see everything, and who is working where"),
        "fast": ([], "Six backdrops, four strengths of glass"),
    }
    caps = {k: caption(*v) for k, v in caps.items()}
    intro, outro = card("A desktop for you and your agents"), card("Tile. Find. Switch. Make things.", "github.com/wexloops/hyprshell")
    T0, T1 = 3.4, 4.0  # title, end card
    body = m["end"]
    n = int((T0 + body + T1) * FPS)

    rd = subprocess.Popen(
        ["ffmpeg", "-loglevel", "error", "-ss", f"{lead:.3f}", "-i", str(work / "take.mkv"), "-vf", f"fps={FPS},scale={W}:{H}:flags=lanczos,scale={sw}:{sh}:flags=lanczos",
         "-f", "rawvideo", "-pix_fmt", "rgb24", "-"], stdout=subprocess.PIPE)
    wr = subprocess.Popen(
        ["ffmpeg", "-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{W}x{H}", "-r", str(FPS), "-i", "-",
         "-c:v", "libx264", "-preset", "medium", "-crf", "17", "-pix_fmt", "yuv420p", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709",
         "-vf", "scale=out_color_matrix=bt709:out_range=tv", "-movflags", "+faststart", str(out)], stdin=subprocess.PIPE)
    ease = lambda x: (lambda c: c * c * (3 - 2 * c))(min(1, max(0, x)))

    def over(base, im, a):
        if a > 0.004:
            layer = im if a > 0.996 else Image.merge("RGBA", (*im.split()[:3], im.getchannel("A").point(lambda v: int(v * a))))
            base.paste(layer, (0, 0), layer)

    size, last = sw * sh * 3, None
    for i in range(n):
        t = i / FPS
        b = t - T0
        show = ease((b + 0.1) / 0.9) * (1 - ease((b - body + 0.8) / 0.8))
        fr = Image.blend(stage, bed, show)
        if b >= 0 and b < body:
            raw = rd.stdout.read(size)
            last = Image.frombytes("RGB", (sw, sh), raw) if len(raw) == size else last
        if show > 0.004 and last is not None:
            fr.paste(last, (sx, sy), mask if show > 0.996 else mask.point(lambda v: int(v * show)))
            over(fr, edge, show)
        over(fr, intro, ease(t / 0.9) * (1 - ease((t - T0 + 0.8) / 0.7)))
        over(fr, outro, ease((b - body - 0.1) / 0.8) * (1 - ease((b - body - T1 + 0.7) / 0.7)))
        for k, name in enumerate(names[:-1]):
            a, z = m[name], m[names[k + 1]]
            over(fr, caps[name], ease((b - a - 0.25) / 0.4) * (1 - ease((b - z + 0.35) / 0.35)))
        # Fade from and to black.
        g = ease(t / 0.6) * (1 - ease((t - n / FPS + 0.6) / 0.55))
        if g < 0.996:
            fr = ImageChops.multiply(fr, Image.new("RGB", (W, H), (int(255 * g),) * 3))
        wr.stdin.write(fr.tobytes())
    wr.stdin.close()
    wr.wait()
    rd.kill()
    print(f"{n / FPS:.1f} s -> {out}")


if __name__ == "__main__":
    {"record": lambda: record(Path(sys.argv[2])), "edit": lambda: edit(Path(sys.argv[2]), Path(sys.argv[3]))}[sys.argv[1]]()
