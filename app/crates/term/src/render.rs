//! Terminal rendering.
//!
//! [`TerminalRenderer`] paints an alacritty grid with GPUI:
//!
//! - **Text** goes out as runs of same-styled cells, shaped once per run and pinned to the cell
//!   grid (`force_width`), so a full screen costs a few dozen shaping lookups instead of one per
//!   character.
//! - **Box drawing, block elements and braille** (U+2500 to U+259F, U+2800 to U+28FF) are drawn as
//!   pixel-snapped rectangles, so borders, progress bars and graphs join without seams whatever
//!   the font or line height.
//! - **Backgrounds** are merged per row and snapped to device pixels (no hairlines between rows).
//! - **Attributes**: bold, italic, dim, inverse, hidden, strikethrough, underline (single, double,
//!   curly, dotted, dashed, with its own color), wide characters, combining marks.
//! - **Cursor**: block (text shows through), beam, underline, hollow when unfocused.
//! - **Scrollback marker**: a thin thumb on the right edge while scrolled back.

use crate::colors::ColorPalette;
use crate::event::GpuiEventProxy;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point as AlacPoint};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::Term;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor};
use gpui::{
    App, BorderStyle, Bounds, Corners, Edges, Font, FontFeatures, FontStyle, FontWeight, Hsla, Pixels, Point,
    SharedString, Size, StrikethroughStyle, TextRun, UnderlineStyle, Window, px, quad, transparent_black,
};

/// Background rectangle to paint: a span of cells on one row.
#[derive(Debug, Clone, PartialEq)]
pub struct BackgroundRect {
    pub start_col: usize,
    /// Exclusive.
    pub end_col: usize,
    pub row: usize,
    pub color: Hsla,
}

/// How a run of cells is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Style {
    fg: Hsla,
    bold: bool,
    italic: bool,
    /// 0 none, 1 single, 2 double, 3 curly, 4 dotted or dashed.
    underline: u8,
    underline_color: Hsla,
    strike: bool,
}

/// Same-styled neighboring cells, shaped as one line.
#[derive(Debug, Clone)]
struct Run {
    col: usize,
    text: String,
    style: Style,
    /// Cells are pinned to the grid. Off for wide characters and cells with combining marks.
    grid: bool,
}

/// A cell drawn with rectangles instead of a glyph.
#[derive(Debug, Clone, Copy)]
struct Drawn {
    col: usize,
    ch: char,
    fg: Hsla,
}

/// Terminal renderer: font settings, cell size and palette.
#[derive(Clone)]
pub struct TerminalRenderer {
    /// Font family name (e.g. "Cascadia Mono").
    pub font_family: String,
    /// Font size in pixels.
    pub font_size: Pixels,
    /// Width of a character cell.
    pub cell_width: Pixels,
    /// Height of a character cell (the line height).
    pub cell_height: Pixels,
    /// Line height as a multiple of the font's ascent + descent.
    pub line_height_multiplier: f32,
    /// Palette for resolving terminal colors.
    pub palette: ColorPalette,
    /// Whether the owning view has keyboard focus (hollow cursor when false).
    pub focused: bool,
    /// Leave the default background unpainted, so whatever is behind the terminal shows.
    pub clear: bool,
}

impl TerminalRenderer {
    /// Creates a renderer. Cell dimensions are estimates until [`measure_cell`](Self::measure_cell) runs.
    ///
    /// ```
    /// use gpui::px;
    /// use hg_term::render::TerminalRenderer;
    /// use hg_term::ColorPalette;
    ///
    /// let renderer = TerminalRenderer::new("Cascadia Mono".to_string(), px(14.0), 1.2, ColorPalette::default());
    /// assert_eq!(renderer.font_size, px(14.0));
    /// ```
    pub fn new(font_family: String, font_size: Pixels, line_height_multiplier: f32, palette: ColorPalette) -> Self {
        Self {
            font_family,
            font_size,
            cell_width: font_size * 0.6,
            cell_height: font_size * 1.4,
            line_height_multiplier,
            palette,
            focused: true,
            clear: false,
        }
    }

    fn font(&self, bold: bool, italic: bool) -> Font {
        Font {
            family: self.font_family.clone().into(),
            // Programming ligatures would merge cells; a terminal grid wants one glyph per cell.
            features: FontFeatures::disable_ligatures(),
            fallbacks: None,
            weight: if bold { FontWeight::BOLD } else { FontWeight::NORMAL },
            style: if italic { FontStyle::Italic } else { FontStyle::Normal },
        }
    }

