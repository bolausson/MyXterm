//! The handles of the session list and of the Files panel (SESS-136): by mouse, in every place they are drawn.

use super::*;
use crate::held_key::HeldKeys;

macro_rules! child {
    ($(#[$doc:meta])* $name:ident, $child:ident) => {
        $(#[$doc])*
        #[test]
        fn $name() {
            in_profile(concat!("workspace::tab_group_tests::around::side_handles::", stringify!($child)));
        }
    };
}

const LIST: &str = "side-handle-sessions";

fn files(g: u64) -> String {
    format!("side-handle-files-{g}")
}

fn arrow(of: &str) -> String {
    match of.strip_prefix("side-handle-files-") {
        Some(g) => format!("side-handle-files-arrow-{g}"),
        None => format!("{of}-arrow"),
    }
}

fn shown(id: &str, cx: &mut VisualTestContext) -> bool {
    cx.run_until_parked();
    let id: &'static str = Box::leak(id.to_string().into_boxed_str());
    cx.debug_bounds(id).is_some()
}

/// A window of 1800 x 900 in which nothing opens the Files panel by itself.
fn start(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(crate::bindings);
    cx.update(crate::text_input::bind_keys);
    let (ws, cx) = open(cx, 3);
    wide(&ws, cx);
    ws.update(cx, |ws, cx| {
        ws.upd_timer = None;
        ws.toasts.clear();
        (ws.sidebar_open, ws.files_auto, ws.files_open) = (true, false, false);
        cx.notify();
    });
    cx.run_until_parked();
    (ws, cx)
}

/// (the list is open, its width, the first Files dock is open, the Files panel's width)
type State = (bool, Option<f32>, bool, Option<f32>);

fn state(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> State {
    cx.run_until_parked();
    ws.read_with(cx, |ws, cx| {
        let dock = ws.dock_visible(MAIN_STRIP, cx);
        (ws.sidebar_open, ws.sidebar_width, dock, ws.files_width)
    })
}

fn at(x: f32, y: f32) -> Point<Pixels> {
    gpui::point(px(x), px(y))
}

/// Takes the strip above its arrow to `x`; `see` looks before the button comes up.
fn take(id: &str, x: f32, cx: &mut VisualTestContext, see: impl FnOnce(&mut VisualTestContext)) {
    let b = bounds(id.into(), cx);
    take_from(gpui::point(b.center().x, b.top() + px(200.0)), x, cx, see)
}

/// The same with the arrow: all that can be taken of a closed panel.
fn take_arrow(
    id: &str,
    x: f32,
    cx: &mut VisualTestContext,
    see: impl FnOnce(&mut VisualTestContext),
) {
    take_from(bounds(arrow(id), cx).center(), x, cx, see)
}

fn take_from(
    from: Point<Pixels>,
    x: f32,
    cx: &mut VisualTestContext,
    see: impl FnOnce(&mut VisualTestContext),
) {
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    for k in 1..=5 {
        let to = f32::from(from.x) + (x - f32::from(from.x)) * k as f32 / 5.0;
        cx.simulate_mouse_move(
            at(to, f32::from(from.y)),
            MouseButton::Left,
            Modifiers::none(),
        );
        cx.run_until_parked();
    }
    see(cx);
    cx.simulate_mouse_up(
        at(x, f32::from(from.y)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.run_until_parked();
    HeldKeys::hands_off(cx);
}

fn press_arrow(id: &str, cx: &mut VisualTestContext) {
    let b = bounds(arrow(id), cx).center();
    click(b, cx);
}

fn near(a: Option<f32>, b: f32) -> bool {
    a.is_some_and(|a| (a - b).abs() <= 1.0)
}

child!(
    /// The list's handle: drag, all the way to the edge, arrow, and the next start, on the left and on the right.
    the_session_list_is_dragged_closed_and_opened,
    list_child
);

#[gpui::test]
#[ignore = "child"]
fn list_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let t = ssh_tab(&ws, "lab-a", cx);
    for right in [false, true] {
        ws.update(cx, |ws, cx| {
            (ws.sidebar_right, ws.sidebar_width) = (right, None);
            cx.notify();
        });
        // `w` px from the edge where the list is.
        let x = |w: f32| if right { 1800.0 - w } else { w };
        assert!(shown(LIST, cx) && shown("session-tree", cx));
        take(LIST, x(404.0), cx, |_| {});
        assert!(near(state(&ws, cx).1, 400.0), "{:?}", state(&ws, cx));
        let saved = crate::app_settings::load().0;
        assert_eq!(
            (saved.sidebar_width, saved.sidebar_hidden),
            (Some(400), false)
        );
        // The least is kept until half of it...
        take(LIST, x(110.0), cx, |cx| assert!(shown("session-tree", cx)));
        assert!(state(&ws, cx).0 && near(state(&ws, cx).1, 180.0));
        take(LIST, x(404.0), cx, |_| {});
        // ...then it is gone, which shows before the button comes up; back again before that, it is there again.
        take(LIST, x(300.0), cx, |_| {});
        let b = bounds(LIST.into(), cx);
        let from = gpui::point(b.center().x, px(300.0));
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        for (w, there) in [(200.0, true), (20.0, false), (240.0, true), (2.0, false)] {
            cx.simulate_mouse_move(at(x(w), 300.0), MouseButton::Left, Modifiers::none());
            assert_eq!(shown("session-tree", cx), there, "{w}");
            assert!(state(&ws, cx).0, "nothing holds yet");
        }
        cx.simulate_mouse_up(at(x(2.0), 300.0), MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        assert!(!state(&ws, cx).0 && near(state(&ws, cx).1, 296.0));
        assert!(crate::app_settings::load().0.sidebar_hidden, "saved");
        // Only the strip is left, at the edge.
        let b = bounds(LIST.into(), cx);
        let edge = if right { b.right() } else { b.left() };
        assert_eq!((f32::from(edge), b.size.width), (x(0.0), px(8.0)));
        // The arrow opens it at its last width, and closes it.
        HeldKeys::hands_off(cx);
        press_arrow(LIST, cx);
        assert!(state(&ws, cx).0 && near(state(&ws, cx).1, 296.0));
        press_arrow(LIST, cx);
        assert!(!state(&ws, cx).0);
        // By the arrow of the closed one.
        take_arrow(LIST, x(60.0), cx, |cx| assert!(!shown("session-tree", cx)));
        assert!(
            !state(&ws, cx).0 && near(state(&ws, cx).1, 296.0),
            "too little"
        );
        take_arrow(LIST, x(354.0), cx, |cx| assert!(shown("session-tree", cx)));
        assert!(state(&ws, cx).0 && near(state(&ws, cx).1, 350.0));
        // A double click on the strip: the usual width.
        let b = bounds(LIST.into(), cx);
        for click_count in [1, 2] {
            cx.simulate_event(MouseDownEvent {
                position: gpui::point(b.center().x, b.top() + px(100.0)),
                button: MouseButton::Left,
                click_count,
                ..Default::default()
            });
            cx.simulate_mouse_up(b.center(), MouseButton::Left, Modifiers::none());
        }
        assert_eq!(state(&ws, cx).1, None);
        // All of it by mouse, and the terminal has the keyboard.
        t.clear();
        types("k", cx);
        HeldKeys::hands_off(cx);
        assert_eq!(t.typed(), "k", "right: {right}");
    }
}

child!(
    /// The Files panel's handle: the same, and the width is there at the next start.
    the_files_panel_is_dragged_closed_and_opened,
    files_child
);

#[gpui::test]
#[ignore = "child"]
fn files_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    assert!(!shown(&files(0), cx), "the Hosts page has no Files panel");
    let local = one(&ws, cx);
    assert!(!shown(&files(0), cx), "nor has a session without SSH");
    let t = ssh_tab(&ws, "lab-a", cx);
    let h = files(0);
    let b = bounds(h.clone(), cx);
    assert_eq!((b.right(), b.size.width), (px(1800.0), px(8.0)));
    press_arrow(&h, cx);
    assert_eq!(state(&ws, cx), (true, None, true, None));
    let dock = bounds("files-dock-0".into(), cx);
    assert_eq!((dock.size.width, dock.right()), (px(380.0), px(1800.0)));
    take(&h, 1800.0 - 504.0, cx, |_| {});
    assert!(near(state(&ws, cx).3, 500.0));
    assert_eq!(crate::app_settings::load().0.files_width, Some(500));
    // As wide as it gets: 60 % of the window beside the list.
    take(&h, 300.0, cx, |_| {});
    let most = (1800.0 - 268.0) * 0.6;
    assert!(near(state(&ws, cx).3, most), "{:?}", state(&ws, cx));
    take(&h, 1800.0 - 504.0, cx, |_| {});
    take(&h, 1795.0, cx, |cx| assert!(!shown("files-dock-0", cx)));
    let closed = state(&ws, cx);
    assert!(!closed.2 && near(closed.3, 500.0), "{closed:?}");
    press_arrow(&h, cx);
    assert_eq!(bounds("files-dock-0".into(), cx).size.width, px(500.0));
    t.clear();
    types("k", cx);
    HeldKeys::hands_off(cx);
    assert_eq!((t.typed(), local.typed()), ("k".into(), String::new()));
    // The palette's steps. A hidden one is shown first.
    cx.dispatch_action(crate::NarrowFiles);
    assert!(near(state(&ws, cx).3, 460.0));
    press_arrow(&h, cx);
    cx.dispatch_action(crate::WidenFiles);
    assert!(state(&ws, cx).2 && near(state(&ws, cx).3, 500.0));
    // The next start.
    let next = cx.update(|_, app| {
        app.open_window(gpui::WindowOptions::default(), |window, cx| {
            cx.new(|cx| Workspace::new(window, cx))
        })
        .expect("a second one")
    });
    cx.run_until_parked();
    let w = cx.update(|_, app| next.update(app, |ws, _, _| ws.files_width).expect("open"));
    assert_eq!(w, Some(500.0));
}

child!(
    /// A press on the arrow is the user's own act: it moves the panel while a pane signs in, as the shortcut does, and
    /// is this tab's own choice when the panel opens by itself. A double click closes it once.
    the_arrow_does_what_the_shortcut_does,
    act_child
);

#[gpui::test]
#[ignore = "child"]
fn act_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let t = ssh_tab(&ws, "lab-a", cx);
    ws.update(cx, |ws, _| ws.files_auto = true);
    let i = place(&ws, &t.view, cx).0;
    let choice = |cx: &mut VisualTestContext| {
        ws.read_with(cx, |ws, _| match &ws.tabs[i] {
            Tab::Terminal(t) => (t.pane().dock, t.held_dock, ws.files_hidden),
            _ => unreachable!(),
        })
    };
    let mut got = Vec::new();
    for by_arrow in [true, false] {
        for held in [Some(true), Some(false), None] {
            ws.update(cx, |ws, cx| {
                if let Some(Tab::Terminal(t)) = ws.tabs.get_mut(i) {
                    (t.pane_mut().dock, t.held_dock) = (None, held);
                }
                ws.files_hidden = false;
                cx.notify();
            });
            if by_arrow {
                press_arrow(&files(0), cx);
            } else {
                cx.dispatch_action(crate::ToggleFiles);
            }
            HeldKeys::hands_off(cx);
            got.push((state(&ws, cx).2, choice(cx)));
        }
    }
    assert_eq!(got[..3], got[3..], "(arrow, shortcut)");
    assert_eq!((got[0].0, got[1].0, got[2].0), (false, true, true));

    // Open; two quick presses at the same place.
    assert!(state(&ws, cx).2);
    let p = bounds(arrow(&files(0)), cx).center();
    for n in [1, 2] {
        cx.simulate_event(MouseDownEvent {
            position: p,
            button: MouseButton::Left,
            click_count: n,
            ..Default::default()
        });
        cx.simulate_event(gpui::MouseUpEvent {
            position: p,
            button: MouseButton::Left,
            click_count: n,
            ..Default::default()
        });
        cx.run_until_parked();
    }
    assert!(!state(&ws, cx).2);
    t.clear();
    types("k", cx);
    assert_eq!(t.typed(), "k", "the second press went nowhere");
}

child!(
    /// Two tab groups: each has the handle of its own dock. The mouse on it leaves the other group in front, with the
    /// keyboard. A drag tells each terminal its new size once.
    each_tab_group_has_a_handle_of_its_own,
    groups_child
);

#[gpui::test]
#[ignore = "child"]
fn groups_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let a = ssh_tab(&ws, "lab-a", cx);
    let b = ssh_tab(&ws, "lab-b", cx);
    split_off(&ws, &b, Side::Right, cx);
    ws.update(cx, |ws, cx| {
        ws.files_auto = true;
        cx.notify();
    });
    let docks = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        ws.read_with(cx, |ws, cx| [0, 1].map(|s| ws.dock_visible(s, cx)))
    };
    assert_eq!((docks(cx), front(&ws, cx)), ([false, false], 1));
    press_arrow(&files(0), cx);
    assert_eq!((docks(cx), front(&ws, cx)), ([true, false], 1));
    let (g, d) = (group(0, cx), bounds("files-dock-0".into(), cx));
    assert!(d.right() <= g.right() && d.left() > g.left());
    assert!(shown(&files(1), cx) && !shown("files-dock-1", cx));
    settle(cx);
    let told = |t: &Term| t.sizes.0.lock().expect("sizes").len();
    let before = (told(&a), told(&b));
    let right = f32::from(g.right());
    take(&files(0), right - 304.0, cx, |_| {
        assert_eq!((told(&a), told(&b)), before, "nothing while it moves");
    });
    settle(cx);
    assert_eq!((told(&a), told(&b)), (before.0 + 1, before.1));
    assert!(near(state(&ws, cx).3, 300.0));
    take(&files(0), right - 5.0, cx, |_| {});
    assert_eq!((docks(cx), front(&ws, cx)), ([false, false], 1));
    a.clear();
    b.clear();
    types("k", cx);
    assert_eq!((a.typed(), b.typed()), (String::new(), "k".into()));
}

child!(
    /// A window of its own has the handle of its Files panel, and none of the session list.
    a_window_of_its_own_has_the_files_handle,
    detached_child
);

#[gpui::test]
#[ignore = "child"]
fn detached_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let a = ssh_tab(&ws, "lab-a", cx);
    let i = place(&ws, &a.view, cx).0;
    in_main_window(&ws, cx, |ws, window, cx| {
        ws.move_tab_to_new_window(i, window, cx)
    });
    cx.run_until_parked();
    let handle = ws.read_with(cx, |ws, _| ws.strips.last().and_then(|s| s.handle));
    let mut there = VisualTestContext::from_window(handle.expect("a window"), cx);
    let cx = &mut there;
    cx.simulate_resize(gpui::size(px(1200.0), px(700.0)));
    assert!(shown(&files(0), cx) && !shown(LIST, cx));
    press_arrow(&files(0), cx);
    let dock = bounds("files-dock-1".into(), cx);
    assert_eq!((dock.size.width, dock.right()), (px(380.0), px(1200.0)));
    take(&files(0), 1200.0 - 604.0, cx, |_| {});
    assert_eq!(bounds("files-dock-1".into(), cx).size.width, px(600.0));
    assert!(!state(&ws, cx).2 || ws.read_with(cx, |ws, _| ws.files_open));
    take(&files(0), 1199.0, cx, |_| {});
    assert!(!shown("files-dock-1", cx) && shown(&files(0), cx));
    a.clear();
    types("k", cx);
    assert_eq!(a.typed(), "k");
}

