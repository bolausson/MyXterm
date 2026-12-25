//! Moving a dialog that is drawn inside the window (a "sheet") by its title row, to read what is behind it.
//!
//! The sheet opens at its usual place: centred, near the top. Dragging the title row moves it, a double click on the
//! row puts it back, and it always stays inside the window. Once moved, the veil behind it gets lighter. The keyboard
//! route: Ctrl+Shift+F7 (⌘⇧F7) puts it to the right edge, then to the left one, then back. (Ctrl+F7 is KDE's.)

use gpui::{
    App, Hsla, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Size,
    Window, canvas, point, prelude::*, px,
};
use std::cell::Cell;
use std::rc::Rc;

/// Kept free below it.
const MARGIN: f32 = 12.0;

/// Where one open sheet is. Dropped with it: the next one opens at the usual place.
#[derive(Default)]
pub(crate) struct SheetMove {
    offset: Point<Pixels>,
    /// The pointer and the offset when the drag began.
    drag: Option<(Point<Pixels>, Point<Pixels>)>,
    /// Its left and top edge while it isn't moved; it is centred between the sides.
    home: Point<Pixels>,
    /// Its height as last drawn.
    drawn: Rc<Cell<Option<Pixels>>>,
}

impl SheetMove {
    pub fn moved(&self) -> bool {
        self.offset != Point::default()
    }

    /// The veil behind the sheet.
    pub fn veil(&self) -> Hsla {
        let veil = crate::theme::scrim();
        if self.moved() {
            return Hsla {
                a: veil.a * 0.3,
                ..veil
            };
        }
        veil
    }

    /// A press on the title row; the second one of a double click puts the sheet back.
    pub fn press(&mut self, ev: &MouseDownEvent) {
        if ev.click_count == 2 {
            (self.offset, self.drag) = (Point::default(), None);
        } else {
            self.drag = Some((ev.position, self.offset));
        }
    }

