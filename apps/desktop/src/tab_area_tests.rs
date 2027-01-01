//! Tab areas (TERM-129): the keyboard, the mouse and the layout with several areas on screen.

use super::hosts_ui_tests::{in_profile, open};
use super::tab_window::ui_tests::{focused_in, in_main_window, place, wait_for, windows};
use super::*;
use crate::tab_areas::{Axis, Side};
use gpui::{Bounds, Modifiers, Pixels, Point, TestAppContext, VisualTestContext};
use myxterm_tab_groups::Onto;
use myxterm_terminal::{Size, Stream, StreamControl, StreamSpec};
use std::io::{Read, Write};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

// ---------------------------------------------------------------------------------------------- helpers

/// The remote end of a scripted session: what the test sends is what the terminal reads.
struct Remote(Receiver<Vec<u8>>, Vec<u8>);

impl Read for Remote {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.1.is_empty() {
            match self.0.recv() {
                Ok(b) => self.1 = b,
                Err(_) => return Ok(0),
            }
        }
        let n = buf.len().min(self.1.len());
        buf[..n].copy_from_slice(&self.1[..n]);
        self.1.drain(..n);
        Ok(n)
    }
}

/// The session's input side: keeps every byte.
struct Typed(Arc<Mutex<Vec<u8>>>);

impl Write for Typed {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("typed").extend_from_slice(b);
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Every window change the remote end is told.
#[derive(Clone, Default)]
struct Sizes(Arc<Mutex<Vec<(u16, u16)>>>);

impl StreamControl for Sizes {
    fn resize(&self, s: Size) {
        self.0.lock().expect("sizes").push((s.cols, s.rows));
    }
}

#[derive(Clone)]
struct Term {
    view: Entity<TerminalView>,
    tx: Sender<Vec<u8>>,
    written: Arc<Mutex<Vec<u8>>>,
    sizes: Sizes,
}

impl Term {
    fn typed(&self) -> String {
        String::from_utf8_lossy(&self.written.lock().expect("typed")).into_owned()
    }