child!(
    /// What the pages are told of their width is what they have, and what is drawn beside the list keeps clear of its
    /// handle.
    widths_count_the_handles,
    widths_child
);

#[gpui::test]
#[ignore = "child"]
fn widths_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let t = ssh_tab(&ws, "lab-a", cx);
    for (list, right, dock) in [
        (true, false, true),
        (false, false, true),
        (true, true, false),
        (false, true, false),
    ] {
        ws.update(cx, |ws, cx| {
            (ws.sidebar_open, ws.sidebar_right, ws.files_open) = (list, right, dock);
            cx.notify();
        });
        cx.run_until_parked();
        let pane = t.view.read_with(cx, |v, _| v.test_bounds()).expect("drawn");
        let (main, room) = ws.update_in(cx, |ws, window, cx| {
            (ws.main_width(window, cx), ws.toast_room(window))
        });
        // A closed one takes nothing.
        let of = 1800.0 - if list { 268.0 } else { 0.0 } - if dock { 388.0 } else { 0.0 };
        assert_eq!(main, of, "{list} {right} {dock}");
        assert!(f32::from(pane.size.width) <= main && f32::from(pane.size.width) > main - 40.0);
        let beside = match (right, list) {
            (false, _) => 0.0,
            (true, true) => 268.0,
            (true, false) => 0.0,
        };
        assert_eq!(room, beside);
    }
}

