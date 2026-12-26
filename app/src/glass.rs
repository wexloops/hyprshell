//! The glass look. One backdrop is drawn behind the whole shell, and every surface (tiles, dock,
//! menus, panels) shows a blurred copy of the part it covers, under a dark tint and a lit edge.
//!
//! The renderer has no blur of its own, so the blur is made once, off the UI thread, when the
//! backdrop is made. A pane then costs a handful of textured rectangles, whatever its size.

use gpui::*;
use std::cell::RefCell;
use std::path::Path;
use std::sync::Arc;

/// Backdrops by config key and name.
pub const BACKDROPS: [(&str, &str); 6] =
    [("aurora", "Aurora"), ("ember", "Ember"), ("tide", "Tide"), ("graphite", "Graphite"), ("picture", "Picture"), ("black", "Black")];

/// How much of the backdrop comes through, by config key and name.
pub const LEVELS: [(&str, &str); 4] = [("clear", "Clear"), ("frosted", "Frosted"), ("dense", "Dense"), ("off", "Off")];

/// What a pane is for: how dark its tint has to be for what sits on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    Tile,
    /// Small text on it all day long.
    Terminal,
    Dock,
    /// Floats over tiles, so it lets the least through.
    Menu,
}

/// Backdrop pixels, BGRA: the picture itself and its blurred copy.
pub struct Made {
    sharp: (u32, u32, Vec<u8>),
    soft: (u32, u32, Vec<u8>),
}

struct Ready {
    sharp: Arc<RenderImage>,
    soft: Arc<RenderImage>,
    /// The blurred pixels again, to pick the color under a rounded corner.
    grid: (u32, u32, Vec<u8>),
    /// The thinnest tint that keeps text readable on this backdrop: terminals, everything else.
    floors: (f32, f32),
}

struct State {
    level: f32,
    on: bool,
    back: Option<Ready>,
}

thread_local! {
    // Everything here is read while painting, which only happens on the UI thread.
    static STATE: RefCell<State> = const { RefCell::new(State { level: 1.0, on: true, back: None }) };
}

// ---------------------------------------------------------------- making a backdrop

fn hash(x: i32, y: i32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
    h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
    h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
    ((h ^ (h >> 15)) & 0xff_ffff) as f32 / 0xff_ffff as f32
}

