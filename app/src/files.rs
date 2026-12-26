//! The Files tile: a media-first file browser in the HYPRGRPH Sift design.
//! Sidebar of places, a clickable path, filter chips, a justified grid that scrubs video on
//! hover, waveform rows for audio, a plain list for everything else, and a detail pane.

use crate::layout::Rect;
use crate::media::{self, Entry, MediaKind, Size, STRIP_FRAMES};
use crate::shell::{ACCENT, BAR_H, DIM, INK, Shell};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

const FAINT: u32 = 0x545963;
const SIDEBAR_W: f32 = 212.0;
const DETAIL_W: f32 = 340.0;
const GAP: f32 = 6.0;

#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    Recent,
    Dir(PathBuf),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    All,
    Video,
    Image,
    Audio,
    Folders,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Newest,
    Name,
    Largest,
}

pub struct FilesState {
    pub place: Place,
    back: Vec<Place>,
    fwd: Vec<Place>,
    pub entries: Vec<Entry>,
    pub filter: Filter,
    pub sort: Sort,
    pub query: String,
    pub selected: Option<PathBuf>,
    /// Hovered media and the strip frame under the mouse.
    pub hover: Option<(PathBuf, u32)>,
    /// Where each grid cell was painted (filled during paint, read by mouse handlers).
    bounds: Rc<RefCell<HashMap<PathBuf, Bounds<Pixels>>>>,
    drives: Vec<(PathBuf, String)>,
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("USERPROFILE").unwrap_or_else(|_| r"C:\Users".into()))
}

/// "Media (E:)", the way Explorer names a drive.
fn drive_label(root: &str) -> String {
    let letter = root.trim_end_matches('\\');
    if crate::showcase::on() {
        return format!("Local Disk ({letter})");
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;
        let w: Vec<u16> = root.encode_utf16().chain(Some(0)).collect();
        let mut name = [0u16; 261];
        let ok = unsafe {
            GetVolumeInformationW(
                w.as_ptr(),
                name.as_mut_ptr(),
                name.len() as u32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
            )
        } != 0;
        let len = name.iter().position(|c| *c == 0).unwrap_or(0);
        if ok && len > 0 {
            return format!("{} ({letter})", String::from_utf16_lossy(&name[..len]));
        }
        if letter.eq_ignore_ascii_case("C:") {
            return format!("Windows ({letter})");
        }
    }
    format!("Local Disk ({letter})")
}

pub(crate) fn fixed_drives() -> Vec<(PathBuf, String)> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
        // Press images: the same three drives the Monitor shows.
        let mask = if crate::showcase::on() { 0b11100 } else { unsafe { GetLogicalDrives() } };
        (0..26u32)
            .filter(|i| mask & (1 << i) != 0)
            .map(|i| format!("{}:\\", (b'A' + i as u8) as char))
            .filter(|d| {
                let w: Vec<u16> = d.encode_utf16().chain(Some(0)).collect();
                unsafe { GetDriveTypeW(w.as_ptr()) == 3 } // DRIVE_FIXED
            })
            .map(|d| {
                let label = drive_label(&d);
                (PathBuf::from(d), label)
            })
            .collect()
    }
    #[cfg(not(windows))]
    vec![]
}

impl FilesState {
    pub fn new() -> Self {
        FilesState {
            place: Place::Recent,
            back: vec![],
            fwd: vec![],
            entries: vec![],
            filter: Filter::All,
            sort: Sort::Newest,
            query: String::new(),
            selected: None,
            hover: None,
            bounds: Rc::default(),
            drives: fixed_drives(),
        }
    }
}

fn kind_matches(f: Filter, e: &Entry) -> bool {
    match f {
        Filter::All => true,
        Filter::Video => !e.is_dir && e.kind == MediaKind::Video,
        Filter::Image => !e.is_dir && e.kind == MediaKind::Image,
        Filter::Audio => !e.is_dir && e.kind == MediaKind::Audio,
        Filter::Folders => e.is_dir,
        Filter::Other => !e.is_dir && e.kind == MediaKind::Other,
    }
}

fn pretty_time(t: SystemTime) -> String {
    let dt: chrono::DateTime<chrono::Local> = t.into();
    dt.format("%b %-d, %Y  %-I:%M %p").to_string()
}