child!(
    /// Nothing is drawn while nobody touches the handles, open or closed.
    an_idle_handle_draws_nothing,
    idle_child
);

#[gpui::test]
#[ignore = "child"]
fn idle_child(cx: &mut TestAppContext) {
    use crate::workspace::tab_window::hooks::renders;
    let (ws, cx) = start(cx);
    let _t = ssh_tab(&ws, "lab-a", cx);
    let main = ws.read_with(cx, |ws, _| ws.main).window_id();
    for _ in 0..2 {
        press_arrow(LIST, cx);
        press_arrow(&files(0), cx);
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(20));
        settle(cx);
        let before = renders(main);
        assert!(before > 0);
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(20));
        settle(cx);
        assert_eq!(renders(main), before);
    }
}

child!(
    /// The panel that closes, by its handle or by the shortcut, has the keyboard: the terminal gets it.
    the_keyboard_leaves_a_panel_that_closes,
    focus_child
);

#[gpui::test]
#[ignore = "child"]
fn focus_child(cx: &mut TestAppContext) {
    use crate::file_conn::{Conn, FileConn};
    let (ws, cx) = start(cx);
    let t = ssh_tab(&ws, "lab-a", cx);
    let i = place(&ws, &t.view, cx).0;
    let dir = myxterm_sessions::data_dir().expect("the throw-away profile");
    let list = in_main_window(&ws, cx, |ws, _, cx| {
        let fc = cx.new(|_| FileConn::for_test("ops@lab-a", None, Conn::Ready, dir));
        let target = SshTarget {
            host: "lab-a".into(),
            user: Some("ops".into()),
            ..Default::default()
        };
        let panel = cx.new(|cx| FilesPanel::new(fc.clone(), &target, cx));
        if let Some(Tab::Terminal(t)) = ws.tabs.get_mut(i) {
            let p = &mut t.panes[0];
            (p.conn, p.files) = (Some(fc), Some(panel.clone()));
        }
        ws.wire_files(&t.view, &panel, cx);
        panel
    });
    let mut got = Vec::new();
    for by_arrow in [false, true] {
        for what in ["files", "list"] {
            in_main_window(&ws, cx, |ws, window, cx| {
                (ws.sidebar_open, ws.files_open) = (true, true);
                match what {
                    "files" => list.update(cx, |p, cx| p.list_for_test(&["a.txt"], window, cx)),
                    _ => window.focus(&ws.tree.focus, cx),
                }
                cx.notify();
            });
            cx.run_until_parked();
            match (what, by_arrow) {
                ("files", true) => press_arrow(&files(0), cx),
                ("files", false) => cx.dispatch_action(crate::ToggleFiles),
                (_, true) => press_arrow(LIST, cx),
                (_, false) => cx.dispatch_action(crate::ToggleSidebar),
            }
            HeldKeys::hands_off(cx);
            let now = state(&ws, cx);
            assert_eq!((now.0, now.2), (what == "files", what != "files"));
            t.clear();
            types("k", cx);
            HeldKeys::hands_off(cx);
            got.push((what, t.typed()));
        }
    }
    assert!(
        got.iter().all(|(_, k)| k == "k"),
        "(shortcut, arrow): {got:?}"
    );
}

