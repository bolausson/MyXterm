//! The transfers under a list of files, in the Files panel and in the Commander (SFTP-110): a handle on the line above
//! them, a title row that always stays, and the rows with a scroll bar.
//!
//! The handle is the one of the side panels (side_handle.rs), lying down. Dragged, it sets the height of the rows. Dragged
//! to where less than half of the least height would be left, only the title row stays, which shows at once and counts
//! when the button comes up; the height before stays for the next time. A click on the arrow folds and unfolds.
//!
//! Until somebody drags it, the pane is as high as its rows, up to [`Place::most_by_itself`]. In a low window it gives way
//! before the files do ([`frame`]).
//!
//! Heights and folds are the user's, one of each for the Files panels and one for the Commanders ([`Sizes`]); the workspace
//! writes them to the settings. The mouse on the handle and on the bars never takes the keyboard.

use crate::file_conn::{Outcome, TransferModel};
use crate::files_panel::{FOOTER_H, tip};
use crate::theme::{c, color, size};
use crate::workspace::side_handle::{self, UNSTEADY, W};
use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, DragMoveEvent, EntityId, FontWeight, Global,
    IntoElement, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, ScrollHandle, Stateful,
    Window, canvas, div, prelude::*, px,
};
use myxterm_l10n::{tr, trn};
use std::cell::Cell;
use std::rc::Rc;

/// A running transfer's row; two of them stay in sight, with the room below the last.
const ROW: f32 = 34.0;
/// The row of one that ended.
const DONE_ROW: f32 = 22.0;
pub(crate) const LEAST: f32 = 2.0 * ROW + 4.0;
/// A question's height until it was drawn once.
const QUESTION: f32 = 150.0;
/// "Taller / Shorter transfer list".
pub(crate) const STEP: f32 = 40.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Dock,
    Commander,
}

impl Place {
    /// The height of many rows until the user sets one.
    fn most_by_itself(self) -> f32 {
        match self {
            Place::Dock => 150.0,
            Place::Commander => 140.0,
        }
    }

    /// What stays for the files above: four rows, in the Commander with the lines over its lists.
    pub(crate) fn files(self) -> f32 {
        let rows = 4.0 * crate::file_list::ROW_H + 2.0;
        match self {
            Place::Dock => rows,
            Place::Commander => rows + 90.0,
        }
    }
}

/// What the user chose for one [`Place`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Kept {
    /// Of the rows; `None`: as high as they need.
    pub height: Option<f32>,
    pub folded: bool,
}

#[derive(Default)]
struct Sizes {
    dock: Kept,
    commander: Kept,
}

impl Global for Sizes {}

pub(crate) fn kept(place: Place, cx: &App) -> Kept {
    let sizes = cx.try_global::<Sizes>();
    sizes.map_or_else(Kept::default, |s| match place {
        Place::Dock => s.dock,
        Place::Commander => s.commander,
    })
}

pub(crate) fn keep(place: Place, to: Kept, cx: &mut App) {
    if kept(place, cx) != to {
        let sizes = cx.default_global::<Sizes>();
        match place {
            Place::Dock => sizes.dock = to,
            Place::Commander => sizes.commander = to,
        }
    }
}

/// What is kept, for the settings: of the Files panels and of the Commanders.
pub(crate) fn all(cx: &App) -> [Kept; 2] {
    [kept(Place::Dock, cx), kept(Place::Commander, cx)]
}

/// `f` runs whenever the user chose another height or fold.
pub(crate) fn on_change<T: 'static>(
    cx: &mut Context<T>,
    f: impl FnMut(&mut T, &mut Context<T>) + 'static,
) -> gpui::Subscription {
    cx.observe_global::<Sizes>(f)
}

/// The rows were folded or unfolded by a press: something else is under the pointer now, and the second press of a double
/// click is for nothing.
#[derive(Default)]
struct Moved(bool);

impl Global for Moved {}

/// Whether that happened since it was asked last.
pub(crate) fn take_moved(cx: &mut App) -> bool {
    cx.has_global::<Moved>() && std::mem::take(&mut cx.global_mut::<Moved>().0)
}