    fn clear(&self) {
        self.written.lock().expect("typed").clear();
    }
}

/// A pane of saved session `session` (or none) whose remote end is the test.
fn pane(
    ws: &mut Workspace,
    session: Option<String>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> (Pane, Term) {
    let identity = Identity::Telnet {
        host: "192.0.2.7".into(),
        port: 23,
        via: None,
    };
    pane_as(ws, session, identity, window, cx)
}

fn pane_as(
    ws: &mut Workspace,
    session: Option<String>,
    identity: Identity,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> (Pane, Term) {
    let (tx, rx) = channel::<Vec<u8>>();
    let written = Arc::new(Mutex::new(Vec::new()));
    let w = written.clone();
    let sizes = Sizes::default();
    let sz = sizes.clone();
    let spec = StreamSpec {
        connecting: None,
        connect: Box::new(move || {
            Ok(Stream {
                reader: Box::new(Remote(rx, Vec::new())),
                writer: Box::new(Typed(w)),
                control: Arc::new(sz),
                banner: None,
            })
        }),
    };
    let view = TerminalView::open_stream(spec, identity, cx).expect("view");
    let pane = ws.wire_pane(view.clone(), session, window, cx);
    let term = Term {
        view,
        tx,
        written,
        sizes,
    };
    (pane, term)
}

/// A terminal tab with one pane per entry of `sessions`, at the end of the first area; active, with the keyboard.
fn tab(
    ws: &Entity<Workspace>,
    sessions: &[Option<String>],
    cx: &mut VisualTestContext,
) -> Vec<Term> {
    let r = in_main_window(ws, cx, |ws, window, cx| {
        let mut terms = Vec::new();
        let mut panes = Vec::new();
        for s in sessions {
            let (p, t) = pane(ws, s.clone(), window, cx);
            panes.push(p);
            terms.push(t);
        }
        let uid = next_tab_uid(cx);
        let i = ws.push_tab(
            MAIN_STRIP,
            Tab::Terminal(TermTab::new(uid, panes, 0, Layout::Columns)),
        );
        ws.activate(i, window, cx);
        terms
    });
    cx.run_until_parked();
    r
}

fn one(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> Term {
    tab(ws, &[None], cx).remove(0)
}

fn bounds(id: String, cx: &mut VisualTestContext) -> Bounds<Pixels> {
    cx.run_until_parked();
    let id: &'static str = Box::leak(id.into_boxed_str());
    cx.debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} isn't drawn"))
}

fn area(g: u64, cx: &mut VisualTestContext) -> Bounds<Pixels> {
    bounds(format!("tab-area-{g}"), cx)
}

/// The middle of what area `g` shows under its tab bar.
fn body(g: u64, cx: &mut VisualTestContext) -> Point<Pixels> {
    let b = area(g, cx);
    gpui::point(b.center().x, b.top() + (b.size.height + px(60.0)) / 2.0)
}

fn press(at: Point<Pixels>, button: MouseButton, cx: &mut VisualTestContext) {
    cx.simulate_mouse_move(at, None, Modifiers::none());
    cx.simulate_mouse_down(at, button, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_mouse_up(at, button, Modifiers::none());
    cx.run_until_parked();
}

fn click(at: Point<Pixels>, cx: &mut VisualTestContext) {
    press(at, MouseButton::Left, cx);
}

/// Types `text` and gives the sessions' writer threads (real ones) time to write it, or to show that nothing comes.
fn types(text: &str, cx: &mut VisualTestContext) {
    cx.simulate_input(text);
    settle(cx);
}

fn settle(cx: &mut VisualTestContext) {
    for _ in 0..15 {
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    cx.run_until_parked();
}

/// Enter as the platform sends it: down and up (a focused button is pressed by both).
fn enter(cx: &mut VisualTestContext) {
    let keystroke = gpui::Keystroke {
        modifiers: Modifiers::none(),
        key: "enter".into(),
        key_char: None,
    };
    cx.simulate_event(KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(gpui::KeyUpEvent { keystroke });
    cx.run_until_parked();
}

fn drag(from: Point<Pixels>, to: Point<Pixels>, cx: &mut VisualTestContext) {
    let none = Modifiers::none();
    cx.simulate_mouse_down(from, MouseButton::Left, none);
    for k in 1..=5 {
        let at = from + (to - from) * (k as f32 / 5.0);
        cx.simulate_mouse_move(at, MouseButton::Left, none);
    }
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    cx.run_until_parked();
}

fn split_off(ws: &Entity<Workspace>, t: &Term, side: Side, cx: &mut VisualTestContext) {
    let i = place(ws, &t.view, cx).0;
    in_main_window(ws, cx, |ws, window, cx| {
        ws.tab_to_new_area(i, side, window, cx)
    });
    cx.run_until_parked();
}

fn front(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> u64 {
    ws.read_with(cx, |ws, _| ws.areas.front())
}

fn to_area(ws: &Entity<Workspace>, g: u64, cx: &mut VisualTestContext) {
    in_main_window(ws, cx, |ws, window, cx| ws.focus_area(g, window, cx));
    cx.run_until_parked();
}

fn main_of(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> gpui::AnyWindowHandle {
    ws.read_with(cx, |ws, _| ws.main)
}

/// A saved session in the throw-away profile; its id.
fn saved(ws: &Entity<Workspace>, e: Entry, cx: &mut VisualTestContext) -> String {
    in_main_window(ws, cx, |ws, _, cx| {
        let id = ws.store.as_mut().expect("store").add(e).expect("add");
        cx.notify();
        id
    })
}

fn prod(ws: &Entity<Workspace>, name: &str, cx: &mut VisualTestContext) -> String {
    let e = Entry {
        name: name.into(),
        host: "192.0.2.9".into(),
        environment: Some("prod".into()),
        ..Entry::default()
    };
    saved(ws, e, cx)
}

fn wide(ws: &Entity<Workspace>, cx: &mut VisualTestContext) {
    cx.simulate_resize(gpui::size(px(1800.0), px(900.0)));
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let _ = ws;
}

macro_rules! in_child {
    ($(#[$doc:meta])* $name:ident, $child:ident) => {
        $(#[$doc])*
        #[test]
        fn $name() {
            in_profile(concat!("workspace::tab_area_tests::", stringify!($child)));
        }
    };
}

// ---------------------------------------------------------------------------------------------- 1. PROD click

in_child!(
    /// BUG-101 review F4: "in a PROD pane [the press that moves focus into it] only focuses … so a click meant to start
    /// typing never lands on a button of htop or mc on a production host". A click into another tab area is that press.
    a_click_that_brings_a_prod_area_forward_only_focuses,
    prod_click_child
);

#[gpui::test]
#[ignore = "child"]
fn prod_click_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let id = prod(&ws, "db-prod", cx);
    let a = one(&ws, cx);
    let b = tab(&ws, &[Some(id)], cx).remove(0);
    split_off(&ws, &b, Side::Right, cx); // a | b (PROD)
    // The program on the PROD host uses the mouse, as htop and mc do.
    b.tx.send(b"\x1b[?1049h\x1b[?1000h\x1b[?1006hready".to_vec())
        .expect("send");
    wait_for(&b.view, "ready", cx);
    to_area(&ws, 0, cx);
    let main = main_of(&ws, cx);
    assert!(focused_in(&a.view, main, cx));
    b.clear();

    let at = body(1, cx);
    click(at, cx);
    settle(cx);
    assert_eq!(front(&ws, cx), 1);
    assert!(
        focused_in(&b.view, main, cx),
        "the click brings the keyboard"
    );
    assert_eq!(
        b.typed(),
        "",
        "the press that only brings a PROD terminal the keyboard must not be sent to its program"
    );
    // The next click is the program's.
    click(at, cx);
    settle(cx);
    assert!(b.typed().starts_with("\u{1b}[<0;"), "{:?}", b.typed());
}

in_child!(
    /// Issue #360 S1: "the click that brings an ADMIN pane forward only focuses it" (right-click paste).
    a_click_that_brings_an_admin_area_forward_pastes_nothing,
    admin_click_child
);

#[gpui::test]
#[ignore = "child"]
fn admin_click_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    crate::terminal_view::set_mouse_paste(crate::app_settings::MousePaste::RightClick);
    let (ws, cx) = open(cx, 0);
    crate::terminal_view::set_mouse_paste(crate::app_settings::MousePaste::RightClick);
    wide(&ws, cx);
    let a = one(&ws, cx);
    let b = one(&ws, cx);
    b.view.update(cx, |v, _| v.set_admin_for_test(true));
    split_off(&ws, &b, Side::Right, cx);
    b.tx.send(b"ready".to_vec()).expect("send");
    wait_for(&b.view, "ready", cx);
    to_area(&ws, 0, cx);
    let main = main_of(&ws, cx);
    assert!(focused_in(&a.view, main, cx));
    cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("rmdir".into())));
    b.clear();
    let at = body(1, cx);
    press(at, MouseButton::Right, cx);
    settle(cx);
    assert!(focused_in(&b.view, main, cx));
    assert_eq!(b.typed(), "", "the activation click pastes nothing");
    press(at, MouseButton::Right, cx);
    settle(cx);
    assert_eq!(b.typed(), "rmdir", "the second one does");
}

// ---------------------------------------------------------------------------------------------- 2. remote desktops

/// A VNC tab in the first area, active; the counter says how often it dialled.
fn vnc_tab(
    ws: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> (
    Entity<crate::vnc_view::VncView>,
    std::rc::Rc<std::cell::Cell<usize>>,
) {
    let dir = std::env::temp_dir().join("myxterm-areas-vnc");
    let dialled = std::rc::Rc::new(std::cell::Cell::new(0));
    let d = dialled.clone();
    let v = in_main_window(ws, cx, |ws, window, cx| {
        let e = Entry {
            id: "s-vnc".into(),
            name: "vnc lab".into(),
            kind: Kind::Vnc,
            host: "192.0.2.20".into(),
            ..Entry::default()
        };
        let v = cx.new(|cx| {
            crate::vnc_view::VncView::new_for_test(
                &e,
                std::rc::Rc::new(move |_| {
                    d.set(d.get() + 1);
                    None
                }),
                dir.join("records.txt"),
                dir.join("pins.txt"),
                window,
                cx,
            )
        });
        let i = ws.push_tab(MAIN_STRIP, Tab::Vnc(v.clone()));
        ws.activate(i, window, cx);
        v
    });
    cx.run_until_parked();
    (v, dialled)
}

in_child!(
    /// A VNC session in the first area ends (the computer was shut down) while the user types in another area.
    a_vnc_card_leaves_the_keyboard_of_another_area_alone,
    vnc_child
);

#[gpui::test]
#[ignore = "child"]
fn vnc_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let b = one(&ws, cx);
    let (vnc, dialled) = vnc_tab(&ws, cx);
    split_off(&ws, &b, Side::Right, cx); // vnc | b
    let before = dialled.get();
    let main = main_of(&ws, cx);
    assert_eq!(front(&ws, cx), 1);
    assert!(focused_in(&b.view, main, cx));
    types("ls ", cx);
    // What `Event::Closed` does.
    vnc.update(cx, |v, cx| {
        v.ended_for_test(
            myxterm_vnc::policy::Card {
                kind: myxterm_vnc::policy::CardKind::Ended,
                title: "Disconnected".into(),
                body: "The server closed the connection.".into(),
                buttons: vec![
                    myxterm_vnc::policy::Button::Reconnect,
                    myxterm_vnc::policy::Button::Close,
                ],
            },
            cx,
        );
        cx.notify();
    });
    cx.run_until_parked();
    types("-la", cx);
    let state = (front(&ws, cx), focused_in(&b.view, main, cx), b.typed());
    enter(cx);
    assert_eq!(
        (state, dialled.get() - before),
        ((1, true, "ls -la".to_string()), 0),
        "((marked area, its terminal has the keyboard, what it got), times Enter dialled the VNC host again)"
    );
}

/// A VNC helper that takes everything and says nothing.
struct Quiet;

impl myxterm_vnc::session::Pipe for Quiet {
    fn try_send(
        &self,
        _: myxterm_remote_display::supervisor::Frame,
    ) -> myxterm_remote_display::supervisor::TrySend {
        myxterm_remote_display::supervisor::TrySend::Sent
    }
    fn send_or_drop(&self, _: myxterm_remote_display::supervisor::Frame) -> bool {
        true
    }
    fn disconnect(&self) {}
    fn poll(
        &self,
        _: &mut Vec<myxterm_remote_display::supervisor::Update<myxterm_vnc::proto::Event>>,
    ) {
    }
    fn framebuffer(&self, _: &mut dyn FnMut(&mut myxterm_remote_display::Framebuffer)) {}
}

in_child!(
    /// "Connect all" gets to a VNC tab that another area shows: it dials, and the user goes on typing here.
    a_vnc_tab_that_the_queue_starts_leaves_the_keyboard_alone,
    vnc_queue_child
);

#[gpui::test]
#[ignore = "child"]
fn vnc_queue_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let b = one(&ws, cx);
    split_off(&ws, &b, Side::Right, cx); // Hosts | b
    let main = main_of(&ws, cx);
    assert!(focused_in(&b.view, main, cx));
    let dir = std::env::temp_dir().join("myxterm-areas-vnc-queue");
    let dials = std::rc::Rc::new(std::cell::Cell::new(0));
    let d = dials.clone();
    let vnc = in_main_window(&ws, cx, |ws, window, cx| {
        let e = Entry {
            id: "s-vnc".into(),
            name: "vnc lab".into(),
            kind: Kind::Vnc,
            host: "192.0.2.20".into(),
            ..Entry::default()
        };
        let v = cx.new(|cx| {
            crate::vnc_view::VncView::new_for_test(
                &e,
                std::rc::Rc::new(move |_| {
                    d.set(d.get() + 1);
                    Some(Box::new(Quiet))
                }),
                dir.join("records.txt"),
                dir.join("pins.txt"),
                window,
                cx,
            )
        });
        // As `desktop_into_cold` puts it in the place of the cold tab on screen.
        let i = ws.push_tab(MAIN_STRIP, Tab::Vnc(v.clone()));
        ws.set_active(MAIN_STRIP, i);
        v.update(cx, |v, cx| v.set_visible(true, window, cx));
        v
    });
    cx.run_until_parked();
    types("ls", cx);
    assert_eq!(dials.get(), 1);
    assert_eq!((front(&ws, cx), b.typed().as_str()), (1, "ls"));
    // The keyboard comes to it later, as ever.
    to_area(&ws, 0, cx);
    let h = vnc.read_with(cx, |v, cx| v.focus_handle(cx));
    assert!(cx.update(|window, cx| h.contains_focused(window, cx)));
}

in_child!(
    /// The user pressed Connect on a tab and went on in another area: the tab connects once its login is read, and takes
    /// neither the keyboard nor the mark, also if it asks for a user name first.
    a_tab_that_connects_later_leaves_the_keyboard_alone,
    connects_later_child
);

#[gpui::test]
#[ignore = "child"]
fn connects_later_child(cx: &mut TestAppContext) {
    use super::workspaces_view::Why;
    use myxterm_sessions::workspaces::{SavedPane, SavedTab};
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let b = one(&ws, cx);
    split_off(&ws, &b, Side::Right, cx); // Hosts | b
    let main = main_of(&ws, cx);
    for kind in [Kind::Telnet, Kind::Ssh] {
        let mut e = Entry {
            name: "later".into(),
            kind,
            host: "127.0.0.1".into(),
            port: Some(1),
            ..Entry::default()
        };
        e.ssh.engine = Some(myxterm_sessions::Engine::Builtin);
        e.ssh.ask_sign_in = kind == Kind::Ssh;
        let id = saved(&ws, e, cx);
        let was_cold = in_main_window(&ws, cx, |ws, window, cx| {
            let tab = SavedTab {
                panes: vec![SavedPane::session(&id, "later", None)],
                ..SavedTab::default()
            };
            let t = ws.new_cold(tab, cx);
            let i = ws.push_tab(MAIN_STRIP, Tab::Cold(t));
            ws.set_active(MAIN_STRIP, i);
            ws.connect_cold(i, Why::Asked, window, cx);
            matches!(ws.tabs[i], Tab::Cold(_))
        });
        cx.run_until_parked();
        assert_eq!(was_cold, kind == Kind::Ssh, "SSH asks for the user name");
        assert_eq!(
            (front(&ws, cx), focused_in(&b.view, main, cx)),
            (1, true),
            "{kind:?}: (marked area, its terminal has the keyboard)"
        );
    }
}

in_child!(
    /// The card of a VNC tab came while the user was elsewhere. A press on its second button is for that one: the card
    /// doesn't put the keyboard on its first.
    a_press_on_a_button_of_a_waiting_card_stays_there,
    vnc_button_child
);

#[gpui::test]
#[ignore = "child"]
fn vnc_button_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let b = one(&ws, cx);
    let (vnc, _) = vnc_tab(&ws, cx);
    split_off(&ws, &b, Side::Right, cx); // vnc | b
    vnc.update(cx, |v, cx| {
        v.ended_for_test(
            myxterm_vnc::policy::Card {
                kind: myxterm_vnc::policy::CardKind::Ended,
                title: "Disconnected".into(),
                body: "The server closed the connection.".into(),
                buttons: vec![
                    myxterm_vnc::policy::Button::Reconnect,
                    myxterm_vnc::policy::Button::Close,
                ],
            },
            cx,
        );
        cx.notify();
    });
    cx.run_until_parked();
    let second = vnc.read_with(cx, |v, _| v.stop_for_test(1));
    cx.update(|window, cx| window.focus(&second, cx));
    cx.run_until_parked();
    assert_eq!(front(&ws, cx), 0);
    assert!(cx.update(|window, _| second.is_focused(window)));
}

in_child!(
    /// A press on a text of Settings marks it, and the keyboard stays in the search field. From another area it comes to
    /// this one.
    a_press_on_text_leaves_the_keyboard_in_its_area,
    text_press_child
);

#[gpui::test]
#[ignore = "child"]
fn text_press_child(cx: &mut TestAppContext) {
    use crate::select_text::testing::mark_and_copy;
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let b = one(&ws, cx);
    split_off(&ws, &b, Side::Right, cx);
    let main = main_of(&ws, cx);
    in_main_window(&ws, cx, |ws, window, cx| ws.open_settings(window, cx));
    cx.run_until_parked();
    let field = ws.read_with(cx, |ws, cx| {
        let search = ws.settings_search.as_ref().expect("search");
        search.focus_handle(cx)
    });
    cx.update(|window, cx| window.focus(&field, cx));
    cx.run_until_parked();
    assert_eq!(front(&ws, cx), 0);
    let text = "Changes are saved as you make them.";
    assert_eq!(mark_and_copy(text, cx), text);
    cx.run_until_parked();
    let here = |cx: &mut VisualTestContext| cx.update(|window, _| field.is_focused(window));
    assert!(here(cx), "still in the field");
    to_area(&ws, 1, cx);
    assert!(focused_in(&b.view, main, cx));
    assert_eq!(mark_and_copy(text, cx), text);
    cx.run_until_parked();
    assert_eq!((front(&ws, cx), focused_in(&b.view, main, cx)), (0, false));
}

in_child!(
    /// A tmux tab in another area is in this window: its pane can get the keyboard here.
    a_tab_in_another_area_is_in_the_same_window,
    same_window_child
);

#[gpui::test]
#[ignore = "child"]
fn same_window_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let (a, b) = (one(&ws, cx), one(&ws, cx));
    split_off(&ws, &b, Side::Right, cx);
    for t in [&a, &b] {
        let (i, _) = place(&ws, &t.view, cx);
        let other = in_main_window(&ws, cx, |ws, window, _| ws.tmux_other_window(i, window));
        assert!(other.is_none());
    }
}

in_child!(
    /// Ctrl+D in an ended tab of the second area closes that one. The keyboard goes on in its area, or, if it was the
    /// area's last tab, in the other one, where what is typed right after it does nothing.
    ctrl_d_closes_an_ended_tab_in_the_second_area,
    ended_child
);

#[gpui::test]
#[ignore = "child"]
fn ended_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        crate::bindings(cx);
        crate::held_key::watch_keys(cx);
    });
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let (a, b, c) = (one(&ws, cx), one(&ws, cx), one(&ws, cx));
    split_off(&ws, &b, Side::Right, cx);
    in_main_window(&ws, cx, |ws, window, cx| {
        let i = ws.tab_of_view(&c.view).expect("tab");
        ws.tab_to_area(i, 1, Onto::End, window, cx);
    });
    cx.run_until_parked();
    let main = main_of(&ws, cx);
    for (t, next, area) in [(&c, &b, 1), (&b, &a, 0)] {
        assert!(focused_in(&t.view, main, cx));
        t.view.update(cx, |v, cx| v.drop_for_test(cx));
        cx.run_until_parked();
        t.view.update(cx, |v, _| v.age_bar_for_test());
        cx.update(|_, cx| crate::held_key::rested(cx));
        cx.simulate_keystrokes("ctrl-d");
        cx.run_until_parked();
        assert!(ws.read_with(cx, |ws, _| ws.tab_of_view(&t.view).is_none()));
        assert_eq!(front(&ws, cx), area);
        assert!(focused_in(&next.view, main, cx));
        types("x", cx);
        assert_eq!(next.typed(), "", "meant for the tab that is gone");
    }
}

