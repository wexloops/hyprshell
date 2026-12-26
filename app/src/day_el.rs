//! The day panel on the left of the dock: local weather, a turning headline, what's due.

use crate::day::{self, Day};
use crate::shell::{ACCENT, DIM, INK, Shell};
use chrono::Local;
use gpui::prelude::FluentBuilder;
use gpui::*;

const AMBER: u32 = 0xffc46b;
const NEWS_SECS: u64 = 8;

/// Which headline is up right now.
pub fn news_slot() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / NEWS_SECS).unwrap_or(0)
}

impl Shell {
    /// Settings and the Recycle Bin, bottom left.
    pub(crate) fn sys_el(&self, cx: &mut Context<Self>) -> AnyElement {
        let ink: Hsla = rgb(INK).into();
        let (items, bytes) = self.day.lock().1.bin;
        let armed = self.bin_armed.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(4));
        let btn = |id: &'static str| {
            div()
                .id(id)
                .size(px(42.0))
                .rounded(px(12.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        // Gear: a ring and a hub.
        let gear = btn("dock-settings")
            .hover(|s| s.bg(rgba(0xffffff12)))
            .on_click(cx.listener(|this, _, window, cx| this.run(crate::topbar::Cmd::Settings, window, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.open_dock_menu(ev.position.x.into(), crate::dockmenu::Target::Gear, cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .size(px(20.0))
                    .relative()
                    .children((0..8).map(move |i| {
                        let a = i as f32 * std::f32::consts::FRAC_PI_4;
                        let (x, y) = (10.0 + a.cos() * 8.0 - 2.0, 10.0 + a.sin() * 8.0 - 2.0);
                        div().absolute().left(px(x)).top(px(y)).size(px(4.0)).rounded(px(1.0)).bg(ink.opacity(0.8))
                    }))
                    .child(div().absolute().left(px(3.0)).top(px(3.0)).size(px(14.0)).rounded(px(7.0)).border_2().border_color(ink.opacity(0.8)))
                    .child(div().absolute().left(px(8.0)).top(px(8.0)).size(px(4.0)).rounded(px(2.0)).bg(ink.opacity(0.8))),
            );
        // Bin: lid and body; filled while there's something in it.
        let full = items > 0;
        let tone = if armed { hsla(0.0, 0.7, 0.6, 1.0) } else { ink.opacity(0.8) };
        let bin = btn("dock-bin")
            .when(armed, |d| d.bg(hsla(0.0, 0.7, 0.55, 0.25)))
            .when(!armed, |d| d.hover(|s| s.bg(rgba(0xffffff12))))
            .on_click(cx.listener(move |this, _, _, cx| this.bin_click(cx)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(2.0))
                    .child(div().w(px(6.0)).h(px(2.0)).rounded_t(px(1.0)).bg(tone))
                    .child(div().w(px(18.0)).h(px(2.0)).rounded(px(1.0)).bg(tone))
                    .child(
                        div()
                            .w(px(14.0))
                            .h(px(15.0))
                            .rounded_b(px(3.0))
                            .border_2()
                            .border_color(tone)
                            .flex()
                            .justify_center()
                            .gap(px(2.0))
                            .pt(px(2.0))
                            .when(full, |d| {
                                d.children((0..2).map(move |_| div().w(px(2.0)).h(px(7.0)).rounded(px(1.0)).bg(tone)))
                            }),
                    ),
            );
        let _ = bytes;
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.0))
            .px(px(6.0))
            .h(px(56.0))
            .rounded(px(18.0))
            .child(crate::glass::pane(17.0, crate::glass::Pane::Dock))
            .border_1()
            .border_color(rgba(0xffffff18))
            .child(gear)
            .child(bin)
            .into_any_element()
    }

    /// First click shows what's in the bin; a second click within four seconds empties it.
    fn bin_click(&mut self, cx: &mut Context<Self>) {
        let (items, bytes) = self.day.lock().1.bin;
        let armed = self.bin_armed.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(4));
        if items == 0 {
            self.show_toast("The Recycle Bin is empty", cx);
            return;
        }
        if !armed {
            self.bin_armed = Some(std::time::Instant::now());
            let what = format!("{items} item{}, {}", if items == 1 { "" } else { "s" }, crate::media::human_size(bytes.max(0) as u64));
            self.show_toast(format!("Click again to empty the Recycle Bin ({what}). This can't be undone."), cx);
            // Disarm visibly when the window passes.
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(4100)).await;
                this.update(cx, |_, cx| cx.notify()).ok();
            })
            .detach();
            cx.notify();
            return;
        }
        self.bin_armed = None;
        let shared = self.day.clone();
        std::thread::spawn(move || {
            day::empty_recycle_bin();
            let bin = day::recycle_bin();
            let mut s = shared.lock();
            s.1.bin = bin;
            s.0 += 1;
        });
        self.show_toast("Recycle Bin emptied", cx);
        cx.notify();
    }

    pub(crate) fn day_el(&self, room: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        day::set_enabled(self.config.day_widget);
        day::configure(day::DaySettings {
            place: self.config.weather.clone(),
            feed: self.config.news_feed.clone(),
            schedule: self.config.schedule_file.clone(),
        });
        if !self.config.day_widget || room < 220.0 {
            return None;
        }
        let d: Day = self.day.lock().1.clone();
        let mut pill = div()
            .flex()
            .items_center()
            .h(px(56.0))
            .max_w(px(room))
            .overflow_hidden()
            .px(px(14.0))
            .gap(px(14.0))
            .rounded(px(18.0))
            .child(crate::glass::pane(17.0, crate::glass::Pane::Dock))
            .border_1()
            .border_color(rgba(0xffffff18));
        let mut left = room - 28.0;

        // Weather
        let wx_w = 170.0;
        pill = pill.child(
            div()
                .flex_none()
                .w(px(wx_w))
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(sky_glyph(d.weather.as_ref()))
                .child(match &d.weather {
                    Some(w) => div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap(px(6.0))
                                .child(div().text_size(px(19.0)).text_color(rgb(INK)).child(format!("{:.0}\u{00B0}", w.temp_f)))
                                .child(div().text_size(px(11.0)).text_color(rgb(DIM)).when(!w.high_f.is_nan() && !w.low_f.is_nan(), |d| d.child(format!("{:.0}\u{00B0} / {:.0}\u{00B0}", w.high_f, w.low_f)))),
                        )
                        .child(div().text_size(px(10.5)).text_color(rgb(DIM)).whitespace_nowrap().overflow_hidden().text_ellipsis().w(px(124.0)).child(w.summary.clone()))
                        .into_any_element(),
                    None => div()
                        .text_size(px(11.0))
                        .text_color(rgb(DIM))
                        .child(match &self.config.weather {
                            Some(p) => p.name.clone(),
                            None => "Set a location in Settings".into(),
                        })
                        .into_any_element(),
                }),
        );
        left -= wx_w + 14.0;

        // What's due: as many chips as fit after a fair share for the headline.
        let due_w = 150.0;
        let n_due = d.due.len().min(((left - 280.0) / (due_w + 8.0)).floor().max(0.0) as usize).min(3);
        let news_w = (left - n_due as f32 * (due_w + 8.0) - 14.0).min(560.0);

        // Headline
        if news_w > 120.0 {
            let news = if d.news.is_empty() {
                None
            } else {
                Some(d.news[(news_slot() as usize) % d.news.len()].clone())
            };
            let link = news.as_ref().map(|h| h.link.clone()).unwrap_or_default();
            pill = pill.child(div().flex_none().w(px(1.0)).h(px(30.0)).bg(rgba(0xffffff10))).child(
                div()
                    .id("day-news")
                    .flex_none()
                    .w(px(news_w))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if link.starts_with("https://") || link.starts_with("http://") {
                            crate::winmgr::launch(&link);
                            this.show_toast("Opening the story", cx);
                        }
                    }))
                    .child(div().text_size(px(10.0)).text_color(rgb(DIM)).child("Headlines"))
                    .child(
                        div()
                            .w(px(news_w))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(12.5))
                            .text_color(rgb(INK))
                            .hover(|s| s.text_color(rgb(ACCENT)))
                            .child(news.map(|h| h.title).unwrap_or_else(|| "Loading".into())),
                    ),
            );
        }

        // Due dates
        if n_due > 0 {
            pill = pill.child(div().flex_none().w(px(1.0)).h(px(30.0)).bg(rgba(0xffffff10)));
            let today = Local::now().date_naive();
            for item in d.due.iter().take(n_due) {
                let days = (item.date - today).num_days();
                let when = match days {
                    0 => "Today".to_string(),
                    1 => "Tomorrow".to_string(),
                    n if n < 7 => format!("{}, in {n} days", item.date.format("%a")),
                    _ => item.date.format("%b %-d").to_string(),
                };
                let soon = days <= 3;
                pill = pill.child(
                    div()
                        .flex_none()
                        .w(px(due_w))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(div().size(px(6.0)).rounded(px(3.0)).bg(if soon { rgb(AMBER) } else { rgb(ACCENT) }))
                                .child(div().text_size(px(10.5)).text_color(if soon { rgb(AMBER) } else { rgb(DIM) }).child(when)),
                        )
                        .child(
                            div()
                                .w(px(due_w))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(12.0))
                                .text_color(rgb(INK))
                                .child(project_name(&item.project)),
                        ),
                );
            }
        }
        Some(pill.into_any_element())
    }
}