/// A terminal with 300 lines, both panels closed; the list was 300 px wide.
fn with_lines(cx: &mut TestAppContext) -> (Entity<Workspace>, Term, &mut VisualTestContext) {
    let (ws, cx) = start(cx);
    let t = ssh_tab(&ws, "lab-a", cx);
    ws.update(cx, |ws, cx| {
        (ws.sidebar_open, ws.sidebar_width) = (false, Some(300.0));
        cx.notify();
    });
    let lines: String = (0..300)
        .map(|n| format!("line {n} with some text\r\n"))
        .collect();
    t.tx.send(lines.into_bytes()).expect("open");
    settle(cx);
    settle(cx);
    (ws, t, cx)
}

fn drag_from(from: Point<Pixels>, to: Point<Pixels>, cx: &mut VisualTestContext) {
    cx.simulate_mouse_move(from, None, Modifiers::none());
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    for k in 1..=6 {
        let p = from + (to - from) * (k as f32 / 6.0);
        cx.simulate_mouse_move(p, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
    }
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    HeldKeys::hands_off(cx);
}

child!(
    /// The list is hidden, and text is selected from the start of a line: with the mouse at the window's edge, where a
    /// pointer that is pushed to the left ends up. The list stays hidden, and keeps its width.
    text_is_selected_from_the_windows_edge,
    select_child
);

#[gpui::test]
#[ignore = "child"]
fn select_child(cx: &mut TestAppContext) {
    let (ws, t, cx) = with_lines(cx);
    drag_from(at(2.0, 600.0), at(600.0, 600.0), cx);
    let selected = t.view.read_with(cx, |v, _| v.has_selection());
    let (open, width, ..) = state(&ws, cx);
    assert_eq!(
        (selected, open, width),
        (true, false, Some(300.0)),
        "(text is selected, the list is open, its width)"
    );
}

child!(
    /// The Files panel is closed: the terminal's scroll bar is at the window's edge, where a pointer that is pushed to the
    /// right ends up.
    the_scroll_bar_is_at_the_windows_edge,
    scroll_child
);

#[gpui::test]
#[ignore = "child"]
fn scroll_child(cx: &mut TestAppContext) {
    let (_ws, t, cx) = with_lines(cx);
    drag_from(at(1798.0, 800.0), at(1798.0, 300.0), cx);
    let back = t.view.read_with(cx, |v, _| v.scrollbar_probe().0);
    assert!(back > 0, "scrolled back by {back} lines");
}

child!(
    /// The Files panel is closed in a window of its own, and goes in the main window, too. There it had the keyboard.
    the_keyboard_leaves_a_panel_that_another_window_closed,
    other_window_child
);

#[gpui::test]
#[ignore = "child"]
fn other_window_child(cx: &mut TestAppContext) {
    use crate::file_conn::{Conn, FileConn};
    let (ws, cx) = start(cx);
    let a = ssh_tab(&ws, "lab-a", cx);
    let b = ssh_tab(&ws, "lab-b", cx);
    in_main_window(&ws, cx, |ws, window, cx| {
        ws.files_open = true;
        let i = ws.tab_of_view(&b.view).expect("open");
        ws.move_tab_to_new_window(i, window, cx);
    });
    cx.run_until_parked();
    let dir = myxterm_sessions::data_dir().expect("the throw-away profile");
    in_main_window(&ws, cx, |ws, window, cx| {
        let fc = cx.new(|_| FileConn::for_test("ops@lab-a", None, Conn::Ready, dir));
        let target = SshTarget {
            host: "lab-a".into(),
            user: Some("ops".into()),
            ..Default::default()
        };
        let panel = cx.new(|cx| FilesPanel::new(fc.clone(), &target, cx));
        let i = ws.tab_of_view(&a.view).expect("open");
        if let Some(Tab::Terminal(t)) = ws.tabs.get_mut(i) {
            let p = &mut t.panes[0];
            (p.conn, p.files) = (Some(fc), Some(panel.clone()));
        }
        ws.wire_files(&a.view, &panel, cx);
        ws.activate(i, window, cx);
        panel.update(cx, |p, cx| p.list_for_test(&["a.txt"], window, cx));
    });
    cx.run_until_parked();
    a.clear();
    types("k", cx);
    HeldKeys::hands_off(cx);
    assert_eq!(a.typed(), "", "the panel has the keyboard");
    let there = ws.read_with(cx, |ws, _| ws.strips.last().and_then(|s| s.handle));
    let mut there = VisualTestContext::from_window(there.expect("a window"), cx);
    there.update(|window, _| window.activate_window());
    there.dispatch_action(crate::ToggleFiles);
    there.run_until_parked();
    assert!(!state(&ws, cx).2, "closed in the main window, too");
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    types("k", cx);
    assert_eq!(a.typed(), "k", "typed in the main window");
}

child!(
    /// A press of the right or the middle button on a handle leaves the keyboard where it is, as one of the left does.
    no_button_on_a_handle_takes_the_keyboard,
    buttons_child
);

#[gpui::test]
#[ignore = "child"]
fn buttons_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let t = ssh_tab(&ws, "lab-a", cx);
    let mut got = Vec::new();
    // Of a closed panel only the arrow is there for the mouse.
    let other = [MouseButton::Right, MouseButton::Middle];
    for button in other {
        press(bounds(arrow(&files(0)), cx).center(), button, cx);
        t.clear();
        types("k", cx);
        HeldKeys::hands_off(cx);
        got.push((arrow(&files(0)), button, t.typed()));
    }
    press_arrow(&files(0), cx);
    for id in [LIST.to_string(), files(0)] {
        for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
            in_main_window(&ws, cx, |ws, window, cx| ws.refocus_active(window, cx));
            cx.run_until_parked();
            let b = bounds(id.clone(), cx);
            press(gpui::point(b.center().x, b.top() + px(150.0)), button, cx);
            HeldKeys::hands_off(cx);
            t.clear();
            types("k", cx);
            HeldKeys::hands_off(cx);
            got.push((id.clone(), button, t.typed()));
        }
    }
    assert!(got.iter().all(|(.., k)| k == "k"), "{got:?}");
}

