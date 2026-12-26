//! The root of the window: the shell, and the invaders drawn over it.
//!
//! The invaders step up to 12 times a second. Drawn inside the shell, each step laid out and
//! painted the whole desktop again. Here the shell is a cached view: a step repaints only the
//! invaders, and the rest of the frame is reused as it was. While something may lie over an
//! invader (a menu, a panel, a dragged tile, the overview) the shell draws them itself, in place.

use crate::agents::State;
use crate::shell::Shell;
use gpui::*;
use std::cell::RefCell;

pub struct Sprite {
    pub bounds: Bounds<Pixels>,
    pub mask: ContentMask<Pixels>,
    pub bits: [[u16; 8]; 2],
    pub state: State,
    pub seed: u64,
    pub color: Hsla,
}

#[derive(Default)]
struct Stage {
    /// Collect invaders for the layer on top, rather than drawing them in place.
    over: bool,
    tick: u64,
    list: Vec<Sprite>,
}

thread_local! {
    static STAGE: RefCell<Stage> = RefCell::new(Stage::default());
}

/// The shell starts a new frame. `over`: nothing lies on top of it.
pub fn begin(over: bool, tick: u64) {
    STAGE.with(|s| {
        let mut s = s.borrow_mut();
        s.over = over;
        s.tick = tick;
        s.list.clear();
    });
}

/// Take an invader for the layer on top. Gives it back when it should be drawn in place.
pub fn take(sprite: Sprite) -> Option<Sprite> {
    STAGE.with(|s| {
        let mut s = s.borrow_mut();
        if !s.over {
            return Some(sprite);
        }
        s.list.push(sprite);
        None
    })
}

/// Step the invaders on top. False when the shell draws them and has to be repainted instead.
pub fn step(tick: u64) -> bool {
    STAGE.with(|s| {
        let mut s = s.borrow_mut();
        s.tick = tick;
        s.over
    })
}

pub struct Layer;

impl Render for Layer {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        canvas(
            |_, _, _| (),
            |_, _, window, _| {
                STAGE.with(|s| {
                    let s = s.borrow();
                    for sp in &s.list {
                        window.with_content_mask(Some(sp.mask.clone()), |window| crate::widgets::paint_invader(sp, s.tick, window));
                    }
                })
            },
        )
        .size_full()
    }
}

pub struct Root {
    pub shell: Entity<Shell>,
    layer: Entity<Layer>,
}

impl Root {
    pub fn new(shell: Entity<Shell>, cx: &mut Context<Self>) -> Self {
        let layer = cx.new(|_| Layer);
        shell.update(cx, |s, _| s.sprite_layer = Some(layer.downgrade()));
        Root { shell, layer }
    }
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .relative()
            .child(AnyView::from(self.shell.clone()).cached(StyleRefinement::default().size_full()))
            .child(div().absolute().top_0().left_0().size_full().child(self.layer.clone()))
    }
}
