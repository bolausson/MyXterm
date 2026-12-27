//! TERM-101 through the workspace, in GPUI's test windows, with a desk that takes no key and shows no window.

use super::super::hosts_ui_tests::{in_profile, open};
use super::super::settings_page::TEST_POLICY;
use super::*;
use gpui::{TestAppContext, VisualTestContext};
use std::cell::{Cell, RefCell};

/// The desk of every other test: whatever reaches it was not asked for.
pub(super) struct NoDesk;

impl Desk for NoDesk {
    fn support(&self) -> Support {
        Support::Key
    }
    fn register(&self, key: &Chord, _: OnPress) -> Result<Box<dyn Any>, Fault> {
        panic!("a test took {key} from every program")
    }
    fn hides(&self) -> bool {
        true
    }
    fn pointer_area(&self) -> Option<Rect> {
        None
    }
    fn visible(&self, _: AnyWindowHandle, _: &mut App) -> Option<bool> {
        None
    }
    fn show(&self, _: AnyWindowHandle, _: Option<Rect>, _: &mut AsyncApp) {}
    fn hide(&self, _: AnyWindowHandle, _: &mut AsyncApp) {}
}

struct Fake {
    support: Support,
    hides: bool,
    refuses: RefCell<Option<Fault>>,
    area: Cell<Rect>,
    /// The key that is held now.
    held: Rc<RefCell<Option<String>>>,
    press: RefCell<Option<OnPress>>,
    /// Where the window was shown, or `None` when it was hidden.
    calls: RefCell<Vec<Option<Rect>>>,
    visible: Cell<bool>,
}

struct Holding(Rc<RefCell<Option<String>>>);

impl Drop for Holding {
    fn drop(&mut self) {
        *self.0.borrow_mut() = None;
    }
}

const SCREEN: Rect = Rect {
    x: 0.0,
    y: 25.0,
    w: 1500.0,
    h: 900.0,
};

impl Fake {
    fn new(support: Support, hides: bool) -> Rc<Self> {
        Rc::new(Self {
            support,
            hides,
            refuses: RefCell::new(None),
            area: Cell::new(SCREEN),
            held: Rc::default(),
            press: RefCell::new(None),
            calls: RefCell::default(),
            visible: Cell::new(false),
        })
    }

    fn holds(&self) -> Option<String> {
        self.held.borrow().clone()
    }

    /// The key is pressed, as the system tells it.
    fn press(&self, cx: &mut VisualTestContext) {
        (self.press.borrow().as_ref().expect("a key is registered"))();
        cx.run_until_parked();
    }
}

impl Desk for Fake {
    fn support(&self) -> Support {
        self.support
    }
    fn register(&self, key: &Chord, on_press: OnPress) -> Result<Box<dyn Any>, Fault> {
        assert_eq!(self.holds(), None, "the old key is given back first");
        if let Some(why) = self.refuses.borrow().clone() {
            return Err(why);
        }
        *self.held.borrow_mut() = Some(key.to_string());
        *self.press.borrow_mut() = Some(on_press);
        Ok(Box::new(Holding(self.held.clone())))
    }
    fn hides(&self) -> bool {
        self.hides
    }
    fn pointer_area(&self) -> Option<Rect> {
        Some(self.area.get())
    }
    fn visible(&self, _: AnyWindowHandle, _: &mut App) -> Option<bool> {
        self.hides.then(|| self.visible.get())
    }
    fn show(&self, window: AnyWindowHandle, at: Option<Rect>, cx: &mut AsyncApp) {
        self.calls.borrow_mut().push(at);
        self.visible.set(true);
        let _ = window.update(cx, |_, w, _| w.activate_window());
    }
    fn hide(&self, _: AnyWindowHandle, _: &mut AsyncApp) {
        self.calls.borrow_mut().push(None);
        self.visible.set(false);
    }
}

type Hub = Entity<Workspace>;

/// The workspace with the drop-down terminal on.
fn on<'a>(desk: &Rc<Fake>, cx: &'a mut TestAppContext) -> (Hub, &'a mut VisualTestContext) {
    // Its shells are real ones.
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 1);
    ws.update(cx, |ws, cx| {
        ws.drop.desk = desk.clone();
        ws.drop.on = true;
        ws.sync_drop(cx);
    });
    cx.run_until_parked();
    (ws, cx)
}

