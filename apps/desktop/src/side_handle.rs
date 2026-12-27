//! The handle on the inner edge of the session list and of the Files panel (SESS-136): a thin strip over the panel's
//! whole height with an arrow in its middle.
//!
//! Dragged, it changes the panel's width. Dragged to where less than half of the least width would be left, the panel is
//! gone, which shows at once and counts when the button comes up; the width it had stays for the next time. A click on
//! the arrow does what the menu and the shortcut do ([`Workspace::toggle_sidebar`], [`Workspace::toggle_files`]).
//!
//! While the panel is closed, a line and the arrow stay at the window's (or tab group's) edge, over what is there: it has
//! the whole width, and only the arrow takes the mouse. Text is selected and the terminal's scroll bar moved up to the edge.
//!
//! The mouse on it never takes the keyboard, and never brings another tab group to the front. The terminals hold their
//! grid size during a drag, so each gets one window change (as with a split divider, pane_split.rs).

use super::strips::WinId;
use super::*;
use crate::files_auto;
use gpui::{CursorStyle, DragMoveEvent, MouseUpEvent};
use myxterm_l10n::tr;

/// The strip's width; the arrow fills it.
pub(crate) const W: f32 = 8.0;
const ARROW_H: f32 = 24.0;
/// A press on the arrow is a click as long as the mouse moves no further than this.
pub(crate) const UNSTEADY: f64 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Panel {
    Sessions,
    /// The Files panel of a tab bar: its window and tab group.
    Files(WinId, u64),
}

/// A view with transfers under its files.
enum Transfers {
    Dock(Entity<FilesPanel>),
    Commander(Entity<CommanderView>),
}

/// What a drag of a handle carries.
struct HandleDrag(Panel);

/// The arrow of a handle: a button of the strip's width. `flat`: the handle lies between two things one above the other
/// (transfers_pane.rs).
pub(crate) fn arrow(
    id: impl Into<gpui::ElementId>,
    what: &'static str,
    chevron: &'static str,
    flat: bool,
) -> gpui::Stateful<gpui::Div> {
    let (w, h) = if flat { (ARROW_H, W) } else { (W, ARROW_H) };
    div()
        .id(id)
        .group("side-arrow")
        .role(gpui::Role::Button)
        .aria_label(what)
        // The strip behind it isn't meant: its hint, its double click.
        .occlude()
        .relative()
        .w(px(w))
        .h(px(h))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(2.0))
        .bg(c(color::RAISED))
        .cursor_pointer()
        .hover(|s| s.bg(c(color::HOVER)))
        .child(
            icon(chevron, 10.0, color::TEXT_SECONDARY)
                .group_hover("side-arrow", |s| s.text_color(c(color::TEXT))),
        )
}

/// A drag that runs.
pub(super) struct SideDrag {
    panel: Panel,
    was_open: bool,
    /// What is drawn, and what holds once the button comes up.
    open: bool,
    /// The user's width before: it comes back when the drag ends with the panel closed.
    before: Option<f32>,
}

impl Workspace {
    /// Whether the session list is drawn: a drag of its handle shows what it will do.
    pub(super) fn sidebar_drawn(&self) -> bool {
        match &self.side_drag {
            Some(d) if d.panel == Panel::Sessions => d.open,
            _ => self.sidebar_open,
        }
    }

    /// The same for the Files dock of strip `s`.
    pub(super) fn dock_drawn(&self, s: usize, cx: &App) -> bool {
        match &self.side_drag {
            Some(d) if d.panel == self.files_panel(s) => d.open,
            _ => self.dock_visible(s, cx),
        }
    }

    /// What the session list takes from the width of `window`, with its handle.
    pub(super) fn sidebar_space(&self, window: &Window) -> f32 {
        if self.is_detached(self.strip_in(window)) {
            return 0.0;
        }
        if self.sidebar_drawn() {
            self.sidebar_w(window) + W
        } else {
            0.0
        }
    }

    /// What the Files dock of strip `s` takes from the strip's width `area`, with its handle.
    pub(super) fn dock_space(&self, s: usize, area: f32, cx: &App) -> f32 {
        if self.dock_drawn(s, cx) {
            files_auto::dock_width(area, self.files_width) + W
        } else {
            0.0
        }
    }