/// What a drag of a handle carries: whose it is.
struct HandleDrag(EntityId);

struct NoPreview;

impl gpui::Render for NoPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// The transfers of one view.
pub(crate) struct Pane {
    place: Place,
    pub scroll: ScrollHandle,
    /// While the handle is dragged: what is drawn, and what holds once the button comes up.
    drag: Option<Kept>,
    /// Where the arrow was pressed.
    press: Option<Point<Pixels>>,
    /// The rows went away: if they had the keyboard, it goes back.
    closed: bool,
    /// Where the handle was drawn last; the heights of the files above and of the rows then.
    at: Rc<Cell<Bounds<Pixels>>>,
    above: Rc<Cell<f32>>,
    shown: Rc<Cell<f32>>,
    /// The heights of the title row, of the question among the rows, and of the whole view.
    title: Rc<Cell<f32>>,
    question: Rc<Cell<f32>>,
    view: Rc<Cell<f32>>,
    /// What everything else in the view takes from its height.
    others: Cell<f32>,
}

/// A view with transfers under its files.
pub(crate) trait Host: Sized + 'static {
    fn pane(&self) -> &Pane;
    fn pane_mut(&mut self) -> &mut Pane;
    /// Where the keyboard goes when the rows that had it are gone.
    fn keyboard_back(&mut self, window: &mut Window, cx: &mut Context<Self>);
}

impl Pane {
    pub(crate) fn new(place: Place) -> Pane {
        Pane {
            place,
            scroll: ScrollHandle::new(),
            drag: None,
            press: None,
            closed: false,
            at: Default::default(),
            above: Default::default(),
            shown: Default::default(),
            title: Default::default(),
            question: Default::default(),
            view: Default::default(),
            others: Default::default(),
        }
    }

    fn drawn(&self, cx: &App) -> Kept {
        self.drag.unwrap_or_else(|| kept(self.place, cx))
    }

    /// Only the title row is there.
    pub(crate) fn folded(&self, cx: &App) -> bool {
        self.drawn(cx).folded
    }

    /// Lies over the files above and measures them.
    pub(crate) fn measure_files(&self) -> impl IntoElement + use<> {
        measure(self.above.clone())
    }

    /// Lies over the whole view and measures it.
    pub(crate) fn measure_view<V: 'static>(&self, cx: &Context<V>) -> impl IntoElement + use<V> {
        measure_and_draw(self.view.clone(), cx)
    }

    /// The same for the question among the rows.
    pub(crate) fn measure_question<V: 'static>(
        &self,
        cx: &Context<V>,
    ) -> impl IntoElement + use<V> {
        measure_and_draw(self.question.clone(), cx)
    }

    /// No transfers are drawn.
    pub(crate) fn absent(&self) {
        self.shown.set(-W - FOOTER_H);
    }

    /// The height at which a question is seen whole, as far as the view has it: below that it scrolls.
    fn whole_question(&self) -> f32 {
        let (above, view) = (self.above.get(), self.view.get());
        // With files in sight nothing is cut off, so what is left over is the others'.
        if above > 1.0 && view > 0.0 {
            self.others.set(view - above - self.shown.get());
        }
        let needs = match self.question.get() {
            0.0 => QUESTION,
            h => h.ceil(),
        };
        let room = view - self.others.get();
        if view > 0.0 {
            needs.min(room.max(ROW))
        } else {
            needs
        }
    }

    /// The highest that leaves the files their rows.
    fn most(&self, folded: bool) -> f32 {
        let rows = if folded { 0.0 } else { self.shown.get() };
        (self.above.get() + rows - self.place.files()).max(LEAST)
    }

    /// Whether a press at `at` is on the handle or on the rows' bar.
    pub(crate) fn quiet_at(&self, at: Point<Pixels>, cx: &App) -> bool {
        self.at.get().contains(&at)
            || (!self.folded(cx) && crate::page_scroll::bar_at(&self.scroll, at))
    }

    fn drag_to(&mut self, h: f32, cx: &App) {
        let before = kept(self.place, cx);
        let now = self.drawn(cx);
        let folded = h < LEAST / 2.0;
        let height = if folded {
            before.height
        } else {
            Some(h.clamp(LEAST, self.most(now.folded)).round())
        };
        self.drag = Some(Kept { height, folded });
    }

    fn settle(&mut self, cx: &mut App) {
        if let Some(to) = self.drag.take() {
            self.closed |= to.folded;
            keep(self.place, to, cx);
        }
    }

    fn fold(&mut self, folded: bool, cx: &mut App) {
        let now = kept(self.place, cx);
        self.closed |= folded;
        if !folded {
            // From the top: a question is there.
            self.scroll.set_offset(Default::default());
        }
        keep(self.place, Kept { folded, ..now }, cx);
    }
}