/// Settings, at the drop-down terminal's row.
fn row(ws: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    let def = (settings_page::SETTINGS.iter()).find(|d| d.id == SETTING);
    ws.open_settings_at(def.expect("a row"), window, cx)
}

fn windows(cx: &mut VisualTestContext) -> usize {
    cx.cx.update(|app| app.windows().len())
}

/// The drop-down strip's panes.
fn panes(ws: &Hub, cx: &mut VisualTestContext) -> Vec<Entity<TerminalView>> {
    ws.read_with(cx, |ws, _| {
        let Some(s) = ws.drop_strip() else {
            return Vec::new();
        };
        ws.tabs[ws.strip_range(s)]
            .iter()
            .filter_map(|t| match t {
                Tab::Terminal(t) => Some(t.pane().view.clone()),
                _ => None,
            })
            .collect()
    })
}

fn handle(ws: &Hub, cx: &mut VisualTestContext) -> AnyWindowHandle {
    ws.read_with(cx, |ws, _| {
        ws.strips[ws.drop_strip().expect("a strip")]
            .handle
            .expect("open")
    })
}

fn in_drop<R>(
    ws: &Hub,
    cx: &mut VisualTestContext,
    f: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) -> R,
) -> R {
    let h = handle(ws, cx);
    cx.cx.update(|app| {
        h.update(app, |_, window, app| {
            ws.update(app, |ws, cx| f(ws, window, cx))
        })
        .expect("window")
    })
}

#[test]
fn it_is_off_until_it_is_turned_on() {
    in_profile("workspace::drop_terminal::tests::off_child");
}

#[gpui::test]
#[ignore = "runs in a throw-away profile, started by it_is_off_until_it_is_turned_on"]
fn off_child(cx: &mut TestAppContext) {
    // NoDesk fails the test if a key is taken.
    let (ws, cx) = open(cx, 0);
    let held = Fake::new(Support::Key, true);
    ws.update(cx, |ws, cx| {
        assert!(!ws.drop.on && !ws.drop_changed(&Default::default()));
        ws.sync_drop(cx);
        ws.drop.desk = held.clone();
        ws.drop_toggle(cx);
    });
    cx.run_until_parked();
    assert_eq!(windows(cx), 1, "the command opens nothing while it is off");
    ws.update(cx, |ws, cx| {
        assert!(
            ws.command_blocked(MAIN_STRIP, "a-drop-terminal", cx)
                .is_some()
        );
        // The end of the run gives the key back.
        ws.drop.on = true;
        ws.sync_drop(cx);
        assert_eq!(held.holds().as_deref(), Some("ctrl-`"));
        assert_eq!(ws.command_blocked(MAIN_STRIP, "a-drop-terminal", cx), None);
        ws.shutdown(cx);
        assert_eq!(held.holds(), None);
        ws.sync_drop(cx);
    });
    assert_eq!(held.holds(), None);
}

#[test]
fn the_key_shows_and_hides_a_shell_that_runs_on() {
    in_profile("workspace::drop_terminal::tests::shows_child");
}