child!(
    /// The mouse moves by three pixels between press and release: still a click on the arrow.
    an_unsteady_click_on_the_arrow_is_a_click,
    unsteady_child
);

#[gpui::test]
#[ignore = "child"]
fn unsteady_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let _t = ssh_tab(&ws, "lab-a", cx);
    let mut got = Vec::new();
    for by in [0.0, 1.0, 3.0] {
        ws.update(cx, |ws, cx| {
            ws.sidebar_open = false;
            cx.notify();
        });
        cx.run_until_parked();
        let p = bounds(arrow(LIST), cx).center();
        cx.simulate_mouse_move(p, None, Modifiers::none());
        cx.simulate_mouse_down(p, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(p + at(0.0, by), MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(p + at(0.0, by), MouseButton::Left, Modifiers::none());
        got.push((by, state(&ws, cx).0));
    }
    assert_eq!(
        got,
        [(0.0, true), (1.0, true), (3.0, true)],
        "(moved by, the list is open)"
    );
    // Further with the open one: a drag.
    let p = bounds(arrow(LIST), cx).center();
    drag_from(p, p + at(40.0, 0.0), cx);
    let (open, width, ..) = state(&ws, cx);
    assert!(open && near(width, 300.0), "{open} {width:?}");
}

#[path = "transfers_tests.rs"]
mod transfers;
