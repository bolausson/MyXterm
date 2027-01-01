//! Where the tab areas of a window are (TERM-129): side by side, one below the other, or both nested.
//!
//! An area is one part of the window with its own tab bar. The arrangement is a tree: a split has parts along one axis,
//! each with a share of it (the shares of a split sum to 1), and every leaf is an area. A split never has a part that
//! splits along the same axis, and never fewer than two parts, so one arrangement has one tree. Pure arithmetic: no GPUI
//! and nothing about tabs; which tabs an area holds is in `workspace/strips.rs`.

pub(crate) use crate::splits::Axis;

/// The most areas one window has.
pub(crate) const MAX: usize = 6;
/// The divider between two areas, in logical px: all of it can be grabbed.
pub(crate) const GAP: f32 = 5.0;
/// The smallest area a divider leaves: a tab bar with its buttons, and the smallest pane under it.
const MIN_W: f32 = 220.0;
/// The first area's bar has the Hosts tab as well.
const FIRST_MIN_W: f32 = MIN_W + crate::tab_overflow::HOME_W + crate::tab_overflow::TAB_GAP;
const MIN_H: f32 = crate::splits::MIN_H + crate::theme::size::TAB_BAR;
/// The area that is always there: it holds Hosts and the pages.
pub(crate) const FIRST: u64 = 0;

/// Where a new area goes, seen from the area it is made from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    Right,
    Left,
    Above,
    Below,
}

/// A rectangle inside the areas' space, in logical px.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Space {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Node {
    Area(u64),
    Split(Axis, Vec<(f32, Node)>),
}

/// One divider: after part `after` of the split at `path` (the place of each part from the root down).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Divider {
    pub axis: Axis,
    path: Vec<usize>,
    after: usize,
    /// The arrangement it belongs to: a divider of an earlier one moves nothing.
    rev: u64,
}

/// A window's areas: the arrangement, and the area in front (the one the keyboard and new tabs go to).
#[derive(Clone, Debug)]
pub(crate) struct Areas {
    root: Node,
    front: u64,
    next: u64,
    rev: u64,
}

impl Default for Areas {
    fn default() -> Self {
        Self {
            root: Node::Area(FIRST),
            front: FIRST,
            next: FIRST + 1,
            rev: 0,
        }
    }
}

impl Node {
    fn each(&self, f: &mut impl FnMut(u64)) {
        match self {
            Node::Area(g) => f(*g),
            Node::Split(_, parts) => parts.iter().for_each(|(_, n)| n.each(f)),
        }
    }

    fn first(&self) -> u64 {
        match self {
            Node::Area(g) => *g,
            Node::Split(_, parts) => parts.first().map_or(FIRST, |(_, n)| n.first()),
        }
    }

    fn last(&self) -> u64 {
        match self {
            Node::Area(g) => *g,
            Node::Split(_, parts) => parts.last().map_or(FIRST, |(_, n)| n.last()),
        }
    }

    /// The least this node takes along `axis`.
    fn least(&self, axis: Axis) -> f32 {
        match self {
            Node::Area(g) => match axis {
                Axis::Cols if *g == FIRST => FIRST_MIN_W,
                Axis::Cols => MIN_W,
                Axis::Rows => MIN_H,
            },
            Node::Split(a, parts) => {
                let each = parts.iter().map(|(_, n)| n.least(axis));
                if *a == axis {
                    each.sum::<f32>() + GAP * parts.len().saturating_sub(1) as f32
                } else {
                    each.fold(0.0, f32::max)
                }
            }
        }
    }

    /// Puts `new` beside area `at`; `false` when `at` isn't here.
    fn insert(&mut self, at: u64, axis: Axis, before: bool, new: u64) -> bool {
        match self {
            Node::Area(g) if *g == at => {
                let (a, b) = if before { (new, at) } else { (at, new) };
                *self = Node::Split(axis, vec![(0.5, Node::Area(a)), (0.5, Node::Area(b))]);
                true
            }
            Node::Area(_) => false,
            Node::Split(a, parts) => {
                // Beside a part of a split along the same axis: the two share that part's space.
                if *a == axis
                    && let Some(k) = parts.iter().position(|(_, n)| *n == Node::Area(at))
                {
                    let half = parts[k].0 / 2.0;
                    parts[k].0 = half;
                    parts.insert(k + usize::from(!before), (half, Node::Area(new)));
                    return true;
                }
                parts
                    .iter_mut()
                    .any(|(_, n)| n.insert(at, axis, before, new))
            }
        }
    }

