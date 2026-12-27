//! A popover list to pick one of many (TERM-126, review M2): a search field over a virtualized list, used by Settings →
//! Terminal for the font and the colour scheme. Keyboard first: the search field has focus; ↑ ↓ Page Up/Down move
//! the highlight without leaving it (Home and End too while the field is empty), Enter picks, Esc or Tab closes
//! without a change, and a click outside is Esc. Picking only reports; the owner applies it (on commit, never on
//! highlight, so arrowing through fonts doesn't resize every pane per key).

use crate::assets::icon;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{self, c, color, lit, size};
use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, ScrollStrategy,
    SharedString, StatefulInteractiveElement, Styled, Subscription, UniformListScrollHandle,
    Window, div, px, uniform_list,
};
use myxterm_l10n::tr;
use std::collections::HashSet;

/// Rows shown at once before the list scrolls.
pub const VISIBLE_ROWS: usize = 8;
const ROW_H: f32 = 30.0;
/// The popover's width: at least the control it opens from (Fable: max(control, 280 px)).
pub const WIDTH: f32 = 320.0;

/// A colour-scheme row's sample: background, foreground and eight ANSI colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swatch {
    pub bg: u32,
    pub fg: u32,
    pub colours: [u32; 8],
}

#[derive(Debug, Clone)]
pub struct PickItem {
    /// What [`PickerEvent::Picked`] reports.
    pub id: SharedString,
    pub label: SharedString,
    pub detail: Option<SharedString>,
    pub swatch: Option<Swatch>,
    /// Shown in the preview line while this row is highlighted (fonts).
    pub font: Option<gpui::Font>,
    /// A glyph before the label (session and folder icons, issue #343).
    pub icon: Option<crate::session_icons::Glyph>,
    /// More words the search finds this row by, never shown (English names, short forms).
    pub words: Option<SharedString>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerEvent {
    Picked(SharedString),
    /// A removable row was taken away: its button, or Delete, pressed twice. The list stays open.
    Remove(SharedString),
    Dismissed,
}

pub struct ListPicker {
    /// "Terminal font", "Colour scheme": the list's name.
    name: &'static str,
    /// The name is drawn above the list: a picker that doesn't hang under the button it belongs to.
    titled: bool,
    search: Option<Entity<TextInput>>,
    items: Vec<PickItem>,
    /// Indexes into `items` that match the search, in order.
    shown: Vec<usize>,
    /// Position in `shown`.
    highlight: Option<usize>,
    /// The user moved the highlight since the last search: new rows leave it where it is.
    moved: bool,
    selected: SharedString,
    /// Above the list while something is still loading ("Looking for fixed-width fonts…").
    status: Option<SharedString>,
    /// Shown when the list has only what was there before loading (e.g. no other fonts found).
    only_note: Option<SharedString>,
    footer: Option<SharedString>,
    /// Rows that can be taken away, and the one whose button was pressed once.
    removable: HashSet<SharedString>,
    removing: Option<SharedString>,
    /// Delete is down: its repeats answer no question.
    delete_down: bool,
    /// Enter answered a question and is still down: its repeats pick nothing.
    enter_down: bool,
    /// Where a remove button was pressed: another click on that spot isn't for the row that is there by then.
    pressed_at: Option<gpui::Point<gpui::Pixels>>,
    scroll: UniformListScrollHandle,
    width: f32,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<PickerEvent> for ListPicker {}

impl Focusable for ListPicker {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.search {
            Some(s) => s.focus_handle(cx),
            None => self.focus.clone(),
        }
    }
}

/// Indexes of the items whose label, detail or search words hold every word of `query` (case ignored).
pub fn filter(items: &[PickItem], query: &str) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    items
        .iter()
        .enumerate()
        .filter(|(_, it)| {
            let hay = format!(
                "{} {} {}",
                it.label,
                it.detail.as_deref().unwrap_or_default(),
                it.words.as_deref().unwrap_or_default()
            )
            .to_lowercase();
            q.split_whitespace().all(|w| hay.contains(w))
        })
        .map(|(i, _)| i)
        .collect()
}

/// The highlight after a key: `None` for keys the list doesn't take. `len` rows, `at` the current one.
pub fn moved(key: &str, at: Option<usize>, len: usize, query_empty: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let last = len - 1;
    let at = at.unwrap_or(0);
    Some(match key {
        "down" => (at + 1).min(last),
        "up" => at.saturating_sub(1),
        "pagedown" => (at + VISIBLE_ROWS).min(last),
        "pageup" => at.saturating_sub(VISIBLE_ROWS),
        "home" if query_empty => 0,
        "end" if query_empty => last,
        _ => return None,
    })
}

