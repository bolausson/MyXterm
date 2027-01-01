//! The open tabs as a list at the side of a window (APP-126), a choice instead of the bar over it. The same pills as in
//! the bar, one below the other; only the rows in sight are made. The list has a handle for its width (side_handle.rs)
//! and never opens or closes by itself, so a terminal beside it keeps its size.
//!
//! With several tab areas (TERM-129) the main window's list has all of them, one below the other in reading order, each
//! under a heading; the marked one's heading is in the accent colour. The areas have no tab bars then.

use super::*;
use myxterm_l10n::tr;
use myxterm_tab_groups::{Item, Onto};

const DEFAULT: f32 = 208.0;
/// The least and the most a user can set. The window has the last word: never more than [`MAX_SHARE`] of it.
pub(super) const MIN: f32 = 140.0;
const MAX: f32 = 480.0;
const MAX_SHARE: f32 = 0.35;
/// A row with the space below it.
const ROW: f32 = 30.0;

/// The width drawn in a window `vw` px wide for the width the user `set`.
pub(super) fn width_in(vw: f32, set: Option<f32>) -> f32 {
    let most = (vw * MAX_SHARE).clamp(MIN, MAX);
    set.unwrap_or(DEFAULT).clamp(MIN, most)
}

/// A row of the list.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    /// The heading of the `n`th tab area (from 1), which is strip `s`.
    Area { n: usize, s: usize },
    /// Something of strip `s`.
    Of(usize, Item),
}

impl Workspace {
    /// The strips whose tabs the list of strip `s`'s window has, in its order.
    fn listed(&self, s: usize) -> Vec<usize> {
        if self.is_detached(s) {
            return vec![s];
        }
        let ids = self.areas.ids().into_iter();
        ids.filter_map(|g| self.strip_of_area(g)).collect()
    }

    /// The rows of the list of strip `s`'s window.
    fn list_rows(&self, s: usize) -> Vec<Row> {
        let strips = self.listed(s);
        let several = strips.len() > 1;
        let of = |(n, s): (usize, usize)| {
            let head = several.then_some(Row::Area { n: n + 1, s });
            (head.into_iter()).chain(self.strip_items(s).into_iter().map(move |x| Row::Of(s, x)))
        };
        strips.into_iter().enumerate().flat_map(of).collect()
    }

    fn list_scroll(&self, s: usize) -> &gpui::UniformListScrollHandle {
        let s = if self.is_detached(s) { s } else { MAIN_STRIP };
        &self.strips[s].list_scroll
    }

    /// The heading of a tab area: a click marks it, a tab dropped on it goes last there.
    fn area_row(&self, n: usize, s: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let g = self.strips[s].area;
        let marked = s == self.front_strip();
        let name = tr!(ctx = "heading in the list of open tabs", "Area {n}", n = n);
        focusable_flat(div().id(("tab-list-area", g)))
            .debug_selector(move || format!("tab-list-area-{g}"))
            .role(gpui::Role::Button)
            .aria_label(name.clone())
            .aria_selected(marked)
            .h(px(28.0))
            .px(px(8.0))
            .flex()
            .items_center()
            .rounded(px(size::R_MD))
            .cursor_pointer()
            .text_size(px(size::UI_SECONDARY))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(c(if marked {
                color::ACCENT
            } else {
                color::TEXT_SECONDARY
            }))
            .hover(|s| s.bg(c(color::HOVER)))
            .on_click(cx.listener(move |ws, _, window, cx| ws.focus_area(g, window, cx)))
            .drag_over::<tab_menu_view::DraggedTab>(|style, _, _, _| style.bg(c(color::SELECTED)))
            .on_drop(
                cx.listener(move |ws, d: &tab_menu_view::DraggedTab, window, cx| {
                    if let Some(s) = ws.strip_of_area(g) {
                        ws.drop_in_strip(d, s, Onto::End, window, cx);
                    }
                }),
            )
            .child(name)
            .into_any_element()
    }

    fn tab_list_w(&self, window: &Window) -> f32 {
        width_in(window.viewport_size().width.into(), self.tabs_width)
    }

    /// The width left for the tab's content and the Files panel in `window`.
    pub(super) fn tab_area(&self, window: &Window) -> f32 {
        let list = if self.tabs_drawn_at_side() {
            self.tab_list_w(window) + side_handle::W
        } else {
            0.0
        };
        f32::from(window.viewport_size().width) - self.sidebar_space(window) - list
    }

    /// Settings > Workspaces > Tabs as a list at the side, its command, and the list dragged shut.
    pub(super) fn set_tabs_side(&mut self, on: bool, cx: &mut Context<Self>) {
        if settings_page::Policy::current()
            .lock_of("tabs_side")
            .is_some()
        {
            return;
        }
        self.tabs_side = on;
        self.save_settings();
        cx.notify();
    }