    /// Takes area `g` out. Its space goes to the part beside it; returns the area there that is next to it.
    fn remove(&mut self, g: u64) -> Option<u64> {
        let Node::Split(axis, parts) = self else {
            return None;
        };
        let axis = *axis;
        let heir = match parts.iter().position(|(_, n)| *n == Node::Area(g)) {
            Some(k) => {
                let (share, _) = parts.remove(k);
                let to = k.saturating_sub(1);
                let (s, n) = parts.get_mut(to)?;
                *s += share;
                if k == 0 { n.first() } else { n.last() }
            }
            None => parts.iter_mut().find_map(|(_, n)| n.remove(g))?,
        };
        // One part left is no split, and a part that now splits along this axis becomes parts of this split.
        let mut flat = Vec::with_capacity(parts.len());
        for (share, n) in std::mem::take(parts) {
            match n {
                Node::Split(a, inner) if a == axis => {
                    flat.extend(inner.into_iter().map(|(s, n)| (s * share, n)));
                }
                n => flat.push((share, n)),
            }
        }
        *self = match <[(f32, Node); 1]>::try_from(flat) {
            Ok([(_, only)]) => only,
            Err(flat) => Node::Split(axis, flat),
        };
        Some(heir)
    }

    /// Whether area `g` is here and reaches the right (else the left) edge.
    fn at_edge(&self, g: u64, right: bool) -> bool {
        match self {
            Node::Area(id) => *id == g,
            Node::Split(Axis::Cols, parts) => {
                let part = if right { parts.last() } else { parts.first() };
                part.is_some_and(|(_, n)| n.at_edge(g, right))
            }
            Node::Split(_, parts) => parts.iter().any(|(_, n)| n.at_edge(g, right)),
        }
    }

    fn equalize(&mut self) {
        if let Node::Split(_, parts) = self {
            let share = 1.0 / parts.len().max(1) as f32;
            for (s, n) in parts {
                *s = share;
                n.equalize();
            }
        }
    }

    fn spaces(&self, a: Space, out: &mut Vec<(u64, Space)>) {
        match self {
            Node::Area(g) => out.push((*g, a)),
            Node::Split(axis, parts) => {
                for (k, (_, n)) in parts.iter().enumerate() {
                    n.spaces(part_space(*axis, parts, k, a), out);
                }
            }
        }
    }
}

/// What part `k` of a split over `a` gets.
fn part_space(axis: Axis, parts: &[(f32, Node)], k: usize, a: Space) -> Space {
    let gaps = GAP * parts.len().saturating_sub(1) as f32;
    let before: f32 = parts[..k].iter().map(|(s, _)| *s).sum();
    let share = parts[k].0;
    match axis {
        Axis::Cols => {
            let free = (a.w - gaps).max(0.0);
            Space {
                x: a.x + before * free + GAP * k as f32,
                w: share * free,
                ..a
            }
        }
        Axis::Rows => {
            let free = (a.h - gaps).max(0.0);
            Space {
                y: a.y + before * free + GAP * k as f32,
                h: share * free,
                ..a
            }
        }
    }
}

impl Areas {
    pub fn root(&self) -> &Node {
        &self.root
    }

    pub fn front(&self) -> u64 {
        self.front
    }

    /// Every area in reading order: left to right, top to bottom.
    pub fn ids(&self) -> Vec<u64> {
        let mut out = Vec::new();
        self.root.each(&mut |g| out.push(g));
        out
    }

    pub fn len(&self) -> usize {
        let mut n = 0;
        self.root.each(&mut |_| n += 1);
        n
    }

    /// Makes `g` the area in front; returns whether that changed anything.
    pub fn set_front(&mut self, g: u64) -> bool {
        let there = self.ids().contains(&g);
        there && std::mem::replace(&mut self.front, g) != g
    }

    /// A new area on `side` of area `at`; `None` when there is no room for one more, or no `at`.
    pub fn split(&mut self, at: u64, side: Side) -> Option<u64> {
        if self.len() >= MAX {
            return None;
        }
        let (axis, before) = match side {
            Side::Right => (Axis::Cols, false),
            Side::Left => (Axis::Cols, true),
            Side::Above => (Axis::Rows, true),
            Side::Below => (Axis::Rows, false),
        };
        let new = self.next;
        if !self.root.insert(at, axis, before, new) {
            return None;
        }
        self.next += 1;
        self.rev += 1;
        Some(new)
    }