    /// Measure the cell from the font ("M" advance, ascent + descent times the multiplier).
    pub fn measure_cell(&mut self, window: &mut Window) {
        let run = TextRun {
            len: 1,
            font: self.font(false, false),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = window.text_system().shape_line("M".into(), self.font_size, &[run], None);
        if shaped.width > px(0.0) {
            self.cell_width = shaped.width;
        }
        let line_height = shaped.ascent + shaped.descent;
        if line_height > px(0.0) {
            self.cell_height = line_height * self.line_height_multiplier;
        }
    }

    /// Merge neighboring background rects of one color.
    fn merge_backgrounds(&self, rects: Vec<BackgroundRect>) -> Vec<BackgroundRect> {
        let mut merged: Vec<BackgroundRect> = Vec::with_capacity(rects.len());
        for rect in rects {
            match merged.last_mut() {
                Some(last) if last.row == rect.row && last.color == rect.color && last.end_col == rect.start_col => {
                    last.end_col = rect.end_col;
                }
                _ => merged.push(rect),
            }
        }
        merged
    }

    /// Resolve one cell to (foreground, background), applying inverse, dim and hidden.
    fn cell_colors(&self, cell: &Cell, colors: &Colors) -> (Hsla, Hsla) {
        let mut fg = self.palette.resolve(cell.fg, colors);
        let mut bg = self.palette.resolve(cell.bg, colors);
        if cell.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if cell.flags.intersects(Flags::DIM | Flags::DIM_BOLD) {
            fg.a *= 0.62;
        }
        if cell.flags.contains(Flags::HIDDEN) {
            fg = bg;
        }
        (fg, bg)
    }

    /// Split one row into background rects, text runs and rectangle-drawn cells.
    fn layout_row<'a>(
        &self,
        row: usize,
        cells: impl Iterator<Item = (usize, &'a Cell)>,
        colors: &Colors,
        default_bg: Hsla,
    ) -> (Vec<BackgroundRect>, Vec<Run>, Vec<Drawn>) {
        let mut backgrounds = Vec::new();
        let mut runs: Vec<Run> = Vec::new();
        let mut drawn = Vec::new();
        // The run being extended, and the column right after it.
        let mut open: Option<(Run, usize)> = None;
        let close = |open: &mut Option<(Run, usize)>, runs: &mut Vec<Run>| {
            if let Some((mut run, _)) = open.take() {
                // Blank tails cost shaping for nothing, unless they carry a line.
                if run.style.underline == 0 && !run.style.strike {
                    let kept = run.text.trim_end_matches(' ').len();
                    run.text.truncate(kept);
                }
                if !run.text.is_empty() {
                    runs.push(run);
                }
            }
        };

        for (col, cell) in cells {
            let flags = cell.flags;
            if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let (fg, bg) = self.cell_colors(cell, colors);
            let wide = flags.contains(Flags::WIDE_CHAR);
            if bg != default_bg {
                backgrounds.push(BackgroundRect { start_col: col, end_col: col + 1 + wide as usize, row, color: bg });
            }

            let ch = if cell.c == '\0' || cell.c == '\t' { ' ' } else { cell.c };
            let underline = if flags.contains(Flags::UNDERCURL) {
                3
            } else if flags.contains(Flags::DOUBLE_UNDERLINE) {
                2
            } else if flags.intersects(Flags::DOTTED_UNDERLINE | Flags::DASHED_UNDERLINE) {
                4
            } else if flags.contains(Flags::UNDERLINE) {
                1
            } else {
                0
            };
            let style = Style {
                fg,
                bold: flags.intersects(Flags::BOLD | Flags::DIM_BOLD),
                italic: flags.contains(Flags::ITALIC),
                underline,
                underline_color: cell.underline_color().map(|c| self.palette.resolve(c, colors)).unwrap_or(fg),
                strike: flags.contains(Flags::STRIKEOUT),
            };
            let plain = underline == 0 && !style.strike;

            if plain && is_drawn(ch) {
                close(&mut open, &mut runs);
                drawn.push(Drawn { col, ch, fg });
                continue;
            }
            if ch == ' ' && plain {
                // Nothing to paint. A space inside a run stays (keeps the run in one piece).
                if let Some((run, next)) = open.as_mut() {
                    if *next == col && run.grid {
                        run.text.push(' ');
                        *next = col + 1;
                    }
                }
                continue;
            }

            let marks = cell.zerowidth();
            let on_grid = !wide && marks.is_none();
            if on_grid {
                if let Some((run, next)) = open.as_mut() {
                    if *next == col && run.grid && run.style == style {
                        run.text.push(ch);
                        *next = col + 1;
                        continue;
                    }
                }
            }
            close(&mut open, &mut runs);
            let mut text = String::new();
            text.push(ch);
            if let Some(marks) = marks {
                text.extend(marks.iter());
            }
            let run = Run { col, text, style, grid: on_grid };
            if on_grid {
                open = Some((run, col + 1));
            } else {
                runs.push(run);
            }
        }
        close(&mut open, &mut runs);
        (self.merge_backgrounds(backgrounds), runs, drawn)
    }

    fn paint_run(&self, run: &Run, origin: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let s = &run.style;
        let underline = (s.underline != 0).then(|| UnderlineStyle {
            thickness: px(if s.underline == 2 { 2.0 } else { 1.0 }),
            color: Some(s.underline_color),
            wavy: s.underline == 3,
        });
        let strikethrough = s.strike.then(|| StrikethroughStyle { thickness: px(1.0), color: Some(s.fg) });
        let text_run = TextRun {
            len: run.text.len(),
            font: self.font(s.bold, s.italic),
            color: s.fg,
            background_color: None,
            underline,
            strikethrough,
        };
        let force = run.grid.then_some(self.cell_width);
        let text: SharedString = run.text.clone().into();
        let shaped = window.text_system().shape_line(text, self.font_size, &[text_run], force);
        let _ = shaped.paint(origin, self.cell_height, window, cx);
    }

    /// Paint the terminal: background, cells, selection, cursor, scrollback marker.
    pub fn paint(
        &self,
        bounds: Bounds<Pixels>,
        padding: Edges<Pixels>,
        term: &Term<GpuiEventProxy>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let grid = term.grid();
        let num_lines = grid.screen_lines();
        let num_cols = grid.columns();
        let colors = term.colors();
        let scale = window.scale_factor().max(0.5);

        let default_bg = self.palette.resolve(Color::Named(NamedColor::Background), colors);
        if !self.clear {
            window.paint_quad(fill(bounds, default_bg));
        }

        let origin = Point { x: bounds.origin.x + padding.left, y: bounds.origin.y + padding.top };
        let (ox, oy): (f32, f32) = (origin.x.into(), origin.y.into());
        let (cw, ch): (f32, f32) = (self.cell_width.into(), self.cell_height.into());
        // Cell edges in device pixels, so neighbors share an exact edge.
        let col_dev = |c: usize| ((ox + cw * c as f32) * scale).round() as i32;
        let row_dev = |r: usize| ((oy + ch * r as f32) * scale).round() as i32;
        let dev_rect = |x0: i32, y0: i32, x1: i32, y1: i32| Bounds {
            origin: Point { x: px(x0 as f32 / scale), y: px(y0 as f32 / scale) },
            size: Size { width: px((x1 - x0) as f32 / scale), height: px((y1 - y0) as f32 / scale) },
        };
        let font_dev = f32::from(self.font_size) * scale;

        let display_offset = grid.display_offset() as i32;
        let selection = term.selection.as_ref().and_then(|s| s.to_range(term));
        let sel_color = Hsla { h: 0.64, s: 0.9, l: 0.72, a: 0.30 };

        for line_idx in 0..num_lines {
            let line = Line(line_idx as i32 - display_offset);
            let row = &grid[line];
            let cells = (0..num_cols).map(|c| (c, &row[Column(c)]));
            let (backgrounds, runs, drawn) = self.layout_row(line_idx, cells, colors, default_bg);
            let (y0, y1) = (row_dev(line_idx), row_dev(line_idx + 1));

            for bg in &backgrounds {
                window.paint_quad(fill(dev_rect(col_dev(bg.start_col), y0, col_dev(bg.end_col), y1), bg.color));
            }

            if let Some(range) = &selection {
                let mut start: Option<usize> = None;
                for col_idx in 0..=num_cols {
                    let inside = col_idx < num_cols && range.contains(AlacPoint::new(line, Column(col_idx)));
                    match (inside, start) {
                        (true, None) => start = Some(col_idx),
                        (false, Some(s)) => {
                            window.paint_quad(fill(dev_rect(col_dev(s), y0, col_dev(col_idx), y1), sel_color));
                            start = None;
                        }
                        _ => {}
                    }
                }
            }

            for d in &drawn {
                let cell = [col_dev(d.col), y0, col_dev(d.col + 1), y1];
                draw_cell(d.ch, cell, d.fg, font_dev, scale, window);
            }

            let y = origin.y + self.cell_height * (line_idx as f32);
            for run in &runs {
                let x = origin.x + self.cell_width * (run.col as f32);
                self.paint_run(run, Point { x, y }, window, cx);
            }
        }

        self.paint_cursor(term, origin, default_bg, window, cx);

        // Scrollback marker: where the view sits in the history.
        if display_offset > 0 {
            let history = grid.history_size() as f32;
            let total = history + num_lines as f32;
            let track: f32 = (bounds.size.height - padding.top - padding.bottom).into();
            if total > 0.0 && track > 24.0 {
                let h = (track * num_lines as f32 / total).max(24.0);
                let top = (track - h) * (1.0 - display_offset as f32 / history.max(1.0));
                let x = bounds.origin.x + bounds.size.width - px(7.0);
                let thumb = Bounds { origin: Point { x, y: origin.y + px(top) }, size: Size { width: px(3.0), height: px(h) } };
                let mut color = self.palette.resolve(Color::Named(NamedColor::Foreground), colors);
                color.a = 0.35;
                window.paint_quad(quad(thumb, px(1.5), color, Edges::default(), transparent_black(), BorderStyle::default()));
            }
        }
    }

    fn paint_cursor(
        &self,
        term: &Term<GpuiEventProxy>,
        origin: Point<Pixels>,
        default_bg: Hsla,
        window: &mut Window,
        cx: &mut App,
    ) {
        let content = term.renderable_content();
        let cursor = content.cursor;
        if cursor.shape == CursorShape::Hidden {
            return;
        }
        // Viewport row: the cursor scrolls away with the text it sits in.
        let row = cursor.point.line.0 + content.display_offset as i32;
        if row < 0 || row >= term.screen_lines() as i32 {
            return;
        }
        let grid = term.grid();
        let cell = &grid[cursor.point];
        let wide = cell.flags.contains(Flags::WIDE_CHAR);
        let colors = term.colors();
        let color = self.palette.resolve(Color::Named(NamedColor::Cursor), colors);
        let x = origin.x + self.cell_width * (cursor.point.column.0 as f32);
        let y = origin.y + self.cell_height * (row as f32);
        let width = self.cell_width * if wide { 2.0 } else { 1.0 };
        let cell_bounds = Bounds { origin: Point { x, y }, size: Size { width, height: self.cell_height } };

        if !self.focused || cursor.shape == CursorShape::HollowBlock {
            window.paint_quad(quad(cell_bounds, px(1.0), transparent_black(), Edges::all(px(1.0)), color, BorderStyle::default()));
            return;
        }
        match cursor.shape {
            CursorShape::Beam => {
                let b = Bounds { origin: cell_bounds.origin, size: Size { width: px(2.0), height: self.cell_height } };
                window.paint_quad(fill(b, color));
            }
            CursorShape::Underline => {
                let b = Bounds {
                    origin: Point { x, y: y + self.cell_height - px(2.0) },
                    size: Size { width, height: px(2.0) },
                };
                window.paint_quad(fill(b, color));
            }
            _ => {
                window.paint_quad(quad(cell_bounds, px(1.0), color, Edges::default(), transparent_black(), BorderStyle::default()));
                // The character under a block cursor shows through in the background color.
                let ch = cell.c;
                if ch != ' ' && ch != '\0' && !cell.flags.contains(Flags::HIDDEN) {
                    let mut text = String::new();
                    text.push(ch);
                    if let Some(marks) = cell.zerowidth() {
                        text.extend(marks.iter());
                    }
                    let style = Style {
                        fg: default_bg,
                        bold: cell.flags.intersects(Flags::BOLD | Flags::DIM_BOLD),
                        italic: cell.flags.contains(Flags::ITALIC),
                        underline: 0,
                        underline_color: default_bg,
                        strike: false,
                    };
                    let run = Run { col: cursor.point.column.0, text, style, grid: false };
                    self.paint_run(&run, Point { x, y }, window, cx);
                }
            }
        }
    }
}

fn fill(bounds: Bounds<Pixels>, color: Hsla) -> gpui::PaintQuad {
    quad(bounds, px(0.0), color, Edges::default(), transparent_black(), BorderStyle::default())
}

/// Characters painted as rectangles instead of glyphs.
fn is_drawn(ch: char) -> bool {
    match ch as u32 {
        0x2500..=0x259F => box_arms(ch).is_some() || matches!(ch as u32, 0x256D..=0x2570 | 0x2580..=0x259F),
        0x2800..=0x28FF => true,
        _ => false,
    }
}

/// Arm weights `[left, right, up, down]` of a box-drawing character: 0 none, 1 light, 2 heavy,
/// 3 double. `None` for characters left to the font (diagonals, mixed single/double joints).
fn box_arms(ch: char) -> Option<[u8; 4]> {
    let c = ch as u32;
    // Rows of four characters: a corner or joint in its light/heavy variants.
    let quad4 = |base: u32, f: fn(u8, u8) -> [u8; 4]| {
        let i = c - base;
        // Order within a row: (v light, h light), (v light, h heavy), (v heavy, h light), (v heavy, h heavy).
        f(if i & 2 != 0 { 2 } else { 1 }, if i & 1 != 0 { 2 } else { 1 })
    };
    Some(match c {
        0x2500 | 0x2504 | 0x2508 | 0x254C => [1, 1, 0, 0],
        0x2501 | 0x2505 | 0x2509 | 0x254D => [2, 2, 0, 0],
        0x2502 | 0x2506 | 0x250A | 0x254E => [0, 0, 1, 1],
        0x2503 | 0x2507 | 0x250B | 0x254F => [0, 0, 2, 2],
        0x250C..=0x250F => quad4(0x250C, |v, h| [0, h, 0, v]),
        0x2510..=0x2513 => quad4(0x2510, |v, h| [h, 0, 0, v]),
        0x2514..=0x2517 => quad4(0x2514, |v, h| [0, h, v, 0]),
        0x2518..=0x251B => quad4(0x2518, |v, h| [h, 0, v, 0]),
        // Tees and crosses: [left, right, up, down].
        0x251C => [0, 1, 1, 1],
        0x251D => [0, 2, 1, 1],
        0x251E => [0, 1, 2, 1],
        0x251F => [0, 1, 1, 2],
        0x2520 => [0, 1, 2, 2],
        0x2521 => [0, 2, 2, 1],
        0x2522 => [0, 2, 1, 2],
        0x2523 => [0, 2, 2, 2],
        0x2524 => [1, 0, 1, 1],
        0x2525 => [2, 0, 1, 1],
        0x2526 => [1, 0, 2, 1],
        0x2527 => [1, 0, 1, 2],
        0x2528 => [1, 0, 2, 2],
        0x2529 => [2, 0, 2, 1],
        0x252A => [2, 0, 1, 2],
        0x252B => [2, 0, 2, 2],
        0x252C => [1, 1, 0, 1],
        0x252D => [2, 1, 0, 1],
        0x252E => [1, 2, 0, 1],
        0x252F => [2, 2, 0, 1],
        0x2530 => [1, 1, 0, 2],
        0x2531 => [2, 1, 0, 2],
        0x2532 => [1, 2, 0, 2],
        0x2533 => [2, 2, 0, 2],
        0x2534 => [1, 1, 1, 0],
        0x2535 => [2, 1, 1, 0],
        0x2536 => [1, 2, 1, 0],
        0x2537 => [2, 2, 1, 0],
        0x2538 => [1, 1, 2, 0],
        0x2539 => [2, 1, 2, 0],
        0x253A => [1, 2, 2, 0],
        0x253B => [2, 2, 2, 0],
        0x253C => [1, 1, 1, 1],
        0x253D => [2, 1, 1, 1],
        0x253E => [1, 2, 1, 1],
        0x253F => [2, 2, 1, 1],
        0x2540 => [1, 1, 2, 1],
        0x2541 => [1, 1, 1, 2],
        0x2542 => [1, 1, 2, 2],
        0x2543 => [2, 1, 2, 1],
        0x2544 => [1, 2, 2, 1],
        0x2545 => [2, 1, 1, 2],
        0x2546 => [1, 2, 1, 2],
        0x2547 => [2, 2, 2, 1],
        0x2548 => [2, 2, 1, 2],
        0x2549 => [2, 1, 2, 2],
        0x254A => [1, 2, 2, 2],
        0x254B => [2, 2, 2, 2],
        // Pure double lines.
        0x2550 => [3, 3, 0, 0],
        0x2551 => [0, 0, 3, 3],
        0x2554 => [0, 3, 0, 3],
        0x2557 => [3, 0, 0, 3],
        0x255A => [0, 3, 3, 0],
        0x255D => [3, 0, 3, 0],
        0x2560 => [0, 3, 3, 3],
        0x2563 => [3, 0, 3, 3],
        0x2566 => [3, 3, 0, 3],
        0x2569 => [3, 3, 3, 0],
        0x256C => [3, 3, 3, 3],
        // Half lines.
        0x2574 => [1, 0, 0, 0],
        0x2575 => [0, 0, 1, 0],
        0x2576 => [0, 1, 0, 0],
        0x2577 => [0, 0, 0, 1],
        0x2578 => [2, 0, 0, 0],
        0x2579 => [0, 0, 2, 0],
        0x257A => [0, 2, 0, 0],
        0x257B => [0, 0, 0, 2],
        0x257C => [1, 2, 0, 0],
        0x257D => [0, 0, 1, 2],
        0x257E => [2, 1, 0, 0],
        0x257F => [0, 0, 2, 1],
        _ => return None,
    })
}

/// Rectangles (device pixels, `[x0, y0, x1, y1]`) for a box-drawing character with the given arms
/// in a cell, with light stroke `t`.
fn box_rects(arms: [u8; 4], cell: [i32; 4], t: i32) -> Vec<[i32; 4]> {
    let [x0, y0, x1, y1] = cell;
    let [l, r, u, d] = arms;
    let mut out = Vec::with_capacity(6);
    // Start of a centered band `w` wide between `a` and `b`.
    let mid = |a: i32, b: i32, w: i32| (a + b - w).div_euclid(2);

    if arms.contains(&3) {
        // Double lines: two strokes `t` wide in a band `3t` wide, joined along the outside and
        // the inside of every corner.
        let (bx, by) = (mid(x0, x1, 3 * t), mid(y0, y1, 3 * t));
        let (l, r, u, d) = (l != 0, r != 0, u != 0, d != 0);
        let mut h_stroke = |y: i32, crossing: bool| {
            if !(l || r) {
                return;
            }
            if crossing {
                if l {
                    out.push([x0, y, bx + t, y + t]);
                }
                if r {
                    out.push([bx + 2 * t, y, x1, y + t]);
                }
            } else {
                out.push([if l { x0 } else { bx }, y, if r { x1 } else { bx + 3 * t }, y + t]);
            }
        };
        h_stroke(by, u);
        h_stroke(by + 2 * t, d);
        let mut v_stroke = |x: i32, crossing: bool| {
            if !(u || d) {
                return;
            }
            if crossing {
                if u {
                    out.push([x, y0, x + t, by + t]);
                }
                if d {
                    out.push([x, by + 2 * t, x + t, y1]);
                }
            } else {
                out.push([x, if u { y0 } else { by }, x + t, if d { y1 } else { by + 3 * t }]);
            }
        };
        v_stroke(bx, l);
        v_stroke(bx + 2 * t, r);
        return out;
    }

    let w = |weight: u8| if weight == 2 { 2 * t } else { t };
    // Each arm runs from its edge through the center, far enough to square off the joint.
    let reach_h = w(u.max(d)) * (u.max(d) != 0) as i32;
    let reach_v = w(l.max(r)) * (l.max(r) != 0) as i32;
    let (cx0, cy0) = (mid(x0, x1, reach_h), mid(y0, y1, reach_v));
    let (cx_mid, cy_mid) = ((x0 + x1).div_euclid(2), (y0 + y1).div_euclid(2));
    if l != 0 {
        let y = mid(y0, y1, w(l));
        out.push([x0, y, if reach_h > 0 { cx0 + reach_h } else { cx_mid }, y + w(l)]);
    }
    if r != 0 {
        let y = mid(y0, y1, w(r));
        out.push([if reach_h > 0 { cx0 } else { cx_mid }, y, x1, y + w(r)]);
    }
    if u != 0 {
        let x = mid(x0, x1, w(u));
        out.push([x, y0, x + w(u), if reach_v > 0 { cy0 + reach_v } else { cy_mid }]);
    }
    if d != 0 {
        let x = mid(x0, x1, w(d));
        out.push([x, if reach_v > 0 { cy0 } else { cy_mid }, x + w(d), y1]);
    }
    out
}

/// Rectangles and their opacity for a block element (U+2580 to U+259F).
fn block_rects(ch: char, cell: [i32; 4]) -> (Vec<[i32; 4]>, f32) {
    let [x0, y0, x1, y1] = cell;
    let (w, h) = (x1 - x0, y1 - y0);
    let xm = x0 + w / 2;
    let ym = y0 + h / 2;
    let eighth_x = |n: i32| x0 + (w * n + 4) / 8;
    let eighth_y = |n: i32| y0 + (h * n + 4) / 8;
    let (ul, ur, ll, lr) = ([x0, y0, xm, ym], [xm, y0, x1, ym], [x0, ym, xm, y1], [xm, ym, x1, y1]);
    let c = ch as u32;
    let rects = match c {
        0x2580 => vec![[x0, y0, x1, ym]],
        0x2581..=0x2588 => vec![[x0, eighth_y(8 - (c - 0x2580) as i32), x1, y1]],
        0x2589..=0x258F => vec![[x0, y0, eighth_x(8 - (c - 0x2588) as i32), y1]],
        0x2590 => vec![[xm, y0, x1, y1]],
        0x2591..=0x2593 => vec![cell],
        0x2594 => vec![[x0, y0, x1, eighth_y(1)]],
        0x2595 => vec![[eighth_x(7), y0, x1, y1]],
        0x2596 => vec![ll],
        0x2597 => vec![lr],
        0x2598 => vec![ul],
        0x2599 => vec![ul, ll, lr],
        0x259A => vec![ul, lr],
        0x259B => vec![ul, ur, ll],
        0x259C => vec![ul, ur, lr],
        0x259D => vec![ur],
        0x259E => vec![ur, ll],
        0x259F => vec![ur, ll, lr],
        _ => vec![],
    };
    let alpha = match c {
        0x2591 => 0.25,
        0x2592 => 0.5,
        0x2593 => 0.75,
        _ => 1.0,
    };
    (rects, alpha)
}

/// Dots of a braille character as rectangles.
fn braille_rects(ch: char, cell: [i32; 4]) -> Vec<[i32; 4]> {
    let [x0, y0, x1, y1] = cell;
    let bits = ch as u32 - 0x2800;
    let (w, h) = ((x1 - x0) as f32, (y1 - y0) as f32);
    let dot = ((w / 4.0).round() as i32).max(1);
    // Bit to (column, row) in the 2 by 4 dot grid.
    const AT: [(i32, i32); 8] = [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2), (0, 3), (1, 3)];
    let mut out = Vec::new();
    for (i, (cx, cy)) in AT.iter().enumerate() {
        if bits & (1 << i) != 0 {
            let x = x0 + (w * (0.25 + 0.5 * *cx as f32)).round() as i32 - dot / 2;
            let y = y0 + (h * (0.125 + 0.25 * *cy as f32)).round() as i32 - dot / 2;
            out.push([x, y, x + dot, y + dot]);
        }
    }
    out
}

