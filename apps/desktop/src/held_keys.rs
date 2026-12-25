//! A key that is held too long is still one press, except where it types.
//!
//! Keyboards repeat a key that stays down, and much here acts at key-down. The rest of a hold would go on acting: on
//! whatever gets the keyboard next (Enter closes a sheet, and its repeats run what is typed in the session behind it), on
//! the next card of a row, or as the second press that a PROD host asks for. So a key repeats only in a running program, a
//! remote desktop or a text field, and only in the one where it went down.
//!
//! X11 doesn't say that a press is a repeat. A key therefore counts as down until it is released, on every platform. All
//! windows share this: the one that comes forward may be another one. On X11 the release of a chord's key can get lost, so
//! there it counts as up once a modifier comes up ([`Down::is_down`]): better a repeat too many than a letter that is missing.

use gpui::{
    AnyWindowHandle, App, Global, KeyContext, KeyDownEvent, Keystroke, Modifiers,
    ModifiersChangedEvent, Subscription, WeakFocusHandle,
};
use std::time::{Duration, Instant};

/// A release can get lost, for example to a web page. A key that was quiet for this long was let go, because no keyboard
/// waits that long before it starts to repeat.
const LOST_RELEASE: Duration = Duration::from_secs(6);
/// X11: a key that hasn't repeated for this long is up, whatever became of its release.
const LOST_ON_X11: Duration = Duration::from_millis(1200);
/// X11 releases a held key before each repeat. GPUI drops these releases unless one arrives on its own; there, a press this
/// soon after a release is none.
const FAKE_RELEASE: Duration = Duration::from_millis(40);
/// So long the keyboard may be on its way from one window of the app to another.
const ON_ITS_WAY: Duration = Duration::from_millis(100);

/// A press this soon after a tab closed with Ctrl+D or `exit` still belongs to that one, ...
const IMPATIENT: Duration = Duration::from_millis(800);
/// ... and so does one this soon after a character that belonged to it.
const TYPED_ON: Duration = Duration::from_millis(500);

/// In the key context of a terminal whose session has ended.
pub(crate) const ENDED: &str = "Ended"; // l10n: not-ui key context name
/// In the key context of a terminal whose program gets the keys, and of a remote desktop that has the keyboard: not while
/// a card is open over it or its session has ended.
pub(crate) const TYPING: &str = "Typing"; // l10n: not-ui key context name

/// What has the keyboard: a window and an element in it.
type Place = (AnyWindowHandle, Option<WeakFocusHandle>);

pub(crate) struct HeldKeys {
    state: State<Place>,
    _watch: Subscription,
}

impl Global for HeldKeys {}

impl HeldKeys {
    /// Follows the keyboard from now on, before any key binding and any remote desktop (once for the app).
    pub fn watch(cx: &mut App) {
        if cx.has_global::<HeldKeys>() {
            return;
        }
        let watch = cx.intercept_keystrokes(|ev, window, cx| {
            let k = &ev.keystroke;
            // Shift, tapped while another key is down, changes nothing.
            if k.is_modifier_key() {
                return;
            }
            let keymap = cx.key_bindings();
            let bound = || {
                let keymap = keymap.borrow();
                let (runs, _) =
                    keymap.bindings_for_input(std::slice::from_ref(k), &ev.context_stack);
                !runs.is_empty()
            };
            let here = types(k, &ev.context_stack, bound).then(|| {
                let focus = window.focused(cx).map(|f| f.downgrade());
                (window.window_handle(), focus)
            });
            let ended = ev.context_stack.iter().any(|c| c.contains(ENDED));
            let x11 = cx.compositor_name() == "X11"; // l10n: not-ui name of a window system
            // macOS sends no release of a key while Command is down.
            let key = (!k.modifiers.platform).then_some(k);
            let Some(keys) = Self::state(cx) else {
                return;
            };
            let now = Instant::now();
            // A plain character runs no command, and `stops` knows more about it.
            let gone = keys.press(key, here, x11, now) && !plain(k);
            if gone || keys.impatient(k, ended, now) {
                cx.stop_propagation();
            }
            // The answers are about this key only: what asks for them can be reached with the mouse, too.
            cx.defer(|cx| {
                if let Some(keys) = Self::state(cx) {
                    (keys.repeats, keys.gone) = (false, false);
                }
            });
        });
        cx.set_global(HeldKeys {
            state: State::default(),
            _watch: watch,
        });
    }