    /// Takes area `g` out (never the last one). If it was in front, the area that gets its space is now.
    pub fn remove(&mut self, g: u64) {
        if let Some(heir) = self.root.remove(g) {
            self.rev += 1;
            if self.front == g {
                self.front = heir;
            }
        }
    }

    /// All areas in one row (`Cols`) or one column (`Rows`), of equal size, in the order they have.
    pub fn arrange(&mut self, axis: Axis) {
        let ids = self.ids();
        if ids.len() < 2 {
            return;
        }
        let share = 1.0 / ids.len() as f32;
        self.root = Node::Split(
            axis,
            ids.into_iter().map(|g| (share, Node::Area(g))).collect(),
        );
        self.rev += 1;
    }

    /// Equal sizes, the arrangement as it is.
    pub fn equalize(&mut self) {
        self.root.equalize();
    }

    /// The area after the one in front (`back`: before it), round the window.
    pub fn step(&self, back: bool) -> u64 {
        let ids = self.ids();
        let n = ids.len();
        let at = ids.iter().position(|g| *g == self.front).unwrap_or(0);
        ids[(at + if back { n - 1 } else { 1 }) % n]
    }

    /// Where every area is when they fill `w` × `h`.
    pub fn spaces(&self, w: f32, h: f32) -> Vec<(u64, Space)> {
        let mut out = Vec::new();
        let all = Space {
            x: 0.0,
            y: 0.0,
            w,
            h,
        };
        self.root.spaces(all, &mut out);
        out
    }

    /// How wide area `g` is when the areas are `w` wide together.
    pub fn width(&self, g: u64, w: f32) -> f32 {
        self.spaces(w, 0.0)
            .into_iter()
            .find(|(id, _)| *id == g)
            .map_or(w, |(_, a)| a.w)
    }

    /// Whether area `g` reaches the right edge of the areas' space.
    pub fn at_right_edge(&self, g: u64) -> bool {
        self.root.at_edge(g, true)
    }

    pub fn at_left_edge(&self, g: u64) -> bool {
        self.root.at_edge(g, false)
    }

    /// Whether area `g` is at the window's top left (`right`: top right) corner.
    pub fn in_corner(&self, g: u64, right: bool) -> bool {
        let mut n = &self.root;
        loop {
            n = match n {
                Node::Area(id) => return *id == g,
                Node::Split(axis, parts) => {
                    let part = if right && *axis == Axis::Cols {
                        parts.last()
                    } else {
                        parts.first()
                    };
                    match part {
                        Some((_, n)) => n,
                        None => return false,
                    }
                }
            };
        }
    }

    /// The divider after part `after` of the split at `path`.
    pub fn divider(&self, axis: Axis, path: &[usize], after: usize) -> Divider {
        Divider {
            axis,
            path: path.to_vec(),
            after,
            rev: self.rev,
        }
    }