in_child!(
    /// New session in a window of its own while a form with something in it is open over two areas: the form stays, and
    /// closed it gives the keyboard back to the marked area.
    a_form_over_two_areas_stays_for_new_session_elsewhere,
    form_child
);

#[gpui::test]
#[ignore = "child"]
fn form_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::bindings);
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let (_a, b, c) = (one(&ws, cx), one(&ws, cx), one(&ws, cx));
    in_main_window(&ws, cx, |ws, window, cx| {
        let i = ws.tab_of_view(&c.view).expect("tab");
        ws.move_tab_to_new_window(i, window, cx);
    });
    cx.run_until_parked();
    split_off(&ws, &b, Side::Right, cx);
    let there = ws.read_with(cx, |ws, _| {
        let main = ws.main;
        let mut all = ws.strips.iter().filter_map(|s| s.handle);
        all.find(|h| *h != main).expect("its window")
    });
    let main = main_of(&ws, cx);
    in_main_window(&ws, cx, |ws, window, cx| {
        window.activate_window();
        ws.open_editor(None, Vec::new(), window, cx);
    });
    cx.run_until_parked();
    cx.simulate_input("x");
    cx.run_until_parked();
    let form = ws.read_with(cx, |ws, _| ws.editor.clone().expect("open"));
    let mut other = VisualTestContext::from_window(there, cx);
    other.update(|window, _| window.activate_window());
    other.dispatch_action(crate::NewSession);
    cx.run_until_parked();
    assert!(ws.read_with(cx, |ws, _| ws.editor.as_ref() == Some(&form)));
    let has = |cx: &mut VisualTestContext| {
        let h = form.read_with(cx, |f, cx| f.focus_handle(cx));
        cx.update(|window, cx| window.is_window_active() && h.contains_focused(window, cx))
    };
    assert!(has(cx), "in front, with the keyboard in the form");
    assert_eq!(front(&ws, cx), 1);
    in_main_window(&ws, cx, |ws, window, cx| ws.close_editor(window, cx));
    cx.run_until_parked();
    assert_eq!(front(&ws, cx), 1);
    assert!(focused_in(&b.view, main, cx));
}

in_child!(
    /// The Snippet bar is as wide whichever area is marked: beside the sidebar.
    the_snippet_bar_has_the_same_room_from_every_area,
    snippet_room_child
);

#[gpui::test]
#[ignore = "child"]
fn snippet_room_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let b = one(&ws, cx);
    split_off(&ws, &b, Side::Right, cx);
    in_main_window(&ws, cx, |ws, _, cx| {
        let ids: Vec<String> = (0..40)
            .map(|n| {
                let store = ws.snippets().expect("snippets");
                store.add(&format!("snippet {n}"), "id").expect("added")
            })
            .collect();
        ws.snippet_bar.buttons = ids;
        ws.snippet_bar.on = true;
        ws.sidebar_open = true;
        cx.notify();
    });
    let drawn = [0, 1].map(|g| {
        to_area(&ws, g, cx);
        (0..40)
            .filter(|i| {
                let id: &'static str = Box::leak(format!("snippet-button-{i}").into_boxed_str());
                cx.debug_bounds(id).is_some()
            })
            .count()
    });
    assert!(
        drawn[0] > 0 && drawn[0] < 40 && drawn[0] == drawn[1],
        "{drawn:?}"
    );
}

in_child!(
    /// The RDP sign-in card comes back (the server wants a password) while the user types in another area.
    an_rdp_card_leaves_the_keyboard_of_another_area_alone,
    rdp_child
);

#[gpui::test]
#[ignore = "child"]
fn rdp_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let b = one(&ws, cx);
    let rdp = in_main_window(&ws, cx, |ws, window, cx| {
        let e = Entry {
            id: "s-rdp".into(),
            name: "rdp lab".into(),
            kind: Kind::Rdp,
            host: "192.0.2.21".into(),
            user: Some("admin".into()),
            ..Entry::default()
        };
        let v = cx.new(|cx| crate::rdp_view::RdpView::new(&e, true, window, cx));
        let i = ws.push_tab(MAIN_STRIP, Tab::Rdp(v.clone()));
        ws.activate(i, window, cx);
        v
    });
    cx.run_until_parked();
    split_off(&ws, &b, Side::Right, cx); // rdp | b
    let main = main_of(&ws, cx);
    assert!(focused_in(&b.view, main, cx));
    types("sudo ", cx);
    rdp.update(cx, |v, cx| v.back_to_card_for_test(cx));
    cx.run_until_parked();
    types("reboot", cx);
    let state = (front(&ws, cx), focused_in(&b.view, main, cx), b.typed());
    let field =
        cx.update(|window, cx| format!("{:?}", rdp.read(cx).card_focus_for_test(window, cx)));
    assert_eq!(
        (state, field.as_str()),
        ((1, true, "sudo reboot".to_string()), "None"),
        "((marked area, its terminal has the keyboard, what it got), the RDP card's field that has it)"
    );
}

// ---------------------------------------------------------------------------------------------- 3. an open menu

in_child!(
    /// A menu is open in one area; the click that closes it presses "+" on the other area's bar.
    a_press_in_another_area_with_a_menu_open_means_that_area,
    menu_plus_child
);

