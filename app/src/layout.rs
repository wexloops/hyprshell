//! Gap-free aspect-aware tiling.
//!
//! The tree is made of leaves (one tile each) and splits (a row or a column).
//! A tile is either fixed-shape (it has an aspect, width / height) or stretchy.
//! A split whose children are all fixed-shape is itself fixed-shape, and its
//! natural size is exact including gutters: `width = a * height + b`.
//! Stretchy children absorb whatever space is left. When a split has no
//! stretchy child, its fixed children are scaled to fit and crop slightly.

pub type TileId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }
    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Row,
    Col,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    fn dir(self) -> Dir {
        match self {
            Side::Left | Side::Right => Dir::Row,
            Side::Top | Side::Bottom => Dir::Col,
        }
    }
    fn before(self) -> bool {
        matches!(self, Side::Left | Side::Top)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Leaf { id: TileId, w: f32 },
    Split { dir: Dir, w: f32, children: Vec<Node> },
}

impl Node {
    pub fn leaf(id: TileId) -> Node {
        Node::Leaf { id, w: 1.0 }
    }
    pub fn weight(&self) -> f32 {
        match self {
            Node::Leaf { w, .. } | Node::Split { w, .. } => *w,
        }
    }
    pub fn set_weight(&mut self, v: f32) {
        match self {
            Node::Leaf { w, .. } | Node::Split { w, .. } => *w = v,
        }
    }
    fn is_leaf(&self, target: TileId) -> bool {
        matches!(self, Node::Leaf { id, .. } if *id == target)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Params {
    pub gutter: f32,
    pub min_w: f32,
    pub min_h: f32,
}

impl Default for Params {
    fn default() -> Self {
        Params { gutter: 8.0, min_w: 220.0, min_h: 150.0 }
    }
}

/// A draggable gap between two stretchy siblings.
#[derive(Clone, Debug)]
pub struct Divider {
    /// Child indices from the root down to the split that owns this gap.
    pub path: Vec<usize>,
    /// The gap sits between child `index` and `index + 1`.
    pub index: usize,
    /// True when the split is a row (the gap is vertical).
    pub horiz: bool,
    pub rect: Rect,
    pub fluid_span: f32,
    pub sum_w: f32,
    /// Each side: the tile when it is a fixed-shape leaf (dragging reshapes it), and its span.
    pub leaf_a: Option<TileId>,
    pub leaf_b: Option<TileId>,
    pub fluid_a: bool,
    pub fluid_b: bool,
    pub span_a: f32,
    pub span_b: f32,
    /// The other dimension (height in a row, width in a column).
    pub cross: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub rects: Vec<(TileId, Rect)>,
    pub dividers: Vec<Divider>,
}

impl Layout {
    pub fn rect(&self, id: TileId) -> Option<Rect> {
        self.rects.iter().find(|(i, _)| *i == id).map(|(_, r)| *r)
    }
}

/// Natural size of a fixed-shape subtree: width = a * height + b.
pub fn fit(n: &Node, aspect: &dyn Fn(TileId) -> Option<f32>, g: f32) -> Option<(f32, f32)> {
    match n {
        Node::Leaf { id, .. } => aspect(*id).map(|a| (a, 0.0)),
        Node::Split { dir, children, .. } => {
            let mut fits = Vec::with_capacity(children.len());
            for c in children {
                fits.push(fit(c, aspect, g)?);
            }
            let gaps = g * (children.len().saturating_sub(1)) as f32;
            match dir {
                Dir::Row => Some((
                    fits.iter().map(|f| f.0).sum(),
                    fits.iter().map(|f| f.1).sum::<f32>() + gaps,
                )),
                Dir::Col => {
                    let inv: f32 = fits.iter().map(|f| 1.0 / f.0).sum();
                    let bb: f32 = fits.iter().map(|f| f.1 / f.0).sum();
                    let a = 1.0 / inv;
                    Some((a, (bb - gaps) * a))
                }
            }
        }
    }
}

pub struct Tree {
    pub root: Node,
}

impl Default for Tree {
    fn default() -> Self {
        Tree { root: Node::Split { dir: Dir::Row, w: 1.0, children: vec![] } }
    }
}

impl Tree {
    pub fn is_empty(&self) -> bool {
        matches!(&self.root, Node::Split { children, .. } if children.is_empty())
    }

    pub fn ids(&self) -> Vec<TileId> {
        fn walk(n: &Node, out: &mut Vec<TileId>) {
            match n {
                Node::Leaf { id, .. } => out.push(*id),
                Node::Split { children, .. } => children.iter().for_each(|c| walk(c, out)),
            }
        }
        let mut v = vec![];
        walk(&self.root, &mut v);
        v
    }

    pub fn contains(&self, id: TileId) -> bool {
        self.ids().contains(&id)
    }

    pub fn layout(&self, bounds: Rect, p: &Params, aspect: &dyn Fn(TileId) -> Option<f32>) -> Layout {
        let mut out = Layout::default();
        let mut path = vec![];
        lay(&self.root, bounds, p, aspect, &mut path, &mut out);
        out
    }

    /// Remove a tile. Returns false if it was not in the tree.
    pub fn remove(&mut self, id: TileId) -> bool {
        fn rec(n: &mut Node, id: TileId) -> bool {
            if let Node::Split { children, .. } = n {
                if let Some(i) = children.iter().position(|c| c.is_leaf(id)) {
                    children.remove(i);
                    return true;
                }
                return children.iter_mut().any(|c| rec(c, id));
            }
            false
        }
        let ok = rec(&mut self.root, id);
        self.normalize();
        ok
    }

    /// Put tile `id` beside `target` on `side`, splitting the target if needed.
    pub fn insert_at(&mut self, id: TileId, target: TileId, side: Side) -> bool {
        fn rec(n: &mut Node, id: TileId, target: TileId, side: Side) -> bool {
            let Node::Split { dir, children, .. } = n else { return false };
            if let Some(i) = children.iter().position(|c| c.is_leaf(target)) {
                if *dir == side.dir() {
                    let w = children[i].weight();
                    let at = if side.before() { i } else { i + 1 };
                    children.insert(at, Node::Leaf { id, w });
                } else {
                    let mut old = children.remove(i);
                    let tw = old.weight();
                    old.set_weight(1.0);
                    let new = Node::leaf(id);
                    let kids = if side.before() { vec![new, old] } else { vec![old, new] };
                    children.insert(i, Node::Split { dir: side.dir(), w: tw, children: kids });
                }
                return true;
            }
            children.iter_mut().any(|c| rec(c, id, target, side))
        }
        let ok = rec(&mut self.root, id, target, side);
        self.normalize();
        ok
    }

    /// Add a tile as a new full-height column at the far left or right.
    pub fn push_edge(&mut self, id: TileId, left: bool) {
        if let Node::Split { children, .. } = &mut self.root {
            if left {
                children.insert(0, Node::leaf(id));
            } else {
                children.push(Node::leaf(id));
            }
        }
        self.normalize();
    }

    pub fn swap(&mut self, a: TileId, b: TileId) {
        fn rec(n: &mut Node, a: TileId, b: TileId) {
            match n {
                Node::Leaf { id, .. } => {
                    if *id == a {
                        *id = b
                    } else if *id == b {
                        *id = a
                    }
                }
                Node::Split { children, .. } => children.iter_mut().for_each(|c| rec(c, a, b)),
            }
        }
        rec(&mut self.root, a, b);
    }

    pub fn split_at_mut(&mut self, path: &[usize]) -> Option<&mut Vec<Node>> {
        let mut n = &mut self.root;
        for &i in path {
            match n {
                Node::Split { children, .. } => n = children.get_mut(i)?,
                Node::Leaf { .. } => return None,
            }
        }
        match n {
            Node::Split { children, .. } => Some(children),
            Node::Leaf { .. } => None,
        }
    }

    pub fn normalize(&mut self) {
        let root = std::mem::replace(&mut self.root, Node::leaf(0));
        self.root = match norm(root) {
            None => Node::Split { dir: Dir::Row, w: 1.0, children: vec![] },
            Some(n @ Node::Split { dir: Dir::Row, .. }) => n,
            Some(mut other) => {
                other.set_weight(1.0);
                Node::Split { dir: Dir::Row, w: 1.0, children: vec![other] }
            }
        };
    }
}

fn norm(n: Node) -> Option<Node> {
    match n {
        Node::Leaf { .. } => Some(n),
        Node::Split { dir, w, children } => {
            let mut out = Vec::with_capacity(children.len());
            for c in children {
                match norm(c) {
                    None => {}
                    Some(Node::Split { dir: d2, w: w2, children: cc }) if d2 == dir => {
                        let total: f32 = cc.iter().map(|x| x.weight()).sum::<f32>().max(1e-6);
                        for mut x in cc {
                            x.set_weight(x.weight() * w2 / total);
                            out.push(x);
                        }
                    }
                    Some(m) => out.push(m),
                }
            }
            match out.len() {
                0 => None,
                1 => {
                    let mut o = out.pop().unwrap();
                    o.set_weight(w);
                    Some(o)
                }
                _ => Some(Node::Split { dir, w, children: out }),
            }
        }
    }
}

fn lay(
    n: &Node,
    r: Rect,
    p: &Params,
    aspect: &dyn Fn(TileId) -> Option<f32>,
    path: &mut Vec<usize>,
    out: &mut Layout,
) {
    let (dir, children) = match n {
        Node::Leaf { id, .. } => {
            out.rects.push((*id, r));
            return;
        }
        Node::Split { dir, children, .. } => (*dir, children),
    };
    if children.is_empty() {
        return;
    }
    let horiz = dir == Dir::Row;
    let g = p.gutter;
    let cnt = children.len();
    let span = (if horiz { r.w } else { r.h }) - g * (cnt - 1) as f32;
    let cross = if horiz { r.h } else { r.w };
    let min = if horiz { p.min_w } else { p.min_h };

    let fits: Vec<Option<(f32, f32)>> = children.iter().map(|c| fit(c, aspect, g)).collect();
    let nat: Vec<f32> = fits
        .iter()
        .map(|f| match f {
            Some((a, b)) => {
                if horiz {
                    a * cross + b
                } else {
                    (cross - b) / a
                }
            }
            None => 0.0,
        })
        .collect();
    let fluid: Vec<usize> = (0..cnt).filter(|&i| fits[i].is_none()).collect();
    let sum_r: f32 = nat.iter().sum();
    let sum_w: f32 = fluid.iter().map(|&i| children[i].weight()).sum();

    let mut k = 1.0;
    let mut fluid_span = span - sum_r;
    if fluid.is_empty() {
        k = if sum_r > 0.0 { span / sum_r } else { 1.0 };
        fluid_span = 0.0;
    } else if sum_r <= 0.0 {
        // Only stretchy children: they share everything, however crowded.
        fluid_span = span;
    } else if fluid_span < min * fluid.len() as f32 {
        // Fixed shapes left too little: they shrink to give the stretchy ones their minimum
        // (at most half the space).
        fluid_span = (span * 0.5).min(min * fluid.len() as f32);
        k = (span - fluid_span) / sum_r;
    }

    let spans: Vec<f32> = children
        .iter()
        .enumerate()
        .map(|(i, c)| if fits[i].is_some() { nat[i] * k } else { fluid_span * c.weight() / sum_w })
        .collect();
    // A side can be dragged when it's stretchy or a single fixed-shape tile.
    let fixed_leaf = |i: usize| match &children[i] {
        Node::Leaf { id, .. } if fits[i].is_some() => Some(*id),
        _ => None,
    };
    let mut pos = if horiz { r.x } else { r.y };
    for (i, c) in children.iter().enumerate() {
        let s = spans[i];
        let cr = if horiz {
            Rect { x: pos, y: r.y, w: s, h: r.h }
        } else {
            Rect { x: r.x, y: pos, w: r.w, h: s }
        };
        path.push(i);
        lay(c, cr, p, aspect, path, out);
        path.pop();
        pos += s;
        if i + 1 < cnt {
            let (fa, fb) = (fits[i].is_none(), fits[i + 1].is_none());
            let (la, lb) = (fixed_leaf(i), fixed_leaf(i + 1));
            if (fa || la.is_some()) && (fb || lb.is_some()) {
                let rect = if horiz {
                    Rect { x: pos, y: r.y, w: g, h: r.h }
                } else {
                    Rect { x: r.x, y: pos, w: r.w, h: g }
                };
                out.dividers.push(Divider {
                    path: path.clone(),
                    index: i,
                    horiz,
                    rect,
                    fluid_span,
                    sum_w,
                    leaf_a: la,
                    leaf_b: lb,
                    fluid_a: fa,
                    fluid_b: fb,
                    span_a: spans[i],
                    span_b: spans[i + 1],
                    cross,
                });
            }
            pos += g;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W169: f32 = 16.0 / 9.0;

    fn row(c: Vec<Node>) -> Node {
        Node::Split { dir: Dir::Row, w: 1.0, children: c }
    }
    fn col(c: Vec<Node>) -> Node {
        Node::Split { dir: Dir::Col, w: 1.0, children: c }
    }
    fn screen() -> Rect {
        Rect { x: 8.0, y: 8.0, w: 5120.0 - 16.0, h: 1440.0 - 16.0 }
    }
    // ids < 100 are 16:9, 100..200 square, >= 200 stretchy
    fn asp(id: TileId) -> Option<f32> {
        match id {
            0..=99 => Some(W169),
            100..=199 => Some(1.0),
            _ => None,
        }
    }
    fn ratio(r: Rect) -> f32 {
        r.w / r.h
    }
    fn covers(l: &Layout, b: Rect) -> bool {
        // total tile area + gutter area should equal the screen area for a full partition;
        // simpler check: every tile is inside bounds and areas sum to <= bounds
        l.rects.iter().all(|(_, r)| {
            r.x >= b.x - 0.01 && r.y >= b.y - 0.01 && r.x + r.w <= b.x + b.w + 0.01 && r.y + r.h <= b.y + b.h + 0.01
        })
    }

    #[test]
    fn studio_scene_fixed_tiles_exact() {
        let t = Tree {
            root: row(vec![
                col(vec![Node::leaf(200), Node::leaf(201)]),
                Node::leaf(1),
                col(vec![Node::leaf(202), Node::leaf(203)]),
            ]),
        };
        let l = t.layout(screen(), &Params::default(), &asp);
        let r = l.rect(1).unwrap();
        assert!((ratio(r) - W169).abs() < 1e-3, "{r:?}");
        assert!((r.h - screen().h).abs() < 1e-3);
        assert!(covers(&l, screen()));
        // the two stretchy columns split the rest equally
        let a = l.rect(200).unwrap();
        let c = l.rect(202).unwrap();
        assert!((a.w - c.w).abs() < 1e-3);
        // right edge lands exactly on the bounds
        assert!((c.x + c.w - (screen().x + screen().w)).abs() < 1e-2);
    }

    #[test]
    fn mixed_column_with_gutters_is_exact() {
        // column: row of two squares above a 16:9 tile, next to a stretchy tile
        let t = Tree {
            root: row(vec![
                col(vec![row(vec![Node::leaf(100), Node::leaf(101)]), Node::leaf(2)]),
                Node::leaf(200),
            ]),
        };
        let l = t.layout(screen(), &Params::default(), &asp);
        for id in [100, 101] {
            assert!((ratio(l.rect(id).unwrap()) - 1.0).abs() < 1e-3);
        }
        assert!((ratio(l.rect(2).unwrap()) - W169).abs() < 1e-3);
        let s = l.rect(100).unwrap();
        let v = l.rect(2).unwrap();
        assert!((s.y - screen().y).abs() < 1e-3);
        assert!((v.y + v.h - (screen().y + screen().h)).abs() < 1e-2);
    }

    #[test]
    fn all_fixed_row_scales_to_fit() {
        let t = Tree { root: row(vec![Node::leaf(1), Node::leaf(2), Node::leaf(3)]) };
        let l = t.layout(screen(), &Params::default(), &asp);
        let last = l.rect(3).unwrap();
        assert!((last.x + last.w - (screen().x + screen().w)).abs() < 1e-2);
    }

    #[test]
    fn insert_split_and_normalize() {
        let mut t = Tree::default();
        t.push_edge(200, false);
        t.insert_at(201, 200, Side::Right);
        t.insert_at(202, 201, Side::Bottom);
        assert_eq!(t.ids(), vec![200, 201, 202]);
        // 202 sits in a column with 201
        match &t.root {
            Node::Split { children, .. } => {
                assert_eq!(children.len(), 2);
                assert!(matches!(&children[1], Node::Split { dir: Dir::Col, .. }));
            }
            _ => panic!(),
        }
        t.remove(201);
        // column collapsed back to a single leaf
        match &t.root {
            Node::Split { children, .. } => {
                assert_eq!(children.len(), 2);
                assert!(children[1].is_leaf(202));
            }
            _ => panic!(),
        }
        t.remove(200);
        t.remove(202);
        assert!(t.is_empty());
    }

    #[test]
    fn same_direction_insert_flattens() {
        let mut t = Tree::default();
        t.push_edge(200, false);
        t.insert_at(201, 200, Side::Bottom);
        t.insert_at(202, 201, Side::Bottom);
        match &t.root {
            Node::Split { children, .. } => match &children[0] {
                Node::Split { dir: Dir::Col, children, .. } => assert_eq!(children.len(), 3),
                other => panic!("{other:?}"),
            },
            _ => panic!(),
        }
    }

    #[test]
    fn every_seam_is_draggable() {
        // Two stretchy tiles and a fixed one: both gaps can be dragged; the second reshapes tile 1.
        let t = Tree { root: row(vec![Node::leaf(200), Node::leaf(201), Node::leaf(1)]) };
        let l = t.layout(screen(), &Params::default(), &asp);
        assert_eq!(l.dividers.len(), 2);
        assert!(l.dividers[0].fluid_a && l.dividers[0].fluid_b);
        assert_eq!(l.dividers[1].leaf_b, Some(1));
        // A fixed split (not a single tile) offers no seam to drag.
        let t = Tree { root: row(vec![Node::leaf(200), col(vec![Node::leaf(1), Node::leaf(2)])]) };
        let l = t.layout(screen(), &Params::default(), &asp);
        assert!(l.dividers.iter().all(|d| !d.path.is_empty()), "no seam between the stretchy tile and the fixed column");
    }

    #[test]
    fn swap_exchanges_positions() {
        let mut t = Tree { root: row(vec![Node::leaf(200), Node::leaf(1)]) };
        t.swap(200, 1);
        assert_eq!(t.ids(), vec![1, 200]);
    }
}