fn measure(to: Rc<Cell<f32>>) -> impl IntoElement {
    canvas(
        move |b, _, _| to.set(f32::from(b.size.height)),
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// [`measure`] for a height that the next frame needs: it comes at once when this one has changed.
fn measure_and_draw<V: 'static>(to: Rc<Cell<f32>>, cx: &Context<V>) -> impl IntoElement + use<V> {
    let view = cx.weak_entity();
    canvas(
        move |b, _, cx| {
            let h = f32::from(b.size.height);
            if (to.replace(h) - h).abs() > 0.5 {
                let view = view.clone();
                cx.defer(move |cx| {
                    let _ = view.update(cx, |_, cx| cx.notify());
                });
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// "Fold or unfold transfers", and the arrow.
pub(crate) fn toggle<V: Host>(v: &mut V, cx: &mut Context<V>) {
    let to = !kept(v.pane().place, cx).folded;
    v.pane_mut().fold(to, cx);
    cx.notify();
}

pub(crate) fn unfold<V: Host>(v: &mut V, cx: &mut Context<V>) {
    if kept(v.pane().place, cx).folded {
        toggle(v, cx);
    }
}

/// "Taller / Shorter transfer list". A folded one is shown first, at its last height.
pub(crate) fn step<V: Host>(v: &mut V, by: f32, cx: &mut Context<V>) {
    if kept(v.pane().place, cx).folded {
        return toggle(v, cx);
    }
    let p = v.pane();
    let to = (p.shown.get() + by).clamp(LEAST, p.most(false)).round();
    let to = Kept {
        height: Some(to),
        folded: false,
    };
    keep(p.place, to, cx);
    cx.notify();
}

fn arrow_clicked<V: Host>(v: &mut V, cx: &mut Context<V>) {
    v.pane_mut().press = None;
    toggle(v, cx);
    cx.default_global::<Moved>().0 = true;
}

fn let_go<V: Host>(v: &mut V, cx: &mut Context<V>) {
    // GPUI calls it a drag after two pixels, and then there is no click.
    if v.pane_mut().press.take().is_some() && cx.has_active_drag() {
        arrow_clicked(v, cx);
    }
    if v.pane().drag.is_some() {
        v.pane_mut().settle(cx);
        cx.notify();
    }
}

/// Before every draw of the view: a drag whose end nobody saw is over, and the keyboard leaves rows that are gone.
pub(crate) fn sync<V: Host>(v: &mut V, window: &mut Window, cx: &mut Context<V>) {
    if v.pane().drag.is_some() && !cx.has_active_drag() {
        cx.defer_in(window, |v, _, cx| {
            v.pane_mut().settle(cx);
            cx.notify();
        });
    }
    if std::mem::take(&mut v.pane_mut().closed) {
        // After this frame, which no longer has them.
        cx.defer_in(window, |v, window, cx| {
            if window.focused(cx).is_some_and(|h| !h.is_rendered(window)) {
                v.keyboard_back(window, cx);
            }
        });
    }
}

/// What the title row says while the rows are folded: a question that waits, and what went wrong.
fn unseen<V: Host>(tm: &TransferModel, cx: &mut Context<V>) -> Vec<AnyElement> {
    let asks = tm.conflicts.len();
    let bad = (tm.history.iter())
        .filter(|f| {
            matches!(
                f.outcome,
                Outcome::Failed(_) | Outcome::Unknown { .. } | Outcome::Rename(..)
            )
        })
        .count();
    let mut out = Vec::new();
    let mut say = |id: &'static str, glyph, text: String, colour, cx: &mut Context<V>| {
        out.push(
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex_none()
                .flex()
                .items_center()
                .gap(px(3.0))
                .cursor_pointer()
                .text_color(c(colour))
                .tooltip(tip(tr!("Unfold the transfers"), &[]))
                // From the list the keyboard goes on to the question that shows then.
                .on_any_mouse_down(|_, window, _| window.prevent_default())
                .on_click(cx.listener(|v, _, _, cx| {
                    unfold(v, cx);
                    // The question is under the pointer now, and nobody has read it.
                    cx.default_global::<Moved>().0 = true;
                }))
                .child(crate::assets::icon(glyph, 12.0, colour))
                .child(text)
                .into_any_element(),
        );
    };
    if asks > 0 {
        let text = trn!(
            ctx = "transfers header",
            n = asks,
            one = "{n} QUESTION",
            other = "{n} QUESTIONS"
        );
        say("transfers-asks", "warning", text, color::WARN, cx);
    }
    if bad > 0 {
        let text = tr!(ctx = "transfers header", "{n} FAILED", n = bad);
        say("transfers-failed", "status-error", text, color::ERROR, cx);
    }
    out
}

/// The handle, the title row with `links` at its end, and the rows: `rows` scrolls and tracks [`Pane::scroll`], and is
/// drawn only while it isn't folded. `extra`: how many rows there are besides the transfers.
pub(crate) fn frame<V: Host>(
    v: &V,
    tm: &TransferModel,
    extra: usize,
    links: Vec<AnyElement>,
    rows: impl FnOnce(&mut Context<V>) -> Stateful<gpui::Div>,
    cx: &mut Context<V>,
) -> AnyElement {
    let p = v.pane();
    let now = p.drawn(cx);
    let asks = !tm.conflicts.is_empty() && p.place == Place::Dock;
    let active = tm.active.len();
    let question = p.whole_question();
    if now.folded {
        p.shown.set(0.0);
    }
    let title = div()
        .debug_selector(|| "transfers-title".into())
        .relative()
        .child(measure(p.title.clone()))
        // Folded it has more to say, in two lines if need be: Pause stays in reach.
        .map(|d| match now.folded {
            true => d.min_h(px(FOOTER_H)).flex_wrap(),
            false => d.h(px(FOOTER_H)),
        })
        .flex_none()
        .px(px(10.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(10.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c(color::TEXT_TERTIARY))
        .child(tr!(ctx = "transfers header", "TRANSFERS"))
        .when(active > 0 && !tm.paused, |d| {
            d.child(tr!("{n} ACTIVE", n = active))
        })
        .when(now.folded, |d| d.children(unseen(tm, cx)))
        .child(
            div()
                .ml_auto()
                .flex()
                .items_center()
                .gap(px(6.0))
                .children(links),
        );
    // What the rows need by themselves, as far as it matters: two of them stay when room gets short.
    let need = active as f32 * ROW + (tm.history.len() + extra) as f32 * DONE_ROW + 4.0;
    let least = match (now.folded, now.height, asks) {
        (true, ..) => 0.0,
        // What is answered can be read, also in a low window.
        (_, _, true) => question,
        (_, None, false) => need.min(LEAST),
        _ => LEAST,
    };
    let list = (!now.folded).then(|| {
        let page = rows(cx);
        let outer = div()
            .w_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(measure(p.shown.clone()));
        let (outer, page) = match now.height {
            Some(h) => {
                let h = h.max(if asks { question } else { LEAST });
                (outer.h(px(h)), page.flex_1().min_h_0())
            }
            None => {
                let most = p.place.most_by_itself();
                let most = most.max(if asks { question } else { 0.0 });
                (outer, page.min_h_0().max_h(px(most)))
            }
        };
        crate::page_scroll::tracked("transfers-list-bar", outer, &p.scroll, page)
    });
    let mut block = div()
        .debug_selector(|| "transfers-pane".into())
        .w_full()
        .flex()
        .flex_col()
        .min_h(px(W + FOOTER_H + least))
        .bg(c(color::SURFACE))
        .text_size(px(size::UI_TEXT))
        .child(handle(p, now.folded, cx))
        .child(title)
        .children(list);
    // Where there isn't room for all, the rows give way before the files do.
    block.style().flex_shrink = Some(if now.folded { 0.0 } else { 1000.0 });
    block
        .on_drag_move(cx.listener(|v, ev: &DragMoveEvent<HandleDrag>, _, cx| {
            if ev.drag(cx).0 != cx.entity_id() {
                return;
            }
            if let Some(from) = v.pane().press {
                if (ev.event.position - from).magnitude() <= UNSTEADY {
                    return;
                }
                v.pane_mut().press = None;
            }
            let title = v.pane().title.get();
            let h = f32::from(ev.bounds.bottom() - ev.event.position.y) - W / 2.0 - title;
            let before = v.pane().drag;
            v.pane_mut().drag_to(h, cx);
            if v.pane().drag != before {
                cx.notify();
            }
        }))
        .capture_any_mouse_up(cx.listener(|v, _: &MouseUpEvent, _, cx| let_go(v, cx)))
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|v, _: &MouseUpEvent, _, cx| let_go(v, cx)),
        )
        .into_any_element()
}

/// The strip on the line above the title row, with the arrow in its middle.
fn handle<V: Host>(p: &Pane, folded: bool, cx: &mut Context<V>) -> impl IntoElement + use<V> {
    let me = cx.entity_id();
    let (what, chevron) = match folded {
        true => (tr!("Unfold the transfers"), "chevron-up"),
        false => (tr!("Fold the transfers"), "chevron-down"),
    };
    let at = p.at.clone();
    let place = canvas(move |b, _, _| at.set(b), |_, _, _, _| {})
        .absolute()
        .size_full();
    let arrow = side_handle::arrow("transfers-arrow", what, chevron, true)
        .debug_selector(|| "transfers-arrow".into())
        .on_any_mouse_down(cx.listener(|v, ev: &MouseDownEvent, window, _| {
            window.prevent_default();
            v.pane_mut().press = (ev.button == MouseButton::Left).then_some(ev.position);
        }))
        .on_drag(HandleDrag(me), |_, _, _, cx| cx.new(|_| NoPreview))
        .on_click(cx.listener(|v, _, _, cx| arrow_clicked(v, cx)))
        .tooltip(tip(what, crate::keybinds::short_caps("a-transfers-fold")));
    div()
        .id("transfers-handle")
        .debug_selector(|| "transfers-handle".into())
        .group("transfers-handle")
        .relative()
        .w_full()
        .h(px(W))
        .flex_none()
        .flex()
        .justify_center()
        .bg(c(color::APP))
        .cursor(CursorStyle::ResizeUpDown)
        .child(place)
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(3.0))
                .h(px(1.0))
                .bg(c(color::SEPARATOR))
                .group_hover("transfers-handle", |s| s.bg(c(color::SEPARATOR_STRONG))),
        )
        .on_any_mouse_down(cx.listener(|v, ev: &MouseDownEvent, window, cx| {
            window.prevent_default();
            v.pane_mut().press = None;
            if ev.button == MouseButton::Left && ev.click_count == 2 {
                let place = v.pane().place;
                let now = kept(place, cx);
                keep(
                    place,
                    Kept {
                        height: None,
                        ..now
                    },
                    cx,
                );
                cx.notify();
            }
        }))
        .on_drag(HandleDrag(me), |_, _, _, cx| cx.new(|_| NoPreview))
        .tooltip(tip(
            tr!("Drag to resize · double-click for the default height"),
            &[],
        ))
        .child(arrow)
}
