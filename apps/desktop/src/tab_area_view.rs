//! Tab areas (TERM-129): the main window in parts, each with its own tab bar and its own tab in front.
//!
//! An area is one more strip of the main window (`strips.rs`): the tabs keep their one list, and a tab moves between
//! areas as it moves between windows, with the same terminal views and connections. Where the areas are is
//! [`crate::tab_areas`]. The first area holds Hosts, which never closes, so it is always there; it also holds every
//! page, remote desktop and web page. Only terminal tabs go to other areas.
//!
//! One area is in front: "the strip of the main window" ([`Workspace::strip_in`]) is that one, so the keyboard, new
//! tabs, the commands, the status bar and Next tab all mean it. It changes with a click into another area, with
//! "Next tab area", and with whatever puts the keyboard into another area's terminal ([`Workspace::watch_areas`]):
//! the marked area is always the one that gets the typing.

use super::strips::{MAIN_STRIP, Strip, WinId};
use super::*;
use crate::tab_areas::{self, Axis, Divider, Node, Side};
use gpui::{CursorStyle, DragMoveEvent, MouseUpEvent};
use myxterm_l10n::tr;
use myxterm_tab_groups::Onto;

/// Why a tab can't go to another area.
pub(crate) fn terminal_only() -> &'static str {
    tr!(
        ctx = "tab menu",
        "Only terminal tabs can move to another tab area"
    )
}

/// Why there can't be one more area.
pub(crate) fn no_more() -> &'static str {
    tr!("Not enough room: a window holds at most 6 tab areas")
}

/// Why the only tab of an area can't start a new one.
pub(crate) fn already_alone() -> &'static str {
    tr!(
        ctx = "tab menu",
        "This tab already has a tab area of its own"
    )
}

/// Why the commands for several areas do nothing.
pub(crate) fn only_one() -> &'static str {
    tr!("There is only one tab area")
}

/// Why the first area doesn't close.
pub(crate) fn first_stays() -> &'static str {
    tr!("This tab area holds Hosts, so it stays")
}

/// Why nothing about areas works in a detached window.
pub(crate) fn main_only() -> &'static str {
    tr!("Tab areas are only in the main window")
}

impl Workspace {
    /// Whether strip `s` is a window of its own, not an area of the main window.
    pub(super) fn is_detached(&self, s: usize) -> bool {
        self.strips.get(s).is_some_and(|x| x.win != WinId::MAIN)
    }

    /// The strips of the main window, one per area. They come before every detached window's.
    pub(super) fn main_strips(&self) -> std::ops::Range<usize> {
        let end = self.strips.iter().take_while(|s| s.win == WinId::MAIN);
        0..end.count()
    }

    pub(super) fn has_areas(&self) -> bool {
        self.main_strips().len() > 1
    }

    /// The strip of area `g`, while it is there.
    pub(super) fn strip_of_area(&self, g: u64) -> Option<usize> {
        self.main_strips().find(|&s| self.strips[s].area == g)
    }

    /// The strip of the area in front.
    pub(super) fn front_strip(&self) -> usize {
        self.strip_of_area(self.areas.front()).unwrap_or(MAIN_STRIP)
    }

    /// A new empty area on `side` of the one in front of the main window; its strip. The caller fills it.
    fn add_area(&mut self, beside: u64, side: Side) -> Option<usize> {
        let area = self.areas.split(beside, side)?;
        let at = self.main_strips().end;
        let mut strip = Strip::new(WinId::MAIN, Some(self.main));
        strip.area = area;
        self.strips.insert(at, strip);
        Some(at)
    }

    /// Areas left without tabs go, and their space to their neighbours. Tab indices stay as they are. Returns whether
    /// the area in front was one of them.
    pub(super) fn prune_areas(&mut self) -> bool {
        let front = self.areas.front();
        for s in self.main_strips().skip(1).rev() {
            if self.strip_range(s).is_empty() {
                let gone = self.strips.remove(s);
                self.areas.remove(gone.area);
            }
        }
        self.areas.front() != front
    }

    /// Strip `s` may show another tab than before without the keyboard going there (its tab left or closed): what
    /// [`Self::activate`] does for a tab that is merely visible. A tab that stays shown stays as it is: its Files dock
    /// never moves for something that happens elsewhere (BUG-075).
    pub(super) fn shown_changed(&mut self, s: usize, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.tabs.get(self.active_of(s)).map(Tab::key);
        if self.strips[s].shown == now {
            return;
        }
        self.strips[s].shown = now;
        self.settle_dock(s, cx);
        if self.dock_visible(s, cx) {
            self.ensure_files(s, cx);
        }
        self.show_desktops(s, window, cx);
    }