#[gpui::test]
#[ignore = "runs in a throw-away profile, started by the_key_shows_and_hides_a_shell_that_runs_on"]
fn shows_child(cx: &mut TestAppContext) {
    let desk = Fake::new(Support::Key, true);
    let (ws, cx) = on(&desk, cx);
    assert_eq!(windows(cx), 1, "nothing opens before the first press");
    desk.press(cx);
    assert_eq!(windows(cx), 2);
    let top = Rect { h: 405.0, ..SCREEN };
    assert_eq!(*desk.calls.borrow(), [Some(top)]);
    let first = panes(&ws, cx);
    assert_eq!(first.len(), 1, "one shell");
    let ti = in_drop(&ws, cx, |ws, window, cx| {
        assert!(ws.drop_shown());
        let ti = ws.active_in(window);
        assert!(first[0].focus_handle(cx).is_focused(window));
        ti
    });
    // Escape is the shell's: it never hides the window.
    let h = handle(&ws, cx);
    cx.cx.update(|app| {
        let escape = gpui::Keystroke::parse("escape").expect("key");
        h.update(app, |_, window, app| window.dispatch_keystroke(escape, app))
            .expect("window");
    });
    cx.run_until_parked();
    assert!(ws.read_with(cx, |ws, _| ws.drop_shown() && ws.is_shown(ti)));

    // A palette left open there must not wait in a hidden window.
    in_drop(&ws, cx, |ws, window, cx| {
        ws.open_palette_with(palette_placeholder(), "x", window, cx)
    });
    cx.run_until_parked();
    desk.press(cx);
    assert_eq!(desk.calls.borrow().last(), Some(&None), "hidden");
    assert_eq!(windows(cx), 2, "hidden, not closed");
    assert_eq!(panes(&ws, cx), first, "the same shell");
    ws.update(cx, |ws, cx| {
        assert!(ws.palette.is_none());
        assert!(!ws.is_shown(ti), "a background tab like any other");
        assert!(
            !first[0].read(cx).output_watch_off(),
            "its output is marked, as in a background tab"
        );
        assert!(!first[0].read(cx).exited(), "it runs on");
    });

    // The pointer is on a second screen now, and the size was changed.
    let second = Rect {
        x: 1500.0,
        y: 0.0,
        w: 2000.0,
        h: 1000.0,
    };
    desk.area.set(second);
    ws.update(cx, |ws, _| (ws.drop.width, ws.drop.height) = (50, 60));
    desk.press(cx);
    let half = Rect {
        x: 2000.0,
        y: 0.0,
        w: 1000.0,
        h: 600.0,
    };
    assert_eq!(desk.calls.borrow().last(), Some(&Some(half)));
    assert_eq!(panes(&ws, cx), first);
    in_drop(&ws, cx, |_, window, cx| {
        assert!(
            first[0].focus_handle(cx).is_focused(window),
            "the keyboard is the shell's again, not the palette's"
        );
    });

    // Hidden together with the program (Command+H): the next press shows it.
    desk.visible.set(false);
    desk.press(cx);
    assert_eq!(desk.calls.borrow().last(), Some(&Some(half)));

    // Its last tab closes: the window goes, and the next press starts over.
    in_drop(&ws, cx, |ws, window, cx| {
        ws.close(ws.active_in(window), window, cx)
    });
    cx.run_until_parked();
    assert_eq!(windows(cx), 1);
    desk.press(cx);
    assert_eq!(windows(cx), 2);
    let again = panes(&ws, cx);
    assert!(again.len() == 1 && again != first);

    // Turned off: no key, and what ran there is in the main window.
    ws.update(cx, |ws, cx| {
        ws.drop.on = false;
        ws.sync_drop(cx);
    });
    cx.run_until_parked();
    assert_eq!((desk.holds(), windows(cx)), (None, 1));
    ws.read_with(cx, |ws, cx| {
        let ti = ws.tab_of_view(&again[0]).expect("still open");
        assert_eq!(ws.strip_of(ti), MAIN_STRIP);
        assert!(!again[0].read(cx).exited());
    });
}

#[test]
fn where_a_window_cannot_hide_it_closes_and_the_tabs_stay() {
    in_profile("workspace::drop_terminal::tests::closes_child");
}