fn noise(x: f32, y: f32) -> f32 {
    let (ix, iy) = (x.floor(), y.floor());
    let (fx, fy) = (x - ix, y - iy);
    let (sx, sy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let (i, j) = (ix as i32, iy as i32);
    let a = hash(i, j) + (hash(i + 1, j) - hash(i, j)) * sx;
    let b = hash(i, j + 1) + (hash(i + 1, j + 1) - hash(i, j + 1)) * sx;
    a + (b - a) * sy
}

fn fbm(mut x: f32, mut y: f32) -> f32 {
    let (mut v, mut a) = (0.0, 0.5);
    for _ in 0..4 {
        v += a * noise(x, y);
        (x, y) = (x * 1.62 + y * 1.18 + 17.0, y * 1.62 - x * 1.18 + 9.0);
        a *= 0.5;
    }
    v / 0.9375
}

struct Look {
    base: [f32; 3],
    ribbons: [[f32; 3]; 3],
}

fn look(style: &str) -> Look {
    match style {
        "ember" => Look { base: [0.030, 0.018, 0.020], ribbons: [[0.62, 0.25, 0.10], [0.45, 0.10, 0.24], [0.26, 0.12, 0.42]] },
        "tide" => Look { base: [0.010, 0.024, 0.032], ribbons: [[0.06, 0.40, 0.46], [0.09, 0.24, 0.58], [0.10, 0.42, 0.28]] },
        "graphite" => Look { base: [0.022, 0.023, 0.027], ribbons: [[0.24, 0.25, 0.28], [0.17, 0.18, 0.21], [0.21, 0.21, 0.23]] },
        _ => Look { base: [0.014, 0.017, 0.032], ribbons: [[0.27, 0.32, 0.76], [0.07, 0.42, 0.46], [0.46, 0.20, 0.58]] },
    }
}

/// Linear-ish light folded into 0..1 without hard clipping.
fn tone(v: f32) -> f32 {
    1.0 - (-v * 1.25).exp()
}

fn paint_rows(style: &str, w: u32, h: u32, y0: u32, rows: &mut [u8]) {
    let l = look(style);
    for (i, px) in rows.chunks_exact_mut(4).enumerate() {
        let (x, y) = (i as u32 % w, y0 + i as u32 / w);
        let (u, v) = (x as f32 / h as f32, y as f32 / h as f32);
        let q = fbm(u * 0.9 + 3.1, v * 0.9);
        let r = fbm(u * 0.7 + q * 1.7, v * 1.3 + q * 1.3 + 5.2);
        let mut c = l.base;
        for (k, rib) in l.ribbons.iter().enumerate() {
            let kf = k as f32;
            let center = 0.24 + 0.27 * kf + 0.52 * (r - 0.5) + 0.13 * (u * (0.8 + 0.23 * kf) + kf * 2.1).sin();
            let d = (v - center) / (0.15 + 0.10 * q);
            let glow = (-d * d).exp() * (0.25 + 1.0 * fbm(u * 0.8 + kf * 11.0, v * 0.5 + kf * 4.0));
            // Fine curtains inside each ribbon: detail for the glass to blur away.
            let fold = ((u * 34.0 + r * 60.0 + kf * 9.0).sin() * 0.5 + 0.5).powi(5);
            let lit = glow * (0.72 + 0.75 * fold);
            for (a, b) in c.iter_mut().zip(rib) {
                *a += b * lit;
            }
        }
        // A few stars where the sky is dark.
        let s = hash(x as i32 / 2, y as i32 / 2 + 977);
        if s > 0.9994 {
            let t = (s - 0.9994) / 0.0006 * 0.5;
            c.iter_mut().for_each(|a| *a += t);
        }
        // Darker toward the edges, so the bar and the dock sit on quiet ground.
        let edge = 1.0 - 0.42 * ((v - 0.5).abs() * 2.0).powi(3);
        let grain = hash(x as i32, y as i32) + hash(y as i32 + 31, x as i32) - 1.0;
        for (k, a) in c.iter().enumerate() {
            px[2 - k] = (tone(a * edge) * 255.0 + grain + 0.5).clamp(0.0, 255.0) as u8;
        }
        px[3] = 255;
    }
}

fn drawn(style: &str, w: u32, h: u32) -> Vec<u8> {
    let mut buf = vec![0u8; (w * h * 4) as usize];
    let threads = std::thread::available_parallelism().map(|n| n.get() as u32 / 2).unwrap_or(2).clamp(1, 8);
    let band = h.div_ceil(threads);
    std::thread::scope(|s| {
        for (i, rows) in buf.chunks_mut((band * w * 4) as usize).enumerate() {
            s.spawn(move || paint_rows(style, w, h, i as u32 * band, rows));
        }
    });
    buf
}

/// A picture cropped to fill, held back enough for text to stay readable on it.
fn from_picture(path: &Path, w: u32, h: u32) -> Option<Vec<u8>> {
    let img = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()?;
    let mut buf = img.resize_to_fill(w, h, image::imageops::FilterType::Triangle).to_rgba8().into_raw();
    for px in buf.chunks_exact_mut(4) {
        px.swap(0, 2);
        for c in &mut px[..3] {
            *c = (*c as f32 * 0.72) as u8;
        }
        px[3] = 255;
    }
    Some(buf)
}

/// One pass of a running average along rows (`step` 1) or columns (`step` = width).
fn average(src: &[f32], dst: &mut [f32], len: usize, lines: usize, step: usize, line_step: usize, r: usize) {
    let n = (2 * r + 1) as f32;
    for l in 0..lines {
        for c in 0..3 {
            let at = |i: isize| (l * line_step + i.clamp(0, len as isize - 1) as usize * step) * 3 + c;
            let mut sum: f32 = (-(r as isize)..=r as isize).map(|i| src[at(i)]).sum();
            for i in 0..len as isize {
                dst[at(i)] = sum / n;
                sum += src[at(i + r as isize + 1)] - src[at(i - r as isize)];
            }
        }
    }
}

/// A smaller, heavily blurred and slightly richer copy.
fn blurred(w: u32, h: u32, sharp: &[u8]) -> (u32, u32, Vec<u8>) {
    const K: u32 = 4;
    let (sw, sh) = ((w / K).max(1), (h / K).max(1));
    let mut a = vec![0f32; (sw * sh * 3) as usize];
    for y in 0..sh {
        for x in 0..sw {
            let mut sum = [0f32; 3];
            let mut n = 0.0;
            for yy in y * K..((y + 1) * K).min(h) {
                for xx in x * K..((x + 1) * K).min(w) {
                    let i = ((yy * w + xx) * 4) as usize;
                    (0..3).for_each(|c| sum[c] += sharp[i + c] as f32);
                    n += 1.0;
                }
            }
            let i = ((y * sw + x) * 3) as usize;
            (0..3).for_each(|c| a[i + c] = sum[c] / f32::max(n, 1.0));
        }
    }
    let mut b = a.clone();
    let r = (sh as usize / 28).max(2);
    let (uw, uh) = (sw as usize, sh as usize);
    // Three box passes each way come out close to a Gaussian.
    for _ in 0..3 {
        average(&a, &mut b, uw, uh, 1, uw, r);
        average(&b, &mut a, uh, uw, uw, 1, r);
    }
    let mut out = vec![255u8; (sw * sh * 4) as usize];
    for (i, (p, o)) in a.chunks_exact(3).zip(out.chunks_exact_mut(4)).enumerate() {
        let gray = (p[0] + p[1] + p[2]) / 3.0;
        let grain = hash(i as i32 % sw as i32, i as i32 / sw as i32) - 0.5;
        for c in 0..3 {
            o[c] = ((gray + (p[c] - gray) * 1.3) * 1.12 + grain + 0.5).clamp(0.0, 255.0) as u8;
        }
    }
    (sw, sh, out)
}

/// Make a backdrop for a window this many pixels big. Slow (tens of ms): call it off the UI
/// thread. None for plain black, or when a picture can't be read.
pub fn make(style: &str, picture: Option<&Path>, w: u32, h: u32) -> Option<Made> {
    if style == "black" || w < 16 || h < 16 {
        return None;
    }
    // Half size is plenty for something this soft.
    let (w, h) = (w / 2, h / 2);
    let sharp = match style {
        "picture" => from_picture(picture?, w, h)?,
        s => drawn(s, w, h),
    };
    let soft = blurred(w, h, &sharp);
    Some(Made { sharp: (w, h, sharp), soft })
}

// ---------------------------------------------------------------- using it

fn image_of((w, h, px): (u32, u32, Vec<u8>)) -> Option<Arc<RenderImage>> {
    let buf = image::RgbaImage::from_raw(w, h, px)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}

/// Put a backdrop up (or take it down), and free the old one's textures.
pub fn install(made: Option<Made>, window: &mut Window) {
    let ready = made.and_then(|m| Some(Ready { floors: (floor(&m.soft.2, TERM_LUM), floor(&m.soft.2, INK_LUM)), grid: m.soft.clone(), sharp: image_of(m.sharp)?, soft: image_of(m.soft)? }));
    let old = STATE.with(|s| std::mem::replace(&mut s.borrow_mut().back, ready));
    if let Some(o) = old {
        let _ = window.drop_image(o.sharp);
        let _ = window.drop_image(o.soft);
    }
}

pub fn set_level(key: &str) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.on = key != "off";
        s.level = match key {
            "clear" => 0.74,
            "dense" => 1.24,
            _ => 1.0,
        };
    });
}