impl ListPicker {
    pub fn new(
        name: &'static str,
        items: Vec<PickItem>,
        selected: SharedString,
        searchable: bool,
        cx: &mut Context<Self>,
    ) -> ListPicker {
        let mut subs = Vec::new();
        let search = searchable.then(|| {
            let input = cx.new(|cx| {
                TextInput::new(tr!(ctx = "search field", "Search"), "", cx)
                    .first_line_paste()
                    .max_len(80)
            });
            subs.push(
                cx.subscribe(&input, |p: &mut ListPicker, _, _: &InputEvent, cx| {
                    p.refilter(cx);
                }),
            );
            input
        });
        let mut p = ListPicker {
            name,
            titled: false,
            search,
            items,
            shown: Vec::new(),
            highlight: None,
            moved: false,
            selected,
            status: None,
            only_note: None,
            footer: None,
            removable: HashSet::new(),
            removing: None,
            delete_down: false,
            enter_down: false,
            pressed_at: None,
            scroll: UniformListScrollHandle::new(),
            width: WIDTH,
            focus: cx.focus_handle(),
            _subs: subs,
        };
        p.refilter(cx);
        p
    }

    #[cfg(test)]
    pub(crate) fn name(&self) -> &'static str {
        self.name
    }

    /// Draws the list's name above it.
    pub fn titled(mut self) -> ListPicker {
        self.titled = true;
        self
    }

    fn query(&self, cx: &App) -> String {
        self.search
            .as_ref()
            .map(|s| s.read(cx).text())
            .unwrap_or_default()
    }

    /// Replaces the rows (a scan finished), keeping the search and, when it is still listed, the highlighted row.
    pub fn set_items(&mut self, items: Vec<PickItem>, cx: &mut Context<Self>) {
        let moved = self.moved;
        let keep = self
            .highlight
            .filter(|_| moved)
            .and_then(|h| self.shown.get(h))
            .and_then(|&i| self.items.get(i))
            .map(|it| it.id.clone());
        self.items = items;
        self.refilter(cx);
        if let Some(id) = keep
            && let Some(pos) = self.shown.iter().position(|&i| self.items[i].id == id)
        {
            self.highlight = Some(pos);
            self.moved = true;
        }
        cx.notify();
    }

    /// Wider than [`WIDTH`], for long rows.
    pub fn wide(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// The whole list, with its search field.
    pub fn whole(&self) -> &FocusHandle {
        &self.focus
    }

    /// Whether the keyboard is in the list (a click elsewhere has taken it by the time the list closes).
    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    /// Starts the search with what was typed on the control the list opens from.
    pub fn search_for(&mut self, text: &str, cx: &mut Context<Self>) {
        if let Some(s) = self.search.clone() {
            s.update(cx, |s, cx| s.set_text(text, cx));
            self.refilter(cx);
        }
    }

    pub fn set_status(&mut self, status: Option<SharedString>, cx: &mut Context<Self>) {
        self.status = status;
        cx.notify();
    }

    pub fn set_only_note(&mut self, note: Option<SharedString>, cx: &mut Context<Self>) {
        self.only_note = note;
        cx.notify();
    }

    pub fn set_footer(&mut self, footer: Option<SharedString>) {
        self.footer = footer;
    }

    /// Which rows have a button that takes them away.
    pub fn set_removable(&mut self, ids: HashSet<SharedString>) {
        self.removable = ids;
    }

    /// The first press asks, the second one takes the row away.
    fn remove(&mut self, id: SharedString, cx: &mut Context<Self>) {
        if self.removing.as_ref() == Some(&id) {
            self.removing = None;
            cx.emit(PickerEvent::Remove(id));
        } else {
            // The keyboard is for the row that is asked about.
            let at = self.shown.iter().position(|&i| self.items[i].id == id);
            self.highlight = at.or(self.highlight);
            self.removing = Some(id);
        }
        cx.notify();
    }

    /// Takes a row out of the open list. The others stay where they are: the next click is for what is seen there.
    pub fn drop_row(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(i) = self.items.iter().position(|it| it.id == id) else {
            return;
        };
        let gone = self.shown.iter().position(|&s| s == i);
        self.items.remove(i);
        self.shown.retain(|&s| s != i);
        for s in self.shown.iter_mut().filter(|s| **s > i) {
            *s -= 1;
        }
        self.highlight = match (self.highlight, self.shown.len()) {
            (_, 0) | (None, _) => None,
            (Some(h), n) if gone.is_some_and(|g| g < h) => Some((h - 1).min(n - 1)),
            (Some(h), n) => Some(h.min(n - 1)),
        };
        self.removable.remove(id);
        self.removing = None;
        cx.notify();
    }

    /// Delete in the empty search field is for the highlighted row.
    fn delete_key(
        &mut self,
        _: &crate::text_input::Delete,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Held down (it may have cleared the search until now), it repeats.
        let repeat = std::mem::replace(&mut self.delete_down, true);
        let id = self.highlighted().map(|it| it.id.clone());
        match id.filter(|id| self.removable.contains(id)) {
            Some(id) if self.query(cx).is_empty() => {
                if !repeat {
                    self.remove(id, cx);
                }
                cx.stop_propagation();
            }
            _ => cx.propagate(),
        }
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        self.removing = None;
        let q = self.query(cx);
        self.shown = filter(&self.items, &q);
        self.moved = false;
        // The chosen row while nothing is typed; the first match while searching.
        self.highlight = if q.trim().is_empty() {
            self.shown
                .iter()
                .position(|&i| self.items[i].id == self.selected)
                .or((!self.shown.is_empty()).then_some(0))
        } else {
            (!self.shown.is_empty()).then_some(0)
        };
        if let Some(h) = self.highlight {
            self.scroll.scroll_to_item(h, ScrollStrategy::Center);
        }
        cx.notify();
    }

    /// The highlighted row's id (tests and the owner's preview).
    pub fn highlighted(&self) -> Option<&PickItem> {
        self.highlight
            .and_then(|h| self.shown.get(h))
            .and_then(|&i| self.items.get(i))
    }

    fn pick(&mut self, at: usize, cx: &mut Context<Self>) {
        self.removing = None;
        if let Some(&i) = self.shown.get(at) {
            let id = self.items[i].id.clone();
            cx.emit(PickerEvent::Picked(id));
        }
    }

    fn key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = ev.keystroke.key.as_str();
        let m = &ev.keystroke.modifiers;
        if m.control || m.alt || m.platform {
            return;
        }
        match key {
            "escape" | "tab" => cx.emit(PickerEvent::Dismissed),
            "enter" => {
                if let Some(id) = self.removing.clone() {
                    // "Remove for all sessions?"
                    self.enter_down = true;
                    self.remove(id, cx);
                } else if let Some(h) = self.highlight.filter(|_| !self.enter_down) {
                    self.pick(h, cx);
                }
            }
            _ => {
                let empty = self.query(cx).trim().is_empty();
                match moved(key, self.highlight, self.shown.len(), empty) {
                    Some(h) => {
                        self.removing = None;
                        self.highlight = Some(h);
                        self.moved = true;
                        self.scroll.scroll_to_item(h, ScrollStrategy::Nearest);
                    }
                    None => return,
                }
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The button at the end of a removable row.
    fn remove_button(&self, id: SharedString, cx: &mut Context<Self>) -> gpui::AnyElement {
        let asks = self.removing.as_ref() == Some(&id);
        let selector = format!("pick-remove-{id}");
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .flex_none()
            .h(px(20.0))
            .px(px(4.0))
            .flex()
            .items_center()
            .rounded(px(size::R_SM))
            .text_size(px(size::UI_SECONDARY))
            .hover(|s| s.bg(c(color::SURFACE)))
            // The keyboard stays in the search field.
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                window.prevent_default()
            })
            .on_click(cx.listener(move |p, ev: &gpui::ClickEvent, _, cx| {
                cx.stop_propagation();
                // The second click of a double click hasn't read the question.
                if ev.click_count() < 2 {
                    p.pressed_at = Some(ev.position());
                    p.remove(id.clone(), cx);
                }
            }))
            .map(|d| {
                if asks {
                    d.text_color(c(color::ERROR))
                        .child(tr!("Remove for all sessions?"))
                } else {
                    d.child(icon("close", 12.0, color::TEXT_TERTIARY))
                }
            })
            .into_any_element()
    }

    fn rows(&self, range: std::ops::Range<usize>, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let tints = theme::tints();
        range
            .filter_map(|pos| {
                let &i = self.shown.get(pos)?;
                let it = &self.items[i];
                let lit_row = self.highlight == Some(pos);
                let chosen = it.id == self.selected;
                let swatch = it.swatch.map(|s| {
                    let mut strip = div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(1.0))
                        .p(px(2.0))
                        .rounded(px(size::R_SM))
                        .bg(lit(s.bg))
                        // A light swatch stays visible on a light popover (and a dark one on a dark popover).
                        .border_1()
                        .border_color(c(color::SEPARATOR_STRONG))
                        .child(
                            div()
                                .px(px(3.0))
                                .text_size(px(size::CAPTION))
                                .text_color(lit(s.fg))
                                .child("Aa"),
                        );
                    for col in s.colours {
                        strip = strip.child(div().size(px(8.0)).rounded(px(2.0)).bg(lit(col)));
                    }
                    strip
                });
                Some(
                    div()
                        .id(("pick-row", pos))
                        .w_full()
                        .h(px(ROW_H))
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .rounded(px(size::R_MD))
                        .cursor_pointer()
                        .when(lit_row && tints, |d| d.bg(c(color::SELECTED)))
                        // High contrast has no tinted fills: the highlight is an outline in the focus colour.
                        .when(lit_row && !tints, |d| {
                            d.border_2().border_color(c(color::ACCENT))
                        })
                        .when(!lit_row, |d| d.hover(|s| s.bg(c(color::HOVER))))
                        // The keyboard stays in the search field, also after a click that counts for nothing.
                        .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                            window.prevent_default()
                        })
                        .on_click(cx.listener(move |p, ev: &gpui::ClickEvent, _, cx| {
                            let same_spot = p.pressed_at.is_some_and(|at| {
                                let d = ev.position() - at;
                                d.x.abs() < px(4.0) && d.y.abs() < px(4.0)
                            });
                            if ev.click_count() < 2 && !same_spot {
                                p.pick(pos, cx)
                            }
                        }))
                        .child(
                            div()
                                .w(px(14.0))
                                .flex_none()
                                .when(chosen, |d| d.child(icon("check", 14.0, color::ACCENT))),
                        )
                        .children(swatch)
                        .when_some(it.icon, |d, name| {
                            d.child(name.draw(16.0, color::TEXT_SECONDARY))
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .text_color(c(color::TEXT))
                                .when(chosen, |d| d.font_weight(FontWeight::MEDIUM))
                                .child(it.label.clone()),
                        )
                        .when_some(it.detail.clone(), |d, detail| {
                            d.child(
                                div()
                                    .flex_none()
                                    .text_size(px(size::CAPTION))
                                    .text_color(c(color::TEXT_SECONDARY))
                                    .child(detail),
                            )
                        })
                        .when(self.removable.contains(&it.id), |d| {
                            d.child(self.remove_button(it.id.clone(), cx))
                        })
                        .into_any_element(),
                )
            })
            .collect()
    }
}

