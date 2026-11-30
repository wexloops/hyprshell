"""Procedural demo media for HYPRSHELL screenshots: fractals and reaction-diffusion, rendered
with dark cinematic palettes. Nothing personal; every pixel is computed here.

usage: python3 demo_media.py OUT_DIR [--jobs N]
Needs numpy, Pillow and ffmpeg on PATH. Writes short mp4 clips, a few stills and a quiet wav.
"""

import os
import subprocess
import sys
from concurrent.futures import ProcessPoolExecutor

import numpy as np
from PIL import Image

FF = os.environ.get("FFMPEG", "ffmpeg")


def palette(stops, n=1024):
    """stops: list of (pos 0..1, (r, g, b))."""
    xs = np.linspace(0, 1, n)
    out = np.zeros((n, 3))
    for c in range(3):
        out[:, c] = np.interp(xs, [s[0] for s in stops], [s[1][c] for s in stops])
    return (out * 255).clip(0, 255).astype(np.uint8)


PALETTES = {
    "nebula": palette([(0, (0, 0, 0)), (0.35, (0.03, 0.02, 0.12)), (0.6, (0.18, 0.12, 0.6)), (0.8, (0.45, 0.6, 1.0)), (0.93, (0.85, 0.92, 1.0)), (1, (1, 1, 1))]),
    "ember": palette([(0, (0, 0, 0)), (0.4, (0.12, 0.01, 0.0)), (0.65, (0.6, 0.12, 0.02)), (0.85, (1.0, 0.55, 0.15)), (1, (1.0, 0.95, 0.75))]),
    "aurora": palette([(0, (0, 0, 0)), (0.4, (0.0, 0.07, 0.08)), (0.65, (0.0, 0.4, 0.38)), (0.85, (0.35, 0.95, 0.7)), (1, (0.95, 1.0, 0.95))]),
    "orchid": palette([(0, (0, 0, 0)), (0.4, (0.08, 0.0, 0.1)), (0.65, (0.5, 0.08, 0.5)), (0.85, (1.0, 0.45, 0.8)), (1, (1.0, 0.92, 0.98))]),
}


def shade(v, pal, gamma=1.0):
    v = np.nan_to_num(v, nan=0.0)
    v = np.clip(v, 0, 1) ** gamma
    return pal[(v * (len(pal) - 1)).astype(np.int32)]


def escape(z, c, maxit):
    """Smooth escape-time values in 0..1 (0 = inside)."""
    out = np.zeros(z.shape)
    alive = np.ones(z.shape, bool)
    for i in range(maxit):
        z[alive] = z[alive] ** 2 + (c[alive] if np.ndim(c) else c)
        esc = alive & (np.abs(z) > 4)
        out[esc] = i + 1 - np.log2(np.log2(np.abs(z[esc])))
        alive &= ~esc
    out = out / maxit
    return np.where(out > 0, np.log1p(out * 40) / np.log1p(40), 0)


def grid(w, h, cx, cy, scale):
    x = np.linspace(-scale, scale, w) + cx
    y = np.linspace(-scale * h / w, scale * h / w, h) + cy
    return x[None, :] + 1j * y[:, None]


def frame_julia(args):
    i, n, w, h, pal = args
    a = 2 * np.pi * i / n
    c = 0.7885 * np.exp(1j * (a * 0.35 + 2.1))
    z = grid(w, h, 0, 0, 1.55)
    return shade(escape(z, c, 220), PALETTES[pal], 0.9)


def frame_zoom(args):
    i, n, w, h, pal, cx, cy, s0, s1 = args
    s = s0 * (s1 / s0) ** (i / max(1, n - 1))
    c = grid(w, h, cx, cy, s)
    it = int(200 + 260 * i / n)
    return shade(escape(np.zeros_like(c), c, it), PALETTES[pal], 0.85)