#[gpui::test]
#[ignore = "child"]
fn menu_plus_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let _a = one(&ws, cx);
    let b = one(&ws, cx);
    split_off(&ws, &b, Side::Right, cx);
    to_area(&ws, 0, cx);
    let n = |cx: &mut VisualTestContext| {
        ws.read_with(cx, |ws, _| {
            (ws.strip_range(0).len(), ws.strip_range(1).len())
        })
    };
    assert_eq!(n(cx), (2, 1));
    let at = body(0, cx);
    press(at, MouseButton::Right, cx);
    assert!(
        ws.read_with(cx, |ws, _| ws.menu.is_some()),
        "the pane's menu is open"
    );
    let plus = bounds("new-tab-1".into(), cx).center();
    click(plus, cx);
    assert_eq!(
        (n(cx), front(&ws, cx)),
        ((2, 2), 1),
        "\"+\" of the second area opens in it, and that area is in front"
    );
}

in_child!(
    /// "+" of the second area with Settings > New tab button on "Menu": no arrow beside it, in any area, and what is
    /// picked in the menu opens in that area. Its bar has as much more room for tabs.
    plus_of_another_area_can_open_its_menu,
    plus_is_a_menu_child
);

#[gpui::test]
#[ignore = "child"]
fn plus_is_a_menu_child(cx: &mut TestAppContext) {
    use crate::app_settings::PlusOpens;
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let _a = one(&ws, cx);
    let b = one(&ws, cx);
    split_off(&ws, &b, Side::Right, cx);
    to_area(&ws, 0, cx);
    let drawn = |id: &'static str, cx: &mut VisualTestContext| cx.debug_bounds(id).is_some();
    // Beside "+", in each bar: the arrow opens the menu for its own area.
    let (plus, arrow) = (
        bounds("new-tab-1".into(), cx),
        bounds("new-tab-menu-1".into(), cx),
    );
    assert!(drawn("new-tab-menu", cx) && arrow.left() >= plus.right());
    assert!(arrow.right() <= area(1, cx).right());
    let menu = |cx: &mut VisualTestContext| {
        ws.read_with(cx, |ws, _| {
            matches!(
                ws.menu.as_ref().map(|m| &m.target),
                Some(MenuTarget::Plus(_))
            )
        })
    };
    click(arrow.center(), cx);
    assert!(menu(cx));
    assert_eq!(front(&ws, cx), 1);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    to_area(&ws, 0, cx);
    ws.update(cx, |ws, cx| {
        ws.plus_opens = PlusOpens::Menu;
        cx.notify();
    });
    cx.run_until_parked();
    assert!(!drawn("new-tab-menu", cx) && !drawn("new-tab-menu-1", cx));
    let n = |cx: &mut VisualTestContext| {
        ws.read_with(cx, |ws, _| {
            (ws.strip_range(0).len(), ws.strip_range(1).len())
        })
    };
    let before = n(cx);
    let plus = bounds("new-tab-1".into(), cx).center();
    click(plus, cx);
    assert!(menu(cx));
    assert_eq!((n(cx), front(&ws, cx)), (before, 1), "nothing opens yet");
    // Its first row: a local terminal.
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert!(!menu(cx));
    assert_eq!(n(cx), (before.0, before.1 + 1));
}

in_child!(
    /// The same with a press on the free end of the other area's bar: it must be in front afterwards, with the keyboard.
    a_press_on_another_areas_bar_with_a_menu_open_brings_it_forward,
    menu_bar_child
);

#[gpui::test]
#[ignore = "child"]
fn menu_bar_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let a = one(&ws, cx);
    let b = one(&ws, cx);
    split_off(&ws, &b, Side::Right, cx);
    to_area(&ws, 0, cx);
    let at = body(0, cx);
    press(at, MouseButton::Right, cx);
    assert!(ws.read_with(cx, |ws, _| ws.menu.is_some()));
    let r = area(1, cx);
    click(gpui::point(r.right() - px(6.0), r.top() + px(18.0)), cx);
    types("x", cx);
    assert_eq!(
        (front(&ws, cx), a.typed(), b.typed()),
        (1, String::new(), "x".to_string())
    );
}

in_child!(
    /// Without a menu: a click on the free end of another area's bar marks that area. What is typed goes there.
    a_click_on_another_areas_bar_brings_the_keyboard_too,
    bar_click_child
);

#[gpui::test]
#[ignore = "child"]
fn bar_click_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let a = one(&ws, cx);
    let b = one(&ws, cx);
    split_off(&ws, &b, Side::Right, cx);
    to_area(&ws, 0, cx);
    let r = area(1, cx);
    click(gpui::point(r.right() - px(6.0), r.top() + px(18.0)), cx);
    types("x", cx);
    assert_eq!(
        (front(&ws, cx), a.typed(), b.typed()),
        (1, String::new(), "x".to_string())
    );
}

in_child!(
    /// "Stop" on the multi-input strip of one area while a menu is open in the other: it must stop that area's
    /// multi-input, and never start the other area's.
    stop_multi_input_with_a_menu_open_elsewhere,
    menu_stop_child
);

#[gpui::test]
#[ignore = "child"]
fn menu_stop_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let a = tab(&ws, &[None, None], cx);
    let b = tab(&ws, &[None, None], cx);
    split_off(&ws, &b[0], Side::Right, cx);
    for t in a.iter().chain(&b) {
        t.tx.send(b"ready".to_vec()).expect("send");
        wait_for(&t.view, "ready", cx);
    }
    // Multi-input is on in the second area's tab.
    in_main_window(&ws, cx, |ws, window, cx| {
        ws.toggle_broadcast(ws.strip_in(window), cx)
    });
    cx.run_until_parked();
    let on = |cx: &mut VisualTestContext, t: &Term| {
        let i = place(&ws, &t.view, cx).0;
        ws.read_with(
            cx,
            |ws, _| matches!(&ws.tabs[i], Tab::Terminal(t) if t.broadcast == Broadcast::On),
        )
    };
    assert_eq!((on(cx, &a[0]), on(cx, &b[0])), (false, true));
    to_area(&ws, 0, cx);
    let at = body(0, cx) - gpui::point(px(80.0), px(0.0));
    press(at, MouseButton::Right, cx);
    assert!(ws.read_with(cx, |ws, _| ws.menu.is_some()));
    // The strip is under the tab bar; "Stop" is its last button.
    let r = area(1, cx);
    let stop = gpui::point(r.right() - px(28.0), r.top() + px(36.0 + 14.0));
    click(stop, cx);
    let state = (on(cx, &a[0]), on(cx, &b[0]));
    if state.0 {
        types("reboot", cx);
    }
    assert_eq!(
        state,
        (false, false),
        "(multi-input on in the first area's tab, in the second's). Typed afterwards: {:?}",
        a.iter().chain(&b).map(Term::typed).collect::<Vec<_>>()
    );
}

// ---------------------------------------------------------------------------------------------- 4. split panes

in_child!(
    /// Both areas show a split tab. The line between the panes of the left area's tab follows the mouse.
    a_pane_divider_follows_the_mouse_in_every_area,
    divider_child
);

#[gpui::test]
#[ignore = "child"]
fn divider_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let a = tab(&ws, &[None, None], cx);
    let b = tab(&ws, &[None, None], cx);
    split_off(&ws, &b[0], Side::Right, cx);
    let share = |cx: &mut VisualTestContext, t: &Term| {
        let i = place(&ws, &t.view, cx).0;
        ws.read_with(cx, |ws, _| match &ws.tabs[i] {
            Tab::Terminal(t) => t.splits.width(2, 2, 0, 0),
            _ => unreachable!(),
        })
    };
    let mut got = Vec::new();
    for (g, t) in [(1u64, &b[0]), (0, &a[0])] {
        assert!((share(cx, t) - 0.5).abs() < 0.01);
        let r = area(g, cx);
        let line = gpui::point(r.center().x, body(g, cx).y);
        drag(line, line + gpui::point(px(100.0), px(0.0)), cx);
        let want = 0.5 + 100.0 / f32::from(r.size.width);
        got.push((g, share(cx, t), want));
    }
    assert!(
        got.iter().all(|(_, is, want)| (is - want).abs() < 0.02),
        "(area, the first pane's share after dragging its line 100 px to the right, what it should be): {got:?}"
    );
}

in_child!(
    /// A pane of a split tab in another area closes (its card's or bar's Close, or its end): the keyboard stays.
    a_pane_that_closes_in_another_area_leaves_the_keyboard_alone,
    pane_close_child
);

#[gpui::test]
#[ignore = "child"]
fn pane_close_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let a = one(&ws, cx);
    let b = tab(&ws, &[None, None], cx);
    split_off(&ws, &b[0], Side::Right, cx);
    to_area(&ws, 0, cx);
    let main = main_of(&ws, cx);
    b[1].view
        .update(cx, |_, cx| cx.emit(TerminalEvent::CloseRequested));
    cx.run_until_parked();
    assert_eq!(
        (front(&ws, cx), focused_in(&a.view, main, cx)),
        (0, true),
        "(marked area, the first area's terminal has the keyboard)"
    );
}

in_child!(
    /// "Include all PROD" (two presses) on the strips of two areas that both show a multi-input split with PROD panes.
    include_all_prod_can_be_confirmed_in_every_area,
    include_all_child
);