/// "Studio-Archive \ Outputs \ YDG": the last few folders above a file.
fn location(p: &Path) -> String {
    let parent = p.parent().unwrap_or(p);
    let parts: Vec<String> = parent
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().to_string()),
            _ => None,
        })
        .collect();
    let n = parts.len();
    let tail = &parts[n.saturating_sub(3)..];
    tail.join("  \\  ")
}

fn btn(id: impl Into<ElementId>, text: &'static str, enabled: bool) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(28.0))
        .rounded(px(8.0))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(15.0))
        .text_color(if enabled { rgb(INK) } else { rgb(FAINT) })
        .when(enabled, |d| d.hover(|s| s.bg(rgba(0xffffff12))).cursor_pointer())
        .child(text)
}

impl Shell {
    // ---------------------------------------------------------------- navigation

    pub(crate) fn files_go(&mut self, place: Place, remember: bool, cx: &mut Context<Self>) {
        if remember && self.files.place != place {
            let old = std::mem::replace(&mut self.files.place, place.clone());
            self.files.back.push(old);
            self.files.fwd.clear();
        } else {
            self.files.place = place.clone();
        }
        self.files.query.clear();
        self.files.filter = Filter::All;
        self.files.hover = None;
        self.files.entries = match &place {
            Place::Recent => {
                let mut seen = std::collections::HashSet::new();
                let mut v: Vec<Entry> = Vec::new();
                let made: Vec<PathBuf> = self.feed.lock().1.iter().map(|m| m.path.clone()).collect();
                for p in made.into_iter().chain(media::windows_recent(80)) {
                    if seen.insert(p.clone()) {
                        if let Some(e) = media::entry_for(p) {
                            v.push(e);
                        }
                    }
                }
                v
            }
            Place::Dir(d) => media::list_dir(d),
        };
        let exts: std::collections::HashSet<String> = self
            .files
            .entries
            .iter()
            .filter(|e| !e.is_dir && e.kind == MediaKind::Other)
            .filter_map(|e| e.path.extension().map(|x| x.to_string_lossy().to_lowercase()))
            .collect();
        for x in exts {
            self.request_icon(crate::desktop::IconReq::Ext(x));
        }
        cx.notify();
    }

    fn files_back(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.files.back.pop() {
            let cur = std::mem::replace(&mut self.files.place, p.clone());
            self.files.fwd.push(cur);
            self.files_go(p, false, cx);
        }
    }

    fn files_fwd(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.files.fwd.pop() {
            let cur = std::mem::replace(&mut self.files.place, p.clone());
            self.files.back.push(cur);
            self.files_go(p, false, cx);
        }
    }

    fn files_up(&mut self, cx: &mut Context<Self>) {
        if let Place::Dir(d) = &self.files.place {
            if let Some(parent) = d.parent() {
                self.files_go(Place::Dir(parent.to_path_buf()), true, cx);
            }
        }
    }

    fn files_open(&mut self, e: &Entry, cx: &mut Context<Self>) {
        if e.is_dir {
            self.files_go(Place::Dir(e.path.clone()), true, cx);
        } else {
            crate::winmgr::launch(&e.path.to_string_lossy());
        }
    }