/// "SPRING-SHOW" -> "Spring Show".
fn project_name(s: &str) -> String {
    s.split(['-', '_'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The moon, drawn as thin slices of what is left of a disc once a second disc covers part of it:
/// on glass there is no solid color to cover it with.
fn crescent() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |b, _, window, _| {
            let half = |r: f32, dy: f32| (r * r - dy * dy).max(0.0).sqrt();
            for i in 0..32 {
                let y = i as f32 * 0.5 + 0.25;
                let (a, c) = (half(8.0, y - 8.0), half(7.5, y - 4.5));
                let left = 8.0 - a;
                let right = if c > 0.0 { (8.0 + a).min(12.5 - c) } else { 8.0 + a };
                if right > left {
                    let slice = Bounds { origin: point(b.origin.x + px(left), b.origin.y + px(i as f32 * 0.5)), size: size(px(right - left), px(0.5)) };
                    window.paint_quad(fill(slice, rgb(0xdfe3ea)));
                }
            }
        },
    )
    .absolute()
    .left(px(5.0))
    .top(px(4.0))
    .size(px(16.0))
}

/// A tiny sky: sun, moon, cloud, rain or snow, drawn from blocks.
fn sky_glyph(w: Option<&day::Weather>) -> AnyElement {
    let (code, is_day) = w.map(|w| (w.code, w.is_day)).unwrap_or((3, true));
    let sun: Hsla = rgb(AMBER).into();
    let cloud: Hsla = rgb(0xc9ced8).into();
    let base = div().size(px(34.0)).relative().flex_none();
    let orb = |d: Div| {
        if is_day {
            d.child(div().absolute().left(px(5.0)).top(px(4.0)).size(px(16.0)).rounded(px(8.0)).bg(sun))
        } else {
            d.child(crescent())
        }
    };
    let puff = |d: Div, op: f32| {
        d.child(div().absolute().left(px(8.0)).top(px(13.0)).w(px(22.0)).h(px(10.0)).rounded(px(5.0)).bg(cloud.opacity(op)))
            .child(div().absolute().left(px(13.0)).top(px(8.0)).size(px(12.0)).rounded(px(6.0)).bg(cloud.opacity(op)))
    };
    let drops = |d: Div, c: Hsla| {
        d.children((0..3).map(move |i| {
            div().absolute().left(px(11.0 + i as f32 * 6.0)).top(px(26.0)).w(px(2.0)).h(px(5.0)).rounded(px(1.0)).bg(c)
        }))
    };
    let el = match code {
        0 => orb(base),
        1 | 2 => puff(orb(base), 0.95),
        45 | 48 | 3 => puff(base, 0.8),
        71..=77 | 85 | 86 => drops(puff(base, 0.9), rgb(0xffffff).into()),
        51..=67 | 80..=82 | 95..=99 => drops(puff(base, 0.9), rgb(ACCENT).into()),
        _ => puff(base, 0.8),
    };
    el.when(w.is_none(), |d| d.opacity(0.4)).into_any_element()
}
