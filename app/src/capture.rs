//! Live window pictures for the overview, through Windows.Graphics.Capture.
//!
//! One background thread owns a D3D11 device and a capture session per watched window.
//! It only pulls a frame when one is due (about once a second, faster for the window under
//! the cursor), reads it back and shrinks it on the CPU, so the GPU cost stays small. A
//! window that isn't changing produces no frames at all. Nothing runs while the overview
//! is closed.

use crate::winmgr::Hwnd;
use std::collections::HashMap;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// BGRA pixels, alpha forced opaque: the layout gpui's RenderImage wants.
pub struct Pixels {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}

pub enum Req {
    /// Get ready ahead of time: create the device, and (given the shell's own window) keep a
    /// capture of it standing by so a snapshot doesn't have to start one.
    Warm(Option<Hwnd>),
    /// The windows to keep live, each with the longest side its picture needs. Replaces the
    /// previous set; empty stops everything.
    Watch(Vec<(Hwnd, u32)>),
    /// Refresh this window faster (the one under the cursor).
    Hot(Option<Hwnd>),
    /// One picture of `hwnd`, cut into pieces. Each crop is (key, [x, y, w, h]) in 0..1 of the
    /// window.
    Snapshot { hwnd: Hwnd, seq: u64, crops: Vec<(u64, [f32; 4])>, max: u32 },
}

pub enum Out {
    Frame { hwnd: Hwnd, px: Pixels },
    Snapshot { seq: u64, pieces: Vec<(u64, Pixels)> },
}

pub struct Capture {
    tx: mpsc::Sender<Req>,
    pub rx: mpsc::Receiver<Out>,
}

impl Capture {
    pub fn start() -> Capture {
        let (tx, req_rx) = mpsc::channel::<Req>();
        let (out_tx, rx) = mpsc::channel::<Out>();
        std::thread::Builder::new()
            .name("hg-capture".into())
            .spawn(move || imp::run(req_rx, out_tx))
            .ok();
        Capture { tx, rx }
    }

    pub fn send(&self, r: Req) {
        let _ = self.tx.send(r);
    }
}

/// Shrink a BGRA region so its longest side is at most `max`. Two taps per axis when
/// shrinking a lot, which is plenty for a thumbnail and touches little memory.
///
/// Safety: `src` must be valid for `pitch * (sy + sh)` bytes.
unsafe fn shrink(src: *const u8, pitch: usize, sx: u32, sy: u32, sw: u32, sh: u32, max: u32) -> Option<Pixels> {
    if sw == 0 || sh == 0 || max == 0 {
        return None;
    }
    let k = (max as f32 / sw.max(sh) as f32).min(1.0);
    let w = ((sw as f32 * k).round() as u32).max(1);
    let h = ((sh as f32 * k).round() as u32).max(1);
    let mut out = vec![0u8; (w * h * 4) as usize];
    let (fx, fy) = (sw as f32 / w as f32, sh as f32 / h as f32);
    let smooth = k < 0.75;
    let at = |x: u32, y: u32| -> [u8; 4] {
        let x = (sx + x.min(sw - 1)) as usize;
        let y = (sy + y.min(sh - 1)) as usize;
        unsafe {
            let p = src.add(y * pitch + x * 4);
            [*p, *p.add(1), *p.add(2), 255]
        }
    };
    for y in 0..h {
        for x in 0..w {
            let o = ((y * w + x) * 4) as usize;
            let px = if smooth {
                let (x0, x1) = (((x as f32 + 0.25) * fx) as u32, ((x as f32 + 0.75) * fx) as u32);
                let (y0, y1) = (((y as f32 + 0.25) * fy) as u32, ((y as f32 + 0.75) * fy) as u32);
                let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
                let avg = |i: usize| ((a[i] as u16 + b[i] as u16 + c[i] as u16 + d[i] as u16 + 2) / 4) as u8;
                [avg(0), avg(1), avg(2), 255]
            } else {
                at(((x as f32 + 0.5) * fx) as u32, ((y as f32 + 0.5) * fy) as u32)
            };
            out[o..o + 4].copy_from_slice(&px);
        }
    }
    Some(Pixels { w, h, bgra: out })
}