    /// The key event that [`HeldKeys::watch`] has just seen reaches the window. True: it goes nowhere.
    pub fn stops(ev: &KeyDownEvent, cx: &mut App) -> bool {
        // An input method on Wayland sends characters without a release; but there every repeat is marked.
        let marks = cx.compositor_name() == "Wayland"; // l10n: not-ui name of a window system
        let Some(keys) = Self::state(cx) else {
            return false;
        };
        if ev.is_held {
            keys.marked(&ev.keystroke);
        } else if marks && plain(&ev.keystroke) {
            keys.unmarked();
        }
        keys.gone
    }

    /// The key being handled goes nowhere: for what takes keys before the window does.
    pub fn gone(cx: &App) -> bool {
        cx.try_global::<HeldKeys>().is_some_and(|k| k.state.gone)
    }

    /// Whether the key being handled is a repeat, also where the platform doesn't say so: for what a key does besides
    /// typing where it types.
    pub fn repeats(cx: &App) -> bool {
        cx.try_global::<HeldKeys>().is_some_and(|k| k.state.repeats)
    }

    pub fn released(k: &Keystroke, cx: &mut App) {
        if let Some(keys) = Self::state(cx) {
            keys.released(&k.key, Instant::now());
        }
    }

    pub fn modifiers(ev: &ModifiersChangedEvent, cx: &mut App) {
        if let Some(d) = Self::state(cx).and_then(|keys| keys.down.as_mut()) {
            d.modifiers(ev.modifiers);
        }
    }

    /// The key that is down has done what it was for, although it went down where keys type: nothing gets its repeats.
    pub fn used_up(cx: &mut App) {
        if let Some(d) = Self::state(cx).and_then(|keys| keys.down.as_mut()) {
            d.place = None;
        }
    }

    /// Ctrl+D or `exit` closes a tab now, or a question comes up instead; `live`: it has just ended the session in it.
    pub fn closes(live: bool, cx: &mut App) {
        if let Some(keys) = Self::state(cx) {
            keys.closed = Some(Closed {
                until: Instant::now() + IMPATIENT,
                live,
                typed: false,
            });
        }
    }

    /// Ctrl+D or `exit` closed a tab a moment ago.
    pub fn rests(cx: &App) -> bool {
        let closed = cx.try_global::<HeldKeys>().and_then(|k| k.state.closed);
        closed.is_some_and(|c| Instant::now() < c.until)
    }

    /// A window lost the keyboard. If no other one of the app gets it, the release goes to another program.
    pub fn let_go(cx: &mut App) {
        cx.spawn(async move |cx| {
            cx.background_executor().timer(ON_ITS_WAY).await;
            cx.update(|cx| {
                if cx.active_window().is_none()
                    && let Some(keys) = Self::state(cx)
                {
                    keys.down = None;
                }
            });
        })
        .detach();
    }

    /// Tests: every key is released (`simulate_keystrokes` never does that), and a tab that closed is long gone.
    #[cfg(test)]
    pub fn hands_off(cx: &mut gpui::VisualTestContext) {
        cx.update(|_, cx| {
            if let Some(keys) = Self::state(cx) {
                (keys.down, keys.closed) = (None, None);
            }
        });
    }

    fn state(cx: &mut App) -> Option<&mut State<Place>> {
        cx.has_global::<HeldKeys>()
            .then(|| &mut cx.global_mut::<HeldKeys>().state)
    }
}

struct Down<P> {
    /// Its name only: the modifiers may change while it is held.
    key: String,
    /// Where it went down, if it types there; `None`: nothing gets its repeats.
    place: Option<P>,
    last: Instant,
    released: Option<Instant>,
    /// The modifiers it went down with, ...
    with: Modifiers,
    /// ... and one of them came up since.
    let_go: bool,
}

impl<P> Down<P> {
    /// Whether the key is still down when it goes down again.
    fn is_down(&self, x11: bool, now: Instant) -> bool {
        if let Some(at) = self.released {
            return x11 && now - at < FAKE_RELEASE;
        }
        // X11: of two releases that are read together GPUI passes on only the second, the modifier's. If the key is held on
        // after its modifier came up, the rest counts as typed.
        let lost = if x11 { LOST_ON_X11 } else { LOST_RELEASE };
        !(x11 && self.let_go) && now - self.last < lost
    }