/// The line drawn in a highlighted font: letters that are easy to confuse and the box drawing terminals use.
pub const PREVIEW: &str = "0O 1lI {}[] ─┼─ The quick brown fox";

impl Render for ListPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let n = self.shown.len();
        let query = self.query(cx);
        let preview = self.highlighted().and_then(|it| it.font.clone());
        let list_h = ROW_H * n.clamp(1, VISIBLE_ROWS) as f32;
        let empty = if n == 0 {
            Some(tr!(
                "Nothing matches \u{201c}{query}\u{201d}.",
                query = query.trim()
            ))
        } else {
            None
        };
        div()
            .id("list-picker")
            .track_focus(&self.focus)
            .key_context("ListPicker")
            .role(gpui::Role::Dialog)
            .aria_label(self.name)
            .on_key_down(cx.listener(Self::key_down))
            .capture_action(cx.listener(Self::delete_key))
            .on_key_up(cx.listener(
                |p, ev: &gpui::KeyUpEvent, _, _| match ev.keystroke.key.as_str() {
                    "delete" => p.delete_down = false,
                    "enter" => p.enter_down = false,
                    _ => {}
                },
            ))
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(PickerEvent::Dismissed)))
            .occlude()
            .w(px(self.width))
            .max_w(px(self.width))
            .p(px(6.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .rounded(px(size::R_LG))
            .bg(c(color::RAISED))
            .border_1()
            .border_color(c(color::BORDER))
            .shadow(theme::elevation(2))
            .text_size(px(size::UI_TEXT))
            .when(self.titled, |d| {
                d.child(
                    div()
                        .debug_selector(|| "list-picker-title".into())
                        .px(px(8.0))
                        .text_size(px(size::UI_SECONDARY))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(c(color::TEXT_SECONDARY))
                        .child(self.name),
                )
            })
            .children(self.search.clone())
            .when_some(self.status.clone(), |d, s| {
                d.child(
                    div()
                        .px(px(8.0))
                        .text_size(px(size::UI_SECONDARY))
                        .text_color(c(color::TEXT_SECONDARY))
                        .child(s),
                )
            })
            .when_some(empty, |d, e| {
                d.child(
                    div()
                        .px(px(8.0))
                        .py(px(6.0))
                        .text_color(c(color::TEXT_SECONDARY))
                        .child(e),
                )
            })
            .when(n > 0, |d| {
                d.child(crate::page_scroll::tracked_rows(
                    "pick-list-bar",
                    div().w_full().min_h_0().flex().flex_col(),
                    &self.scroll,
                    uniform_list(
                        "pick-list",
                        n,
                        cx.processor(|p, range: std::ops::Range<usize>, _window, cx| {
                            p.rows(range, cx)
                        }),
                    )
                    .track_scroll(&self.scroll)
                    .w_full()
                    .h(px(list_h))
                    .when(n > VISIBLE_ROWS, |d| d.pr(px(crate::page_scroll::ROOM))),
                ))
            })
            .when_some(self.only_note.clone(), |d, s| {
                d.child(
                    div()
                        .px(px(8.0))
                        .text_size(px(size::UI_SECONDARY))
                        .text_color(c(color::TEXT_SECONDARY))
                        .child(s),
                )
            })
            .when_some(preview, |d, font| {
                d.child(
                    div()
                        .mx(px(2.0))
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(size::R_MD))
                        .bg(c(color::APP))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .font(font)
                        .text_size(px(size::TERMINAL_FONT))
                        .text_color(c(color::TEXT))
                        .child(PREVIEW),
                )
            })
            .when_some(self.footer.clone(), |d, s| {
                d.child(
                    div()
                        .px(px(8.0))
                        .text_size(px(size::CAPTION))
                        .text_color(c(color::TEXT_TERTIARY))
                        .child(s),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, label: &str, detail: Option<&str>) -> PickItem {
        PickItem {
            id: id.to_string().into(),
            label: label.to_string().into(),
            detail: detail.map(|d| d.to_string().into()),
            swatch: None,
            font: None,
            icon: None,
            words: None,
        }
    }

    #[test]
    fn search_matches_every_word_in_label_or_detail() {
        let items = [
            item("", "JetBrains Mono", Some("Bundled, default")),
            item("Consolas", "Consolas", Some("Suggested on Windows")),
            item("Courier New", "Courier New", None),
        ];
        assert_eq!(filter(&items, ""), [0, 1, 2]);
        assert_eq!(filter(&items, "co"), [1, 2]);
        assert_eq!(filter(&items, "CONSOLAS"), [1]);
        assert_eq!(filter(&items, "windows sugg"), [1]);
        assert_eq!(filter(&items, "bundled"), [0]);
        assert!(filter(&items, "xyz").is_empty());
    }

    #[test]
    fn keys_move_the_highlight_within_the_list() {
        assert_eq!(moved("down", Some(0), 3, true), Some(1));
        assert_eq!(moved("down", Some(2), 3, true), Some(2), "no wrap");
        assert_eq!(moved("up", Some(0), 3, true), Some(0));
        assert_eq!(moved("pagedown", Some(0), 20, true), Some(VISIBLE_ROWS));
        assert_eq!(moved("pageup", Some(3), 20, true), Some(0));
        assert_eq!(moved("end", Some(0), 20, true), Some(19));
        assert_eq!(moved("home", Some(9), 20, true), Some(0));
        // While a search is typed, Home and End move the caret in the field instead.
        assert_eq!(moved("home", Some(9), 20, false), None);
        assert_eq!(moved("end", Some(0), 20, false), None);
        assert_eq!(moved("a", Some(0), 20, true), None);
        assert_eq!(moved("down", None, 0, true), None);
    }
}