#[cfg(windows)]
mod imp {
    use super::*;
    use windows::Graphics::Capture::{
        Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
    };
    use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
    use windows::Graphics::DirectX::DirectXPixelFormat;
    use windows::Graphics::SizeInt32;
    use windows::Win32::Foundation::{HMODULE, HWND};
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
        D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device,
        ID3D11DeviceContext, ID3D11Texture2D,
    };
    use windows::Win32::Graphics::Dxgi::IDXGIDevice;
    use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
    use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
    use windows::core::{Interface, Result, factory};

    fn debug() -> bool {
        std::env::var_os("HG_DEBUG").is_some()
    }

    struct Gpu {
        device: ID3D11Device,
        ctx: ID3D11DeviceContext,
        winrt: IDirect3DDevice,
    }

    fn gpu() -> Result<Gpu> {
        unsafe {
            let mut device = None;
            let mut ctx = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut ctx),
            )?;
            let device: ID3D11Device = device.ok_or_else(windows::core::Error::empty)?;
            let ctx: ID3D11DeviceContext = ctx.ok_or_else(windows::core::Error::empty)?;
            let dxgi: IDXGIDevice = device.cast()?;
            let winrt: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?;
            Ok(Gpu { device, ctx, winrt })
        }
    }

    struct Session {
        pool: Direct3D11CaptureFramePool,
        session: GraphicsCaptureSession,
        size: SizeInt32,
        max: u32,
        due: Instant,
        got_first: bool,
        born: Instant,
    }

    impl Drop for Session {
        fn drop(&mut self) {
            let _ = self.session.Close();
            let _ = self.pool.Close();
        }
    }

    fn open(gpu: &Gpu, hwnd: Hwnd, max: u32) -> Result<Session> {
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(HWND(hwnd as *mut _))? };
        let size = item.Size()?;
        let size = SizeInt32 { Width: size.Width.max(1), Height: size.Height.max(1) };
        // One buffer: the system keeps a single pending frame and produces the next only after
        // this one is taken, so the cost follows our own pace.
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&gpu.winrt, DirectXPixelFormat::B8G8R8A8UIntNormalized, 1, size)?;
        let session = pool.CreateCaptureSession(&item)?;
        // No yellow border, no cursor in the picture. Older Windows refuses; that's fine.
        if let Err(e) = session.SetIsBorderRequired(false) {
            if debug() {
                eprintln!("capture: border stays on: {e}");
            }
        }
        let _ = session.SetIsCursorCaptureEnabled(false);
        session.StartCapture()?;
        let now = Instant::now();
        Ok(Session { pool, session, size, max, due: now, got_first: false, born: now })
    }

    struct Staging {
        tex: ID3D11Texture2D,
        w: u32,
        h: u32,
    }

    /// A capture of the shell's own window that stays open. Between snapshots it holds on to
    /// the last frame it took: the pool has one buffer, so while that frame is held the
    /// system has nowhere to put another and copies nothing, however much the window draws.
    struct Standing {
        hwnd: Hwnd,
        parked: Option<Direct3D11CaptureFrame>,
        staging: Option<Staging>,
        s: Session,
    }

    impl Drop for Standing {
        fn drop(&mut self) {
            if let Some(f) = self.parked.take() {
                let _ = f.Close();
            }
        }
    }

    /// Cut a mapped frame into the requested pieces (each crop is 0..1 of the frame).
    fn cut(crops: &[(u64, [f32; 4])], max: u32, p: *const u8, pitch: usize, w: u32, h: u32) -> Vec<(u64, Pixels)> {
        crops
            .iter()
            .filter_map(|(key, c)| {
                let x = ((c[0] * w as f32).round().max(0.0) as u32).min(w.saturating_sub(1));
                let y = ((c[1] * h as f32).round().max(0.0) as u32).min(h.saturating_sub(1));
                let cw = ((c[2] * w as f32).round().max(0.0) as u32).min(w - x);
                let ch = ((c[3] * h as f32).round().max(0.0) as u32).min(h - y);
                unsafe { shrink(p, pitch, x, y, cw, ch, max) }.map(|px| (*key, px))
            })
            .collect()
    }

    /// Take the pending frame, if there is one, and hand its pixels to `f` as
    /// (pointer, row pitch, width, height). With `park`, the frame is kept there afterwards
    /// instead of being returned to the pool.
    fn take<R>(
        gpu: &Gpu,
        s: &mut Session,
        staging: &mut Option<Staging>,
        park: Option<&mut Option<Direct3D11CaptureFrame>>,
        f: impl FnOnce(*const u8, usize, u32, u32) -> R,
    ) -> Option<R> {
        let frame = s.pool.TryGetNextFrame().ok()?;
        let content = frame.ContentSize().ok()?;
        let out = (|| -> Result<R> {
            unsafe {
                let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
                let tex: ID3D11Texture2D = access.GetInterface()?;
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                tex.GetDesc(&mut desc);
                let w = (content.Width.max(1) as u32).min(desc.Width);
                let h = (content.Height.max(1) as u32).min(desc.Height);
                if staging.as_ref().is_none_or(|st| st.w < w || st.h < h || st.w > w * 2 || st.h > h * 2) {
                    let sd = D3D11_TEXTURE2D_DESC {
                        Width: w,
                        Height: h,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: desc.Format,
                        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Usage: D3D11_USAGE_STAGING,
                        BindFlags: 0,
                        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                        MiscFlags: 0,
                    };
                    let mut t = None;
                    gpu.device.CreateTexture2D(&sd, None, Some(&mut t))?;
                    *staging = Some(Staging { tex: t.ok_or_else(windows::core::Error::empty)?, w, h });
                }
                let st = staging.as_ref().unwrap();
                let region = D3D11_BOX { left: 0, top: 0, front: 0, right: w, bottom: h, back: 1 };
                gpu.ctx.CopySubresourceRegion(&st.tex, 0, 0, 0, 0, &tex, 0, Some(&region));
                let mut map = D3D11_MAPPED_SUBRESOURCE::default();
                gpu.ctx.Map(&st.tex, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
                let r = f(map.pData as *const u8, map.RowPitch as usize, w, h);
                gpu.ctx.Unmap(&st.tex, 0);
                Ok(r)
            }
        })();
        let resized = content.Width != s.size.Width || content.Height != s.size.Height;
        match park {
            Some(slot) if !resized && out.is_ok() => *slot = Some(frame),
            _ => {
                let _ = frame.Close();
            }
        }
        // The window changed size: the pool has to follow or frames come back cropped.
        if resized {
            let size = SizeInt32 { Width: content.Width.max(1), Height: content.Height.max(1) };
            if s.pool.Recreate(&gpu.winrt, DirectXPixelFormat::B8G8R8A8UIntNormalized, 1, size).is_ok() {
                s.size = size;
            }
        }
        match out {
            Ok(r) => Some(r),
            Err(e) => {
                if debug() {
                    eprintln!("capture: frame read failed: {e}");
                }
                None
            }
        }
    }

    const NORMAL: Duration = Duration::from_millis(1000);
    const HOT: Duration = Duration::from_millis(160);

    pub fn run(rx: mpsc::Receiver<Req>, out: mpsc::Sender<Out>) {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        let supported = GraphicsCaptureSession::IsSupported().unwrap_or(false);
        let mut gpu_slot: Option<Gpu> = None;
        let mut sessions: HashMap<Hwnd, Session> = HashMap::new();
        let mut failed: HashMap<Hwnd, Instant> = HashMap::new();
        let mut staging: Option<Staging> = None;
        let mut hot: Option<Hwnd> = None;
        let mut own: Option<Standing> = None;

        loop {
            let wait = if sessions.is_empty() { Duration::from_secs(3600) } else { Duration::from_millis(33) };
            let req = match rx.recv_timeout(wait) {
                Ok(r) => Some(r),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            };
            if req.is_some() && supported && gpu_slot.is_none() {
                match gpu() {
                    Ok(g) => gpu_slot = Some(g),
                    Err(e) => {
                        if debug() {
                            eprintln!("capture: no device: {e}");
                        }
                    }
                }
            }
            match req {
                Some(Req::Watch(list)) => {
                    sessions.retain(|h, _| list.iter().any(|(l, _)| l == h));
                    if let Some(gpu) = &gpu_slot {
                        for (h, max) in list {
                            if let Some(s) = sessions.get_mut(&h) {
                                s.max = max;
                                continue;
                            }
                            // A window that refused is retried only after a while.
                            if failed.get(&h).is_some_and(|t| t.elapsed() < Duration::from_secs(20)) {
                                continue;
                            }
                            match open(gpu, h, max) {
                                Ok(s) => {
                                    sessions.insert(h, s);
                                }
                                Err(e) => {
                                    failed.insert(h, Instant::now());
                                    if debug() {
                                        eprintln!("capture: can't watch {h:#x}: {e}");
                                    }
                                }
                            }
                        }
                    }
                    if sessions.is_empty() {
                        // Overview closed: let go of the big readback buffer too.
                        staging = None;
                        hot = None;
                    }
                }
                Some(Req::Hot(h)) => {
                    hot = h;
                    if let Some(s) = h.and_then(|h| sessions.get_mut(&h)) {
                        s.due = s.due.min(Instant::now() + HOT);
                    }
                }
                Some(Req::Snapshot { hwnd, seq, crops, max }) => {
                    let mut pieces = Vec::new();
                    let mut done = false;
                    if own.as_ref().is_some_and(|st| st.hwnd != hwnd || !crate::winmgr::is_window(st.hwnd)) {
                        own = None;
                    }
                    if let (Some(gpu), Some(st)) = (&gpu_slot, own.as_mut()) {
                        let t0 = Instant::now();
                        // Let go of the held frame: the next thing the window draws lands in
                        // the freed buffer. (With nothing held, whatever sits in the pool may
                        // be old, so that one is thrown away.)
                        match st.parked.take() {
                            Some(f) => {
                                let _ = f.Close();
                            }
                            None => {
                                if let Ok(f) = st.s.pool.TryGetNextFrame() {
                                    let _ = f.Close();
                                }
                            }
                        }
                        while t0.elapsed() < Duration::from_millis(120) {
                            let got = take(gpu, &mut st.s, &mut st.staging, Some(&mut st.parked), |p, pitch, w, h| cut(&crops, max, p, pitch, w, h));
                            if let Some(p) = got {
                                pieces = p;
                                done = true;
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        // The readback buffer is as big as the whole window: don't keep it.
                        st.staging = None;
                        if debug() {
                            eprintln!("capture: snapshot (standing) {} pieces in {} ms, ok={done}", pieces.len(), t0.elapsed().as_millis());
                        }
                    }
                    if let (Some(gpu), false) = (&gpu_slot, done) {
                        let t0 = Instant::now();
                        match open(gpu, hwnd, max) {
                            Ok(mut s) => {
                                // The first frame arrives right after the capture starts.
                                if debug() {
                                    eprintln!("capture: snapshot session open in {} ms", t0.elapsed().as_millis());
                                }
                                let mut buf: Option<Staging> = None;
                                while t0.elapsed() < Duration::from_millis(220) {
                                    let got = take(gpu, &mut s, &mut buf, None, |p, pitch, w, h| cut(&crops, max, p, pitch, w, h));
                                    if let Some(p) = got {
                                        pieces = p;
                                        break;
                                    }
                                    std::thread::sleep(Duration::from_millis(3));
                                }
                                if debug() {
                                    eprintln!("capture: snapshot {} pieces in {} ms", pieces.len(), t0.elapsed().as_millis());
                                }
                            }
                            Err(e) => {
                                if debug() {
                                    eprintln!("capture: snapshot failed: {e}");
                                }
                            }
                        }
                    }
                    if out.send(Out::Snapshot { seq, pieces }).is_err() {
                        return;
                    }
                }
                Some(Req::Warm(hwnd)) => {
                    // The device (created above) and the capture runtime are the slow parts.
                    let _ = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>();
                    if let (Some(gpu), Some(h), true) = (&gpu_slot, hwnd, own.is_none()) {
                        match open(gpu, h, 0) {
                            Ok(s) => {
                                let mut st = Standing { hwnd: h, parked: None, staging: None, s };
                                // Hold the first frame, so nothing more is copied until asked.
                                let t0 = Instant::now();
                                while t0.elapsed() < Duration::from_millis(400) {
                                    if let Ok(f) = st.s.pool.TryGetNextFrame() {
                                        st.parked = Some(f);
                                        break;
                                    }
                                    std::thread::sleep(Duration::from_millis(5));
                                }
                                if debug() {
                                    eprintln!("capture: standing by on the shell window (frame held: {})", st.parked.is_some());
                                }
                                own = Some(st);
                            }
                            Err(e) => {
                                if debug() {
                                    eprintln!("capture: no standing capture: {e}");
                                }
                            }
                        }
                    }
                }
                None => {}
            }

            let Some(gpu) = &gpu_slot else { continue };
            let now = Instant::now();
            let mut dead = Vec::new();
            for (h, s) in sessions.iter_mut() {
                if now < s.due {
                    continue;
                }
                if !crate::winmgr::is_window(*h) {
                    dead.push(*h);
                    continue;
                }
                let max = s.max;
                match take(gpu, s, &mut staging, None, |p, pitch, w, hh| unsafe { shrink(p, pitch, 0, 0, w, hh, max) }) {
                    Some(Some(px)) => {
                        if debug() && !s.got_first {
                            eprintln!("capture: first frame of {h:#x} {}x{} after {} ms", px.w, px.h, s.born.elapsed().as_millis());
                        }
                        s.got_first = true;
                        s.due = now + if hot == Some(*h) { HOT } else { NORMAL };
                        if out.send(Out::Frame { hwnd: *h, px }).is_err() {
                            return;
                        }
                    }
                    // Nothing new yet. Before the first picture, look again right away;
                    // afterwards an unchanged window is simply checked at its usual pace.
                    _ => {
                        s.due = now + if !s.got_first { Duration::from_millis(33) } else if hot == Some(*h) { HOT } else { NORMAL / 2 };
                    }
                }
            }
            for h in dead {
                sessions.remove(&h);
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn run(rx: mpsc::Receiver<Req>, _out: mpsc::Sender<Out>) {
        while rx.recv().is_ok() {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrink_keeps_aspect_and_is_opaque() {
        let (w, h) = (400u32, 200u32);
        let mut src = vec![0u8; (w * h * 4) as usize];
        for p in src.chunks_exact_mut(4) {
            p.copy_from_slice(&[10, 20, 30, 0]);
        }
        let px = unsafe { shrink(src.as_ptr(), (w * 4) as usize, 0, 0, w, h, 100) }.unwrap();
        assert_eq!((px.w, px.h), (100, 50));
        assert!(px.bgra.chunks_exact(4).all(|p| p == [10, 20, 30, 255]));
    }

    #[test]
    fn shrink_crops() {
        let (w, h) = (8u32, 8u32);
        let mut src = vec![0u8; (w * h * 4) as usize];
        // Right half is white.
        for y in 0..h {
            for x in 4..w {
                let o = ((y * w + x) * 4) as usize;
                src[o..o + 3].copy_from_slice(&[255, 255, 255]);
            }
        }
        let px = unsafe { shrink(src.as_ptr(), (w * 4) as usize, 4, 0, 4, 8, 64) }.unwrap();
        assert_eq!((px.w, px.h), (4, 8));
        assert!(px.bgra.chunks_exact(4).all(|p| p[0] == 255));
        assert!(unsafe { shrink(src.as_ptr(), (w * 4) as usize, 0, 0, 0, 8, 64) }.is_none());
    }
}