    /// A tab left without being closed (it joined another one, or its pane moved): what it uncovered in its area is on
    /// screen now.
    pub(super) fn areas_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for s in self.main_strips() {
            self.shown_changed(s, window, cx);
        }
    }

    /// After tabs closed: empty areas go, the other areas show what they have now, and the keyboard goes to the tab
    /// in front of the area in front.
    pub(super) fn after_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prune_areas();
        let here = self.strip_in(window);
        if !self.is_detached(here) {
            for s in self.main_strips().filter(|&s| s != here) {
                self.shown_changed(s, window, cx);
            }
        }
        let next = self.active_of(here);
        self.activate(next, window, cx);
    }

    /// Why tab `i` can't go to another area now, if it can't.
    pub(super) fn area_move_blocked(&self, i: usize) -> Option<&'static str> {
        if self.is_detached(self.strip_of(i)) {
            return Some(main_only());
        }
        match self.tabs.get(i) {
            Some(Tab::Terminal(_)) => self.move_blocked(),
            // A terminal tab that isn't connected yet (after a restart, or reopened).
            Some(Tab::Cold(t)) if !self.is_cold_desktop(t) => self.move_blocked(),
            _ => Some(terminal_only()),
        }
    }

    /// Why there can't be one more area now, if there can't.
    pub(super) fn new_area_blocked(&self) -> Option<&'static str> {
        (self.areas.len() >= tab_areas::MAX).then(no_more)
    }

    /// Why tab `i` can't start a new area now, if it can't.
    pub(super) fn to_new_area_blocked(&self, i: usize) -> Option<&'static str> {
        self.area_move_blocked(i)
            .or_else(|| self.new_area_blocked())
            .or_else(|| (self.strip_range(self.strip_of(i)).len() == 1).then(already_alone))
    }

    /// "Move tab › New tab area ›": terminal tab `i` goes into a new area on `side` of its own.
    pub(super) fn tab_to_new_area(
        &mut self,
        i: usize,
        side: Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(why) = self.to_new_area_blocked(i) {
            return self.say(why, cx);
        }
        let from = self.strips[self.strip_of(i)].area;
        if let Some(s) = self.add_area(from, side) {
            let g = self.strips[s].area;
            self.tab_to_area(i, g, Onto::End, window, cx);
        }
    }

    /// Terminal tab `i` goes to area `g`, to where `onto` says there. The same views and connections; the area it leaves
    /// shows its neighbour, and goes when it was the last one.
    pub(super) fn tab_to_area(
        &mut self,
        i: usize,
        g: u64,
        onto: Onto,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(why) = self.area_move_blocked(i) {
            return self.say(why, cx);
        }
        let from = self.strip_of(i);
        let Some(to) = self.strip_of_area(g).filter(|to| *to != from) else {
            return;
        };
        let left = self.strips[from].area;
        let key = self.tabs[i].key();
        self.leave_group_behind(i);
        let tab = self.take_tab(i);
        let at = self.push_tab(to, tab);
        if onto != Onto::End {
            self.drop_tab_on(at, onto, cx);
        }
        let at = self.tab_index(key).unwrap_or(at);
        self.prune_areas();
        // Before the keyboard goes to the tab: a remote desktop that is uncovered may connect, and takes it.
        if let Some(s) = self.strip_of_area(left) {
            self.shown_changed(s, window, cx);
        }
        self.activate(at, window, cx);
        self.tabs_changed(cx);
        cx.notify();
    }

    /// "New tab area ›" on a tab bar and the commands: a new area beside the one in front, with a new tab, as "+"
    /// opens it. "+" that asks first (New session, Connect) would leave the area empty: a local terminal then.
    pub(super) fn new_area(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        use crate::app_settings::PlusOpens;
        if self.is_detached(self.strip_in(window)) {
            return self.say(main_only(), cx);
        }
        if let Some(why) = self.move_blocked().or_else(|| self.new_area_blocked()) {
            return self.say(why, cx);
        }
        let before = self.areas.front();
        let Some(s) = self.add_area(before, side) else {
            return;
        };
        let g = self.strips[s].area;
        self.areas.set_front(g);
        let entry = (self.plus_opens == PlusOpens::Saved)
            .then(|| self.stored_session(self.plus_session.as_deref()?).cloned())
            .flatten()
            .filter(|e| match e.kind {
                Kind::Ssh | Kind::Mosh | Kind::Telnet | Kind::Serial | Kind::Local => true,
                // Their tabs are in the first area.
                Kind::Rdp | Kind::Vnc | Kind::Web | Kind::Ftp | Kind::S3 => false,
            });
        match entry {
            // Also when it is open already: "+" would only show that tab, and there would be no new area.
            Some(e) => self.open_entry(&e, true, window, cx),
            None => self.open_local(window, cx),
        }
        // Its password is read first and it opens later, in the area in front then: a shell until it comes.
        if self.strip_range(s).is_empty() && self.areas.front() == g {
            self.open_local(window, cx);
        }
        // Nothing opened there (a saved remote desktop goes to the first area, a shell didn't start): no empty area.
        if self.strip_range(s).is_empty() {
            let went = self.areas.front() == g;
            self.prune_areas();
            if went {
                self.areas.set_front(before);
            }
        }
        cx.notify();
    }

    /// The keyboard goes to area `g`, on the tab it shows.
    pub(super) fn focus_area(&mut self, g: u64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(s) = self.strip_of_area(g) {
            self.activate(self.active_of(s), window, cx);
        }
    }

    /// "Next tab area" / "Previous tab area".
    pub(super) fn step_area(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        match self.areas_blocked(window) {
            Some(why) => self.say(why, cx),
            None => self.focus_area(self.areas.step(back), window, cx),
        }
    }

    /// All areas side by side, or one below the other; the same size each.
    pub(super) fn arrange_areas(&mut self, axis: Axis, window: &Window, cx: &mut Context<Self>) {
        match self.areas_blocked(window) {
            Some(why) => self.say(why, cx),
            None => {
                self.areas.arrange(axis);
                cx.notify();
            }
        }
    }

    pub(super) fn equal_areas(&mut self, window: &Window, cx: &mut Context<Self>) {
        match self.areas_blocked(window) {
            Some(why) => self.say(why, cx),
            None => {
                self.areas.equalize();
                cx.notify();
            }
        }
    }

    /// "Close this tab area": its tabs close, through the close guard; the area goes with the last of them. With a pinned
    /// tab among them it always asks: "Close other tabs" leaves those open (APP-126).
    pub(super) fn close_area(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.strip_in(window);
        match self.close_area_blocked(s) {
            Some(why) => self.say(why, cx),
            None => {
                let tabs: Vec<usize> = self.strip_range(s).collect();
                let pinned = self.pinned_in(&tabs) > 0;
                self.request_close_if(tabs, pinned, window, cx)
            }
        }
    }

    /// Why "Close this tab area" can't act on strip `s`, if it can't.
    pub(super) fn close_area_blocked(&self, s: usize) -> Option<&'static str> {
        if self.is_detached(s) {
            Some(main_only())
        } else if !self.has_areas() {
            Some(only_one())
        } else {
            (s == MAIN_STRIP).then(first_stays)
        }
    }

    /// Why the commands about several areas do nothing in `window`, if they do.
    fn areas_blocked(&self, window: &Window) -> Option<&'static str> {
        self.several_blocked(self.strip_in(window))
    }

    fn several_blocked(&self, s: usize) -> Option<&'static str> {
        if self.is_detached(s) {
            Some(main_only())
        } else {
            (!self.has_areas()).then(only_one)
        }
    }

    /// Why area command `id` can't run from strip `s` now (the menus grey it).
    pub(super) fn area_command_blocked(&self, s: usize, id: &str) -> Option<&'static str> {
        match id {
            "a-area-right" | "a-area-left" | "a-area-above" | "a-area-below" => self
                .is_detached(s)
                .then(main_only)
                .or_else(|| self.new_area_blocked()),
            "a-area-close" => self.close_area_blocked(s),
            _ => self.several_blocked(s),
        }
    }

    fn say(&mut self, why: &str, cx: &mut Context<Self>) {
        self.info = Some(why.to_owned());
        cx.notify();
    }

    /// What the tab menu says about areas for tab `i`; `None` in a detached window.
    pub(super) fn area_facts(&self, i: usize, cx: &App) -> Option<crate::tab_menu::AreaFacts> {
        let here = self.strip_of(i);
        if self.is_detached(here) {
            return None;
        }
        Some(crate::tab_menu::AreaFacts {
            new: self.to_new_area_blocked(i).map_or(Ok(()), Err),
            to: self.area_move_blocked(i).map_or(Ok(()), Err),
            others: self
                .other_areas(here)
                .into_iter()
                .filter_map(|(_, s)| self.tabs.get(self.active_of(s)))
                .map(|t| self.tab_label(t, cx))
                .collect(),
        })
    }

    /// The areas but that of strip `here`, in reading order, with their strips.
    pub(super) fn other_areas(&self, here: usize) -> Vec<(u64, usize)> {
        let ids = self.areas.ids().into_iter();
        ids.filter_map(|g| Some((g, self.strip_of_area(g)?)))
            .filter(|(_, s)| *s != here)
            .collect()
    }

    /// A press anywhere in area `g`: it comes to the front, before what was pressed acts.
    fn area_pressed(&mut self, g: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.areas.front() == g {
            return;
        }
        let s = self.strip_of_area(g).unwrap_or(MAIN_STRIP);
        let dock = self.dock_visible(s, cx);
        self.focus_area(g, window, cx);
        // Its Files column came or went: a double click's second press isn't for what is there now.
        self.clicked_arrow |= self.dock_visible(s, cx) != dock;
        // The press goes on to what it hit. A terminal there has the keyboard already, but only by this press: a PROD
        // pane sends such a press to no program (BUG-101 F4), an ADMIN pane pastes nothing (issue #360 S1).
        let views: Vec<_> = match self
            .strip_of_area(g)
            .and_then(|s| self.tabs.get(self.active_of(s)))
        {
            Some(Tab::Terminal(t)) => t.panes.iter().map(|p| p.view.clone()).collect(),
            _ => Vec::new(),
        };
        for v in &views {
            v.update(cx, |v, _| v.set_brought_by_press(true));
        }
        App::defer(cx, move |cx| {
            for v in &views {
                v.update(cx, |v, _| v.set_brought_by_press(false));
            }
        });
    }

    /// Whether the keyboard is in the area of strip `s`: in its terminal, or in anything else drawn there (its tab
    /// bar, its Files dock, a page, a remote desktop).
    fn focus_in_area(&self, s: usize, window: &Window, cx: &App) -> bool {
        self.focus_in_tab(self.active_of(s), window, cx)
            || self.strips[s]
                .space
                .as_ref()
                .is_some_and(|f| f.contains_focused(window, cx))
    }

    /// The marked area is the one that has the keyboard, however it got there. Looked at when the window draws; the
    /// change itself waits until that is done.
    pub(super) fn watch_areas(&self, window: &Window, cx: &mut Context<Self>) {
        if !self.has_areas() {
            return;
        }
        // A press on nothing that takes the keyboard (the free end of a tab bar) gives it to the area itself: it goes
        // on to the area's tab.
        let bare = |ws: &Self, s: usize, window: &Window| {
            ws.strips[s]
                .space
                .as_ref()
                .is_some_and(|f| f.is_focused(window))
        };
        let front = self.front_strip();
        if self.focus_in_area(front, window, cx) && !bare(self, front, window) {
            return;
        }
        let there = self
            .main_strips()
            .find(|&s| self.focus_in_area(s, window, cx));
        if let Some(g) = there.map(|s| self.strips[s].area) {
            self.in_main(cx, move |ws, window, cx| {
                let Some(s) = ws
                    .strip_of_area(g)
                    .filter(|&s| ws.focus_in_area(s, window, cx))
                else {
                    return;
                };
                if ws.areas.set_front(g) {
                    cx.notify();
                }
                if bare(ws, s, window) {
                    ws.refocus_active(window, cx);
                }
            });
        }
    }

    /// How wide strip `s` is drawn: the window without the sidebar and the list of tabs, or its area's part of that.
    pub(super) fn strip_width(&self, s: usize, window: &Window) -> f32 {
        let all = self.tab_area(window);
        match self.strips.get(s) {
            Some(x) if x.win == WinId::MAIN => self.areas.width(x.area, all),
            _ => all,
        }
    }

    /// Whether strip `s`'s tab bar is at its window's top left (`right`: top right) corner.
    pub(super) fn strip_in_corner(&self, s: usize, right: bool) -> bool {
        self.is_detached(s)
            || self
                .strips
                .get(s)
                .is_none_or(|x| self.areas.in_corner(x.area, right))
    }

    /// The areas, when there are several (`render` draws a single one itself).
    pub(super) fn areas_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let mut path = Vec::new();
        let root = self.areas.root().clone();
        let node = self.area_node(&root, &mut path, window, cx);
        div()
            .id("tab-areas")
            .debug_selector(|| "tab-areas".into())
            .flex_1()
            .min_h_0()
            .flex()
            .on_drag_move(
                cx.listener(|ws, ev: &DragMoveEvent<Divider>, _, cx| ws.drag_areas(ev, cx)),
            )
            .capture_any_mouse_up(cx.listener(|ws, _: &MouseUpEvent, _, cx| {
                if ws.settle_area_drag(cx) {
                    cx.notify();
                }
            }))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|ws, _: &MouseUpEvent, _, cx| {
                    if ws.settle_area_drag(cx) {
                        cx.notify();
                    }
                }),
            )
            .child(node)
            .into_any_element()
    }

    fn area_node(
        &mut self,
        node: &Node,
        path: &mut Vec<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        match node {
            Node::Area(g) => {
                let g = *g;
                let s = self.strip_of_area(g).unwrap_or(MAIN_STRIP);
                let space = self.strips[s]
                    .space
                    .get_or_insert_with(|| cx.focus_handle())
                    .clone();
                div()
                    .id(("tab-area", g as usize))
                    .track_focus(&space)
                    .debug_selector(move || format!("tab-area-{g}"))
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(match self.tab_bar(s, window, cx) {
                        Some(bar) => bar,
                        // Its tabs are in the list at the side: the mark alone.
                        None => {
                            let marked = s == self.front_strip();
                            div()
                                .debug_selector(move || format!("area-mark-{g}-{marked}"))
                                .h(px(2.0))
                                .flex_none()
                                .when(marked, |d| d.bg(c(color::ACCENT)))
                        }
                    })
                    .child(self.strip_body(s, window, cx))
                    // Above everything the area draws, and in nobody's way: what hides the terminal from the pointer
                    // (a sign-in card, the find bar, the line between two panes) must not hide the area from it.
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .capture_any_mouse_down(cx.listener(
                                move |ws, ev: &MouseDownEvent, window, cx| {
                                    if !ws.on_handle(ev.position, cx) {
                                        ws.area_pressed(g, window, cx)
                                    }
                                },
                            )),
                    )
                    .into_any_element()
            }
            Node::Split(axis, parts) => {
                let mut d = div().flex_1().min_w_0().min_h_0().flex();
                if *axis == Axis::Rows {
                    d = d.flex_col();
                }
                for (k, (share, part)) in parts.iter().enumerate() {
                    if k > 0 {
                        d = d.child(self.area_divider(*axis, path, k - 1, cx));
                    }
                    path.push(k);
                    let inner = self.area_node(part, path, window, cx);
                    path.pop();
                    d = d.child(
                        div()
                            .flex_grow(*share)
                            .flex_shrink(1.0)
                            .flex_basis(px(0.0))
                            .min_w_0()
                            .min_h_0()
                            .flex()
                            .child(inner),
                    );
                }
                d.into_any_element()
            }
        }
    }

    /// The line between two areas, wide enough to grab: drag, or double-click for equal sizes.
    fn area_divider(
        &self,
        axis: Axis,
        path: &[usize],
        after: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let d = self.areas.divider(axis, path, after);
        let name: gpui::SharedString = format!("area-line-{path:?}-{after}").into();
        let sel = name.to_string();
        let line = div().bg(c(color::BORDER));
        div()
            .id(name)
            .debug_selector(move || sel)
            .flex_none()
            .flex()
            .justify_center()
            .items_center()
            .bg(c(color::APP))
            .map(|x| match axis {
                Axis::Cols => x
                    .w(px(tab_areas::GAP))
                    .cursor(CursorStyle::ResizeLeftRight)
                    .child(line.w(px(1.0)).h_full()),
                Axis::Rows => x
                    .h(px(tab_areas::GAP))
                    .cursor(CursorStyle::ResizeUpDown)
                    .child(line.h(px(1.0)).w_full()),
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|ws, ev: &MouseDownEvent, window, cx| {
                    // The keyboard stays where it is.
                    window.prevent_default();
                    if ev.click_count >= 2 {
                        ws.equal_areas(window, cx);
                    }
                }),
            )
            .on_drag(d, |_, _, _, cx| cx.new(|_| pane_split::NoPreview))
            .tooltip(crate::files_panel::tip(
                tr!("Drag to resize · double-click for equal sizes"),
                &[],
            ))
    }

    fn drag_areas(&mut self, ev: &DragMoveEvent<Divider>, cx: &mut Context<Self>) {
        let d = ev.drag(cx).clone();
        if self.area_drag.is_none() {
            // The terminals keep their size until the drag ends: one window change each, not one per step.
            self.hold_shown(true, cx);
            self.area_drag = Some(d.clone());
        }
        let (at, space) = (ev.event.position - ev.bounds.origin, ev.bounds.size);
        if self.areas.drag(
            &d,
            f32::from(at.x),
            f32::from(at.y),
            f32::from(space.width),
            f32::from(space.height),
        ) {
            cx.notify();
        }
    }

    /// Ends a divider drag; returns whether one was running.
    pub(super) fn settle_area_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let was = self.area_drag.take().is_some();
        if was {
            self.hold_shown(false, cx);
        }
        was
    }

    fn hold_shown(&mut self, hold: bool, cx: &mut Context<Self>) {
        // Released everywhere: a tab may have gone behind another one during the drag.
        for i in 0..self.tabs.len() {
            if !hold || self.is_shown(i) {
                self.hold_tab(i, hold, cx);
            }
        }
    }
}