#[gpui::test]
#[ignore = "runs in a throw-away profile, started by where_a_window_cannot_hide_it_closes_and_the_tabs_stay"]
fn closes_child(cx: &mut TestAppContext) {
    let desk = Fake::new(Support::Key, false);
    let (ws, cx) = on(&desk, cx);
    desk.press(cx);
    assert_eq!(windows(cx), 2);
    let first = panes(&ws, cx);
    assert!(first[0].read_with(cx, |v, _| v.window_bound_for_test()));
    ws.update(cx, |ws, _| ws.drop.front = true);
    desk.press(cx);
    assert_eq!(windows(cx), 1);
    assert_eq!(panes(&ws, cx), first, "the tab stays, without a window");
    assert!(!first[0].read_with(cx, |v, _| v.exited()));
    // Its tab is asked for in the main window: the drop-down window comes, the main one takes nothing of it.
    let ti = ws.read_with(cx, |ws, _| ws.tab_of_view(&first[0]).expect("open"));
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let main = ws.read_with(cx, |ws, _| ws.main);
    cx.cx.update(|app| {
        main.update(app, |_, window, app| {
            ws.update(app, |ws, cx| ws.activate(ti, window, cx));
            assert!(!first[0].focus_handle(app).is_focused(window));
        })
        .expect("main")
    });
    cx.run_until_parked();
    assert_eq!(windows(cx), 2);
    assert_eq!(panes(&ws, cx), first);
    in_drop(&ws, cx, |_, window, cx| {
        assert!(first[0].focus_handle(cx).is_focused(window));
    });
    // Open, but behind another program's window: brought forward, not hidden.
    ws.update(cx, |ws, _| {
        ws.drop.front = false;
        ws.drop.lost = Instant::now().checked_sub(KEY_TOOK_IT);
    });
    desk.press(cx);
    assert_eq!(windows(cx), 2);

    // Under X11 the key takes the keyboard from the window before it is told: it was in front, so it closes. The shell
    // ends while there is no window: nothing is left of it.
    ws.update(cx, |ws, _| {
        let win = ws.drop.win.expect("open");
        ws.drop_active(win, true);
        ws.drop_active(win, false);
        assert!(!ws.drop.front);
    });
    desk.press(cx);
    assert_eq!(windows(cx), 1);
    cx.cx.update(|app| {
        main.update(app, |_, window, app| {
            ws.update(app, |ws, cx| ws.close(ti, window, cx))
        })
        .expect("main")
    });
    cx.run_until_parked();
    assert_eq!(ws.read_with(cx, |ws, _| ws.strips.len()), 1);
}

#[test]
fn a_key_that_does_nothing_is_told() {
    in_profile("workspace::drop_terminal::tests::told_child");
}