    fn modifiers(&mut self, now: Modifiers) {
        // One that is tapped meanwhile changes nothing.
        self.let_go |= !self.with.is_subset_of(&now);
    }
}

/// `P`: a place where keys type.
struct State<P> {
    /// The key that went down last (keyboards repeat only that one).
    down: Option<Down<P>>,
    /// Where the key event being handled types, ...
    here: Option<P>,
    /// ... whether it is a repeat ...
    repeats: bool,
    /// ... and goes nowhere.
    gone: bool,
    closed: Option<Closed>,
}

/// Ctrl+D or `exit` closed a tab.
#[derive(Clone, Copy)]
struct Closed {
    /// A press before that still belongs to that tab.
    until: Instant,
    /// It ended the session in it, too.
    live: bool,
    /// A character was typed since.
    typed: bool,
}

impl<P> Default for State<P> {
    fn default() -> Self {
        State {
            down: None,
            here: None,
            repeats: false,
            gone: false,
            closed: None,
        }
    }
}

impl<P: Clone + PartialEq> State<P> {
    /// A key goes down (`None`: one that can't be followed); `here`: where it types, if it does.
    fn press(&mut self, key: Option<&Keystroke>, here: Option<P>, x11: bool, now: Instant) -> bool {
        let name = key.map(|k| k.key.as_str());
        let before = (self.down.take()).filter(|d| Some(d.key.as_str()) == name);
        let began = before.filter(|d| d.is_down(x11, now));
        self.repeats = began.is_some();
        let place = match &began {
            Some(d) => d.place.clone(),
            None => here.clone(),
        };
        // The first press always goes on.
        let goes_on = !self.repeats || (here.is_some() && place == here);
        self.gone = !goes_on && key.is_some_and(acts);
        self.here = here;
        self.down = key.map(|k| Down {
            key: k.key.clone(),
            place,
            last: now,
            released: None,
            with: began.as_ref().map_or(k.modifiers, |d| d.with),
            let_go: began.is_some_and(|d| d.let_go),
        });
        self.gone
    }

    /// A tab was left and closed. What is typed on without a pause was meant for that one: a second Ctrl+D doesn't end the next
    /// session, and the Enter of a second `exit` doesn't run the line there, although its letters show up in it. Tabs whose
    /// sessions have `ended` close one after the other in any rhythm.
    fn impatient(&mut self, k: &Keystroke, ended: bool, now: Instant) -> bool {
        let Some(mut c) = self.closed.filter(|_| !self.repeats) else {
            return false;
        };
        let (d, enter) = (ctrl_d(k), k.key == "enter");
        // In a tab that has ended Enter alone would connect it again.
        let goes_on = ended && !c.live && (d || (enter && c.typed));
        if now >= c.until || goes_on {
            self.closed = None;
            return false;
        }
        // An Enter doesn't prolong it: whoever presses it to see whether the next session is alive gets an answer.
        if d {
            c.until = c.until.max(now + IMPATIENT);
        } else if plain(k) {
            (c.until, c.typed) = (c.until.max(now + TYPED_ON), true);
        }
        self.closed = Some(c);
        if !d && !enter {
            return false;
        }
        self.gone = true;
        if let Some(d) = &mut self.down {
            d.place = None;
        }
        true
    }

    /// The platform says that it is a repeat. If its press never came here, it began in another program.
    fn marked(&mut self, k: &Keystroke) {
        if !self.repeats {
            self.repeats = true;
            self.gone = acts(k);
            if let Some(d) = &mut self.down {
                d.place = None;
            }
        }
    }

    /// A platform that marks every repeat says that it is none.
    fn unmarked(&mut self) {
        (self.repeats, self.gone) = (false, false);
        if let Some(d) = &mut self.down {
            d.place = self.here.clone();
        }
    }

    fn released(&mut self, key: &str, now: Instant) {
        if let Some(d) = self.down.as_mut().filter(|d| d.key == key) {
            d.released = Some(now);
        }
    }
}