/// Paint one rectangle-drawn character into its cell (device pixels).
fn draw_cell(ch: char, cell: [i32; 4], fg: Hsla, font_dev: f32, scale: f32, window: &mut Window) {
    let to_bounds = |r: [i32; 4]| Bounds {
        origin: Point { x: px(r[0] as f32 / scale), y: px(r[1] as f32 / scale) },
        size: Size { width: px((r[2] - r[0]) as f32 / scale), height: px((r[3] - r[1]) as f32 / scale) },
    };
    let t = ((font_dev / 11.0).round() as i32).max(1);
    let c = ch as u32;
    let [x0, y0, x1, y1] = cell;

    if (0x256D..=0x2570).contains(&c) {
        // Rounded corners: a quarter of a rounded outline, drawn as two borders of one quad.
        let vx = (x0 + x1 - t).div_euclid(2);
        let vy = (y0 + y1 - t).div_euclid(2);
        let radius = px(((x1 - x0).min(y1 - y0) as f32 / 2.0) / scale);
        let tp = px(t as f32 / scale);
        let zero = px(0.0);
        let (rect, radii, borders) = match c {
            // Down and right.
            0x256D => (
                [vx, vy, x1, y1],
                Corners { top_left: radius, top_right: zero, bottom_right: zero, bottom_left: zero },
                Edges { top: tp, left: tp, right: zero, bottom: zero },
            ),
            // Down and left.
            0x256E => (
                [x0, vy, vx + t, y1],
                Corners { top_left: zero, top_right: radius, bottom_right: zero, bottom_left: zero },
                Edges { top: tp, right: tp, left: zero, bottom: zero },
            ),
            // Up and left.
            0x256F => (
                [x0, y0, vx + t, vy + t],
                Corners { top_left: zero, top_right: zero, bottom_right: radius, bottom_left: zero },
                Edges { bottom: tp, right: tp, left: zero, top: zero },
            ),
            // Up and right.
            _ => (
                [vx, y0, x1, vy + t],
                Corners { top_left: zero, top_right: zero, bottom_right: zero, bottom_left: radius },
                Edges { bottom: tp, left: tp, right: zero, top: zero },
            ),
        };
        window.paint_quad(quad(to_bounds(rect), radii, transparent_black(), borders, fg, BorderStyle::default()));
        return;
    }

    let (rects, alpha) = if (0x2800..=0x28FF).contains(&c) {
        (braille_rects(ch, cell), 1.0)
    } else if (0x2580..=0x259F).contains(&c) {
        block_rects(ch, cell)
    } else if let Some(arms) = box_arms(ch) {
        (box_rects(arms, cell, t), 1.0)
    } else {
        return;
    };
    let mut color = fg;
    color.a *= alpha;
    for r in rects {
        if r[2] > r[0] && r[3] > r[1] {
            window.paint_quad(fill(to_bounds(r), color));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BackgroundRect, TerminalRenderer, block_rects, box_arms, box_rects, braille_rects, is_drawn};
    use crate::colors::ColorPalette;
    use gpui::{Hsla, px};

    fn renderer() -> TerminalRenderer {
        TerminalRenderer::new("monospace".to_string(), px(14.0), 1.2, ColorPalette::default())
    }

    #[test]
    fn renderer_creation() {
        let r = renderer();
        assert_eq!(r.font_size, px(14.0));
        assert_eq!(r.line_height_multiplier, 1.2);
    }

    #[test]
    fn merges_neighboring_backgrounds() {
        let black = Hsla::black();
        let rect = |start_col, end_col, row| BackgroundRect { start_col, end_col, row, color: black };
        let merged = renderer().merge_backgrounds(vec![rect(0, 5, 0), rect(5, 10, 0), rect(12, 14, 0), rect(0, 3, 1)]);
        assert_eq!(merged, vec![rect(0, 10, 0), rect(12, 14, 0), rect(0, 3, 1)]);
    }

    #[test]
    fn drawn_ranges() {
        for ch in ['─', '│', '┌', '┼', '═', '╬', '╭', '╯', '█', '▄', '░', '▟', '⣿', '⠁'] {
            assert!(is_drawn(ch), "{ch} should be drawn");
        }
        // Diagonals and mixed single/double joints stay with the font.
        for ch in ['╱', '╳', '╒', 'a', '→'] {
            assert!(!is_drawn(ch), "{ch} should come from the font");
        }
    }

    #[test]
    fn corner_rows_decode() {
        assert_eq!(box_arms('┌'), Some([0, 1, 0, 1]));
        assert_eq!(box_arms('┍'), Some([0, 2, 0, 1]));
        assert_eq!(box_arms('┎'), Some([0, 1, 0, 2]));
        assert_eq!(box_arms('┏'), Some([0, 2, 0, 2]));
        assert_eq!(box_arms('┘'), Some([1, 0, 1, 0]));
        assert_eq!(box_arms('┛'), Some([2, 0, 2, 0]));
    }

    /// Covered device pixels of a set of rectangles, as a set.
    fn pixels(rects: &[[i32; 4]]) -> std::collections::BTreeSet<(i32, i32)> {
        let mut s = std::collections::BTreeSet::new();
        for r in rects {
            for x in r[0]..r[2] {
                for y in r[1]..r[3] {
                    s.insert((x, y));
                }
            }
        }
        s
    }

    #[test]
    fn lines_meet_cell_edges() {
        let cell = [0, 0, 10, 20];
        // Horizontal line touches both side edges on the same rows a neighbor would.
        let h = pixels(&box_rects(box_arms('─').unwrap(), cell, 2));
        assert!(h.contains(&(0, 9)) && h.contains(&(9, 9)) && h.contains(&(0, 10)));
        assert!(!h.contains(&(0, 8)) && !h.contains(&(0, 11)));
        // Vertical line touches top and bottom.
        let v = pixels(&box_rects(box_arms('│').unwrap(), cell, 2));
        assert!(v.contains(&(4, 0)) && v.contains(&(5, 19)));
        // A corner covers the joint and leaves the outside quadrant empty.
        let c = pixels(&box_rects(box_arms('┌').unwrap(), cell, 2));
        assert!(c.contains(&(4, 9)) && c.contains(&(9, 9)) && c.contains(&(4, 19)));
        assert!(!c.contains(&(0, 9)) && !c.contains(&(4, 0)));
        // A half line stops at the center.
        let half = pixels(&box_rects(box_arms('╴').unwrap(), cell, 2));
        assert!(half.contains(&(0, 9)) && !half.contains(&(6, 9)));
    }

    #[test]
    fn double_lines_have_a_gap_and_closed_corners() {
        let cell = [0, 0, 12, 24];
        let h = pixels(&box_rects(box_arms('═').unwrap(), cell, 2));
        // Band of 6 centered: rows 9-10 and 13-14 inked, 11-12 empty.
        assert!(h.contains(&(0, 9)) && h.contains(&(11, 14)) && !h.contains(&(5, 11)));
        let c = pixels(&box_rects(box_arms('╔').unwrap(), cell, 2));
        // Outer corner pixel inked, inner gap empty, nothing up or left of the joint.
        assert!(c.contains(&(3, 9)) && !c.contains(&(5, 11)) && c.contains(&(7, 13)));
        assert!(!c.contains(&(0, 9)) && !c.contains(&(3, 0)));
        let x = pixels(&box_rects(box_arms('╬').unwrap(), cell, 2));
        // The crossing stays open in the middle.
        assert!(!x.contains(&(5, 11)) && x.contains(&(0, 9)) && x.contains(&(3, 0)) && x.contains(&(8, 23)));
    }

    #[test]
    fn blocks_and_braille() {
        let cell = [0, 0, 8, 16];
        assert_eq!(block_rects('█', cell), (vec![[0, 0, 8, 16]], 1.0));
        assert_eq!(block_rects('▄', cell).0, vec![[0, 8, 8, 16]]);
        assert_eq!(block_rects('▌', cell).0, vec![[0, 0, 4, 16]]);
        assert_eq!(block_rects('▁', cell).0, vec![[0, 14, 8, 16]]);
        assert_eq!(block_rects('▒', cell).1, 0.5);
        assert_eq!(block_rects('▚', cell).0.len(), 2);
        assert_eq!(braille_rects('⣿', cell).len(), 8);
        assert_eq!(braille_rects('⠁', cell).len(), 1);
        assert!(braille_rects('\u{2800}', cell).is_empty());
    }
}