fn viewport(window: &Window) -> Bounds<Pixels> {
    Bounds { origin: point(px(0.0), px(0.0)), size: window.viewport_size() }
}

/// The backdrop, filling the window. Black until one is ready.
pub fn backdrop() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |b, _, window, _| {
            window.paint_quad(fill(b, rgb(0x000000)));
            let img = STATE.with(|s| s.borrow().back.as_ref().map(|r| r.sharp.clone()));
            if let Some(img) = img {
                let _ = window.paint_image(viewport(window), Corners::default(), img, 0, false);
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// A pane's surface: put it in first, under the content of a box with this corner radius.
pub fn pane(radius: f32, kind: Pane) -> impl IntoElement {
    canvas(|_, _, _| (), move |b, _, window, _| paint_pane(b, radius, kind, window)).absolute().top_0().left_0().size_full()
}

fn solid(kind: Pane) -> Hsla {
    match kind {
        Pane::Menu => rgb(crate::shell::SURFACE_2).into(),
        _ => rgb(crate::shell::TILE_BG).into(),
    }
}

/// Relative luminance of terminal text (#d8d5ce) and of the shell's own (#ebe8e2).
const TERM_LUM: f32 = 0.66;
const INK_LUM: f32 = 0.80;

/// Contrast of text on one blurred pixel, once a tint this strong and the sheen are over it.
fn contrast(p: &[u8], tint: f32, text: f32) -> f32 {
    let lin = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    let ch = |i: usize| lin((p[i] as f32 / 255.0 * (1.0 - tint) + 0.04 * tint + 0.055).min(1.0));
    (text + 0.05) / (0.2126 * ch(2) + 0.7152 * ch(1) + 0.0722 * ch(0) + 0.05)
}

/// The thinnest tint that gives text 7 to 1 on the brightest part of a backdrop, whatever picture
/// was chosen.
fn floor(soft: &[u8], text: f32) -> f32 {
    let Some(p) = soft.chunks_exact(4).max_by(|a, b| contrast(b, 0.0, text).total_cmp(&contrast(a, 0.0, text))) else { return 0.0 };
    // One step past the first that passes: another color may be a hair worse than the brightest.
    (0..47).map(|i| i as f32 * 0.02).find(|t| contrast(p, *t, text) >= 7.0).map_or(0.94, |t| (t + 0.02).min(0.94))
}

/// Tint opacity: at the usual level, scaled by the setting, never so thin that text suffers.
fn tint(kind: Pane, level: f32) -> f32 {
    let base = match kind {
        Pane::Tile => 0.56,
        Pane::Terminal => 0.70,
        Pane::Dock => 0.48,
        Pane::Menu => 0.72,
    };
    (base * level).clamp(0.3, 0.94)
}

fn paint_pane(b: Bounds<Pixels>, radius: f32, kind: Pane, window: &mut Window) {
    let (w, h): (f32, f32) = (b.size.width.into(), b.size.height.into());
    if w < 1.0 || h < 1.0 {
        return;
    }
    let r = radius.min(w / 2.0).min(h / 2.0).max(0.0);
    let vp = viewport(window);
    let (vw, vh): (f32, f32) = (vp.size.width.into(), vp.size.height.into());
    let (x, y): (f32, f32) = (b.origin.x.into(), b.origin.y.into());

    // The colors under the four corners: the blur barely changes over a corner's few pixels.
    let got = STATE.with(|s| {
        let s = s.borrow();
        let level = s.on.then_some(s.level)?;
        let back = s.back.as_ref().map(|back| {
            let (gw, gh, px) = &back.grid;
            let pick = |cx: f32, cy: f32| -> Hsla {
                let gx = ((cx / vw * *gw as f32) as i64).clamp(0, *gw as i64 - 1) as usize;
                let gy = ((cy / vh * *gh as f32) as i64).clamp(0, *gh as i64 - 1) as usize;
                let i = (gy * *gw as usize + gx) * 4;
                Rgba { r: px[i + 2] as f32 / 255.0, g: px[i + 1] as f32 / 255.0, b: px[i] as f32 / 255.0, a: 1.0 }.into()
            };
            let m = r / 2.0;
            (back.soft.clone(), [pick(x + m, y + m), pick(x + w - m, y + m), pick(x + w - m, y + h - m), pick(x + m, y + h - m)])
        });
        let floors = s.back.as_ref().map_or((0.0, 0.0), |b| b.floors);
        Some((level, if kind == Pane::Terminal { floors.0 } else { floors.1 }, back))
    });
    let radii = Corners::all(px(r));
    let Some((level, least, back)) = got else {
        window.paint_quad(quad(b, radii, solid(kind), Edges::default(), transparent_black(), BorderStyle::default()));
        return;
    };
    let area = |x0: f32, y0: f32, w: f32, h: f32| Bounds { origin: point(px(x0), px(y0)), size: size(px(w), px(h)) };

    if let Some((soft, corners)) = back {
        // The renderer clips to rectangles only, so the blur goes down as three bands that leave
        // the corners out, and the corners are filled with the color they would have had.
        // The cut is a pixel larger than the radius: a clip lands on whole pixels, a curve doesn't.
        let c = if r > 0.0 { (r + 1.0).min(w / 2.0).min(h / 2.0) } else { 0.0 };
        for band in [area(x, y + c, w, h - 2.0 * c), area(x + c, y, w - 2.0 * c, c), area(x + c, y + h - c, w - 2.0 * c, c)] {
            if band.size.width <= px(0.0) || band.size.height <= px(0.0) {
                continue;
            }
            let img = soft.clone();
            window.with_content_mask(Some(ContentMask { bounds: band }), |window| {
                let _ = window.paint_image(vp, Corners::default(), img, 0, false);
            });
        }
        if r > 0.0 {
            let z = px(0.0);
            let rr = px(r);
            let spots = [
                (x, y, Corners { top_left: rr, top_right: z, bottom_right: z, bottom_left: z }),
                (x + w - c, y, Corners { top_left: z, top_right: rr, bottom_right: z, bottom_left: z }),
                (x + w - c, y + h - c, Corners { top_left: z, top_right: z, bottom_right: rr, bottom_left: z }),
                (x, y + h - c, Corners { top_left: z, top_right: z, bottom_right: z, bottom_left: rr }),
            ];
            for ((cx, cy, rad), color) in spots.into_iter().zip(corners) {
                window.paint_quad(quad(area(cx, cy, c, c), rad, color, Edges::default(), transparent_black(), BorderStyle::default()));
            }
        }
    }

    // Tint, then light falling on the top of the pane, then a lit upper edge.
    let dark: Hsla = rgb(if kind == Pane::Menu { 0x0e1016 } else { 0x090a0e }).into();
    window.paint_quad(quad(b, radii, dark.opacity(tint(kind, level).max(least)), Edges::default(), transparent_black(), BorderStyle::default()));
    let white = hsla(0.0, 0.0, 1.0, 1.0);
    let sheen = h.min(150.0);
    let top = Corners { top_left: px(r), top_right: px(r), bottom_right: px(if sheen >= h { r } else { 0.0 }), bottom_left: px(if sheen >= h { r } else { 0.0 }) };
    let light = linear_gradient(180.0, linear_color_stop(white.opacity(0.055), 0.0), linear_color_stop(white.opacity(0.0), 1.0));
    window.paint_quad(quad(area(x, y, w, sheen), top, light, Edges::default(), transparent_black(), BorderStyle::default()));
    if w > 2.0 * r + 8.0 {
        let half = (w - 2.0 * r) / 2.0;
        let rim = |from: f32, to: f32| linear_gradient(90.0, linear_color_stop(white.opacity(from), 0.0), linear_color_stop(white.opacity(to), 1.0));
        window.paint_quad(fill(area(x + r, y, half, 1.0), rim(0.04, 0.30)));
        window.paint_quad(fill(area(x + r + half, y, half, 1.0), rim(0.30, 0.04)));
    }
}

#[cfg(test)]
mod tests {
    use super::{INK_LUM, Pane, TERM_LUM, average, contrast, floor, make, tint};

    /// Every blurred pixel, not just the brightest, at the thinnest tint a pane can get.
    fn readable(soft: &[u8], name: &str) {
        for (kind, text) in [(Pane::Terminal, TERM_LUM), (Pane::Tile, INK_LUM), (Pane::Dock, INK_LUM), (Pane::Menu, INK_LUM)] {
            let t = tint(kind, 0.74).max(floor(soft, text));
            let worst = soft.chunks_exact(4).map(|p| contrast(p, t, text)).fold(f32::MAX, f32::min);
            assert!(worst >= 7.0, "{name}, {kind:?}: contrast {worst:.2} at tint {t:.2}");
        }
    }

    #[test]
    fn text_stays_readable_on_every_backdrop() {
        for style in ["aurora", "ember", "tide", "graphite"] {
            let m = make(style, None, 1280, 720).unwrap();
            assert_eq!((m.sharp.0, m.sharp.1), (640, 360));
            assert_eq!(m.sharp.2.len(), 640 * 360 * 4);
            readable(&m.soft.2, style);
        }
        // Pictures can be anything: white, and every strong color.
        readable(&[255; 16], "white");
        for i in 0..27u32 {
            let c = |k: u32| (i / 3u32.pow(k) % 3 * 127) as u8;
            readable(&[c(0), c(1), c(2), 255, 0, 0, 0, 255], "colors");
        }
    }

    #[test]
    fn black_and_missing_pictures_make_nothing() {
        assert!(make("black", None, 1280, 720).is_none());
        assert!(make("picture", None, 1280, 720).is_none());
        assert!(make("picture", Some(std::path::Path::new("no such file.png")), 1280, 720).is_none());
    }

    #[test]
    fn averaging_keeps_a_flat_field_flat() {
        let a = vec![0.5f32; 20 * 10 * 3];
        let mut b = vec![0.0; a.len()];
        average(&a, &mut b, 20, 10, 1, 20, 4);
        assert!(b.iter().all(|v| (v - 0.5).abs() < 1e-4));
        average(&a, &mut b, 10, 20, 20, 1, 4);
        assert!(b.iter().all(|v| (v - 0.5).abs() < 1e-4));
    }
}