/// Keys that do something or type a character. Not those that move (Tab, arrows, Page Down: held, they go on in the next row
/// or field), and not digits and signs with Ctrl, Alt or Command (held, they zoom step by step).
fn acts(k: &Keystroke) -> bool {
    let key = k.key.as_str();
    matches!(
        key,
        "enter" | "space" | "escape" | "delete" | "backspace" | "insert"
    ) || letter(key)
        || (character(key) && !commands(k))
        || (key.len() > 1 && key.starts_with('f') && key[1..].parse::<u8>().is_ok())
}

fn letter(key: &str) -> bool {
    key.len() == 1 && key.as_bytes()[0].is_ascii_alphabetic()
}

/// A letter, digit or sign, by the name of the key.
fn character(key: &str) -> bool {
    key.chars().count() == 1
}

/// With a modifier that makes a command of the key, not another character: AltGr (Windows: Ctrl+Alt) types one.
fn commands(k: &Keystroke) -> bool {
    let m = &k.modifiers;
    let mods = crate::keys::Mods {
        ctrl: m.control,
        alt: m.alt,
        shift: m.shift,
    };
    let altgr = crate::platform::CTRL_ALT_IS_ALTGR;
    (m.control || m.alt || m.platform)
        && !crate::keys::is_altgr_text(&k.key, k.key_char.as_deref(), mods, altgr)
}

/// Ctrl+D, on macOS too: the end of input.
pub(crate) fn ctrl_d(k: &Keystroke) -> bool {
    let m = &k.modifiers;
    k.key == "d" && m.control && !(m.shift || m.alt || m.platform || m.function)
}

/// A character without any modifier.
fn plain(k: &Keystroke) -> bool {
    character(&k.key) && k.modifiers == Modifiers::default()
}