    /// Whether the tab that strip `s` shows can have a Files panel: one of its panes is an SSH session.
    fn can_have_files(&self, s: usize, cx: &App) -> bool {
        matches!(self.tabs.get(self.active_of(s)), Some(Tab::Terminal(t))
            if t.panes.iter().any(|p| matches!(p.view.read(cx).identity(), Identity::Ssh(_))))
    }

    fn files_panel(&self, s: usize) -> Panel {
        let strip = &self.strips[s];
        Panel::Files(strip.win, strip.group)
    }

    fn strip_of_panel(&self, panel: Panel) -> Option<usize> {
        match panel {
            Panel::Sessions => None,
            Panel::Files(win, group) => {
                (self.strips.iter()).position(|x| (x.win, x.group) == (win, group))
            }
        }
    }

    /// The content of strip `s` with its Files dock and the dock's handle, in any window.
    pub(super) fn with_dock(
        &self,
        s: usize,
        content: Option<gpui::AnyElement>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let area = self.strip_width(s, window);
        let (panel, open) = (self.files_panel(s), self.dock_drawn(s, cx));
        let clear = self.clear_of_arrow(s);
        let files_tab = matches!(self.tabs.get(self.active_of(s)), Some(Tab::Commander(_)));
        let row = div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(files_tab, |d| d.pr(px(clear)))
                    .children(content),
            )
            .when(open || self.can_have_files(s, cx), |d| {
                d.child(self.side_handle(panel, open, cx))
            })
            .when(open, |d| {
                d.child(
                    div()
                        .debug_selector(move || format!("files-dock-{s}"))
                        .w(px(files_auto::dock_width(area, self.files_width)))
                        .flex_none()
                        .pr(px(clear))
                        .child(self.files_dock(s, cx)),
                )
            });
        Self::follow_handle(row, panel, cx)
    }

    /// `row` holds the panel at one of its ends: it follows the drags of the panel's handle.
    pub(super) fn follow_handle<E: InteractiveElement>(
        row: E,
        panel: Panel,
        cx: &mut Context<Self>,
    ) -> E {
        row.on_drag_move(
            cx.listener(move |ws, ev: &DragMoveEvent<HandleDrag>, window, cx| {
                if ev.drag(cx).0 != panel {
                    return;
                }
                if let Some((_, from)) = ws.arrow_press {
                    if (ev.event.position - from).magnitude() <= UNSTEADY {
                        return;
                    }
                    ws.arrow_press = None;
                }
                let x = ev.event.position.x;
                let w = if ws.on_the_right(panel) {
                    ev.bounds.right() - x
                } else {
                    x - ev.bounds.left()
                };
                let area = f32::from(ev.bounds.size.width);
                ws.drag_side(panel, f32::from(w) - W / 2.0, area, window, cx);
            }),
        )
        .capture_any_mouse_up(cx.listener(|ws, _: &MouseUpEvent, _, cx| ws.handle_let_go(cx)))
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|ws, _: &MouseUpEvent, _, cx| ws.handle_let_go(cx)),
        )
    }

    fn on_the_right(&self, panel: Panel) -> bool {
        match panel {
            Panel::Sessions => self.sidebar_right,
            Panel::Files(..) => true,
        }
    }

    /// The handle of `panel`; `open`: the panel is beside it.
    pub(super) fn side_handle(
        &self,
        panel: Panel,
        open: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let (name, id, command) = match panel {
            Panel::Sessions => ("side-handle-sessions", 0, "a-sidebar"),
            Panel::Files(_, group) => ("side-handle-files", group, "a-files"),
        };
        let what = match (panel, open) {
            (Panel::Sessions, true) => tr!("Hide Sessions"),
            (Panel::Sessions, false) => tr!("Show Sessions"),
            (Panel::Files(..), true) => tr!("Hide Files"),
            (Panel::Files(..), false) => tr!("Show Files"),
        };
        // It points to where the panel goes.
        let arrow = if open == self.on_the_right(panel) {
            "chevron-right"
        } else {
            "chevron-left"
        };
        let selector = move |part: &str| match panel {
            Panel::Sessions => format!("{name}{part}"), // l10n: not-ui a test's name for it
            Panel::Files(_, g) => format!("{name}{part}-{g}"), // l10n: not-ui a test's name for it
        };
        let at = self.handles_at.clone();
        // What takes the mouse here: the strip, or only its arrow while the panel is closed.
        let place = gpui::canvas(
            move |b, _, _| {
                let mut at = at.borrow_mut();
                at.retain(|(p, _)| *p != panel);
                at.push((panel, b));
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let (on_strip, on_arrow) = if open {
            (Some(place), None)
        } else {
            (None, Some(place))
        };
        let button = self::arrow(("side-arrow", id), what, arrow, false)
            .debug_selector(move || selector("-arrow"))
            .children(on_arrow)
            .on_any_mouse_down(cx.listener(move |ws, ev: &MouseDownEvent, window, _| {
                window.prevent_default();
                ws.arrow_press = (ev.button == MouseButton::Left).then_some((panel, ev.position));
            }))
            .on_drag(HandleDrag(panel), |_, _, _, cx| {
                cx.new(|_| pane_split::NoPreview)
            })
            .on_click(cx.listener(move |ws, _, _, cx| ws.arrow_clicked(panel, cx)))
            .tooltip(crate::files_panel::tip(
                what,
                crate::keybinds::short_caps(command),
            ));
        let line = div().absolute().top_0().bottom_0().w(px(1.0));
        let strip = div()
            .id((name, id))
            .debug_selector(move || selector(""))
            .w(px(W))
            .flex()
            .items_center();
        if !open {
            let line = line.bg(c(color::SEPARATOR));
            let right = self.on_the_right(panel);
            return strip
                .absolute()
                .top_0()
                .bottom_0()
                .map(|d| if right { d.right_0() } else { d.left_0() })
                .child(if right { line.right_0() } else { line.left_0() })
                .child(button);
        }
        strip
            .group(name)
            .relative()
            .h_full()
            .flex_none()
            .bg(c(color::APP))
            .cursor(CursorStyle::ResizeLeftRight)
            .children(on_strip)
            .child(
                line.left(px(3.0))
                    .bg(c(color::SEPARATOR))
                    .group_hover(name, |s| s.bg(c(color::SEPARATOR_STRONG))),
            )
            .on_any_mouse_down(cx.listener(move |ws, ev: &MouseDownEvent, window, cx| {
                window.prevent_default();
                ws.arrow_press = None;
                if ev.button == MouseButton::Left && ev.click_count == 2 {
                    ws.set_side_width(panel, None, cx);
                }
            }))
            .on_drag(HandleDrag(panel), |_, _, _, cx| {
                cx.new(|_| pane_split::NoPreview)
            })
            .tooltip(crate::files_panel::tip(
                tr!("Drag to resize · double-click for the default width"),
                &[],
            ))
            .child(button)
    }

    fn arrow_clicked(&mut self, panel: Panel, cx: &mut Context<Self>) {
        self.arrow_press = None;
        self.toggle_side(panel, cx);
        // Something else is under the pointer now: the second press of a double click is for nothing.
        self.click_moved_dock = true;
    }

    /// The mouse button came up, wherever.
    fn handle_let_go(&mut self, cx: &mut Context<Self>) {
        // GPUI calls it a drag after two pixels, and then there is no click.
        if let Some((panel, _)) = self.arrow_press.take()
            && cx.has_active_drag()
        {
            self.arrow_clicked(panel, cx);
        }
        self.settle_side_drag(cx);
    }

    /// Whether `at` in the main window is on a handle there, or on a scroll bar of files or transfers: such a press brings
    /// no tab group to the front.
    pub(super) fn on_handle(&self, at: gpui::Point<gpui::Pixels>, cx: &App) -> bool {
        (self.handles_at.borrow().iter())
            .any(|(p, b)| matches!(p, Panel::Files(WinId::MAIN, _)) && b.contains(&at))
            || (self.main_strips()).any(|s| match self.transfers_of(s, cx) {
                Some(Transfers::Dock(p)) => p.read(cx).quiet_at(at, cx),
                Some(Transfers::Commander(v)) => v.read(cx).quiet_at(at, cx),
                None => false,
            })
    }

    /// What strip `s` shows that has transfers under its files.
    fn transfers_of(&self, s: usize, cx: &App) -> Option<Transfers> {
        if let Some(Tab::Commander(v)) = self.tabs.get(self.active_of(s)) {
            return Some(Transfers::Commander(v.clone()));
        }
        let pane = self.dock_pane(s, cx).filter(|_| self.dock_drawn(s, cx))?;
        let files = pane.files.clone()?;
        // Files as root lies over it, with transfers of its own.
        let root = files.read(cx).root_shown();
        let root = root.filter(|_| !files.read(cx).has_transfers(cx));
        Some(Transfers::Dock(root.unwrap_or(files)))
    }

    /// Why the commands for the transfers do nothing in strip `s`.
    pub(super) fn transfers_blocked(&self, s: usize, cx: &App) -> Option<&'static str> {
        let some = match self.transfers_of(s, cx) {
            Some(Transfers::Dock(p)) => p.read(cx).has_transfers(cx),
            Some(Transfers::Commander(v)) => v.read(cx).has_transfers(cx),
            None => false,
        };
        (!some).then(|| tr!("No transfers are shown here"))
    }

    /// "Taller / Shorter transfer list" (`by`), or fold and unfold it.
    pub(super) fn change_transfers(
        &mut self,
        by: Option<f32>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        fn change<V: crate::transfers_pane::Host>(v: &mut V, by: Option<f32>, cx: &mut Context<V>) {
            match by {
                Some(by) => crate::transfers_pane::step(v, by, cx),
                None => crate::transfers_pane::toggle(v, cx),
            }
        }
        let s = self.strip_in(window);
        if let Some(why) = self.transfers_blocked(s, cx) {
            self.info = Some(why.to_owned());
            return cx.notify();
        }
        match self.transfers_of(s, cx) {
            Some(Transfers::Dock(p)) => p.update(cx, |p, cx| change(p, by, cx)),
            Some(Transfers::Commander(v)) => v.update(cx, |v, cx| change(v, by, cx)),
            None => {}
        }
    }

    /// The arrow of the hidden session list lies over the right edge of what is there: files keep clear of it, because
    /// their scroll bars are at that edge.
    fn clear_of_arrow(&self, s: usize) -> f32 {
        let over = self.sidebar_right && !self.sidebar_drawn() && !self.is_detached(s);
        if over { W } else { 0.0 }
    }

    /// Whether `at` is on the arrow of a handle of window `win`.
    pub(super) fn on_arrow(handles: &HandlesAt, win: WinId, at: gpui::Point<gpui::Pixels>) -> bool {
        (handles.borrow().iter()).any(|(p, b)| {
            let here = match p {
                Panel::Sessions => win == WinId::MAIN,
                Panel::Files(w, _) => *w == win,
            };
            here && b.contains(&at) && (at.y - b.center().y).abs() <= px(ARROW_H / 2.0)
        })
    }

    fn toggle_side(&mut self, panel: Panel, cx: &mut Context<Self>) {
        match panel {
            Panel::Sessions => self.toggle_sidebar(cx),
            Panel::Files(..) => {
                if let Some(s) = self.strip_of_panel(panel) {
                    self.toggle_files(s, cx);
                }
            }
        }
    }

    fn side_open(&self, panel: Panel, cx: &App) -> bool {
        match self.strip_of_panel(panel) {
            Some(s) => self.dock_visible(s, cx),
            None => panel == Panel::Sessions && self.sidebar_open,
        }
    }

    fn side_width(&mut self, panel: Panel) -> &mut Option<f32> {
        match panel {
            Panel::Sessions => &mut self.sidebar_width,
            Panel::Files(..) => &mut self.files_width,
        }
    }

    pub(super) fn set_side_width(&mut self, panel: Panel, w: Option<f32>, cx: &mut Context<Self>) {
        *self.side_width(panel) = w;
        self.save_settings();
        cx.notify();
    }

    /// The handle is dragged to where `panel` is `w` px wide in a row of `area` px.
    fn drag_side(
        &mut self,
        panel: Panel,
        w: f32,
        area: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.side_drag.as_ref().is_none_or(|d| d.panel != panel) {
            self.settle_side_drag(cx);
            let open = self.side_open(panel, cx);
            self.side_drag = Some(SideDrag {
                panel,
                was_open: open,
                open,
                before: *self.side_width(panel),
            });
            self.hold_all(true, cx);
        }
        let (least, fits) = match panel {
            Panel::Sessions => (sidebar_size::MIN, self.sidebar_fits(w, window)),
            Panel::Files(..) => (
                files_auto::dock_least(area),
                files_auto::dock_width(area, Some(w)),
            ),
        };
        let open = w >= least / 2.0;
        let mut changed = false;
        if let Some(d) = self.side_drag.as_mut() {
            changed = std::mem::replace(&mut d.open, open) != open;
        }
        let to = Some(fits.round());
        if open && *self.side_width(panel) != to {
            *self.side_width(panel) = to;
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    /// Ends a drag of a handle: the panel is open or closed as it is drawn, the width is saved, and the terminals take
    /// their final size.
    pub(super) fn settle_side_drag(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.side_drag.take() else {
            return;
        };
        if !d.open {
            *self.side_width(d.panel) = d.before;
        }
        if d.open != d.was_open && self.side_open(d.panel, cx) != d.open {
            self.toggle_side(d.panel, cx);
        }
        self.hold_all(false, cx);
        self.save_settings();
        cx.notify();
    }

    /// A drag whose end no handler saw (the button came up in another program): looked at when a window draws.
    pub(super) fn end_lost_side_drag(&mut self, cx: &mut Context<Self>) {
        if self.side_drag.is_some() && !cx.has_active_drag() {
            let ws = cx.weak_entity();
            App::defer(cx, move |cx| {
                let _ = ws.update(cx, |ws, cx| ws.settle_side_drag(cx));
            });
        }
    }

    /// "Widen / Narrow the Files panel". A hidden one is shown first, so the step is seen.
    pub(super) fn step_files(&mut self, by: f32, window: &Window, cx: &mut Context<Self>) {
        let s = self.strip_in(window);
        if !self.dock_visible(s, cx) {
            self.toggle_files(s, cx);
        }
        let area = self.strip_width(s, window);
        let now = files_auto::dock_width(area, self.files_width);
        let to = files_auto::dock_width(area, Some(now + by)).round();
        self.set_side_width(self.files_panel(s), Some(to), cx);
    }

    fn hold_all(&mut self, hold: bool, cx: &mut Context<Self>) {
        for i in 0..self.tabs.len() {
            self.hold_tab(i, hold, cx);
        }
    }

    /// A panel closes in the windows `wins`: where it has the keyboard, the tab in front gets it once the panel is gone.
    pub(super) fn side_closes(&mut self, wins: Vec<WinId>) {
        self.side_closed = wins;
    }

    /// Called when window `win` draws: the frame that no longer has the panel.
    pub(super) fn keyboard_leaves_side(&mut self, win: WinId, cx: &mut Context<Self>) {
        if !self.side_closed.contains(&win) {
            return;
        }
        self.side_closed.retain(|w| *w != win);
        self.in_strip(win, cx, |ws, window, cx| {
            if window.focused(cx).is_some_and(|h| !h.is_rendered(window)) {
                ws.refocus_active(window, cx);
            }
        });
    }

    /// View > Sessions sidebar, its shortcut, and the arrow of its handle.
    pub(super) fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        if !self.sidebar_open {
            self.side_closes(vec![WinId::MAIN]);
        }
        // Issue #212 item 6: the next start opens the same way.
        self.save_settings();
        cx.notify();
    }
}

/// Where the handles are drawn, in their windows.
pub(super) type HandlesAt =
    std::rc::Rc<std::cell::RefCell<Vec<(Panel, gpui::Bounds<gpui::Pixels>)>>>;