    /// Typing while the Files tile is focused searches the current place.
    pub(crate) fn files_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let focused_files = self.focus.and_then(|f| self.tiles.get(&f)).is_some_and(|t| matches!(t.kind, crate::shell::Kind::Media));
        if !focused_files || self.overlay_open() {
            return false;
        }
        let k = &ev.keystroke;
        if k.modifiers.control || k.modifiers.alt || k.modifiers.platform {
            return false;
        }
        match k.key.as_str() {
            "backspace" if !self.files.query.is_empty() => {
                self.files.query.pop();
            }
            "backspace" => self.files_up(cx),
            "escape" if !self.files.query.is_empty() => self.files.query.clear(),
            _ => {
                let Some(ch) = k.key_char.as_ref().filter(|c| !c.chars().any(|c| c.is_control())) else {
                    return false;
                };
                self.files.query.push_str(ch);
            }
        }
        cx.notify();
        true
    }

    fn visible_entries(&self) -> Vec<Entry> {
        let q = self.files.query.to_lowercase();
        let mut v: Vec<Entry> = self
            .files
            .entries
            .iter()
            .filter(|e| kind_matches(self.files.filter, e))
            .filter(|e| q.is_empty() || e.name.to_lowercase().contains(&q))
            .cloned()
            .collect();
        match self.files.sort {
            Sort::Newest => v.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(b.modified.cmp(&a.modified))),
            Sort::Name => v.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))),
            Sort::Largest => v.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(b.size.cmp(&a.size))),
        }
        v
    }

    // ---------------------------------------------------------------- render

    pub(crate) fn files_el(&self, r: Rect, cx: &mut Context<Self>) -> AnyElement {
        let w = (r.w - 12.0).max(200.0);
        let show_detail = w > 1150.0 && self.files.selected.is_some();
        // Narrow (the side rail, a thin column): no sidebar, a slimmer header.
        let compact = w < 720.0;
        let side = if compact { 0.0 } else { SIDEBAR_W };
        let grid_w = w - side - if show_detail { DETAIL_W } else { 0.0 } - if compact { 24.0 } else { 36.0 };
        div()
            .size_full()
            .pt(px(BAR_H))
            .flex()
            .when(!compact, |d| d.child(self.files_sidebar(cx)))
            .child(self.files_main(grid_w.max(120.0), compact, cx))
            .when(show_detail, |d| d.children(self.files_detail(cx)))
            .into_any_element()
    }

    fn files_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let accent: Hsla = rgb(ACCENT).into();
        let h = home();
        let mut places: Vec<(String, Place)> = vec![("Recent".into(), Place::Recent)];
        // Known folders (OneDrive moves some of them), then any folders you added.
        let known = |name: &str| {
            let local = h.join(name);
            if local.exists() { local } else { h.join("OneDrive").join(name) }
        };
        let mut list: Vec<(String, PathBuf)> = vec![
            ("Home".into(), h.clone()),
            ("Desktop".into(), known("Desktop")),
            ("Documents".into(), known("Documents")),
            ("Downloads".into(), h.join("Downloads")),
            ("Pictures".into(), known("Pictures")),
            ("Videos".into(), h.join("Videos")),
            ("Music".into(), h.join("Music")),
        ];
        for p in &self.config.files_places {
            let pb = PathBuf::from(p);
            let name = pb.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| p.clone());
            list.push((name, pb));
        }
        if let Some(wh) = media::wsl_home() {
            list.push(("Linux home".into(), wh));
        }
        for (n, p) in list {
            if p.exists() {
                places.push((n.into(), Place::Dir(p)));
            }
        }
        let item = |id: (&'static str, usize), name: String, place: Place, dot: Option<Hsla>, cx: &mut Context<Self>| {
            let on = match (&self.files.place, &place) {
                (Place::Recent, Place::Recent) => true,
                (Place::Dir(a), Place::Dir(b)) => a == b,
                _ => false,
            };
            div()
                .id(id)
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(8.0))
                .flex()
                .items_center()
                .gap(px(9.0))
                .text_size(px(13.0))
                .text_color(if on { rgb(INK) } else { rgb(DIM) })
                .when(on, |d| d.bg(rgba(0xffffff10)))
                .hover(|s| s.bg(rgba(0xffffff0a)).text_color(rgb(INK)))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| this.files_go(place.clone(), true, cx)))
                .children(dot.map(|c| div().size(px(7.0)).rounded(px(4.0)).bg(c)))
                .child(div().whitespace_nowrap().overflow_hidden().text_ellipsis().child(name))
        };
        let head = |t: &'static str| div().pt(px(14.0)).pb(px(4.0)).px(px(10.0)).text_size(px(11.5)).text_color(rgb(FAINT)).child(t);

        let mut col = div().id("files-side").w(px(SIDEBAR_W)).h_full().overflow_y_scroll().px(px(8.0)).py(px(6.0)).flex().flex_col();
        for (i, (n, p)) in places.into_iter().enumerate() {
            col = col.child(item(("fs-place", i), n, p, None, cx));
        }
        if !self.files.drives.is_empty() {
            col = col.child(head("Drives"));
            for (i, (d, label)) in self.files.drives.iter().enumerate() {
                col = col.child(item(("fs-drive", i), label.clone(), Place::Dir(d.clone()), None, cx));
            }
        }
        // Where your agents are working right now.
        let agents = self.agents.lock().1.clone();
        let mut seen = std::collections::HashSet::new();
        let projects: Vec<(String, PathBuf, bool)> = agents
            .iter()
            .filter_map(|a| {
                let p = if a.cwd.starts_with('/') { media::to_windows_path(&a.cwd) } else { PathBuf::from(&a.cwd) };
                seen.insert(p.clone()).then(|| (a.project.clone(), p, a.state == crate::agents::State::Working))
            })
            .take(8)
            .collect();
        if !projects.is_empty() {
            col = col.child(head("Agent projects"));
            for (i, (n, p, working)) in projects.into_iter().enumerate() {
                let dot = if working { accent } else { rgb(0x5a606c).into() };
                col = col.child(item(("fs-proj", i), n, Place::Dir(p), Some(dot), cx));
            }
        }
        div().h_full().border_r_1().border_color(rgba(0xffffff0c)).child(col).into_any_element()
    }

    fn files_main(&self, grid_w: f32, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let accent: Hsla = rgb(ACCENT).into();
        let entries = self.visible_entries();

        // Header: back / forward / up, clickable path, search
        let can_up = matches!(&self.files.place, Place::Dir(d) if d.parent().is_some());
        let mut crumbs = div().flex().items_center().gap(px(2.0)).text_size(px(12.5)).overflow_hidden();
        match &self.files.place {
            Place::Recent => crumbs = crumbs.child(div().text_color(rgb(INK)).child("Recent")),
            Place::Dir(d) => {
                let mut comps: Vec<PathBuf> = d.ancestors().map(|p| p.to_path_buf()).collect();
                comps.reverse();
                let last = comps.len().saturating_sub(1);
                for (i, p) in comps.into_iter().enumerate() {
                    let name = p
                        .file_name()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_else(|| p.to_string_lossy().trim_end_matches('\\').to_string());
                    if i > 0 {
                        crumbs = crumbs.child(div().text_color(rgb(FAINT)).px(px(2.0)).child("\u{203A}"));
                    }
                    crumbs = crumbs.child(
                        div()
                            .id(("fs-crumb", i))
                            .px(px(5.0))
                            .py(px(2.0))
                            .rounded(px(6.0))
                            .whitespace_nowrap()
                            .text_color(if i == last { rgb(INK) } else { rgb(DIM) })
                            .hover(|s| s.bg(rgba(0xffffff10)))
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| this.files_go(Place::Dir(p.clone()), true, cx)))
                            .child(name),
                    );
                }
            }
        }
        let search = div()
            .w(px(if compact { (grid_w * 0.42).min(180.0) } else { 260.0 }))
            .h(px(30.0))
            .px(px(12.0))
            .rounded(px(9.0))
            .bg(rgba(0xffffff0a))
            .flex()
            .items_center()
            .gap(px(2.0))
            .text_size(px(12.5))
            .when(self.files.query.is_empty(), |d| d.text_color(rgb(FAINT)).child(if compact { "Search" } else { "Type to search here" }))
            .when(!self.files.query.is_empty(), |d| {
                d.text_color(rgb(INK)).child(self.files.query.clone()).child(div().w(px(2.0)).h(px(15.0)).bg(accent))
            });
        let header = div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(
                btn("fs-back", "\u{2039}", !self.files.back.is_empty())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| this.files_back(cx))),
            )
            .child(
                btn("fs-fwd", "\u{203A}", !self.files.fwd.is_empty())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| this.files_fwd(cx))),
            )
            .child(
                btn("fs-up", "\u{2191}", can_up)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| this.files_up(cx))),
            )
            .child(div().flex_1().min_w(px(40.0)).pl(px(6.0)).child(crumbs))
            .child(search);

        // Title
        let (title, sub) = match &self.files.place {
            Place::Recent => ("Recent".to_string(), "What your agents made and what you opened lately".to_string()),
            Place::Dir(d) => (
                d.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| d.to_string_lossy().to_string()),
                d.to_string_lossy().to_string(),
            ),
        };

        // Chips with counts
        let count = |f: Filter| self.files.entries.iter().filter(|e| kind_matches(f, e)).count();
        let mut chips = div().flex().flex_wrap().items_center().gap(px(6.0));
        for (i, (f, name)) in [
            (Filter::All, "All"),
            (Filter::Video, "Video"),
            (Filter::Image, "Images"),
            (Filter::Audio, "Audio"),
            (Filter::Folders, "Folders"),
            (Filter::Other, "Other"),
        ]
        .into_iter()
        .enumerate()
        {
            let n = count(f);
            if n == 0 && f != Filter::All {
                continue;
            }
            let on = self.files.filter == f;
            chips = chips.child(
                div()
                    .id(("fs-chip", i))
                    .h(px(28.0))
                    .px(px(12.0))
                    .rounded(px(14.0))
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .text_size(px(12.5))
                    .border_1()
                    .border_color(if on { accent } else { rgba(0xffffff14).into() })
                    .bg(if on { accent.opacity(0.14) } else { rgba(0x00000000).into() })
                    .text_color(rgb(INK))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(0xffffff0c)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.files.filter = f;
                        cx.notify();
                    }))
                    .child(name)
                    .child(div().text_color(rgb(DIM)).child(n.to_string())),
            );
        }
        let sort_label = match self.files.sort {
            Sort::Newest => "Newest first",
            Sort::Name => "By name",
            Sort::Largest => "Largest first",
        };
        chips = chips.child(div().flex_1()).child(
            div()
                .id("fs-sort")
                .px(px(10.0))
                .py(px(4.0))
                .rounded(px(8.0))
                .text_size(px(12.5))
                .text_color(rgb(DIM))
                .hover(|s| s.bg(rgba(0xffffff0c)).text_color(rgb(INK)))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.files.sort = match this.files.sort {
                        Sort::Newest => Sort::Name,
                        Sort::Name => Sort::Largest,
                        Sort::Largest => Sort::Newest,
                    };
                    cx.notify();
                }))
                .child(sort_label),
        );

        // Sections
        let folders: Vec<&Entry> = entries.iter().filter(|e| e.is_dir).collect();
        let visual: Vec<&Entry> = entries.iter().filter(|e| !e.is_dir && matches!(e.kind, MediaKind::Image | MediaKind::Video)).collect();
        let audio: Vec<&Entry> = entries.iter().filter(|e| !e.is_dir && e.kind == MediaKind::Audio).collect();
        let other: Vec<&Entry> = entries.iter().filter(|e| !e.is_dir && e.kind == MediaKind::Other).collect();

        let mut scroll = div().id("fs-scroll").flex_1().overflow_y_scroll().flex().flex_col().gap(px(18.0)).pb(px(16.0));
        if entries.is_empty() {
            scroll = scroll.child(div().pt(px(30.0)).text_size(px(13.0)).text_color(rgb(DIM)).child(if self.files.query.is_empty() {
                "Nothing here."
            } else {
                "Nothing matches. Backspace to widen the search."
            }));
        }
        if !folders.is_empty() {
            let mut g = div().flex().flex_wrap().gap(px(6.0));
            for (i, e) in folders.iter().take(400).enumerate() {
                let e2 = (*e).clone();
                g = g.child(
                    div()
                        .id(("fs-dir", i))
                        .w(px(if compact { (grid_w - 6.0) / 2.0 } else { 212.0 }))
                        .h(px(38.0))
                        .px(px(12.0))
                        .rounded(px(9.0))
                        .bg(rgba(0xffffff06))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .hover(|s| s.bg(rgba(0xffffff10)))
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| this.files_open(&e2, cx)))
                        .child(div().w(px(16.0)).h(px(12.0)).rounded(px(3.0)).bg(rgb(0x3a3f4a)).border_t_2().border_color(rgb(0x4a505c)))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.5))
                                .text_color(rgb(INK))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(SharedString::from(e.name.clone())),
                        ),
                );
            }
            scroll = scroll.child(g);
        }
        if !visual.is_empty() {
            scroll = scroll.child(self.justified(&visual, grid_w, cx));
        }
        if !audio.is_empty() {
            let mut list = div().flex().flex_col().gap(px(6.0));
            for (i, e) in audio.iter().take(200).enumerate() {
                let t = self.thumbs.get(&e.path, Size::Small);
                let e2 = (*e).clone();
                let sel = self.files.selected.as_ref() == Some(&e.path);
                let p = e.path.clone();
                list = list.child(
                    div()
                        .id(("fs-aud", i))
                        .h(px(58.0))
                        .px(px(12.0))
                        .rounded(px(10.0))
                        .bg(rgba(0xffffff06))
                        .border_1()
                        .border_color(if sel { accent } else { rgba(0xffffff0a).into() })
                        .flex()
                        .items_center()
                        .gap(px(14.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff0c)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                            if ev.click_count() >= 2 {
                                this.files_open(&e2, cx);
                            } else {
                                this.files.selected = Some(p.clone());
                                cx.notify();
                            }
                        }))
                        .child(
                            div()
                                .size(px(30.0))
                                .rounded(px(15.0))
                                .border_1()
                                .border_color(rgba(0xffffff24))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(10.0))
                                .text_color(rgb(INK))
                                .child("\u{25B6}"),
                        )
                        .child(
                            div()
                                .w(px(260.0))
                                .text_size(px(12.5))
                                .text_color(rgb(INK))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(SharedString::from(e.name.clone())),
                        )
                        .child(div().flex_1().h(px(36.0)).children(t.as_ref().map(|t| img(t.poster.clone()).size_full().object_fit(ObjectFit::Fill))))
                        .child(
                            div()
                                .w(px(48.0))
                                .flex()
                                .justify_end()
                                .text_size(px(12.0))
                                .text_color(rgb(DIM))
                                .child(t.and_then(|t| t.duration).map(media::clock).unwrap_or_default()),
                        ),
                );
            }
            scroll = scroll.child(div().flex().flex_col().gap(px(8.0)).child(section_head("Audio", audio.len())).child(list));
        }
        if !other.is_empty() {
            let mut list = div().flex().flex_col();
            for (i, e) in other.iter().take(400).enumerate() {
                let e2 = (*e).clone();
                let ext = e.path.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
                let icon = self.icon(&format!("ext:{ext}"));
                list = list.child(
                    div()
                        .id(("fs-oth", i))
                        .h(px(34.0))
                        .px(px(10.0))
                        .rounded(px(8.0))
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff0a)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                            if ev.click_count() >= 2 {
                                this.files_open(&e2, cx);
                            }
                        }))
                        .child(div().size(px(20.0)).children(icon.map(|i| img(ImageSource::Render(i)).size(px(20.0)))))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.5))
                                .text_color(rgb(INK))
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(SharedString::from(e.name.clone())),
                        )
                        .child(div().w(px(80.0)).flex().justify_end().text_size(px(12.0)).text_color(rgb(DIM)).child(media::human_size(e.size)))
                        .child(div().w(px(170.0)).flex().justify_end().text_size(px(12.0)).text_color(rgb(DIM)).child(pretty_time(e.modified))),
                );
            }
            scroll = scroll.child(div().flex().flex_col().gap(px(6.0)).child(section_head("Other files", other.len())).child(list));
        }

        div()
            .flex_1()
            .min_w(px(100.0))
            .h_full()
            .px(px(if compact { 12.0 } else { 18.0 }))
            .pt(px(6.0))
            .flex()
            .flex_col()
            .gap(px(if compact { 8.0 } else { 12.0 }))
            .child(header)
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(14.0))
                    .overflow_hidden()
                    .child(
                        div()
                            .text_size(px(if compact { 16.0 } else { 22.0 }))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(INK))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(title),
                    )
                    .when(!compact, |d| {
                        d.child(div().text_size(px(12.5)).text_color(rgb(DIM)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(sub))
                    }),
            )
            .child(chips)
            .child(scroll)
            .into_any_element()
    }

    /// Thumbnails keep their real shape; rows stretch to fill the width exactly.
    fn justified(&self, items: &[&Entry], grid_w: f32, cx: &mut Context<Self>) -> AnyElement {
        let accent: Hsla = rgb(ACCENT).into();
        let target = if grid_w > 1800.0 { 210.0 } else if grid_w < 420.0 { 120.0 } else { 170.0 };
        let aspects: Vec<f32> = items
            .iter()
            .map(|e| self.thumbs.get(&e.path, Size::Small).map(|t| t.aspect.clamp(0.4, 3.2)).unwrap_or(16.0 / 9.0))
            .collect();
        let mut rows: Vec<(Vec<usize>, f32)> = Vec::new();
        let mut cur: Vec<usize> = Vec::new();
        let mut sum = 0.0;
        for (i, a) in aspects.iter().enumerate().take(600) {
            cur.push(i);
            sum += a;
            let gaps = GAP * (cur.len() as f32 - 1.0);
            if sum * target + gaps >= grid_w {
                let h = (grid_w - gaps) / sum;
                rows.push((std::mem::take(&mut cur), h));
                sum = 0.0;
            }
        }
        if !cur.is_empty() {
            rows.push((cur, target));
        }

        let bounds = self.files.bounds.clone();
        let mut col = div().flex().flex_col().gap(px(GAP));
        for (row, h) in rows {
            let mut line = div().flex().gap(px(GAP));
            for i in row {
                let e = items[i];
                let w = (aspects[i] * h).floor();
                let thumb = self.thumbs.get(&e.path, Size::Small);
                let hovered = self.files.hover.as_ref().filter(|(p, _)| p == &e.path).map(|(_, f)| *f);
                let selected = self.files.selected.as_ref() == Some(&e.path);
                let inner: AnyElement = match (&thumb, hovered) {
                    (Some(t), Some(frame)) if t.strip.is_some() => {
                        crate::widgets::strip_frame(t.strip.clone().unwrap(), frame, w, h).into_any_element()
                    }
                    (Some(t), _) => img(t.poster.clone()).w(px(w)).h(px(h)).object_fit(ObjectFit::Cover).into_any_element(),
                    (None, _) => div().size_full().into_any_element(),
                };
                let (p_move, p_hover, p_click, b_rec) = (e.path.clone(), e.path.clone(), e.path.clone(), e.path.clone());
                let (bm, bp) = (bounds.clone(), bounds.clone());
                let e2 = e.clone();
                line = line.child(
                    div()
                        .id(SharedString::from(format!("fs-m-{}", e.path.to_string_lossy())))
                        .relative()
                        .w(px(w))
                        .h(px(h))
                        .rounded(px(8.0))
                        .overflow_hidden()
                        .bg(rgb(0x0a0b0e))
                        .cursor_pointer()
                        .child(inner)
                        // Record where this cell landed, for scrubbing.
                        .child(
                            canvas(
                                move |b, _, _| {
                                    bp.borrow_mut().insert(b_rec.clone(), b);
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        )
                        .when_some(thumb.as_ref().and_then(|t| t.duration), |d, dur| {
                            d.child(
                                div()
                                    .absolute()
                                    .right(px(8.0))
                                    .bottom(px(7.0))
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded(px(5.0))
                                    .bg(hsla(0.0, 0.0, 0.0, 0.55))
                                    .text_size(px(11.0))
                                    .text_color(rgb(INK))
                                    .child(media::clock(dur)),
                            )
                        })
                        .when(hovered.is_some() || selected, |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .bottom_0()
                                    .pl(px(10.0))
                                    .pr(px(58.0))
                                    .py(px(6.0))
                                    .bg(hsla(0.0, 0.0, 0.0, 0.5))
                                    .text_size(px(11.5))
                                    .text_color(rgb(INK))
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(SharedString::from(e.name.clone())),
                            )
                        })
                        .when(selected, |d| d.border_2().border_color(accent))
                        .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                            let Some(b) = bm.borrow().get(&p_move).copied() else { return };
                            let f = (f32::from(ev.position.x - b.origin.x) / f32::from(b.size.width)).clamp(0.0, 0.999);
                            let frame = (f * STRIP_FRAMES as f32) as u32;
                            if this.files.hover.as_ref() != Some(&(p_move.clone(), frame)) {
                                this.files.hover = Some((p_move.clone(), frame));
                                cx.notify();
                            }
                        }))
                        .on_hover(cx.listener(move |this, h: &bool, _, cx| {
                            if !*h && this.files.hover.as_ref().is_some_and(|(p, _)| p == &p_hover) {
                                this.files.hover = None;
                                cx.notify();
                            }
                        }))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                            if ev.click_count() >= 2 {
                                this.files_open(&e2, cx);
                                return;
                            }
                            this.files.selected = Some(p_click.clone());
                            // With no room for the detail pane, the Viewfinder shows it.
                            if !this.files_has_detail_room() {
                                this.show_in_viewfinder(p_click.clone(), cx);
                            }
                            cx.notify();
                        })),
                );
            }
            col = col.child(line);
        }
        col.into_any_element()
    }

    fn files_has_detail_room(&self) -> bool {
        self.tiles
            .iter()
            .find(|(_, t)| matches!(t.kind, crate::shell::Kind::Media))
            .and_then(|(id, _)| self.layout.rect(*id))
            .is_some_and(|r| r.w - 12.0 > 1150.0)
    }

    fn files_detail(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let accent: Hsla = rgb(ACCENT).into();
        let p = self.files.selected.clone()?;
        let e = media::entry_for(p.clone())?;
        let t = self.thumbs.get(&p, Size::Large).or_else(|| self.thumbs.get(&p, Size::Small));
        let pw = DETAIL_W - 32.0;
        let preview: AnyElement = match &t {
            Some(t) if e.kind != MediaKind::Audio => {
                let ph = (pw / t.aspect).min(pw * 1.25);
                let frame = self.files.hover.as_ref().filter(|(hp, _)| hp == &p).map(|(_, f)| *f);
                let inner: AnyElement = match (&t.strip, frame) {
                    (Some(s), Some(f)) => crate::widgets::strip_frame(s.clone(), f, pw, ph).into_any_element(),
                    _ => img(t.poster.clone()).w(px(pw)).h(px(ph)).object_fit(ObjectFit::Cover).into_any_element(),
                };
                // Clip: a cover-fit image paints past its own box otherwise.
                div().w(px(pw)).h(px(ph)).rounded(px(10.0)).overflow_hidden().child(inner).into_any_element()
            }
            Some(t) => img(t.poster.clone()).w(px(pw)).h(px(60.0)).object_fit(ObjectFit::Fill).into_any_element(),
            None => div().w(px(pw)).h(px(pw * 0.56)).rounded(px(10.0)).bg(rgb(0x0a0b0e)).into_any_element(),
        };
        let meta_row = |k: &'static str, v: String| {
            div()
                .flex()
                .gap(px(12.0))
                .text_size(px(12.5))
                .child(div().w(px(84.0)).text_color(rgb(DIM)).child(k))
                .child(div().flex_1().text_color(rgb(INK)).child(v))
        };
        let mut meta = div().flex().flex_col().gap(px(7.0));
        if let Some((w, h)) = t.as_ref().and_then(|t| t.dims) {
            meta = meta.child(meta_row("Resolution", format!("{w} \u{00D7} {h}")));
        }
        if let Some(d) = t.as_ref().and_then(|t| t.duration) {
            let fps = t.as_ref().and_then(|t| t.fps).map(|f| format!(" at {:.0} fps", f)).unwrap_or_default();
            meta = meta.child(meta_row("Length", format!("{}{fps}", media::clock(d))));
        }
        if let Some(c) = t.as_ref().and_then(|t| t.codec.clone()) {
            meta = meta.child(meta_row("Codec", c));
        }
        meta = meta.child(meta_row("Size", media::human_size(e.size))).child(meta_row("Modified", pretty_time(e.modified)));

        let action = |id: &'static str, label: &'static str, primary: bool| {
            div()
                .id(id)
                .h(px(32.0))
                .px(px(12.0))
                .rounded(px(9.0))
                .flex()
                .items_center()
                .text_size(px(12.5))
                .when(primary, |d| d.bg(accent).text_color(rgb(0x0f1115)).font_weight(FontWeight::SEMIBOLD))
                .when(!primary, |d| d.bg(rgba(0xffffff0e)).text_color(rgb(INK)).hover(|s| s.bg(rgba(0xffffff18))))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(label)
        };
        let (p1, p2, p3, p4) = (p.clone(), p.clone(), p.clone(), p.clone());
        let actions = div()
            .flex()
            .flex_wrap()
            .gap(px(6.0))
            .child(action("fd-open", "Open", true).on_click(move |_, _, _| {
                crate::winmgr::launch(&p1.to_string_lossy());
            }))
            .child(action("fd-vf", "Viewfinder", false).on_click(cx.listener(move |this, _, _, cx| this.show_in_viewfinder(p2.clone(), cx))))
            .child(action("fd-show", "Show in Explorer", false).on_click(move |_, _, _| {
                crate::winmgr::launch_args("explorer.exe", &format!("/select,\"{}\"", p3.to_string_lossy()));
            }))
            .child(action("fd-copy", "Copy path", false).on_click(cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(p4.to_string_lossy().to_string()));
                this.show_toast("Path copied", cx);
            })));

        Some(
            div()
                .id("files-detail")
                .w(px(DETAIL_W))
                .h_full()
                .overflow_y_scroll()
                .border_l_1()
                .border_color(rgba(0xffffff0c))
                .p(px(16.0))
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(preview)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(div().text_size(px(15.5)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(INK)).child(SharedString::from(e.name.clone())))
                        .child(div().text_size(px(12.0)).text_color(rgb(DIM)).child(location(&p))),
                )
                .child(meta)
                .child(actions)
                .into_any_element(),
        )
    }
}

fn section_head(t: &'static str, n: usize) -> Div {
    div()
        .flex()
        .items_baseline()
        .gap(px(8.0))
        .child(div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(INK)).child(t))
        .child(div().text_size(px(12.0)).text_color(rgb(DIM)).child(format!("{n} items")))
}