    /// The pointer moved over the window. Whether the sheet did.
    pub fn drag(&mut self, ev: &MouseMoveEvent, window: Size<Pixels>) -> bool {
        // Released outside the window: nobody said so.
        if ev.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
        }
        let Some((from, start)) = self.drag else {
            return false;
        };
        self.place(start + (ev.position - from), window)
    }

    pub fn release(&mut self) {
        self.drag = None;
    }

    /// Ctrl+Shift+F7: aside to the right, to the left, back. Whether the key was that.
    pub fn key(&mut self, ev: &KeyDownEvent, window: Size<Pixels>, cx: &App) -> bool {
        let k = &ev.keystroke;
        if k.key != "f7" || !(k.modifiers.secondary(cx) && k.modifiers.shift) || k.modifiers.alt {
            return false;
        }
        if !ev.is_held {
            let far = match self.offset.x {
                x if x > px(0.0) => -window.width,
                x if x < px(0.0) => px(0.0),
                _ => window.width,
            };
            self.place(point(far, px(0.0)), window);
        }
        true
    }

    /// Moves it to `offset`, or as far as the window goes. Whether that is another place.
    fn place(&mut self, offset: Point<Pixels>, window: Size<Pixels>) -> bool {
        let Some(height) = self.drawn.get() else {
            return false;
        };
        let clamp =
            |v: Pixels, home: Pixels, last: Pixels| (home + v).min(last).max(px(0.0)) - home;
        let to = point(
            clamp(offset.x, self.home.x, self.home.x * 2.0),
            clamp(offset.y, self.home.y, window.height - height - px(MARGIN)),
        );
        std::mem::replace(&mut self.offset, to) != to
    }

    /// Puts the sheet where it was moved to and measures its height. `home`: its left and top edge while it isn't moved,
    /// from the window as it is now. A page higher
    /// than the last one doesn't push it back up: it ends above the window's lower edge and scrolls.
    pub fn apply<E: Styled + ParentElement>(
        &mut self,
        sheet: E,
        home: Point<Pixels>,
        window: Size<Pixels>,
    ) -> E {
        self.home = home;
        let drawn = self.drawn.clone();
        let sheet = sheet.relative().child(
            canvas(
                move |b, _: &mut Window, _: &mut App| drawn.set(Some(b.size.height)),
                |_, _, _, _| {},
            )
            .absolute()
            // With the 1 px border, which lies outside of an inset of 0.
            .inset(px(-1.0)),
        );
        if !self.moved() {
            return sheet;
        }
        // The window may have become smaller since.
        self.place(self.offset, window);
        let room = window.height - home.y - self.offset.y - px(MARGIN);
        sheet
            .left(self.offset.x)
            .top(self.offset.y)
            .max_h(room.max(px(0.0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, size};

    const WINDOW: Size<Pixels> = Size {
        width: px(1000.0),
        height: px(800.0),
    };

    fn sheet() -> SheetMove {
        let s = SheetMove {
            home: point(px(160.0), px(24.0)),
            ..Default::default()
        };
        s.drawn.set(Some(px(500.0)));
        s
    }

    fn press(x: f32, y: f32, click_count: usize) -> MouseDownEvent {
        MouseDownEvent {
            button: MouseButton::Left,
            position: point(px(x), px(y)),
            modifiers: Modifiers::none(),
            click_count,
            first_mouse: false,
        }
    }

    fn to(x: f32, y: f32, pressed: bool) -> MouseMoveEvent {
        MouseMoveEvent {
            position: point(px(x), px(y)),
            pressed_button: pressed.then_some(MouseButton::Left),
            modifiers: Modifiers::none(),
        }
    }

    #[test]
    fn it_follows_the_pointer_and_stays_in_the_window() {
        let mut s = sheet();
        assert!(!s.drag(&to(500.0, 90.0, true), WINDOW), "not pressed on it");
        s.press(&press(400.0, 40.0, 1));
        assert!(!s.moved(), "a click alone moves nothing");
        assert!(s.drag(&to(450.0, 100.0, true), WINDOW));
        assert_eq!(s.offset, point(px(50.0), px(60.0)));
        assert!(s.veil().a < crate::theme::scrim().a);
        // Far outside: it stops at the edges.
        s.release();
        let mut s = sheet();
        s.press(&press(400.0, 40.0, 1));
        s.drag(&to(5000.0, 5000.0, true), WINDOW);
        assert_eq!(s.offset, point(px(160.0), px(264.0)));
        // The window becomes smaller: it comes along.
        let small = size(px(800.0), px(600.0));
        s.home.x = px(60.0);
        s.place(s.offset, small);
        assert_eq!(s.offset, point(px(60.0), px(64.0)));
        s.home.x = px(160.0);
        s.drag(&to(-5000.0, -5000.0, true), WINDOW);
        assert_eq!(s.offset, point(px(-160.0), px(-24.0)));
        // Let go outside the window: the next move without the button ends the drag.
        assert!(!s.drag(&to(300.0, 300.0, false), WINDOW));
        assert!(!s.drag(&to(310.0, 310.0, true), WINDOW));
        s.press(&press(400.0, 40.0, 2));
        assert!(
            !s.moved() && s.drag.is_none(),
            "a double click puts it back"
        );
    }

    #[gpui::test]
    fn the_keyboard_moves_it_too(cx: &mut gpui::TestAppContext) {
        let mut s = sheet();
        let mut key = |k: &'static str, is_held: bool| {
            let ev = KeyDownEvent {
                keystroke: gpui::Keystroke::parse(k).expect("a key"),
                is_held,
                prefer_character_input: false,
            };
            (cx.update(|cx| s.key(&ev, WINDOW, cx)), s.offset.x)
        };
        let chord = if cfg!(target_os = "macos") {
            "cmd-shift-f7"
        } else {
            "ctrl-shift-f7"
        };
        assert_eq!(key("f7", false), (false, px(0.0)));
        assert_eq!(key(chord, false), (true, px(160.0)), "right");
        assert_eq!(key(chord, true), (true, px(160.0)), "held");
        assert_eq!(key(chord, false), (true, px(-160.0)), "left");
        assert_eq!(key(chord, false), (true, px(0.0)), "back");
    }
}