    /// `content` of strip `s`, with the list of its tabs beside it if the user wants it there.
    pub(super) fn with_tab_list(
        &self,
        s: usize,
        content: gpui::Div,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if !self.tabs_drawn_at_side() {
            // Also while the list is dragged shut: its handle's row must follow the pointer back.
            return Self::follow_handle(content, side_handle::Panel::Tabs, cx);
        }
        let row = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .child(self.tab_list(s, window, cx))
            .child(self.side_handle(side_handle::Panel::Tabs, cx))
            .child(content.min_w_0());
        Self::follow_handle(row, side_handle::Panel::Tabs, cx)
    }

    fn tab_list(
        &self,
        s: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let front = window.is_window_active();
        let n = self.list_rows(s).len();
        let win = self.strips[s].win;
        let rows = gpui::uniform_list(
            "tab-list-rows",
            n,
            cx.processor(move |ws, range: std::ops::Range<usize>, _, cx| {
                let Some(s) = ws.strip_ix(win) else {
                    return Vec::new();
                };
                let rows = ws.list_rows(s);
                range
                    .filter_map(|n| {
                        let mut grouped = false;
                        let row = match *rows.get(n)? {
                            Row::Area { n, s } => ws.area_row(n, s, cx),
                            Row::Of(s, Item::Label(id)) => {
                                ws.group_label(id, s, true, cx)?.into_any_element()
                            }
                            Row::Of(s, Item::Tab(l)) => {
                                let i = ws.strip_start(s) + l;
                                let key = ws.tabs.get(i)?.key();
                                grouped = ws.groups.group_of(key).is_some();
                                let front = front && (ws.is_detached(s) || s == ws.front_strip());
                                ws.tab_pill(i, i == ws.active_of(s), None, front, cx)?
                                    .into_any_element()
                            }
                        };
                        Some(
                            div()
                                .h(px(ROW))
                                .w_full()
                                .px(px(4.0))
                                .when(grouped, |d| d.pl(px(12.0)))
                                .child(row),
                        )
                    })
                    .collect()
            }),
        )
        .track_scroll(self.list_scroll(s))
        .flex_1()
        .min_h_0();
        div()
            .debug_selector(|| "tab-list".into())
            .w(px(self.tab_list_w(window)))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(c(color::APP))
            // The empty part takes a drop as the end of the bar does, and has the strip's menu.
            .drag_over::<tab_menu_view::DraggedTab>(|style, _, _, _| {
                style.border_b_2().border_color(c(color::ACCENT))
            })
            .on_drop(
                cx.listener(move |ws, d: &tab_menu_view::DraggedTab, window, cx| {
                    let last = ws.strip_ix(win).and_then(|s| ws.listed(s).pop());
                    if let Some(s) = last {
                        ws.drop_in_strip(d, s, Onto::End, window, cx);
                    }
                }),
            )
            .on_drop(cx.listener(|ws, d: &tab_groups_view::DraggedGroup, _, cx| {
                if let Some(s) = ws.group_strip(d.id) {
                    ws.drop_group(d, s, None, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|ws, ev: &MouseDownEvent, window, cx| {
                    ws.open_tab_menu(MenuTarget::Strip, ev.position, false, window, cx);
                }),
            )
            .child(
                div()
                    .relative() // for "New window" over it (tab_drag_out.rs)
                    .h(px(size::TAB_BAR))
                    .px(px(8.0))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(size::UI_SECONDARY))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(color::TEXT_SECONDARY))
                            .child(tr!(ctx = "heading of the list of open tabs", "Tabs")),
                    )
                    .child(self.plus_buttons(MAIN_STRIP, cx))
                    .children(self.new_window_target(s, cx)),
            )
            .child(rows)
    }

    /// The active tab of strip `s` comes into sight in the list, after a change by the user.
    pub(super) fn reveal_in_tab_list(&self, s: usize) {
        let start = self.strip_start(s);
        let Some(l) = self.active_of(s).checked_sub(start) else {
            return;
        };
        let row = Row::Of(s, Item::Tab(l));
        if let Some(n) = self.list_rows(s).iter().position(|x| *x == row) {
            self.list_scroll(s)
                .scroll_to_item(n, gpui::ScrollStrategy::Nearest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_limits_the_width_of_the_list() {
        assert_eq!(width_in(1600.0, None), DEFAULT);
        assert_eq!(width_in(1600.0, Some(300.0)), 300.0);
        assert_eq!(width_in(1600.0, Some(20.0)), MIN);
        assert_eq!(width_in(3000.0, Some(2000.0)), MAX);
        assert_eq!(width_in(600.0, Some(400.0)).round(), 210.0);
        assert_eq!(width_in(100.0, None), MIN);
    }
}