#[gpui::test]
#[ignore = "child"]
fn include_all_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    cx.simulate_resize(gpui::size(px(2600.0), px(900.0)));
    cx.update(|window, _| window.activate_window());
    let id = prod(&ws, "db-prod", cx);
    let a = tab(&ws, &[None, None, Some(id.clone())], cx);
    let b = tab(&ws, &[None, None, Some(id)], cx);
    split_off(&ws, &b[0], Side::Right, cx);
    for t in a.iter().chain(&b) {
        t.tx.send(b"ready".to_vec()).expect("send");
        wait_for(&t.view, "ready", cx);
    }
    for g in [0, 1] {
        to_area(&ws, g, cx);
        in_main_window(&ws, cx, |ws, window, cx| {
            ws.toggle_broadcast(ws.strip_in(window), cx)
        });
        cx.run_until_parked();
    }
    let is_in = |cx: &mut VisualTestContext, t: &Term| {
        let i = place(&ws, &t.view, cx).0;
        ws.read_with(cx, |ws, _| match &ws.tabs[i] {
            Tab::Terminal(t) => t.panes[2].member.is_in(),
            _ => unreachable!(),
        })
    };
    assert!(!is_in(cx, &a[0]) && !is_in(cx, &b[0]));
    let mut got = Vec::new();
    for (g, t) in [(1u64, &b[0]), (0, &a[0])] {
        to_area(&ws, g, cx);
        // "Include all" sits before "Stop" at the strip's right end.
        let r = area(g, cx);
        let at = gpui::point(r.right() - px(110.0), r.top() + px(36.0 + 14.0));
        click(at, cx);
        let armed = ws.read_with(cx, |ws, _| ws.armed.is_some());
        std::thread::sleep(std::time::Duration::from_millis(700));
        click(at, cx);
        got.push((g, armed, is_in(cx, t)));
    }
    assert_eq!(
        got,
        [(1, true, true), (0, true, true)],
        "(area, armed by the first press, included by the second)"
    );
}

// ---------------------------------------------------------------------------------------------- 5. new tabs, new areas

in_child!(
    /// "+" opens a saved session that is open already; "New tab area > On the right" on a tab bar.
    a_new_area_with_a_saved_session_that_is_open,
    plus_saved_child
);

#[gpui::test]
#[ignore = "child"]
fn plus_saved_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let id = saved(
        &ws,
        Entry {
            name: "jump".into(),
            kind: Kind::Local,
            ..Entry::default()
        },
        cx,
    );
    let _a = tab(&ws, &[Some(id.clone())], cx);
    in_main_window(&ws, cx, |ws, window, cx| {
        ws.plus_opens = crate::app_settings::PlusOpens::Saved;
        ws.plus_session = Some(id);
        ws.new_area(Side::Right, window, cx);
    });
    cx.run_until_parked();
    let (areas, info) = ws.read_with(cx, |ws, _| {
        (
            ws.areas.len(),
            ws.toasts.iter().map(|t| t.text.clone()).collect::<Vec<_>>(),
        )
    });
    assert_eq!(areas, 2, "a new area was asked for; said instead: {info:?}");
}

in_child!(
    /// The area in front is where new tabs open: also "Open 2 selected" and "Open 2 in split" of the session tree.
    sessions_opened_together_go_to_the_marked_area,
    open_many_child
);

#[gpui::test]
#[ignore = "child"]
fn open_many_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 2);
    wide(&ws, cx);
    let _a = one(&ws, cx);
    let b = one(&ws, cx);
    split_off(&ws, &b, Side::Right, cx);
    assert_eq!(front(&ws, cx), 1);
    let ids: Vec<String> = ws.read_with(cx, |ws, _| {
        ws.store
            .as_ref()
            .expect("store")
            .entries()
            .iter()
            .map(|e| e.id.clone())
            .collect()
    });
    let n = |cx: &mut VisualTestContext| {
        ws.read_with(cx, |ws, _| {
            (ws.strip_range(0).len(), ws.strip_range(1).len())
        })
    };
    assert_eq!(n(cx), (2, 1));
    in_main_window(&ws, cx, |ws, window, cx| {
        ws.open_many_cold = true;
        ws.open_split_now(&ids, &[], false, false, window, cx);
    });
    cx.run_until_parked();
    let split = (n(cx), front(&ws, cx));
    to_area(&ws, 1, cx);
    in_main_window(&ws, cx, |ws, window, cx| {
        for i in (0..ws.tabs.len()).rev() {
            if matches!(ws.tabs[i], Tab::Cold(_)) {
                ws.close_now(vec![i], window, cx);
            }
        }
        ws.open_many(&ids, window, cx);
    });
    cx.run_until_parked();
    let many = (n(cx), front(&ws, cx));
    assert_eq!(
        (split, many),
        (((2, 2), 1), ((2, 3), 1)),
        "((tabs in the first area, in the marked one), marked area) after \"in split\", after \"selected\""
    );
}

in_child!(
    /// The new window for the only tab of an area can't be opened: the tab goes back where it was.
    a_window_that_fails_to_open_puts_the_tab_back,
    window_fails_child
);

#[gpui::test]
#[ignore = "child"]
fn window_fails_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let _a = one(&ws, cx);
    let b = one(&ws, cx);
    split_off(&ws, &b, Side::Right, cx);
    let i = place(&ws, &b.view, cx).0;
    super::tab_window::hooks::FAIL_NEXT_WINDOW.with(|f| f.set(true));
    in_main_window(&ws, cx, |ws, window, cx| {
        ws.move_tab_to_new_window(i, window, cx)
    });
    cx.run_until_parked();
    assert_eq!(windows(cx), 1);
    let kinds: Vec<&str> = ws.read_with(cx, |ws, _| {
        ws.tabs
            .iter()
            .map(|t| match t {
                Tab::Home => "Hosts",
                Tab::Terminal(_) => "terminal",
                _ => "other",
            })
            .collect()
    });
    // (Its area is not made again: the tab is in the area that got the space.)
    assert_eq!(kinds, ["Hosts", "terminal", "terminal"]);
}

in_child!(
    /// "+" of a tab bar pressed from the keyboard (Tab to it, then Enter) opens in that bar's area.
    plus_from_the_keyboard_opens_in_its_own_area,
    plus_key_child
);

#[gpui::test]
#[ignore = "child"]
fn plus_key_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let b = one(&ws, cx);
    split_off(&ws, &b, Side::Right, cx); // Hosts | b
    to_area(&ws, 0, cx); // Hosts has the keyboard
    let n = |cx: &mut VisualTestContext| {
        ws.read_with(cx, |ws, _| {
            (ws.strip_range(0).len(), ws.strip_range(1).len())
        })
    };
    assert_eq!(n(cx), (1, 1));
    // Shift+Tab from the start of the window reaches the second bar's controls first. Enter on each of them until one
    // opened a tab: that was a "+".
    for k in 1..12 {
        to_area(&ws, 0, cx);
        cx.update(|window, cx| {
            window.blur(cx);
            for _ in 0..k {
                window.focus_prev(cx);
            }
        });
        cx.run_until_parked();
        enter(cx);
        if n(cx) != (1, 1) {
            assert_eq!(
                (n(cx), front(&ws, cx)),
                ((1, 2), 1),
                "((tabs in the first area, in the second), marked area) after Enter on the second bar's \"+\""
            );
            return;
        }
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
    }
    panic!("no \"+\" was reached");
}

// ---------------------------------------------------------------------------------------------- 5b. more

in_child!(
    /// Files dropped from the desktop onto the Files dock of another area: the mark and the keyboard stay together.
    files_dropped_on_another_areas_dock_keep_the_mark_with_the_keyboard,
    drop_child
);

#[gpui::test]
#[ignore = "child"]
fn drop_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let a = one(&ws, cx);
    let root = std::env::temp_dir().join("myxterm-areas-files");
    std::fs::create_dir_all(&root).expect("folder");
    let b = in_main_window(&ws, cx, |ws, window, cx| {
        ws.files_auto = false;
        ws.files_open = true;
        let target = SshTarget {
            host: "files.example".into(),
            ..Default::default()
        };
        let (mut p, t) = pane_as(ws, None, Identity::Ssh(target.clone()), window, cx);
        let fc = cx.new(|_| {
            crate::file_conn::FileConn::for_test(
                "files.example",
                None,
                crate::file_conn::Conn::Ready,
                root.join("edit"),
            )
        });
        p.conn = Some(fc.clone());
        p.files = Some(cx.new(|cx| FilesPanel::new(fc, &target, cx)));
        let i = ws.push_tab(MAIN_STRIP, Tab::Terminal(TermTab::single(p, cx)));
        ws.activate(i, window, cx);
        t
    });
    cx.run_until_parked();
    split_off(&ws, &b, Side::Right, cx);
    to_area(&ws, 0, cx);
    let main = main_of(&ws, cx);
    assert!(focused_in(&a.view, main, cx));
    let r = area(1, cx);
    let dock = gpui::point(r.right() - px(120.0), r.center().y);
    let file = root.join("notes.txt");
    std::fs::write(&file, "x").expect("file");
    cx.simulate_event(gpui::FileDropEvent::Entered {
        position: dock,
        paths: gpui::ExternalPaths(vec![file].into()),
    });
    cx.run_until_parked();
    cx.simulate_event(gpui::FileDropEvent::Submit { position: dock });
    cx.run_until_parked();
    let got = (front(&ws, cx), focused_in(&a.view, main, cx));
    assert!(
        got == (0, true) || got == (1, false),
        "(marked area, the first area's terminal has the keyboard): {got:?}"
    );
}

in_child!(
    /// "The terminals get one size change per drag" of the line between areas.
    a_drag_of_the_line_is_one_window_change,
    one_resize_child
);