#[gpui::test]
#[ignore = "runs in a throw-away profile, started by a_key_that_does_nothing_is_told"]
fn told_child(cx: &mut TestAppContext) {
    let desk = Fake::new(Support::Key, true);
    *desk.refuses.borrow_mut() = Some(Fault::Taken);
    let (ws, cx) = on(&desk, cx);
    let trouble = |ws: &Hub, cx: &mut VisualTestContext| {
        ws.read_with(cx, |ws, _| ws.drop.trouble.clone().unwrap_or_default())
    };
    assert!(trouble(&ws, cx).contains("another program has it"));
    // The row says it.
    cx.update(|window, app| {
        ws.update(app, |ws, cx| row(ws, window, cx));
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("drop-trouble").is_some());

    *desk.refuses.borrow_mut() = None;
    for (key, said) in [
        ("ctrl-c", "none of them would get it"),
        ("no such key", "can\u{2019}t be read"),
        // One of MyXterm's own.
        (
            if crate::platform::IS_MAC {
                "cmd-alt-n"
            } else {
                "ctrl-shift-w"
            },
            "is already",
        ),
    ] {
        ws.update(cx, |ws, cx| {
            ws.drop.key = key.into();
            ws.sync_drop(cx);
        });
        assert!(trouble(&ws, cx).contains(said), "{key}");
        assert_eq!(desk.holds(), None, "{key}");
    }
    ws.update(cx, |ws, cx| {
        ws.drop.key = "f12".into();
        ws.sync_drop(cx);
    });
    cx.run_until_parked();
    assert_eq!(desk.holds().as_deref(), Some("f12"));
    assert!(cx.debug_bounds("drop-trouble").is_none());
}

#[test]
fn a_policy_keeps_it_off() {
    in_profile("workspace::drop_terminal::tests::policy_child");
}

#[gpui::test]
#[ignore = "runs in a throw-away profile, started by a_policy_keeps_it_off"]
fn policy_child(cx: &mut TestAppContext) {
    TEST_POLICY.with(|p| {
        *p.borrow_mut() = Some(("test", vec![(SETTING, "locked by a test")]));
    });
    let desk = Fake::new(Support::Key, true);
    let (ws, cx) = on(&desk, cx);
    assert_eq!(desk.holds(), None, "on in the file, and still no key");
    ws.update(cx, |ws, cx| ws.drop_toggle(cx));
    cx.run_until_parked();
    assert_eq!(windows(cx), 1);
    TEST_POLICY.with(|p| *p.borrow_mut() = None);
}

#[test]
fn the_row_takes_a_new_key() {
    in_profile("workspace::drop_terminal::tests::listens_child");
}

#[gpui::test]
#[ignore = "runs in a throw-away profile, started by the_row_takes_a_new_key"]
fn listens_child(cx: &mut TestAppContext) {
    let desk = Fake::new(Support::Key, true);
    let (ws, cx) = on(&desk, cx);
    cx.update(|window, app| {
        window.activate_window();
        ws.update(app, |ws, cx| row(ws, window, cx));
    });
    cx.run_until_parked();
    let listen = |cx: &mut VisualTestContext| {
        cx.update(|window, app| ws.update(app, |ws, cx| ws.drop_listen(window, cx)));
        cx.run_until_parked();
        assert_eq!(desk.holds(), None, "it can be pressed there, too");
        assert!(cx.debug_bounds("drop-field").is_some());
    };
    listen(cx);
    // A key every program needs is refused, and the row goes on listening.
    cx.simulate_keystrokes("a");
    assert!(cx.debug_bounds("drop-said").is_some());
    // Escape: the old one stays.
    cx.simulate_keystrokes("escape");
    assert_eq!(desk.holds().as_deref(), Some("ctrl-`"));
    listen(cx);
    cx.simulate_keystrokes("ctrl-f8");
    assert_eq!(desk.holds().as_deref(), Some("ctrl-f8"));
    assert_eq!(crate::app_settings::load().0.drop_terminal_key, "ctrl-f8");
    // The Keyboard page knows whose it is.
    ws.read_with(cx, |ws, _| {
        assert!(ws.drop_has_key(&Chord::parse("ctrl-f8").expect("chord")));
        assert!(!ws.drop_has_key(&Chord::parse("ctrl-`").expect("chord")));
    });
    // A window that lost the keyboard doesn't listen.
    listen(cx);
    ws.update(cx, |ws, cx| ws.keys_stop(cx));
    assert_eq!(desk.holds().as_deref(), Some("ctrl-f8"));
    cx.update(|window, app| ws.update(app, |ws, cx| ws.reset_setting(SETTING, window, cx)));
    assert_eq!(desk.holds(), None, "reset is off");
}

#[test]
fn the_last_session_gets_no_shell_of_its_own() {
    in_profile("workspace::drop_terminal::tests::restore_child");
}

/// The shell the key opened starts anew with the next press: brought back, it would be one more tab of the main window
/// at every start. Anything else opened there comes back.
#[gpui::test]
#[ignore = "runs in a throw-away profile, started by the_last_session_gets_no_shell_of_its_own"]
fn restore_child(cx: &mut TestAppContext) {
    let desk = Fake::new(Support::Key, true);
    let (ws, cx) = on(&desk, cx);
    desk.press(cx);
    ws.read_with(cx, |ws, cx| {
        assert!(ws.snapshot(true, cx).tabs.is_empty());
    });
    let id = ws.read_with(cx, |ws, _| ws.session_snapshot()[0].id.clone());
    in_drop(&ws, cx, |ws, window, cx| {
        let mut pane = super::super::admin_ui_tests::local_pane(ws, false, window, cx);
        pane.session = Some(id.clone());
        let s = ws.strip_in(window);
        ws.push_tab(s, Tab::Terminal(TermTab::single(pane, cx)));
    });
    ws.read_with(cx, |ws, cx| {
        let saved = ws.snapshot(true, cx).tabs;
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].panes[0].session.as_deref(), Some(id.as_str()));
    });

    // Hidden, it still counts when the app is asked to quit, and the question is in a window that is there.
    desk.press(cx);
    cx.update(|window, app| {
        ws.update(app, |ws, cx| {
            assert!(!ws.request_quit(window, cx), "it asks");
            let s = ws.drop_strip().expect("a strip");
            let key = ws.tabs[ws.active_of(s)].key();
            assert!(ws.pending_close.as_ref().is_some_and(|k| k.contains(&key)));
            assert_eq!(ws.sheet_win, WinId::MAIN);
            // The question can't be left behind in a hidden window either.
            ws.drop_pending_close();
        })
    });
    desk.press(cx);
    in_drop(&ws, cx, |ws, window, cx| {
        assert!(!ws.request_quit(window, cx));
        assert!(ws.pending_close.is_some());
    });
    desk.press(cx);
    ws.read_with(cx, |ws, _| {
        assert!(!ws.drop_shown() && ws.pending_close.is_none());
    });
}