/// Whether holding `k` is meant to go on where the keyboard is (`contexts`: from the window to the element that has it).
/// `bound`: it runs a command of the app there.
fn types(k: &Keystroke, contexts: &[KeyContext], bound: impl FnOnce() -> bool) -> bool {
    let chord = commands(k);
    for c in contexts.iter().rev() {
        // l10n: not-ui key context names
        if c.contains(TYPING) {
            // A remote desktop gets the app's own chords as well.
            return c.contains("RemoteDesktop") || !bound();
        }
        if ["Terminal", "RemoteDesktop", "AuthCard", "TextInputMenu"]
            .iter()
            .any(|own| c.contains(own))
        {
            return false;
        }
        if c.contains("TextInput") || c.contains("SecureInput") || c.contains("FindBar") {
            return match k.key.as_str() {
                "backspace" | "delete" => true,
                // From match to match.
                "enter" => c.contains("FindBar"),
                "space" => !chord,
                key => character(key) && !chord,
            };
        }
        // Space and Insert mark row after row, a character jumps to the next name.
        if c.contains("CommanderList") {
            return !chord && (matches!(k.key.as_str(), "space" | "insert") || character(&k.key));
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Places are numbers here: keys type in those below 10.
    struct Keyboard(State<u8>, Instant, /* X11 */ bool);

    impl Keyboard {
        fn new() -> Keyboard {
            Keyboard(State::default(), Instant::now(), true)
        }
        fn at(&self, ms: u64) -> Instant {
            self.1 + Duration::from_millis(ms)
        }
        /// (goes nowhere, is a repeat)
        fn down(&mut self, key: &'static str, marked: bool, place: u8, ms: u64) -> (bool, bool) {
            let at = self.at(ms);
            let k = Keystroke::parse(key).expect("a key");
            let here = (place < 10).then_some(place);
            self.0.press(Some(&k), here, self.2, at);
            if marked {
                self.0.marked(&k);
            }
            (self.0.gone, self.0.repeats)
        }
        fn up(&mut self, key: &str, ms: u64) {
            let at = self.at(ms);
            self.0.released(key, at);
        }
        /// A modifier came up: these are left.
        fn modifiers(&mut self, left: Modifiers) {
            if let Some(d) = &mut self.0.down {
                d.modifiers(left);
            }
        }
        fn modifiers_up(&mut self) {
            self.modifiers(Modifiers::default());
        }
    }

    const PRESS: (bool, bool) = (false, false);
    const REPEAT: (bool, bool) = (false, true);
    const GONE: (bool, bool) = (true, true);
    const SESSION: u8 = 1;
    const ANOTHER: u8 = 2;
    const CARD: u8 = 11;

    /// Marked as repeats (Windows, Wayland, macOS) or not (X11), with a short or a very long delay before the first one.
    #[test]
    fn a_held_key_types_only_where_it_went_down() {
        for (marked, delay) in [
            (true, 250),
            (true, 5000),
            (false, 250),
            (false, 660),
            (false, 1100),
        ] {
            {
                for key in ["enter", "space", "escape", "delete", "d", "f5", "1", "/"] {
                    let mut k = Keyboard::new();
                    k.2 = !marked;
                    assert_eq!(k.down(key, false, SESSION, 0), PRESS);
                    assert_eq!(k.down(key, marked, SESSION, delay), REPEAT, "{key}");
                    for i in 1..50 {
                        let at = delay + i * 33;
                        assert_eq!(k.down(key, marked, ANOTHER, at), GONE, "{key} {marked}");
                    }
                    let end = delay + 1700;
                    assert_eq!(k.down(key, marked, SESSION, end), REPEAT, "back again");
                    k.up(key, end + 10);
                    assert_eq!(k.down(key, false, ANOTHER, end + 80), PRESS);
                }
            }
        }
    }

    /// A card, a list, a button: one press is one press, also if the same element asks the next question or types then.
    #[test]
    fn a_held_key_acts_once_where_it_doesnt_type() {
        for (marked, then) in [
            (true, CARD),
            (false, CARD),
            (true, SESSION),
            (false, SESSION),
        ] {
            let mut k = Keyboard::new();
            assert_eq!(k.down("enter", false, CARD, 0), PRESS);
            for ms in [500, 533, 566] {
                assert_eq!(k.down("enter", marked, then, ms), GONE, "{marked}");
            }
            k.up("enter", 570);
            assert_eq!(k.down("enter", false, then, 700), PRESS);
        }
    }

    /// Ctrl+D or `exit` closed a tab at 0; then come these keys: (key, at, in a tab that has ended, goes nowhere).
    #[test]
    fn a_second_impatient_press_goes_nowhere() {
        let run = |live: bool, keys: &[(&'static str, u64, bool, bool)]| {
            let mut k = Keyboard::new();
            k.0.closed = Some(Closed {
                until: k.at(0) + IMPATIENT,
                live,
                typed: false,
            });
            for &(key, ms, ended, gone) in keys {
                let at = k.at(ms);
                let stroke = Keystroke::parse(key).expect("a key");
                k.0.press(Some(&stroke), Some(SESSION), true, at);
                assert_eq!(k.0.impatient(&stroke, ended, at), gone, "{live} {key} {ms}");
                k.up(&stroke.key, ms + 1);
            }
        };
        for live in [true, false] {
            let next = [("ctrl-d", 200, false, true), ("enter", 400, false, true)];
            run(live, &next);
            run(live, &[("ctrl-d", 900, false, false)]);
            run(live, &[("shift-enter", 100, false, true)]);
            // Ctrl+D again and again ends no other session ...
            run(
                live,
                &[700, 1400, 2100].map(|ms| ("ctrl-d", ms, false, true)),
            );
            // ... but Enter is held back once: it comes through as soon as the time is over.
            run(
                live,
                &[("enter", 600, false, true), ("enter", 1200, false, false)],
            );
            // `exit` a second time: typed, not run. After a pause Enter runs it.
            let mut again = vec![("e", 500, false, false), ("x", 650, false, false)];
            again.extend([("i", 800, false, false), ("t", 950, false, false)]);
            again.extend([("enter", 1150, false, true), ("enter", 1700, false, false)]);
            run(live, &again);
        }
        // Ended tabs close in any rhythm, but not the neighbour of a session that Ctrl+D has just ended.
        run(false, &[("ctrl-d", 100, true, false)]);
        run(true, &[("ctrl-d", 100, true, true)]);
        run(false, &[("enter", 100, true, true)]);
        // `exit` there, too.
        for live in [true, false] {
            run(live, &[("t", 100, true, false), ("enter", 250, true, live)]);
        }
    }

    /// Ctrl comes up a moment before D: the keyboard goes on with a plain D.
    #[test]
    fn a_key_is_followed_by_its_name() {
        let name = |k: &'static str| Keystroke::parse(k).expect("a key").key;
        assert_eq!(name("ctrl-d"), name("d"));
        assert_eq!(name("shift-enter"), name("enter"));
    }

    #[test]
    fn keys_that_move_the_keyboard_go_on_with_it() {
        for key in ["tab", "down", "pageup", "home"] {
            let mut k = Keyboard::new();
            assert_eq!(k.down(key, false, CARD, 0), PRESS);
            assert_eq!(k.down(key, true, CARD + 1, 600), REPEAT, "{key}");
            assert_eq!(k.down(key, false, SESSION, 640), REPEAT, "{key}");
        }
    }

    /// Held Ctrl+Plus zooms step by step. If Ctrl comes up first, nothing is typed.
    #[test]
    fn a_held_sign_with_ctrl_goes_on_and_types_nothing() {
        for key in [("ctrl-=", "="), ("ctrl-1", "1")] {
            let mut k = Keyboard::new();
            assert_eq!(k.down(key.0, false, CARD, 0), PRESS);
            k.2 = false;
            for ms in [500, 533] {
                assert_eq!(k.down(key.0, true, CARD, ms), REPEAT, "{key:?}");
            }
            k.modifiers_up();
            assert_eq!(k.down(key.1, true, SESSION, 566), GONE, "{key:?}");
        }
    }

    #[test]
    fn two_presses_are_two() {
        let mut k = Keyboard::new();
        k.down("enter", false, CARD, 0);
        assert_eq!(k.down("a", false, SESSION, 100), PRESS, "another key");
        assert_eq!(k.down("enter", false, SESSION, 200), PRESS);
        k.up("enter", 210);
        assert_eq!(
            k.down("enter", false, CARD, 260),
            PRESS,
            "a quick second one"
        );
    }

    /// X11: the release in front of a repeat came through.
    #[test]
    fn a_release_right_before_a_press_is_none() {
        let mut k = Keyboard::new();
        k.down("enter", false, CARD, 0);
        for ms in [660, 700, 740] {
            k.up("enter", ms);
            assert_eq!(k.down("enter", false, SESSION, ms + 30), GONE);
        }
    }

    /// X11 loses the key's release when its modifier is let go right after it. Whatever is pressed next counts, at any pace, and
    /// a letter that is held then goes on typing.
    #[test]
    fn a_lost_release_costs_no_press() {
        let presses = |first: &'static str, left: Modifiers, then: &'static str| {
            for ms in [90, 250, 420, 1100] {
                let mut k = Keyboard::new();
                assert_eq!(k.down(first, false, SESSION, 0), PRESS);
                k.modifiers(left);
                assert_eq!(k.down(then, false, ANOTHER, ms), PRESS, "{first} {ms}");
                for i in 1..5 {
                    let at = ms + 300 + i * 40;
                    assert_eq!(k.down(then, false, ANOTHER, at), REPEAT, "{then}");
                }
            }
        };
        let none = Modifiers::default();
        presses("ctrl-shift-t", none, "t"); // a new tab, then "top"
        presses("ctrl-shift-v", none, "ctrl-shift-v");
        presses("ctrl-d", none, "d"); // then "df"
        presses("ctrl-shift-c", Modifiers::control(), "ctrl-c");
        // A modifier that goes down as well changes nothing.
        let mut k = Keyboard::new();
        k.down("enter", false, CARD, 0);
        k.modifiers(Modifiers::shift());
        k.modifiers_up();
        assert_eq!(k.down("enter", false, SESSION, 500), GONE);
    }

    /// X11: a window that is busy for a moment handles the repeats late.
    #[test]
    fn a_long_press_is_one_also_in_a_busy_window() {
        let mut k = Keyboard::new();
        k.down("enter", false, CARD, 0);
        for ms in [500, 540, 1100, 1101, 1102, 2200] {
            assert_eq!(k.down("enter", false, CARD, ms), GONE, "{ms}");
        }
        assert_eq!(
            k.down("enter", false, SESSION, 3500),
            PRESS,
            "its release got lost"
        );
    }

    /// Everywhere else a release is one, also if the window was busy and both arrive at once.
    #[test]
    fn a_quick_second_press_counts() {
        let mut k = Keyboard::new();
        k.2 = false;
        assert_eq!(k.down("r", false, CARD, 0), PRESS);
        k.up("r", 300);
        assert_eq!(k.down("r", false, CARD, 301), PRESS);
    }

    #[test]
    fn a_hold_that_began_in_another_program_does_nothing_here() {
        let mut k = Keyboard::new();
        for ms in [0, 40, 80] {
            assert_eq!(k.down("enter", true, SESSION, ms), GONE);
        }
        k.up("enter", 90);
        assert_eq!(k.down("enter", false, SESSION, 300), PRESS);
    }

    #[test]
    fn a_lost_release_costs_nothing_after_a_while() {
        let mut k = Keyboard::new();
        k.2 = false;
        k.down("enter", false, SESSION, 0);
        assert_eq!(k.down("enter", false, ANOTHER, 6100), PRESS);
        // Command chords on macOS have none at all.
        let at = k.at(7000);
        k.0.press(None, Some(SESSION), false, at);
        k.0.press(None, Some(ANOTHER), false, at);
        assert!(!k.0.gone && !k.0.repeats);
    }

    /// Wayland marks repeats, so a letter without a mark is a press, also if an input method never sent the release.
    #[test]
    fn letters_of_an_input_method_have_no_release() {
        let mut k = Keyboard::new();
        assert_eq!(k.down("r", false, CARD, 0), PRESS);
        assert_eq!(k.down("r", false, CARD, 400), GONE);
        k.0.unmarked();
        assert!(!k.0.gone && !k.0.repeats, "a second press");
        k.down("r", false, SESSION, 800);
        k.0.unmarked();
        assert_eq!(k.down("r", true, SESSION, 1400), REPEAT, "it types here");
    }

    #[test]
    fn a_key_is_held_on_purpose_where_it_types() {
        let at = |contexts: &[&'static str], key: &'static str| {
            let contexts: Vec<KeyContext> = contexts
                .iter()
                .map(|c| KeyContext::parse(c).expect("a context"))
                .collect();
            types(&Keystroke::parse(key).expect("a key"), &contexts, || {
                key == "ctrl-shift-w"
            })
        };
        let session = ["Workspace", "Terminal Typing"];
        let field = ["Workspace", "TextInput"];
        for key in [
            "enter",
            "space",
            "d",
            "1",
            "/",
            "ctrl-d",
            "escape",
            "f3",
            "backspace",
        ] {
            assert!(at(&session, key), "{key} in a running session");
            assert!(at(&["Workspace", "RemoteDesktop Typing"], key), "{key}");
            for closed in ["Terminal", "RemoteDesktop", "ColdTab", "SessionTree"] {
                assert!(!at(&["Workspace", closed], key), "{key}: {closed}");
            }
            assert!(!at(&["Workspace"], key), "{key} on a card");
            assert!(!at(&["Workspace", "TextInput TextInputMenu"], key), "{key}");
            let card = ["Workspace", "Terminal Typing", "AuthCard"];
            assert!(!at(&card, key), "{key} on a button of the sign-in card");
        }
        assert!(at(&["Workspace", "RemoteDesktop Typing"], "ctrl-shift-w"));
        assert!(!at(&session, "ctrl-shift-w"), "a command of the app");
        for key in [
            "space",
            "d",
            "shift-d",
            "1",
            "/",
            "backspace",
            "ctrl-delete",
        ] {
            assert!(at(&field, key), "{key} in a field");
            assert!(at(&["Workspace", "AuthCard", "SecureInput"], key), "{key}");
        }
        for key in ["enter", "escape", "ctrl-v", "f4"] {
            assert!(!at(&field, key), "{key} in a field");
        }
        // The find bar is in the terminal, also when its session has ended.
        for terminal in ["Terminal Typing", "Terminal"] {
            let find = ["Workspace", terminal, "FindBar"];
            for key in ["enter", "shift-enter", "backspace", "d", "1", "space"] {
                assert!(at(&find, key), "{key} in the find bar, {terminal}");
            }
            assert!(!at(&find, "escape") && !at(&find, "alt-c"));
        }
        let commander = ["Workspace", "FilesList CommanderList"];
        assert!(at(&commander, "space") && at(&commander, "a"));
        for key in ["enter", "delete", "f4"] {
            assert!(!at(&commander, key), "{key}");
        }
        assert!(
            !at(&["Workspace", "FilesList"], "space"),
            "it switches there"
        );
        assert!(!at(&field, "shift-insert"), "pastes once");
    }
}