#[gpui::test]
#[ignore = "child"]
fn one_resize_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let a = one(&ws, cx);
    let b = tab(&ws, &[None, None], cx);
    split_off(&ws, &b[0], Side::Right, cx);
    let all = [&a, &b[0], &b[1]];
    settle(cx);
    let counts = |_: &mut VisualTestContext| all.map(|t| t.sizes.0.lock().expect("sizes").len());
    let before = counts(cx);
    let line = bounds("area-line-[]-0".into(), cx).center();
    let none = Modifiers::none();
    cx.simulate_mouse_down(line, MouseButton::Left, none);
    for k in 1..=8 {
        cx.simulate_mouse_move(
            line - gpui::point(px(30.0 * k as f32), px(0.0)),
            MouseButton::Left,
            none,
        );
        settle(cx);
    }
    let during = counts(cx);
    cx.simulate_mouse_up(
        line - gpui::point(px(240.0), px(0.0)),
        MouseButton::Left,
        none,
    );
    settle(cx);
    let after = counts(cx);
    let d = |x: [usize; 3], y: [usize; 3]| [x[0] - y[0], x[1] - y[1], x[2] - y[2]];
    assert_eq!(
        (d(during, before), d(after, during)),
        ([0, 0, 0], [1, 1, 1]),
        "(window changes while dragging, after letting go) of the three terminals"
    );
}

in_child!(
    /// The press that brings another area forward can start a selection there at once, as in a split.
    a_selection_starts_with_the_press_that_brings_the_area_forward,
    select_child
);

#[gpui::test]
#[ignore = "child"]
fn select_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let _a = one(&ws, cx);
    let b = one(&ws, cx);
    split_off(&ws, &b, Side::Right, cx);
    b.tx.send(b"\x1b[Hsome words to select here".to_vec())
        .expect("send");
    wait_for(&b.view, "select", cx);
    to_area(&ws, 0, cx);
    let r = area(1, cx);
    let from = gpui::point(r.left() + px(12.0), r.top() + px(36.0 + 23.0 + 12.0));
    drag(from, from + gpui::point(px(90.0), px(0.0)), cx);
    assert_eq!(front(&ws, cx), 1);
    assert!(b.view.read_with(cx, |v, _| v.has_selection()));
}

/// A sign-in card that asks for a password, as the broker sends it.
fn password_card() -> (
    myxterm_sshterm::Card,
    tokio::sync::oneshot::Receiver<myxterm_sshterm::Reply>,
) {
    use myxterm_ssh::{HopLabel, HostKey, Prompt, PromptKind};
    use myxterm_sshterm::{Ask, Card, RememberOffer};
    let key = HostKey::from_openssh(
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIIM8/1OxuVJfoJwfOegTJmVYKog1p11Ojnp0PmCJDhdF",
    )
    .expect("test key");
    let ask = Ask::Ssh(Box::new(Prompt {
        hop: HopLabel {
            index: 0,
            count: 1,
            host: "db1.lab.example".into(),
            port: 22,
            user: "ops".into(),
        },
        kind: PromptKind::Password,
        attempt: 1,
        host_key: key,
        host_key_status: None,
        host_key_first_use: false,
        after_partial_success: false,
    }));
    Card::for_test(ask, None, RememberOffer::None)
}

/// A pane of the built-in SSH engine whose connection never opens; its broker's queue.
fn engine_pane(
    ws: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> (Pane, tokio::sync::mpsc::Sender<myxterm_sshterm::Request>) {
    let (tx, rx) = tokio::sync::mpsc::channel(8);
    let spec = StreamSpec {
        connecting: None,
        connect: Box::new(|| {
            loop {
                std::thread::park();
            }
        }),
    };
    let target = crate::connect::parse("ops@127.0.0.1").expect("target");
    let view = TerminalView::open_engine(spec, Identity::Ssh(target), rx, false, cx).expect("view");
    (ws.wire_pane(view, None, window, cx), tx)
}

in_child!(
    /// The other area's terminal asks for a password. The user clicks that card (beside its field) and types: the
    /// password must not go to the session of the area they came from.
    a_password_typed_after_a_click_on_its_card_goes_to_no_other_session,
    card_press_child
);

#[gpui::test]
#[ignore = "child"]
fn card_press_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let a = one(&ws, cx);
    let tx = in_main_window(&ws, cx, |ws, window, cx| {
        let (pane, tx) = engine_pane(ws, window, cx);
        let i = ws.push_tab(MAIN_STRIP, Tab::Terminal(TermTab::single(pane, cx)));
        ws.activate(i, window, cx);
        ws.tab_to_new_area(i, Side::Right, window, cx);
        tx
    });
    cx.run_until_parked();
    // The user goes on in the first area; then the server of the second one asks.
    to_area(&ws, 0, cx);
    let main = main_of(&ws, cx);
    assert!(focused_in(&a.view, main, cx));
    let (card, _reply) = password_card();
    tx.try_send(myxterm_sshterm::Request::Card(card))
        .expect("queue");
    cx.run_until_parked();
    assert!(
        focused_in(&a.view, main, cx),
        "the card itself takes nothing from the first area"
    );
    let card = bounds("auth-card".into(), cx);
    let title = gpui::point(card.center().x, card.top() + px(14.0));
    click(title, cx);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(1500));
    cx.run_until_parked();
    types("hunter2", cx);
    assert_eq!(
        (front(&ws, cx), a.typed()),
        (1, String::new()),
        "(marked area, what the first area's session got)"
    );
}

in_child!(
    /// A list that was opened from a terminal in another area than the marked one gives the keyboard back to it.
    a_list_that_closes_goes_back_to_the_area_it_came_from,
    list_back_child
);

#[gpui::test]
#[ignore = "child"]
fn list_back_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let a = one(&ws, cx);
    let b = one(&ws, cx);
    split_off(&ws, &b, Side::Right, cx);
    let main = main_of(&ws, cx);
    for (v, g) in [(&b.view, 1), (&a.view, 0)] {
        to_area(&ws, 1 - g, cx);
        in_main_window(&ws, cx, |ws, window, cx| {
            window.blur(cx);
            ws.list_closed(true, Some(v), window, cx);
        });
        cx.run_until_parked();
        assert!(focused_in(v, main, cx));
        assert_eq!(front(&ws, cx), g);
    }
}

in_child!(
    /// The same inside one split tab, without tab areas.
    a_password_typed_after_a_click_on_its_card_goes_to_no_other_pane,
    card_in_split_child
);

#[gpui::test]
#[ignore = "child"]
fn card_in_split_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let a = one(&ws, cx);
    let i = place(&ws, &a.view, cx).0;
    let tx = in_main_window(&ws, cx, |ws, window, cx| {
        let (pane, tx) = engine_pane(ws, window, cx);
        ws.insert_pane(i, 1, pane, Some(Layout::Columns), cx);
        ws.focus_pane(1, window, cx);
        tx
    });
    cx.run_until_parked();
    let main = main_of(&ws, cx);
    assert!(focused_in(&a.view, main, cx));
    let (card, _reply) = password_card();
    tx.try_send(myxterm_sshterm::Request::Card(card))
        .expect("queue");
    cx.run_until_parked();
    let card = bounds("auth-card".into(), cx);
    click(gpui::point(card.center().x, card.top() + px(14.0)), cx);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(1500));
    cx.run_until_parked();
    types("hunter2", cx);
    assert_eq!(a.typed(), "", "what the other pane's session got");
}

in_child!(
    /// "A click anywhere in another area brings it to the front": also on what covers the terminal there (the find bar,
    /// a card, the line between two panes), which hides the area from the pointer.
    a_press_on_what_covers_a_terminal_brings_its_area_forward,
    covered_child
);

#[gpui::test]
#[ignore = "child"]
fn covered_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let _a = one(&ws, cx);
    let b = tab(&ws, &[None, None], cx);
    split_off(&ws, &b[0], Side::Right, cx);
    let mut got = Vec::new();
    // The find bar of the second area's terminal, beside its text field: its count, then its own background.
    cx.dispatch_action(crate::Find);
    cx.run_until_parked();
    let bar = bounds("find-bar".into(), cx);
    for (what, at) in [
        (
            "find bar",
            gpui::point(bar.right() - px(3.0), bar.center().y),
        ),
        (
            "pane line",
            gpui::point(area(1, cx).center().x, body(1, cx).y),
        ),
    ] {
        to_area(&ws, 0, cx);
        click(at, cx);
        got.push((what, front(&ws, cx)));
    }
    assert_eq!(got, [("find bar", 1), ("pane line", 1)]);
}

in_child!(
    /// BUG-075: the Files dock moves only when the user acts on that tab, never under a running program. A tab that closes
    /// in one area is no act on what another area shows.
    closing_a_tab_elsewhere_leaves_the_files_dock_alone,
    dock_child
);

#[gpui::test]
#[ignore = "child"]
fn dock_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let _a = one(&ws, cx);
    let a2 = one(&ws, cx);
    let root = std::env::temp_dir().join("myxterm-areas-dock");
    let target = SshTarget {
        host: "files.example".into(),
        ..Default::default()
    };
    let t = target.clone();
    let b = in_main_window(&ws, cx, |ws, window, cx| {
        ws.files_auto = false;
        let (p, term) = pane_as(ws, None, Identity::Ssh(t), window, cx);
        let i = ws.push_tab(MAIN_STRIP, Tab::Terminal(TermTab::single(p, cx)));
        ws.activate(i, window, cx);
        term
    });
    cx.run_until_parked();
    split_off(&ws, &b, Side::Right, cx); // a a2 | b
    // SFTP answers after the tab opened without the column (a server's first connection): nothing moves, "Files ready".
    let i = place(&ws, &b.view, cx).0;
    in_main_window(&ws, cx, |ws, _, cx| {
        ws.files_auto = true;
        let fc = cx.new(|_| {
            crate::file_conn::FileConn::for_test(
                "files.example",
                None,
                crate::file_conn::Conn::Ready,
                root.join("edit"),
            )
        });
        if let Some(Tab::Terminal(t)) = ws.tabs.get_mut(i) {
            t.panes[0].conn = Some(fc.clone());
            t.panes[0].files = Some(cx.new(|cx| FilesPanel::new(fc, &target, cx)));
        }
        cx.notify();
    });
    cx.run_until_parked();
    to_area(&ws, 0, cx);
    b.tx.send(b"ready".to_vec()).expect("send");
    wait_for(&b.view, "ready", cx);
    std::thread::sleep(std::time::Duration::from_millis(100));
    let look = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(100));
        let dock = ws.read_with(cx, |ws, cx| ws.dock_visible(1, cx));
        (dock, b.view.read_with(cx, |v, _| v.grid_size().0))
    };
    let before = look(cx);
    assert!(!before.0, "the tab opened without the column");
    // The user closes a tab in the first area.
    let i = place(&ws, &a2.view, cx).0;
    in_main_window(&ws, cx, |ws, window, cx| ws.close_now(vec![i], window, cx));
    let after = look(cx);
    assert_eq!(
        after, before,
        "(Files dock open, columns of the terminal) in the other area"
    );
}

