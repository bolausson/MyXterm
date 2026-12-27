//! A tab that joins another one, and the remote desktops behind it.

use super::*;
use crate::held_key::HeldKeys;

macro_rules! child {
    ($(#[$doc:meta])* $name:ident, $child:ident) => {
        $(#[$doc])*
        #[test]
        fn $name() {
            in_profile(concat!("workspace::tab_group_tests::around::joined_tab::", stringify!($child)));
        }
    };
}

child!(
    /// "Open all" left a VNC tab behind the one in front. The front tab goes into another tab of its group ("Join into"):
    /// nobody sees the VNC tab at any time, so it must not connect. It is taken for uncovered before the other tab
    /// comes to the front, and dials.
    a_tab_that_joins_one_of_its_own_group_connects_no_desktop,
    join_child
);

#[gpui::test]
#[ignore = "child"]
fn join_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let b = ssh_tab(&ws, "lab-b", cx);
    let a = ssh_tab(&ws, "lab-a", cx);
    let dialled = std::rc::Rc::new(std::cell::Cell::new(0));
    let d = dialled.clone();
    let dir = std::path::PathBuf::from(std::env::var_os("HOME").expect("home"));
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
                    None
                }),
                dir.join("records.txt"),
                dir.join("pins.txt"),
                window,
                cx,
            )
        });
        ws.push_tab(MAIN_STRIP, Tab::Vnc(v.clone())); // Hosts, b, a, vnc
        cx.notify();
        v
    });
    cx.run_until_parked();
    assert_eq!(dialled.get(), 0, "it waits until it is seen");
    in_main_window(&ws, cx, |ws, window, cx| {
        let key = |ws: &Workspace, t: &Term| ws.tabs[ws.tab_of_view(&t.view).expect("open")].key();
        let (src, dst) = (key(ws, &a), key(ws, &b));
        ws.join_tab_into(src, dst, window, cx)
    });
    cx.run_until_parked();
    let joined = ws.read_with(cx, |ws, _| {
        ws.tab_of_view(&a.view) == ws.tab_of_view(&b.view)
    });
    assert!(joined && !vnc.read_with(cx, |v, _| v.visible_for_test()));
    assert_eq!(dialled.get(), 0, "times it connected without being seen");
    HeldKeys::hands_off(cx);
}

child!(
    /// The main window has a strip for each of its tab groups, but it is one window: a tab let go over it goes there, to
    /// the marked group, and doesn't open a window of its own.
    a_tab_dragged_back_finds_a_window_with_two_groups,
    drag_back_child
);

#[gpui::test]
#[ignore = "child"]
fn drag_back_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let a = one(&ws, cx);
    let b = one(&ws, cx);
    split_off(&ws, &b, Side::Right, cx); // Hosts, a | b
    let out = one(&ws, cx);
    let i = place(&ws, &out.view, cx).0;
    in_main_window(&ws, cx, |ws, window, cx| {
        ws.move_tab_to_new_window(i, window, cx)
    });
    cx.run_until_parked();
    let win = ws.read_with(cx, |ws, _| {
        let s = ws.strip_of(ws.tab_of_view(&out.view).expect("open"));
        ws.strips[s].win
    });
    assert_ne!(win, strips::WinId::MAIN);
    let at = cx.update(|window, _| window.bounds().center());
    let found = std::rc::Rc::new(std::cell::Cell::new(None));
    let f = found.clone();
    ws.update(cx, |ws, cx| {
        ws.in_strip(win, cx, move |ws, window, cx| {
            f.set(ws.other_window_at(at, window, cx));
        })
    });
    cx.run_until_parked();
    assert_eq!(found.get(), Some(strips::WinId::MAIN));
    let marked = ws.read_with(cx, |ws, _| ws.strips[1].group);
    to_group(&ws, marked, cx);
    ws.update(cx, |ws, cx| {
        ws.in_strip(win, cx, |ws, window, cx| {
            let i = ws.active_in(window);
            ws.move_tab_to_window(i, strips::WinId::MAIN, window, cx)
        })
    });
    cx.run_until_parked();
    let group = |t: &Term, cx: &mut VisualTestContext| place(&ws, &t.view, cx).1;
    assert_eq!(group(&out, cx), group(&b, cx), "the marked group");
    assert_ne!(group(&out, cx), group(&a, cx));
}