    /// Moves divider `d` to (`x`, `y`) of the areas' `w` × `h` space. Only the two parts beside it change, and neither
    /// gets smaller than the areas in it need. Returns whether something moved.
    pub fn drag(&mut self, d: &Divider, x: f32, y: f32, w: f32, h: f32) -> bool {
        if d.rev != self.rev {
            return false;
        }
        let mut space = Space {
            x: 0.0,
            y: 0.0,
            w,
            h,
        };
        let mut node = &mut self.root;
        for &k in &d.path {
            let Node::Split(axis, parts) = node else {
                return false;
            };
            if k >= parts.len() {
                return false;
            }
            space = part_space(*axis, parts, k, space);
            node = &mut parts[k].1;
        }
        let Node::Split(axis, parts) = node else {
            return false;
        };
        let k = d.after;
        if k + 1 >= parts.len() {
            return false;
        }
        let gaps = GAP * (parts.len() - 1) as f32;
        let (pos, free) = match axis {
            Axis::Cols => (x - space.x, space.w - gaps),
            Axis::Rows => (y - space.y, space.h - gaps),
        };
        if free <= 0.0 {
            return false;
        }
        let before: f32 = parts[..k].iter().map(|(s, _)| *s).sum();
        let both = parts[k].0 + parts[k + 1].0;
        let least = |n: &Node| n.least(*axis) / free;
        let (lo, hi) = (least(&parts[k].1), both - least(&parts[k + 1].1));
        if lo > hi {
            return false; // no room to move it
        }
        let want = (pos - GAP * k as f32 - GAP / 2.0) / free - before;
        let to = want.clamp(lo, hi);
        if (to - parts[k].0).abs() < 1e-4 {
            return false;
        }
        parts[k].0 = to;
        parts[k + 1].0 = both - to;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tree is one the module comment allows: no split in a split along the same axis, two parts or more, shares
    /// that sum to 1, no area twice.
    fn sound(g: &Areas) {
        fn walk(n: &Node, above: Option<Axis>) {
            if let Node::Split(axis, parts) = n {
                assert_ne!(Some(*axis), above, "nested along one axis: {n:?}");
                assert!(parts.len() > 1, "{n:?}");
                let sum: f32 = parts.iter().map(|(s, _)| *s).sum();
                assert!((sum - 1.0).abs() < 1e-3, "{sum}: {n:?}");
                parts.iter().for_each(|(_, n)| walk(n, Some(*axis)));
            }
        }
        walk(&g.root, None);
        let mut ids = g.ids();
        assert!(ids.contains(&g.front), "{g:?}");
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), g.len());
    }

    #[test]
    fn a_new_area_goes_to_the_side_asked_for() {
        for (side, order, axis) in [
            (Side::Right, [0, 1], Axis::Cols),
            (Side::Left, [1, 0], Axis::Cols),
            (Side::Below, [0, 1], Axis::Rows),
            (Side::Above, [1, 0], Axis::Rows),
        ] {
            let mut g = Areas::default();
            assert_eq!(g.split(FIRST, side), Some(1));
            assert_eq!(g.ids(), order, "{side:?}");
            assert!(matches!(&g.root, Node::Split(a, _) if *a == axis));
            assert_eq!(
                g.front(),
                FIRST,
                "the caller decides what comes to the front"
            );
            sound(&g);
        }
    }

    #[test]
    fn areas_nest_and_share_only_the_space_of_the_one_they_came_from() {
        let mut g = Areas::default();
        g.split(0, Side::Right); // 0 | 1
        g.split(1, Side::Below); // 0 | (1 / 2)
        g.split(0, Side::Right); // 0 | 3 | (1 / 2)
        assert_eq!(g.ids(), [0, 3, 1, 2]);
        sound(&g);
        let a = g.spaces(1010.0, 505.0);
        let of = |id| a.iter().find(|(g, _)| *g == id).unwrap().1;
        assert_eq!((of(0).w, of(3).w, of(1).w), (250.0, 250.0, 500.0));
        assert_eq!((of(1).h, of(2).h, of(2).y), (250.0, 250.0, 255.0));
        assert_eq!(of(1).x, 510.0);
        assert_eq!(of(0).h, 505.0);
        assert_eq!(g.width(3, 1010.0), 250.0);
        assert!(g.in_corner(0, false) && g.in_corner(1, true));
        assert!(!g.in_corner(2, true) && !g.in_corner(3, false));
        let edge = |right| -> Vec<u64> {
            let at = |id: &u64| {
                if right {
                    g.at_right_edge(*id)
                } else {
                    g.at_left_edge(*id)
                }
            };
            g.ids().into_iter().filter(at).collect()
        };
        assert_eq!((edge(false), edge(true)), (vec![0], vec![1, 2]));
    }

    #[test]
    fn six_areas_are_the_most() {
        let mut g = Areas::default();
        for n in 1..MAX as u64 {
            assert_eq!(g.split(n - 1, Side::Right), Some(n));
        }
        assert_eq!(g.split(0, Side::Below), None);
        assert_eq!(g.len(), MAX);
        assert_eq!(
            Areas::default().split(77, Side::Right),
            None,
            "no such area"
        );
    }

    /// The space goes to the neighbour, which also comes to the front, and the tree stays in its one shape.
    #[test]
    fn an_area_that_goes_leaves_its_space_and_the_front_to_its_neighbour() {
        let mut g = Areas::default();
        g.split(0, Side::Right);
        g.split(1, Side::Below);
        g.split(2, Side::Right); // 0 | (1 / (2 | 3))
        g.set_front(1);
        g.remove(1); // 0 | 2 | 3: the inner row joins the outer one
        assert_eq!(g.ids(), [0, 2, 3]);
        assert_eq!(g.front(), 2);
        sound(&g);
        assert_eq!(g.width(2, 1010.0), 250.0);
        g.set_front(0);
        g.remove(3);
        assert_eq!(g.front(), 0, "the front stays when another area goes");
        g.remove(2);
        assert_eq!(g.ids(), [0]);
        g.remove(0);
        assert_eq!(g.ids(), [0], "never without an area");
        sound(&g);
    }

    #[test]
    fn every_order_of_adding_and_removing_keeps_the_tree_sound() {
        // A small generator: the same walk every run.
        let mut seed = 7u64;
        let mut roll = |n: usize| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        let mut g = Areas::default();
        for _ in 0..4000 {
            let ids = g.ids();
            let at = ids[roll(ids.len())];
            match roll(7) {
                0..=2 => {
                    let side = [Side::Right, Side::Left, Side::Above, Side::Below][roll(4)];
                    assert_eq!(g.split(at, side).is_some(), ids.len() < MAX);
                }
                3 | 4 => g.remove(at),
                5 => {
                    g.set_front(at);
                }
                _ => g.arrange([Axis::Cols, Axis::Rows][roll(2)]),
            }
            sound(&g);
            assert_eq!(g.spaces(1600.0, 900.0).len(), g.len());
        }
    }

    #[test]
    fn the_next_area_goes_round_the_window() {
        let mut g = Areas::default();
        assert_eq!(g.step(false), 0);
        g.split(0, Side::Right);
        g.split(1, Side::Right);
        assert_eq!((g.step(false), g.step(true)), (1, 2));
        assert!(g.set_front(2));
        assert_eq!((g.step(false), g.step(true)), (0, 1));
        assert!(!g.set_front(2), "it is in front already");
        assert!(!g.set_front(9), "no such area");
        assert_eq!(g.front(), 2);
    }

    #[test]
    fn a_divider_moves_only_the_parts_beside_it_and_keeps_them_usable() {
        let mut g = Areas::default();
        g.split(0, Side::Right);
        g.split(1, Side::Right); // 0: 1/2, 1: 1/4, 2: 1/4
        g.arrange(Axis::Cols);
        let (w, h) = (1210.0, 600.0);
        let d = g.divider(Axis::Cols, &[], 0);
        assert!(g.drag(&d, 552.5, 10.0, w, h));
        assert!((g.width(0, w) - 550.0).abs() < 0.1);
        assert!((g.width(1, w) - 250.0).abs() < 0.1);
        assert!(
            (g.width(2, w) - 400.0).abs() < 0.1,
            "the third keeps its size"
        );
        assert!(g.drag(&d, 5000.0, 10.0, w, h));
        assert!((g.width(1, w) - MIN_W).abs() < 0.1, "{}", g.width(1, w));
        assert!(g.drag(&d, -50.0, 10.0, w, h));
        assert!((g.width(0, w) - FIRST_MIN_W).abs() < 0.1);
        assert!(!g.drag(&d, -60.0, 10.0, w, h), "it is at the end already");
        g.equalize();
        assert!((g.width(0, w) - 400.0).abs() < 0.1);
        // Too narrow for three areas: nothing moves, nothing goes wrong.
        assert!(!g.drag(&d, 100.0, 0.0, 300.0, h));
        // A divider of an arrangement that is gone.
        g.remove(1);
        assert!(!g.drag(&d, 300.0, 0.0, w, h));
        sound(&g);
    }

    #[test]
    fn a_divider_inside_a_part_is_measured_from_that_part() {
        let mut g = Areas::default();
        g.split(0, Side::Below);
        g.split(1, Side::Right); // 0 / (1 | 2)
        let d = g.divider(Axis::Cols, &[1], 0);
        assert!(g.drag(&d, 302.5, 700.0, 1005.0, 1005.0));
        assert!((g.width(1, 1005.0) - 300.0).abs() < 0.1);
        let d = g.divider(Axis::Rows, &[], 0);
        assert!(g.drag(&d, 0.0, 302.5, 1005.0, 1005.0));
        let a = g.spaces(1005.0, 1005.0);
        assert!((a[0].1.h - 300.0).abs() < 0.1 && (a[2].1.h - 700.0).abs() < 0.1);
    }
}