/// A pane whose session has files, opened without their column; SFTP answers later.
fn files_pane(
    ws: &mut Workspace,
    host: &str,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> (Pane, Term) {
    let target = SshTarget {
        host: host.into(),
        ..Default::default()
    };
    let (mut p, term) = pane_as(ws, None, Identity::Ssh(target.clone()), window, cx);
    let edit = std::env::temp_dir()
        .join("myxterm-areas-column")
        .join("edit");
    let ready = crate::file_conn::Conn::Ready;
    let fc = cx.new(|_| crate::file_conn::FileConn::for_test(host, None, ready, edit));
    p.conn = Some(fc.clone());
    p.files = Some(cx.new(|cx| FilesPanel::new(fc, &target, cx)));
    (p, term)
}

in_child!(
    /// The press that brings an area, or a pane of a split, to the front can open its Files column under the pointer. The
    /// second press of a double click isn't for what is there now.
    a_double_click_that_opens_the_files_column_is_for_nothing,
    column_child
);

#[gpui::test]
#[ignore = "child"]
fn column_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let _a = one(&ws, cx);
    let (b, c) = in_main_window(&ws, cx, |ws, window, cx| {
        ws.files_auto = true;
        let (p, b) = files_pane(ws, "files.example", window, cx);
        let i = ws.push_tab(MAIN_STRIP, Tab::Terminal(TermTab::single(p, cx)));
        // Nobody has come to it since SFTP answered.
        ws.tab_to_new_area(i, Side::Right, window, cx);
        let (plain, _) = pane(ws, None, window, cx);
        let (p, c) = files_pane(ws, "more.example", window, cx);
        let uid = next_tab_uid(cx);
        let tab = TermTab::new(uid, vec![plain, p], 0, Layout::Columns);
        let i = ws.push_tab(MAIN_STRIP, Tab::Terminal(tab));
        ws.activate(i, window, cx);
        (b, c)
    });
    cx.run_until_parked();
    let (tab_b, _) = place(&ws, &b.view, cx);
    let (tab_c, _) = place(&ws, &c.view, cx);
    in_main_window(&ws, cx, |ws, _, _| {
        for i in [tab_b, tab_c] {
            if let Some(Tab::Terminal(t)) = ws.tabs.get_mut(i) {
                t.panes.iter_mut().for_each(|p| p.auto_dock = false);
            }
        }
    });
    let look = |s: usize, cx: &mut VisualTestContext| {
        ws.read_with(cx, |ws, cx| (ws.dock_visible(s, cx), ws.clicked_arrow))
    };
    let down = |at: Point<Pixels>, cx: &mut VisualTestContext| {
        cx.simulate_mouse_move(at, None, Modifiers::none());
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
    };
    // The second pane of the split, in the area that has the keyboard.
    assert_eq!(look(0, cx), (false, false));
    let g = area(0, cx);
    let at = gpui::point(g.right() - px(40.0), g.center().y);
    down(at, cx);
    assert_eq!(look(0, cx), (true, true), "a pane of a split");
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    // The other area.
    click(body(0, cx), cx);
    assert_eq!(look(1, cx), (false, false));
    let at = body(1, cx);
    down(at, cx);
    assert_eq!(look(1, cx), (true, true), "another area");
}

in_child!(
    /// TERM-129 acceptance 4: the line between areas "never leaves an area too small to use". At its smallest an area
    /// still shows its bar's buttons: with more tabs than fit, "N open" is the mouse's only way to the others.
    an_area_at_its_smallest_still_shows_its_buttons,
    smallest_child
);

#[gpui::test]
#[ignore = "child"]
fn smallest_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let _a = one(&ws, cx);
    let b = one(&ws, cx);
    split_off(&ws, &b, Side::Right, cx);
    for _ in 0..2 {
        let c1 = one(&ws, cx);
        let i = place(&ws, &c1.view, cx).0;
        in_main_window(&ws, cx, |ws, window, cx| {
            ws.tab_to_area(i, 1, Onto::End, window, cx)
        });
    }
    let line = bounds("area-line-[]-0".into(), cx).center();
    drag(line, gpui::point(px(1799.0), line.y), cx);
    let (g, plus) = (area(1, cx), bounds("new-tab-1".into(), cx));
    assert!(
        plus.right() <= g.right(),
        "\"+\" ends at {:?}, the area at {:?} (it is {:?} wide)",
        plus.right(),
        g.right(),
        g.size.width
    );
}

#[cfg(feature = "agents")]
in_child!(
    /// Step-3d-2 review S5: "leaving the page closes [the Add grant sheet], so nothing typed can reach a tab behind its
    /// scrim". Going to another tab area from there (the palette) leaves the page, too.
    the_add_grant_sheet_closes_when_another_area_comes_forward,
    grant_sheet_child
);