#[test]
fn under_wayland_the_row_names_the_command() {
    in_profile("workspace::drop_terminal::tests::wayland_child");
}

#[gpui::test]
#[ignore = "runs in a throw-away profile, started by under_wayland_the_row_names_the_command"]
fn wayland_child(cx: &mut TestAppContext) {
    let desk = Fake::new(Support::Wayland, false);
    let (ws, cx) = on(&desk, cx);
    cx.update(|window, app| {
        ws.update(app, |ws, cx| row(ws, window, cx));
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("drop-wayland").is_some());
    assert!(cx.debug_bounds("drop-change").is_none(), "no key to choose");
    assert!(command_line().ends_with(" --drop-terminal"));
    // What that command does.
    ws.update(cx, |ws, cx| ws.drop_toggle(cx));
    cx.run_until_parked();
    assert_eq!(windows(cx), 2);
}

/// "Send text to: Visible sessions", while the drop-down terminal is hidden. Its shell runs on this
/// computer and nobody sees it: it must not get the line.
#[test]
fn a_hidden_drop_down_terminal_gets_no_sent_text() {
    in_profile("workspace::drop_terminal::tests::sent_text_child");
}

#[gpui::test]
#[ignore = "runs in a throw-away profile"]
fn sent_text_child(cx: &mut TestAppContext) {
    use super::super::tab_window::ui_tests::{in_main_window, scripted_tab};
    use myxterm_sessions::quick::To;
    let desk = Fake::new(Support::Key, true);
    let (ws, cx) = on(&desk, cx);
    let main = scripted_tab(&ws, cx);
    let dropped = scripted_tab(&ws, cx);
    desk.press(cx);
    // The second one is the tab that the drop-down window shows.
    in_main_window(&ws, cx, |ws, window, cx| {
        let i = ws.tab_of_view(&dropped.view).expect("open");
        let tab = ws.take_tab(i);
        let s = ws.drop_strip().expect("a strip");
        let at = ws.push_tab(s, tab);
        ws.set_active(s, at);
        let i = ws.tab_of_view(&main.view).expect("open");
        ws.activate(i, window, cx);
    });
    cx.run_until_parked();
    let mut got = Vec::new();
    for shown in [true, false] {
        if !shown {
            desk.press(cx);
        }
        let hidden = ws.read_with(cx, |ws, _| {
            let i = ws.tab_of_view(&dropped.view).expect("open");
            assert!(ws.is_shown(ws.tab_of_view(&main.view).expect("open")));
            !ws.is_shown(i)
        });
        assert_eq!(hidden, !shown);
        in_main_window(&ws, cx, |ws, window, cx| {
            ws.send_to(
                super::super::quick_bar::Payload::Line("sudo reboot".into()),
                To::Visible,
                window,
                cx,
            )
        });
        for _ in 0..15 {
            cx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let take = |t: &super::super::tab_window::ui_tests::Scripted| {
            let bytes = std::mem::take(&mut *t.written.lock().expect("written"));
            String::from_utf8_lossy(&bytes).into_owned()
        };
        got.push((shown, take(&main), take(&dropped)));
    }
    assert_eq!(
        got,
        [
            (
                true,
                "sudo reboot\r".to_string(),
                "sudo reboot\r".to_string()
            ),
            (false, "sudo reboot\r".to_string(), String::new()),
        ],
        "(the drop-down terminal is on the screen, what the main window's session got, what its shell got)"
    );
    // Nor by the wider names: nothing tells the user that it is meant.
    for to in [To::Window, To::AllWindows, To::Connected] {
        in_main_window(&ws, cx, |ws, window, cx| {
            ws.send_to(
                super::super::quick_bar::Payload::Line("date".into()),
                to,
                window,
                cx,
            )
        });
        for _ in 0..15 {
            cx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(dropped.written.lock().expect("written").len(), 0, "{to:?}");
    }
}

/// The drop-down terminal among tab groups and windows, anything in any order.
#[test]
fn tab_groups_and_the_drop_down_terminal_in_any_order() {
    in_profile("workspace::drop_terminal::tests::any_order_child");
}

#[gpui::test]
#[ignore = "runs in a throw-away profile"]
fn any_order_child(cx: &mut TestAppContext) {
    use super::super::tab_window::ui_tests::{Scripted, in_main_window, scripted_tab};
    use crate::tab_groups::Side;
    let env = |name: &str, or: u64| -> u64 {
        (std::env::var(name).ok())
            .and_then(|s| s.parse().ok())
            .unwrap_or(or)
    };
    let (first, seeds, steps) = (
        env("WALK_SEED", 1),
        env("WALK_SEEDS", 4),
        env("WALK_STEPS", 60),
    );
    cx.update(crate::bindings);
    cx.update(crate::text_input::bind_keys);
    for seed in first..first + seeds {
        let hides = seed % 2 == 0;
        let desk = Fake::new(Support::Key, hides);
        let (ws, cx) = on(&desk, cx);
        cx.simulate_resize(gpui::size(px(1800.0), px(900.0)));
        cx.update(|window, _| window.activate_window());
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut roll = move |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 20) as usize % n.max(1)
        };
        let mut terms: Vec<Scripted> = Vec::new();
        let mut log = vec![format!("seed {seed}, hides {hides}")];
        for step in 0..steps {
            let n = ws.read_with(cx, |ws, _| ws.tabs.len());
            let i = roll(n);
            let what = roll(13);
            log.push(format!("{step}: op {what}, tab {i} of {n}"));
            match what {
                0 | 1 if n < 12 => terms.push(scripted_tab(&ws, cx)),
                2 => {
                    let side = [Side::Right, Side::Left, Side::Above, Side::Below][roll(4)];
                    in_main_window(&ws, cx, |ws, window, cx| {
                        ws.tab_to_new_group(i, side, window, cx)
                    });
                }
                3 => {
                    let g = ws.read_with(cx, |ws, _| ws.groups.ids());
                    let g = g[roll(g.len())];
                    in_main_window(&ws, cx, |ws, window, cx| {
                        ws.tab_to_group(i, g, None, window, cx)
                    });
                }
                4 | 5 => {
                    if desk.holds().is_some() {
                        desk.press(cx)
                    }
                }
                6 => in_main_window(&ws, cx, |ws, window, cx| {
                    if !ws.is_detached(ws.strip_of(i)) && matches!(ws.tabs[i], Tab::Terminal(_)) {
                        ws.move_tab_to_new_window(i, window, cx)
                    }
                }),
                7 => {
                    let w = ws.read_with(cx, |ws, _| {
                        let s = ws.strip_of(i);
                        (ws.is_detached(s)).then(|| ws.strips[s].handle).flatten()
                    });
                    if let Some(h) = w {
                        cx.cx.update(|app| {
                            let _ = h.update(app, |_, window, app| {
                                ws.update(app, |ws, cx| ws.move_tab_to_main(i, window, cx))
                            });
                        });
                    }
                }
                8 => {
                    let h = ws.read_with(cx, |ws, _| {
                        (!matches!(ws.tabs[i], Tab::Home)).then(|| ws.strips[ws.strip_of(i)].handle)
                    });
                    if let Some(Some(h)) = h {
                        cx.cx.update(|app| {
                            let _ = h.update(app, |_, window, app| {
                                ws.update(app, |ws, cx| ws.close_now(vec![i], window, cx))
                            });
                        });
                    }
                }
                9 => {
                    ws.update(cx, |ws, cx| {
                        ws.drop.on = !ws.drop.on;
                        ws.sync_drop(cx);
                    });
                }
                10 => in_main_window(&ws, cx, |ws, window, cx| ws.activate(i, window, cx)),
                11 => in_main_window(&ws, cx, |ws, window, cx| ws.step_group(false, window, cx)),
                _ => ws.update(cx, |ws, cx| ws.toggle_quick_commands(cx)),
            }
            cx.run_until_parked();
            let tail = &log[log.len().saturating_sub(14)..];
            // The strips are sound.
            ws.read_with(cx, |ws, _| {
                let lens: Vec<usize> = (0..ws.strips.len())
                    .map(|s| ws.strip_range(s).len())
                    .collect();
                assert_eq!(
                    lens.iter().sum::<usize>(),
                    ws.tabs.len(),
                    "{lens:?} {tail:#?}"
                );
                assert!(matches!(ws.tabs[0], Tab::Home), "{tail:#?}");
                let mains = ws.main_strips();
                assert_eq!(mains.len(), ws.groups.ids().len(), "{tail:#?}");
                for s in 0..ws.strips.len() {
                    assert_eq!(ws.is_detached(s), !mains.contains(&s), "{tail:#?}");
                    let empty = lens[s] == 0;
                    assert!(!empty, "strip {s} is empty: {lens:?} {tail:#?}");
                    assert!(ws.strip_range(s).contains(&ws.active_of(s)), "{tail:#?}");
                }
                if let Some(s) = ws.drop_strip() {
                    assert!(ws.is_detached(s), "{tail:#?}");
                    assert_eq!(ws.strip_hidden(s), !ws.drop.shown, "{tail:#?}");
                }
            });
            // What is typed in the main window goes to the terminal in front of the marked group, and nowhere else.
            crate::held_key::HeldKeys::hands_off(cx);
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked();
            for t in &terms {
                t.written.lock().expect("w").clear();
            }
            let front = ws.read_with(cx, |ws, _| match &ws.tabs[ws.active_of(ws.front_strip())] {
                Tab::Terminal(t) => Some(t.pane().view.clone()),
                _ => None,
            });
            cx.simulate_input("k");
            crate::held_key::HeldKeys::hands_off(cx);
            for _ in 0..4 {
                cx.run_until_parked();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            for t in &terms {
                let got = String::from_utf8_lossy(&t.written.lock().expect("w")).into_owned();
                let open = ws.read_with(cx, |ws, _| ws.tab_of_view(&t.view));
                let want = if Some(&t.view) == front.as_ref() {
                    "k"
                } else {
                    ""
                };
                assert_eq!(got, want, "tab {open:?} {tail:#?}");
            }
        }
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
}

/// The row "Send text" in the drop-down window goes on after the window was closed and opened again
/// (where a window can't hide), and a small menu of the rows isn't left open without the keyboard (where it can).
#[test]
fn send_text_goes_on_in_the_drop_down_window_after_hiding_it() {
    in_profile("workspace::drop_terminal::tests::rows_child");
}

#[gpui::test]
#[ignore = "runs in a throw-away profile"]
fn rows_child(cx: &mut TestAppContext) {
    use super::super::tab_window::ui_tests::{in_main_window, scripted_tab};
    cx.update(crate::bindings);
    cx.update(crate::text_input::bind_keys);
    for hides in [false, true] {
        let desk = Fake::new(Support::Key, hides);
        let (ws, cx) = on(&desk, cx);
        let t = scripted_tab(&ws, cx);
        desk.press(cx);
        in_main_window(&ws, cx, |ws, _, cx| {
            let i = ws.tab_of_view(&t.view).expect("open");
            let tab = ws.take_tab(i);
            let s = ws.drop_strip().expect("a strip");
            let at = ws.push_tab(s, tab);
            ws.set_active(s, at);
            cx.notify();
        });
        in_drop(&ws, cx, |ws, window, cx| ws.toggle_send_text(window, cx));
        cx.run_until_parked();
        let send = |line: &str, cx: &mut VisualTestContext| {
            let h = handle(&ws, cx);
            let mut d = VisualTestContext::from_window(h, &cx.cx);
            d.simulate_input(line);
            d.simulate_keystrokes("enter");
            for _ in 0..15 {
                d.run_until_parked();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            crate::held_key::HeldKeys::hands_off(&mut d);
            let got = std::mem::take(&mut *t.written.lock().expect("written"));
            String::from_utf8_lossy(&got).into_owned()
        };
        assert_eq!(send("one", cx), "one\r", "hides {hides}");
        desk.press(cx);
        desk.press(cx);
        in_drop(&ws, cx, |ws, window, cx| {
            assert!(ws.drop_shown());
            assert!(t.view.focus_handle(cx).is_focused(window), "hides {hides}");
            // Off and on: the line gets the keyboard.
            ws.toggle_send_text(window, cx);
            ws.toggle_send_text(window, cx);
        });
        cx.run_until_parked();
        assert_eq!(
            send("two", cx),
            "two\r",
            "after it was hidden, hides {hides}"
        );
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
}