#[cfg(test)]
mod ui_tests {
    use super::super::hosts_ui_tests::{in_profile, open};
    use super::super::tab_window::ui_tests::*;
    use super::*;
    use gpui::{Bounds, Modifiers, Pixels, TestAppContext, VisualTestContext};
    use std::sync::atomic::Ordering;

    fn bounds(id: &'static str, cx: &mut VisualTestContext) -> Bounds<Pixels> {
        cx.run_until_parked();
        cx.debug_bounds(id)
            .unwrap_or_else(|| panic!("{id} isn't drawn"))
    }

    fn drawn(id: &'static str, cx: &mut VisualTestContext) -> bool {
        cx.run_until_parked();
        cx.debug_bounds(id).is_some()
    }

    fn click(at: gpui::Point<Pixels>, cx: &mut VisualTestContext) {
        cx.simulate_click(at, Modifiers::default());
        cx.run_until_parked();
    }

    fn drag(from: gpui::Point<Pixels>, to: gpui::Point<Pixels>, cx: &mut VisualTestContext) {
        let none = Modifiers::default();
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        for k in 1..=4 {
            let at = from + (to - from) * (k as f32 / 4.0);
            cx.simulate_mouse_move(at, MouseButton::Left, none);
        }
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        cx.run_until_parked();
    }