def gray_scott(w, h, steps, f=0.037, k=0.06, seed=3):
    rng = np.random.default_rng(seed)
    U = np.ones((h, w))
    V = np.zeros((h, w))
    for _ in range(40):
        y, x = rng.integers(10, h - 10), rng.integers(10, w - 10)
        V[y - 4 : y + 4, x - 4 : x + 4] = 0.5 + rng.random() * 0.2
    frames = []
    lap = lambda Z: (np.roll(Z, 1, 0) + np.roll(Z, -1, 0) + np.roll(Z, 1, 1) + np.roll(Z, -1, 1) - 4 * Z)
    for s in range(steps):
        uvv = U * V * V
        U += 0.16 * lap(U) - uvv + f * (1 - U)
        V += 0.08 * lap(V) + uvv - (f + k) * V
        if s % 40 == 0:
            frames.append(V.copy())
    return frames


def encode(frames_iter, path, fps, w, h):
    p = subprocess.Popen(
        [FF, "-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{w}x{h}", "-r", str(fps), "-i", "-",
         "-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "18", "-preset", "medium", path],
        stdin=subprocess.PIPE,
    )
    for f in frames_iter:
        p.stdin.write(np.ascontiguousarray(f).tobytes())
    p.stdin.close()
    p.wait()


def job(spec):
    out, name, kind, w, h, n, extra = spec
    path = os.path.join(out, name)
    if kind == "julia":
        frames = (frame_julia((i, n, w, h, extra["pal"])) for i in range(n))
    elif kind == "zoom":
        frames = (frame_zoom((i, n, w, h, extra["pal"], extra["cx"], extra["cy"], extra["s0"], extra["s1"])) for i in range(n))
    elif kind == "rd":
        vs = gray_scott(w // 2, h // 2, n * 40, extra.get("f", 0.037), extra.get("k", 0.06))
        pal = PALETTES[extra["pal"]]

        def up(v):
            img = shade(v / max(v.max(), 1e-6), pal, 0.8)
            return np.array(Image.fromarray(img).resize((w, h), Image.BICUBIC))

        frames = (up(v) for v in vs)
    encode(frames, path, 24, w, h)
    return name


def main():
    out = sys.argv[1]
    os.makedirs(out, exist_ok=True)
    jobs = int(sys.argv[sys.argv.index("--jobs") + 1]) if "--jobs" in sys.argv else 8
    W, H, N = 1920, 1080, 72
    specs = [
        (out, "nebula_julia.mp4", "julia", W, H, N, {"pal": "nebula"}),
        (out, "ember_julia.mp4", "julia", 1080, 1350, N, {"pal": "ember"}),
        (out, "deep_zoom_04.mp4", "zoom", W, H, N, {"pal": "nebula", "cx": -0.743643887037151, "cy": 0.13182590420533, "s0": 0.02, "s1": 0.00004}),
        (out, "seahorse_valley.mp4", "zoom", W, H, N, {"pal": "aurora", "cx": -0.7453, "cy": 0.1127, "s0": 0.01, "s1": 0.0004}),
        (out, "orchid_spiral.mp4", "zoom", 1080, 1080, N, {"pal": "orchid", "cx": -0.7746806106269039, "cy": -0.1374168856037867, "s0": 0.003, "s1": 0.00008}),
        (out, "coral_growth.mp4", "rd", W, H, N, {"pal": "aurora", "f": 0.0545, "k": 0.062}),
        (out, "spore_field.mp4", "rd", W, H, N, {"pal": "ember", "f": 0.037, "k": 0.06}),
        (out, "mitosis_study.mp4", "rd", 1080, 1350, N, {"pal": "orchid", "f": 0.0367, "k": 0.0649}),
    ]
    with ProcessPoolExecutor(jobs) as ex:
        for name in ex.map(job, specs):
            print("made", name, flush=True)
    for name in ["nebula_julia", "deep_zoom_04", "coral_growth", "orchid_spiral"]:
        subprocess.run([FF, "-loglevel", "error", "-y", "-ss", "2", "-i", os.path.join(out, name + ".mp4"), "-frames:v", "1",
                        os.path.join(out, name + "_still.png")])
    subprocess.run([FF, "-loglevel", "error", "-y", "-f", "lavfi", "-i",
                    "aevalsrc=0.2*sin(2*PI*110*t)*sin(2*PI*0.25*t)+0.1*sin(2*PI*165*t):s=48000:d=20", os.path.join(out, "ambient_bed.wav")])


if __name__ == "__main__":
    main()