#[cfg(feature = "agents")]
#[gpui::test]
#[ignore = "child"]
fn grant_sheet_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let b = one(&ws, cx);
    split_off(&ws, &b, Side::Right, cx);
    if crate::agents_ui::Unavailable::here(false).is_some() {
        return;
    }
    in_main_window(&ws, cx, |ws, _, cx| {
        ws.agents_enabled = true;
        ws.agents_switch_changed(cx);
    });
    for _ in 0..300 {
        cx.run_until_parked();
        if ws.read_with(cx, |ws, _| ws.agents_page_live()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    in_main_window(&ws, cx, |ws, window, cx| {
        ws.agents_review_close(window, cx);
        ws.open_agents_page(window, cx);
        ws.agents_open_draft(window, cx);
    });
    cx.run_until_parked();
    assert!(
        ws.read_with(cx, |ws, _| ws.agents.page.draft.is_some()),
        "the sheet is open"
    );
    // The palette's "Next tab area".
    in_main_window(&ws, cx, |ws, window, cx| ws.step_area(false, window, cx));
    cx.run_until_parked();
    let sheet = ws.read_with(cx, |ws, _| ws.agents.page.draft.is_some());
    types("x", cx);
    assert_eq!(
        (sheet, b.typed()),
        (false, "x".to_string()),
        "(the sheet still covers the window, what the terminal behind it got)"
    );
}

// ---------------------------------------------------------------------------------------------- 6. random walk

in_child!(
    /// Anything in any order: the lists stay sound, one area is marked, and typing goes to what it shows.
    a_random_walk_keeps_everything_sound,
    walk_child
);

#[gpui::test]
#[ignore = "child"]
fn walk_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let seeds = std::env::var("MYXTERM_WALK_SEEDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1u64);
    let steps = std::env::var("MYXTERM_WALK_STEPS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(100usize);
    let mut terms: Vec<Term> = Vec::new();
    for seed in 1..=seeds {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut roll = move |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 20) as usize % n.max(1)
        };
        let mut log = Vec::new();
        for step in 0..steps {
            let open_tabs = ws.read_with(cx, |ws, _| ws.tabs.len());
            let main_n = ws.read_with(cx, |ws, _| {
                ws.main_strips()
                    .map(|s| ws.strip_range(s).len())
                    .sum::<usize>()
            });
            let i = roll(main_n);
            let sides = [Side::Right, Side::Left, Side::Above, Side::Below];
            let what = roll(22);
            log.push(format!("{step}: op {what} tab {i} of {main_n}/{open_tabs}"));
            match what {
                0 | 1 if open_tabs < 14 => {
                    let n = 1 + roll(2);
                    let sessions = vec![None; n];
                    // In the area in front, as every new terminal.
                    let made = in_main_window(&ws, cx, |ws, window, cx| {
                        let mut out = Vec::new();
                        let mut panes = Vec::new();
                        for s in &sessions {
                            let id = Identity::Local { shell: "sh".into() };
                            let (p, t) = pane_as(ws, s.clone(), id, window, cx);
                            panes.push(p);
                            out.push(t);
                        }
                        let uid = next_tab_uid(cx);
                        let at = ws.push_tab(
                            ws.strip_in(window),
                            Tab::Terminal(TermTab::new(uid, panes, 0, Layout::Columns)),
                        );
                        ws.activate(at, window, cx);
                        out
                    });
                    terms.extend(made);
                }
                2 | 3 => {
                    let side = sides[roll(4)];
                    in_main_window(&ws, cx, |ws, window, cx| {
                        ws.tab_to_new_area(i, side, window, cx)
                    });
                }
                4 | 5 => {
                    let ids = ws.read_with(cx, |ws, _| ws.areas.ids());
                    let g = ids[roll(ids.len())];
                    let at = (roll(2) == 0).then(|| roll(open_tabs));
                    in_main_window(&ws, cx, |ws, window, cx| {
                        let s = ws.strip_of_area(g).expect("strip");
                        let r = ws.strip_range(s);
                        // As the drop handlers call it: onto a tab of that strip (never Hosts), or its end.
                        let at = at
                            .filter(|_| r.len() > 1)
                            .map_or(Onto::End, |at| Onto::Tab(1 + at % (r.len() - 1)));
                        ws.tab_to_area(i, g, at, window, cx)
                    });
                }
                6 => in_main_window(&ws, cx, |ws, window, cx| {
                    let next = ws.strip_step(ws.strip_in(window), 1);
                    ws.activate(next, window, cx)
                }),
                7 => in_main_window(&ws, cx, |ws, window, cx| ws.activate(i, window, cx)),
                8 => in_main_window(&ws, cx, |ws, window, cx| ws.step_area(false, window, cx)),
                9 => in_main_window(&ws, cx, |ws, window, cx| {
                    if !matches!(ws.tabs[i], Tab::Home) {
                        ws.close_now(vec![i], window, cx)
                    }
                }),
                10 => in_main_window(&ws, cx, |ws, window, cx| {
                    if matches!(ws.tabs[i], Tab::Terminal(_)) {
                        ws.move_tab_to_new_window(i, window, cx)
                    }
                }),
                11 => {
                    // A detached window's tab comes back.
                    let w = ws.read_with(cx, |ws, _| {
                        let s = ws.main_strips().end;
                        ws.strips
                            .get(s)
                            .and_then(|x| x.handle)
                            .map(|h| (h, ws.strip_range(s).start))
                    });
                    if let Some((h, at)) = w {
                        cx.cx.update(|app| {
                            let _ = h.update(app, |_, window, app| {
                                ws.update(app, |ws, cx| ws.move_tab_to_main(at, window, cx))
                            });
                        });
                    }
                }
                12 => {
                    let axis = [Axis::Cols, Axis::Rows][roll(2)];
                    in_main_window(&ws, cx, |ws, window, cx| ws.arrange_areas(axis, window, cx));
                }
                13 => {
                    let left = roll(2) == 0;
                    in_main_window(&ws, cx, |ws, _, cx| ws.move_tab_step(i, left, cx));
                }
                14 => in_main_window(&ws, cx, |ws, window, cx| ws.pane_to_new_tab(i, window, cx)),
                15 => {
                    let nth = roll(4);
                    in_main_window(&ws, cx, |ws, window, cx| {
                        let key = ws.tabs[i].key();
                        let to = ws.join_targets(key, cx);
                        if let Some((dst, _, Ok(()))) = to.get(nth) {
                            ws.join_tab_into(key, *dst, window, cx)
                        }
                    });
                }
                16 => {
                    // The smallest window up to a large one.
                    let (w, h) = (
                        [480.0, 700.0, 1100.0, 1800.0][roll(4)],
                        [300.0, 600.0, 1000.0][roll(3)],
                    );
                    log.push(format!("{step}: window {w} x {h}"));
                    cx.simulate_resize(gpui::size(px(w), px(h)));
                }
                17 => cx.dispatch_action(OpenSettings),
                18 => in_main_window(&ws, cx, |ws, window, cx| {
                    let s = ws.strip_in(window);
                    if s != MAIN_STRIP {
                        let r = ws.strip_range(s);
                        ws.close_now(r.collect(), window, cx)
                    }
                }),
                19 => in_main_window(&ws, cx, |ws, window, cx| {
                    let pane =
                        myxterm_sessions::workspaces::SavedPane::session("gone", "web-01", None);
                    let saved = myxterm_sessions::workspaces::SavedTab {
                        panes: vec![pane],
                        ..Default::default()
                    };
                    if ws.tabs.len() < 14 {
                        let t = ws.new_cold(saved, cx);
                        let i = ws.push_tab(ws.front_strip(), Tab::Cold(t));
                        ws.activate(i, window, cx);
                    }
                }),
                20 | 21 => {
                    // A tab dragged with the mouse: onto another tab, or onto the free end or the "+" of a bar.
                    ws.update(cx, |ws, cx| {
                        ws.toasts.clear();
                        cx.notify();
                    });
                    cx.run_until_parked();
                    let pill = |i: usize, cx: &mut VisualTestContext| {
                        let id: &'static str = Box::leak(format!("tab-pill-{i}").into_boxed_str());
                        cx.debug_bounds(id)
                    };
                    let ids = ws.read_with(cx, |ws, _| ws.areas.ids());
                    let onto = roll(main_n);
                    let to = if roll(2) == 0 {
                        pill(onto, cx).map(|b| b.center())
                    } else if ids.len() > 1 {
                        let b = area(ids[roll(ids.len())], cx);
                        Some(gpui::point(b.right() - px(10.0), b.top() + px(18.0)))
                    } else {
                        None
                    };
                    if let (Some(from), Some(to)) = (pill(i, cx), to) {
                        log.push(format!("{step}: drag tab {i} to {to:?}"));
                        drag(from.center(), to, cx);
                        // A pill pressed and not clicked keeps the keyboard, with one tab bar too: not this walk's topic.
                        in_main_window(&ws, cx, |ws, window, cx| ws.refocus_active(window, cx));
                    }
                }
                _ => {}
            }
            cx.run_until_parked();
            check(&ws, &terms, &log, cx);
            if roll(4) == 0 {
                // Press somewhere in a random area.
                let ids = ws.read_with(cx, |ws, _| ws.areas.ids());
                if ids.len() > 1 {
                    let g = ids[roll(ids.len())];
                    let b = area(g, cx);
                    // The grid of a tab with one terminal (pages, cards and the strips of small panes have buttons).
                    let terminal = ws.read_with(cx, |ws, _| {
                        let s = ws.strip_of_area(g).expect("strip");
                        matches!(&ws.tabs[ws.active_of(s)], Tab::Terminal(t) if t.panes.len() == 1)
                    });
                    if terminal && b.size.height > px(140.0) && b.size.width > px(60.0) {
                        // Away from the lines between its panes and from the toasts at the window's corner.
                        ws.update(cx, |ws, cx| {
                            ws.toasts.clear();
                            cx.notify();
                        });
                        cx.run_until_parked();
                        let at = gpui::point(
                            b.left() + b.size.width * [0.2, 0.8][roll(2)],
                            b.top() + px(36.0) + (b.size.height - px(36.0)) * [0.4, 0.85][roll(2)],
                        );
                        let before = front(&ws, cx);
                        log.push(format!(
                            "{step}: click in area {g} (front {before}) at {at:?}, the area {b:?}"
                        ));
                        click(at, cx);
                        let tail = &log[log.len().saturating_sub(12)..];
                        assert_eq!(front(&ws, cx), g, "{tail:#?}");
                        // The pane under the press has the keyboard now, and its tab knows.
                        check(&ws, &terms, &log, cx);
                    }
                }
            }
        }
    }
}

fn check(ws: &Entity<Workspace>, terms: &[Term], log: &[String], cx: &mut VisualTestContext) {
    let tail = &log[log.len().saturating_sub(12)..];
    ws.read_with(cx, |ws, _| {
        let sum: usize = (0..ws.strips.len()).map(|s| ws.strip_range(s).len()).sum();
        assert_eq!(sum, ws.tabs.len(), "{tail:#?}");
        assert!(matches!(ws.tabs[0], Tab::Home), "Hosts is first {tail:#?}");
        let ids = ws.areas.ids();
        assert_eq!(ids.len(), ws.main_strips().len(), "{tail:#?}");
        for g in &ids {
            let s = ws.strip_of_area(*g).expect("a strip per area");
            assert!(!ws.strip_range(s).is_empty(), "area {g} is empty {tail:#?}");
        }
        for s in ws.main_strips().end..ws.strips.len() {
            assert!(
                ws.is_detached(s) && !ws.strip_range(s).is_empty(),
                "{tail:#?}"
            );
        }
        for s in 1..ws.strips.len() {
            for i in ws.strip_range(s) {
                assert!(
                    matches!(ws.tabs[i], Tab::Terminal(_) | Tab::Cold(_)),
                    "only terminals leave the first area {tail:#?}"
                );
            }
        }
        assert!(ids.contains(&ws.areas.front()), "{tail:#?}");
    });
    // What is typed in the main window goes to the focused pane of the marked area's tab, and nowhere else.
    for t in terms {
        t.clear();
    }
    let want = ws.read_with(cx, |ws, _| match &ws.tabs[ws.active_of(ws.front_strip())] {
        Tab::Terminal(t) => Some(t.pane().view.clone()),
        _ => None,
    });
    let main = main_of(ws, cx);
    let root = cx
        .cx
        .update(|app| main.update(app, |_, w, app| ws.read(app).focus.is_focused(w)))
        .expect("main");
    let any = cx
        .cx
        .update(|app| main.update(app, |_, w, app| w.focused(app).is_some()))
        .expect("main");
    cx.simulate_input("k");
    for _ in 0..200 {
        cx.run_until_parked();
        if want.is_none() || terms.iter().any(|t| !t.typed().is_empty()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let got: Vec<_> = terms.iter().filter(|t| !t.typed().is_empty()).collect();
    match want {
        Some(v) => {
            let exited = v.read_with(cx, |v, _| v.exited());
            assert_eq!(
                got.len(),
                1,
                "one terminal got the key; before it: focus on the window's root {root}, on anything {any}; exited {exited} {tail:#?}"
            );
            assert!(got[0].view == v, "the marked one did {tail:#?}");
        }
        None => assert!(got.is_empty(), "{tail:#?}"),
    }
}

#[path = "tab_area_around_tests.rs"]
mod around;