    /// What was typed into `t` so far, once it is `want` (the session's writer runs on its own thread).
    fn typed(t: &Scripted, want: &str) -> String {
        let now = || String::from_utf8_lossy(&t.written.lock().expect("typed")).into_owned();
        for _ in 0..300 {
            if now() == want {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        now()
    }

    fn main_of(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> gpui::AnyWindowHandle {
        ws.read_with(cx, |ws, _| ws.main)
    }

    /// The areas in reading order, and the one in front.
    fn areas(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> (Vec<u64>, u64) {
        ws.read_with(cx, |ws, _| {
            let ids = ws.areas.ids();
            assert_eq!(ids.len(), ws.main_strips().len(), "one strip per area");
            assert!(ids.iter().all(|g| ws.strip_of_area(*g).is_some()));
            (ids, ws.areas.front())
        })
    }

    /// The tab of `t` goes into a new area on `side`.
    fn split_off(ws: &Entity<Workspace>, t: &Scripted, side: Side, cx: &mut VisualTestContext) {
        let i = place(ws, &t.view, cx).0;
        in_main_window(ws, cx, |ws, window, cx| {
            ws.tab_to_new_area(i, side, window, cx)
        });
        cx.run_until_parked();
    }

    #[test]
    fn a_tab_moves_to_a_area_and_back_with_its_session() {
        in_profile("workspace::tab_area_view::ui_tests::session_moves_child");
    }

    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by a_tab_moves_to_a_area_and_back_with_its_session"]
    fn session_moves_child(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (ws, cx) = open(cx, 0);
        let a = scripted_tab(&ws, cx);
        let b = scripted_tab(&ws, cx);
        let main = main_of(&ws, cx);
        b.tx.send(b"one\r\n".to_vec()).expect("send");
        wait_for(&b.view, "one", cx);
        assert!(!drawn("tab-area-0", cx), "one area: drawn as it always was");

        split_off(&ws, &b, Side::Right, cx);
        assert_eq!(areas(&ws, cx), (vec![0, 1], 1));
        assert_eq!(place(&ws, &b.view, cx).1, 1);
        assert_eq!(windows(cx), 1, "no window of its own");
        assert!(
            focused_in(&b.view, main, cx),
            "the moved tab has the keyboard"
        );
        let (l, r) = (bounds("tab-area-0", cx), bounds("tab-area-1", cx));
        assert!(l.right() < r.left() && l.top() == r.top() && l.bottom() == r.bottom());
        assert!((f32::from(l.size.width) - f32::from(r.size.width)).abs() < 1.0);
        assert!(
            ws.read_with(cx, |ws, _| ws.is_shown(a.ti) && ws.is_shown(b.ti)),
            "both areas show their tab"
        );
        b.tx.send(b"two\r\n".to_vec()).expect("send");
        wait_for(&b.view, "two", cx);

        // Back to the first area, from the tab's menu.
        let key = ws.read_with(cx, |ws, _| ws.tabs[place_of(ws, &b.view)].key());
        in_main_window(&ws, cx, |ws, window, cx| {
            ws.run_menu_action(Some(key), crate::tab_menu::Action::ToArea(0), window, cx)
        });
        cx.run_until_parked();
        assert_eq!(areas(&ws, cx), (vec![0], 0), "the empty area is gone");
        assert!(!drawn("tab-area-0", cx));
        assert!(focused_in(&b.view, main, cx));
        b.tx.send(b"three\r\n".to_vec()).expect("send");
        assert_eq!(wait_for(&b.view, "three", cx), "one\ntwo\nthree");
        assert_eq!(b.opened.load(Ordering::SeqCst), 1, "nothing reconnected");
    }

    fn place_of(ws: &Workspace, v: &Entity<TerminalView>) -> usize {
        ws.tab_of_view(v).expect("the tab is open")
    }

    #[test]
    fn typing_goes_to_the_marked_area_only() {
        in_profile("workspace::tab_area_view::ui_tests::typing_child");
    }

    /// The mark, the keyboard and the area of new tabs are one thing, whatever moved the keyboard: a click into the
    /// other terminal, a command, or a focus that nothing here asked for.
    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by typing_goes_to_the_marked_area_only"]
    fn typing_child(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (ws, cx) = open(cx, 0);
        let a = scripted_tab(&ws, cx);
        let b = scripted_tab(&ws, cx);
        split_off(&ws, &b, Side::Below, cx);
        let marked = |cx: &mut VisualTestContext| {
            let on = (drawn("area-mark-0-true", cx), drawn("area-mark-1-true", cx));
            assert_ne!(on.0, on.1, "exactly one area is marked");
            u64::from(on.1)
        };
        assert_eq!(marked(cx), 1);
        cx.simulate_input("b1");
        let first = bounds("tab-area-0", cx);
        click(first.center(), cx);
        assert_eq!((marked(cx), areas(&ws, cx).1), (0, 0));
        cx.simulate_input("a1");
        in_main_window(&ws, cx, |ws, window, cx| ws.step_area(false, window, cx));
        assert_eq!(marked(cx), 1);
        cx.simulate_input("b2");
        // The keyboard gets there some other way: the mark follows it.
        let focus = a.view.read_with(cx, |v, cx| v.focus_handle(cx));
        cx.update(|window, cx| window.focus(&focus, cx));
        cx.run_until_parked();
        assert_eq!((marked(cx), areas(&ws, cx).1), (0, 0));
        cx.simulate_input("a2");
        cx.run_until_parked();
        assert_eq!(typed(&a, "a1a2"), "a1a2");
        assert_eq!(typed(&b, "b1b2"), "b1b2");
        // Next tab stays in its area: there is only one terminal and Hosts in the first, one tab in the second.
        in_main_window(&ws, cx, |ws, window, cx| ws.step_area(false, window, cx));
        cx.dispatch_action(NextTab);
        cx.run_until_parked();
        assert_eq!(areas(&ws, cx).1, 1);
        assert!(ws.read_with(cx, |ws, _| ws.is_shown(place_of(ws, &b.view))));
    }

    #[test]
    fn a_session_that_ends_elsewhere_leaves_the_keyboard_alone() {
        in_profile("workspace::tab_area_view::ui_tests::ends_child");
    }

    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by a_session_that_ends_elsewhere_leaves_the_keyboard_alone"]
    fn ends_child(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (ws, cx) = open(cx, 0);
        let a = scripted_tab(&ws, cx);
        let b = scripted_tab(&ws, cx);
        let c1 = scripted_tab(&ws, cx);
        let main = main_of(&ws, cx);
        split_off(&ws, &c1, Side::Right, cx); // a b | c1
        // `a` ends in the first area, `b` is the tab in front there: it stays that.
        a.view
            .update(cx, |_, cx| cx.emit(TerminalEvent::CloseRequested));
        cx.run_until_parked();
        assert!(focused_in(&c1.view, main, cx));
        assert_eq!(areas(&ws, cx), (vec![0, 1], 1));
        assert!(ws.read_with(cx, |ws, _| ws.is_shown(place_of(ws, &b.view))));
        // `b` ends: Hosts is what that area shows now, and still nothing moves here.
        b.view
            .update(cx, |_, cx| cx.emit(TerminalEvent::CloseRequested));
        cx.run_until_parked();
        cx.simulate_input("x");
        cx.run_until_parked();
        assert!(focused_in(&c1.view, main, cx));
        assert_eq!(typed(&c1, "x"), "x");
        // The last tab of the area in front ends: the area goes, and the keyboard goes to the one beside it.
        c1.view
            .update(cx, |_, cx| cx.emit(TerminalEvent::CloseRequested));
        cx.run_until_parked();
        assert_eq!(areas(&ws, cx), (vec![0], 0));
        assert!(cx.update(|w, cx| ws.read(cx).home_focus.is_focused(w)));
    }

    #[test]
    fn a_background_tab_that_ends_leaves_the_shown_tab() {
        in_profile("workspace::tab_area_view::ui_tests::background_child");
    }

    /// Also without tab areas: the session of a tab before the shown one ends, and the shown tab stays shown.
    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by a_background_tab_that_ends_leaves_the_shown_tab"]
    fn background_child(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (ws, cx) = open(cx, 0);
        let a = scripted_tab(&ws, cx);
        let b = scripted_tab(&ws, cx);
        let _c = scripted_tab(&ws, cx);
        let i = place(&ws, &b.view, cx).0;
        in_main_window(&ws, cx, |ws, window, cx| ws.activate(i, window, cx));
        a.view
            .update(cx, |_, cx| cx.emit(TerminalEvent::CloseRequested));
        cx.run_until_parked();
        assert!(ws.read_with(cx, |ws, _| ws.is_shown(place_of(ws, &b.view))));
        cx.simulate_input("x");
        cx.run_until_parked();
        assert_eq!(typed(&b, "x"), "x");
    }

    #[test]
    fn a_tab_that_is_not_connected_moves_too() {
        in_profile("workspace::tab_area_view::ui_tests::cold_child");
    }

    /// After a restart: tabs not connected yet can be put into areas. The tab with the keyboard is the active one of
    /// what is saved, whichever area it is in.
    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by a_tab_that_is_not_connected_moves_too"]
    fn cold_child(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (ws, cx) = open(cx, 0);
        let a = scripted_tab(&ws, cx);
        in_main_window(&ws, cx, |ws, window, cx| {
            let pane = myxterm_sessions::workspaces::SavedPane::session("gone", "web-01", None);
            for title in ["one", "two"] {
                let saved = myxterm_sessions::workspaces::SavedTab {
                    title: Some(title.into()),
                    panes: vec![pane.clone()],
                    ..Default::default()
                };
                let t = ws.new_cold(saved, cx);
                ws.tab_names.insert(t.uid, title.into());
                ws.push_tab(MAIN_STRIP, Tab::Cold(t));
            }
            let i = ws.tabs.len() - 1;
            ws.tab_to_new_area(i, Side::Right, window, cx);
        });
        assert_eq!(areas(&ws, cx), (vec![0, 1], 1));
        assert!(drawn("tab-area-1", cx));
        ws.read_with(cx, |ws, cx| {
            assert!(matches!(ws.tabs[ws.active_of(1)], Tab::Cold(_)));
            let saved = ws.snapshot(true, cx);
            assert_eq!(saved.tabs[saved.active].title.as_deref(), Some("two"));
        });
        let first = bounds("tab-area-0", cx);
        click(first.center(), cx);
        cx.simulate_input("x");
        cx.run_until_parked();
        assert_eq!(typed(&a, "x"), "x");
    }

    #[test]
    fn a_new_area_starts_with_a_tab_and_closes_as_one() {
        in_profile("workspace::tab_area_view::ui_tests::new_area_child");
    }

    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by a_new_area_starts_with_a_tab_and_closes_as_one"]
    fn new_area_child(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (ws, cx) = open(cx, 0);
        let a = scripted_tab(&ws, cx);
        // Closing the first area is refused: Hosts is in it.
        cx.dispatch_action(CloseTabArea);
        cx.run_until_parked();
        assert!(place(&ws, &a.view, cx).0 > 0);
        cx.dispatch_action(NewAreaLeft);
        cx.run_until_parked();
        assert_eq!(areas(&ws, cx), (vec![1, 0], 1));
        let n = |cx: &mut VisualTestContext, s: usize| {
            ws.read_with(cx, |ws, _| ws.strip_range(s).len())
        };
        assert_eq!(
            (n(cx, 0), n(cx, 1)),
            (2, 1),
            "Hosts and a tab | a new terminal"
        );
        // "+" of the area opens there; a page opens in the first area and brings that to the front.
        let plus = bounds("new-tab-1", cx).center();
        click(plus, cx);
        assert_eq!((n(cx, 0), n(cx, 1)), (2, 2));
        cx.dispatch_action(OpenSettings);
        cx.run_until_parked();
        assert_eq!((n(cx, 0), areas(&ws, cx).1), (3, 0));
        cx.dispatch_action(NewTab);
        cx.run_until_parked();
        assert_eq!((n(cx, 0), n(cx, 1)), (4, 2), "new tabs follow the front");
        // Six are the most; the seventh is refused and nothing is left behind.
        for _ in 0..5 {
            cx.dispatch_action(NewAreaRight);
            cx.run_until_parked();
        }
        assert_eq!(areas(&ws, cx).0.len(), 6);
        cx.dispatch_action(AreasStacked);
        cx.run_until_parked();
        let ids = areas(&ws, cx).0;
        let tops = ["tab-area-0", "tab-area-1", "tab-area-2"].map(|g| bounds(g, cx).top());
        assert!(tops[1] < tops[0] && tops[0] != tops[2], "{ids:?} {tops:?}");
        // Close them one by one, through the close sheet where a shell runs.
        for left in (1..6).rev() {
            let f = |ws: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
                if ws.strip_in(window) == MAIN_STRIP {
                    ws.step_area(false, window, cx);
                }
                let r = ws.strip_range(ws.strip_in(window));
                ws.close_now(r.collect(), window, cx);
            };
            in_main_window(&ws, cx, f);
            cx.run_until_parked();
            assert_eq!(areas(&ws, cx).0.len(), left);
        }
        assert_eq!(n(cx, 0), 4, "the first area kept its tabs");
        assert!(place(&ws, &a.view, cx).0 > 0);
    }

    #[test]
    fn tabs_and_dividers_are_dragged_with_the_mouse() {
        in_profile("workspace::tab_area_view::ui_tests::mouse_child");
    }

    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by tabs_and_dividers_are_dragged_with_the_mouse"]
    fn mouse_child(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (ws, cx) = open(cx, 0);
        let a = scripted_tab(&ws, cx);
        let b = scripted_tab(&ws, cx);
        let c1 = scripted_tab(&ws, cx);
        split_off(&ws, &c1, Side::Right, cx); // Hosts a b | c
        // `a` onto the pill of `c`: it goes before it, and is in front.
        let from = bounds("tab-pill-1", cx).center();
        let to = bounds("tab-pill-3", cx).center();
        drag(from, to, cx);
        assert_eq!(place(&ws, &a.view, cx), (2, 1));
        assert_eq!(place(&ws, &c1.view, cx), (3, 1));
        assert_eq!(place(&ws, &b.view, cx), (1, 0));
        assert_eq!(areas(&ws, cx).1, 1);
        // Inside its area a tab is reordered, as in a single tab bar.
        let from = bounds("tab-pill-2", cx).center();
        let to = bounds("tab-pill-3", cx).center();
        drag(from, to, cx);
        assert_eq!(place(&ws, &a.view, cx), (3, 1));
        // `b` onto the other bar beside its tabs (here the "+" buttons: the bar is narrow): last there.
        let from = bounds("tab-pill-1", cx).center();
        let r = bounds("tab-area-1", cx);
        let end = gpui::point(r.right() - px(20.0), r.top() + px(18.0));
        drag(from, end, cx);
        assert_eq!(place(&ws, &b.view, cx), (3, 1));
        assert_eq!(
            ws.read_with(cx, |ws, _| ws.strip_range(0).len()),
            1,
            "Hosts stays"
        );
        // Hosts itself doesn't move.
        let hosts = bounds("tab-pill-0", cx).center();
        drag(hosts, end, cx);
        assert_eq!(ws.read_with(cx, |ws, _| ws.strip_range(0).len()), 1);

        // The divider: the terminals hold their size until it is let go, and the keyboard stays.
        let before = areas(&ws, cx);
        let line = bounds("area-line-[]-0", cx).center();
        let to = line - gpui::point(px(120.0), px(0.0));
        let w = f32::from(bounds("tab-area-0", cx).size.width);
        drag(line, to, cx);
        let now = f32::from(bounds("tab-area-0", cx).size.width);
        assert!((w - now - 120.0).abs() < 2.0, "{w} {now}");
        assert!(ws.read_with(cx, |ws, _| ws.area_drag.is_none()));
        assert_eq!(areas(&ws, cx), before);
        // A double-click: equal again.
        let line = bounds("area-line-[]-0", cx).center();
        for n in [1, 2] {
            cx.simulate_event(MouseDownEvent {
                position: line,
                button: MouseButton::Left,
                modifiers: Modifiers::default(),
                click_count: n,
                first_mouse: false,
            });
            cx.simulate_mouse_up(line, MouseButton::Left, Modifiers::default());
        }
        let now = f32::from(bounds("tab-area-0", cx).size.width);
        assert!((w - now).abs() < 1.5, "{w} {now}");
    }

    #[test]
    fn areas_and_windows_go_together() {
        in_profile("workspace::tab_area_view::ui_tests::windows_child");
    }

    /// A tab of an area goes to a window of its own and back to the area in front; the window's strip stays behind
    /// the areas', whatever comes and goes.
    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by areas_and_windows_go_together"]
    fn windows_child(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (ws, cx) = open(cx, 0);
        let a = scripted_tab(&ws, cx);
        let b = scripted_tab(&ws, cx);
        let c1 = scripted_tab(&ws, cx);
        let main = main_of(&ws, cx);
        let i = place(&ws, &c1.view, cx).0;
        in_main_window(&ws, cx, |ws, window, cx| {
            ws.move_tab_to_new_window(i, window, cx)
        });
        cx.run_until_parked();
        split_off(&ws, &b, Side::Right, cx); // a | b, and the window with c
        assert_eq!(areas(&ws, cx), (vec![0, 1], 1));
        assert_eq!(place(&ws, &b.view, cx).1, 1);
        assert_eq!(
            place(&ws, &c1.view, cx).1,
            2,
            "windows come after the areas"
        );
        let (id_b, id_c) = (b.view.entity_id(), c1.view.entity_id());
        ws.read_with(cx, |ws, _| {
            assert_eq!(ws.window_for(id_b), main);
            assert_ne!(ws.window_for(id_c), main);
            assert!(ws.is_detached(2) && !ws.is_detached(1));
        });
        // In the window there are no areas: the commands say so and do nothing.
        let w = ws.read_with(cx, |ws, _| ws.strips[2].handle.expect("open"));
        cx.cx.update(|app| {
            w.update(app, |_, window, app| {
                ws.update(app, |ws, cx| {
                    ws.new_area(Side::Right, window, cx);
                    let i = place_of(ws, &c1.view);
                    ws.tab_to_new_area(i, Side::Right, window, cx);
                    assert!(ws.area_facts(i, cx).is_none());
                })
            })
            .expect("window")
        });
        cx.run_until_parked();
        assert_eq!(areas(&ws, cx).0.len(), 2);
        // Back: into the area in front.
        cx.cx.update(|app| {
            w.update(app, |_, window, app| {
                ws.update(app, |ws, cx| {
                    ws.move_tab_to_main(place_of(ws, &c1.view), window, cx)
                })
            })
            .expect("window")
        });
        cx.run_until_parked();
        assert_eq!((windows(cx), place(&ws, &c1.view, cx).1), (1, 1));
        assert!(focused_in(&c1.view, main, cx));
        // The only tab of an area may go to a window: the area goes.
        for v in [&c1.view, &b.view] {
            let i = place(&ws, v, cx).0;
            in_main_window(&ws, cx, |ws, window, cx| {
                ws.move_tab_to_new_window(i, window, cx)
            });
            cx.run_until_parked();
        }
        assert_eq!(areas(&ws, cx), (vec![0], 0));
        assert_eq!(windows(cx), 3);
        assert_eq!(place(&ws, &a.view, cx).1, 0);
        assert_eq!((c1, b).0.opened.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_menus_lead_to_the_areas() {
        in_profile("workspace::tab_area_view::ui_tests::menus_child");
    }

    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by the_menus_lead_to_the_areas"]
    fn menus_child(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (ws, cx) = open(cx, 0);
        let a = scripted_tab(&ws, cx);
        let b = scripted_tab(&ws, cx);
        // The tab's own menu, by keyboard: Move tab, New tab area, Below.
        cx.dispatch_action(TabActions);
        cx.run_until_parked();
        for k in ["m", "e", "b", "e", "e"] {
            cx.simulate_keystrokes(k); // "b" goes back one level, to Move tab
            cx.run_until_parked();
        }
        assert_eq!(areas(&ws, cx), (vec![0, 1], 1));
        let (l, r) = (bounds("tab-area-0", cx), bounds("tab-area-1", cx));
        assert!(l.bottom() < r.top());
        assert_eq!(place(&ws, &b.view, cx).1, 1);
        // A right click on the first area's bar brings that area to the front: its menu is about it.
        let at = gpui::point(l.right() - px(20.0), l.top() + px(18.0));
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
        cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(areas(&ws, cx).1, 0);
        cx.simulate_keystrokes("l"); // Close this tab area: greyed, Hosts is in it
        cx.run_until_parked();
        assert!(ws.read_with(cx, |ws, _| ws.menu.is_some()));
        for k in ["e", "s"] {
            cx.simulate_keystrokes(k);
            cx.run_until_parked();
        }
        let (l, r) = (bounds("tab-area-0", cx), bounds("tab-area-1", cx));
        assert!(l.right() < r.left(), "side by side now");
        assert!(ws.read_with(cx, |ws, _| ws.menu.is_none()));
        let main = main_of(&ws, cx);
        assert!(
            focused_in(&a.view, main, cx),
            "the keyboard is back in the terminal"
        );
    }
}
