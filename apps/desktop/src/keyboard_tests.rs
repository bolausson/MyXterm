//! Who has the keyboard: boxes, panes, tab groups, lists, and what is pressed with the mouse.

use super::*;
use crate::file_conn::{Conn, ConnEvent, FileConn};
use crate::files_menu::FileAct;
use crate::held_keys::HeldKeys;

macro_rules! child {
    ($(#[$doc:meta])* $name:ident, $child:ident) => {
        $(#[$doc])*
        #[test]
        fn $name() {
            in_profile(concat!("workspace::tab_group_tests::around::keyboard::", stringify!($child)));
        }
    };
}

/// A key chord as one short press.
fn chord(keys: &str, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes(keys);
    HeldKeys::hands_off(cx);
    cx.run_until_parked();
}

fn box_open(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> bool {
    ws.read_with(cx, |ws, cx| ws.open_box(strips::WinId::MAIN, cx).is_some())
}

/// Esc until no box is open.
fn close_box(ws: &Entity<Workspace>, cx: &mut VisualTestContext) {
    assert!(box_open(ws, cx), "it was open");
    for _ in 0..3 {
        if box_open(ws, cx) {
            chord("escape", cx);
        }
    }
    assert!(!box_open(ws, cx), "Esc closes it");
}

fn keys(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::bindings);
    cx.update(crate::text_input::bind_keys);
}

fn new_snippet(ws: &Entity<Workspace>, cx: &mut VisualTestContext) {
    in_main_window(ws, cx, |ws, window, cx| {
        ws.edit_snippet(None, "", window, cx)
    });
    cx.run_until_parked();
}

// ------------------------------------------------------------------------------------- the keyboard after a join

/// A VNC connection that is made and then says nothing.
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

/// A VNC tab at the end of the first group that was opened behind another one ("Open all"): it dials when it is shown.
fn unseen_vnc(ws: &Entity<Workspace>, cx: &mut VisualTestContext) {
    let dir = std::path::PathBuf::from(std::env::var("HOME").expect("home"));
    in_main_window(ws, cx, |ws, window, cx| {
        let e = Entry {
            id: "s-vnc".into(),
            name: "vnc lab".into(),
            kind: Kind::Vnc,
            host: "192.0.2.20".into(),
            ..Entry::default()
        };
        let (records, pins) = (dir.join("records.txt"), dir.join("pins.txt"));
        let v = cx.new(|cx| {
            crate::vnc_view::VncView::new_for_test(
                &e,
                std::rc::Rc::new(|_| Some(Box::new(Quiet))),
                records,
                pins,
                window,
                cx,
            )
        });
        ws.push_tab(MAIN_STRIP, Tab::Vnc(v));
        cx.notify();
    });
    cx.run_until_parked();
}

child!(
    /// The tab in front of the first group is dropped on the second group's terminal. The VNC tab that it uncovers
    /// connects now, and takes the keyboard: what is typed for the joined terminal goes to the other computer.
    a_joined_tab_keeps_the_keyboard_when_it_uncovers_a_vnc_tab,
    join_child
);

#[gpui::test]
#[ignore = "child"]
fn join_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let b = ssh_tab(&ws, "lab-b", cx);
    split_off(&ws, &b, Side::Right, cx);
    to_group(&ws, 0, cx);
    let a = ssh_tab(&ws, "lab-a", cx);
    unseen_vnc(&ws, cx); // Hosts a vnc | b
    let i = place(&ws, &a.view, cx).0;
    let from = bounds(format!("tab-pill-{i}"), cx).center();
    let to = body(1, cx) + gpui::point(px(150.0), px(0.0));
    drag(from, to, cx);
    types("k", cx);
    assert_eq!(
        (a.typed(), front(&ws, cx)),
        ("k".to_string(), 1),
        "(what the joined terminal got, the marked group)"
    );
}

// ------------------------------------------------------------------------------------- a box closes

child!(
    /// A command is chosen in the history sheet, or a snippet with a gap is filled in, after a look at another tab. The
    /// terminal it was asked for comes to the front, gets it, and has the keyboard: the next Enter runs it there.
    what_a_box_sends_brings_its_terminal_to_the_front,
    insert_child
);

#[gpui::test]
#[ignore = "child"]
fn insert_child(cx: &mut TestAppContext) {
    keys(cx);
    for (what, text) in [("history", "uptime"), ("snippet", "echo x")] {
        for gone in [false, true] {
            let (ws, cx) = open(cx, 0);
            wide(&ws, cx);
            let a = ssh_tab(&ws, "lab-a", cx);
            let mut split = tab(&ws, &[None, None], cx);
            let other = split.remove(1);
            let mut b = split.remove(0);
            in_main_window(&ws, cx, |ws, window, cx| {
                ws.show_pane(&b.view, window, cx);
                if what == "history" {
                    let (source, label, prod) = ws.history_source(&b.view, cx);
                    crate::cmd_history::record("uptime", source, label, prod, cx);
                    ws.open_history(window, cx);
                } else {
                    let s = ws.snippets().expect("store");
                    let id = s.add("Load", "echo {{what}}").expect("add");
                    ws.use_snippet(&id, window, cx);
                }
            });
            // Its other pane, then a: the box keeps the keyboard.
            chord("alt-]", cx);
            chord("ctrl-shift-tab", cx);
            if what == "snippet" {
                types("x", cx);
            }
            if gone {
                in_main_window(&ws, cx, |ws, window, cx| {
                    let i = ws.tab_of_view(&b.view).expect("open");
                    ws.close_now(vec![i], window, cx)
                });
                // This test holds it as well.
                b.view = other.view.clone();
                cx.run_until_parked();
            }
            enter(cx);
            settle(cx);
            assert_eq!(box_open(&ws, cx), gone, "{what}: it stays open to say why");
            enter(cx);
            settle(cx);
            let (want, there) = match gone {
                true => (String::new(), false),
                false => (format!("{text}\r"), true),
            };
            assert_eq!(
                (a.typed(), other.typed(), b.typed()),
                (String::new(), String::new(), want),
                "{what}, gone: {gone}: (the tab in front, the other pane, the one it was asked for)"
            );
            let main = main_of(&ws, cx);
            assert_eq!(focused_in(&b.view, main, cx), there, "{what}");
            cx.update(|window, _| window.remove_window());
            cx.run_until_parked();
        }
    }
}

child!(
    /// The next pane, a split or another tab group comes to the front while a box is open. When it closes, the marked
    /// pane has the keyboard: typing goes where the window says it goes.
    the_marked_pane_has_the_keyboard_after_a_box_closes,
    marked_child
);

#[gpui::test]
#[ignore = "child"]
fn marked_child(cx: &mut TestAppContext) {
    keys(cx);
    let mut wrong = Vec::new();
    for act in ["next pane", "split", "next group", "from a page"] {
        let (ws, cx) = open(cx, 0);
        wide(&ws, cx);
        let _ab = tab(&ws, &[None, None], cx);
        let c = one(&ws, cx);
        split_off(&ws, &c, Side::Right, cx); // [a, b] | c
        to_group(&ws, 0, cx);
        if act == "from a page" {
            in_main_window(&ws, cx, |ws, window, cx| ws.open_about(window, cx));
            cx.run_until_parked();
        }
        new_snippet(&ws, cx);
        match act {
            "next pane" => chord("alt-]", cx),
            "split" => chord("ctrl-shift-d", cx),
            "next group" => cx.dispatch_action(NextTabGroup),
            _ => chord("ctrl-shift-tab", cx),
        }
        cx.run_until_parked();
        // What the user sees in front now.
        let marked = |cx: &mut VisualTestContext| {
            ws.read_with(cx, |ws, cx| {
                match ws.tabs.get(ws.active_of(ws.front_strip())) {
                    Some(Tab::Terminal(t)) => t.pane().view.focus_handle(cx),
                    _ => panic!("a terminal is in front"),
                }
            })
        };
        let came = marked(cx);
        close_box(&ws, cx);
        let on = cx.update(|window, cx| window.focused(cx));
        if on.as_ref() != Some(&came) || marked(cx) != came {
            let old = on
                == ws.read_with(cx, |ws, cx| {
                    ws.tabs.iter().find_map(|t| match t {
                        Tab::Terminal(t) => Some(t.panes[0].view.focus_handle(cx)),
                        _ => None,
                    })
                });
            wrong.push(format!(
                "{act}: the keyboard is {}; the mark is {}",
                if old {
                    "in the pane from before"
                } else {
                    "nowhere"
                },
                if marked(cx) == came {
                    "on the other pane"
                } else {
                    "back there, too"
                }
            ));
        }
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

// ------------------------------------------------------------------------------------- boxes that still lose it

child!(
    /// "Move to..." and "Change icon..." of the session list are boxes with a field, too: another tab comes to the
    /// front, they stay open, and what is typed on goes to that session.
    the_pickers_of_the_session_list_keep_the_keyboard,
    pickers_child
);

#[gpui::test]
#[ignore = "child"]
fn pickers_child(cx: &mut TestAppContext) {
    keys(cx);
    let mut leaks = Vec::new();
    for what in ["Move to", "Change icon"] {
        let (ws, cx) = open(cx, 1);
        wide(&ws, cx);
        let a = ssh_tab(&ws, "lab-a", cx);
        let _b = ssh_tab(&ws, "lab-b", cx);
        in_main_window(&ws, cx, |ws, window, cx| {
            let id = ws.saved_entries()[0].id.clone();
            ws.set_cursor(Some(crate::session_tree::Key::Session(id)));
            if what == "Move to" {
                ws.open_move_picker(window, cx);
            } else {
                ws.open_icon_picker(false, window, cx);
            }
        });
        chord("ctrl-shift-tab", cx);
        types("web", cx);
        let still = ws.read_with(cx, |ws, _| {
            ws.tree.picker.is_some() || ws.tree.icon_pick.is_some()
        });
        if still && !a.typed().is_empty() {
            leaks.push(what);
        }
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
    assert!(leaks.is_empty(), "open, and the session got it: {leaks:?}");
}

child!(
    /// The command box over an open box: a snippet, or a tab that isn't connected yet, is chosen there. The box stays
    /// open, but the keyboard is in the session behind it.
    a_choice_in_the_command_box_leaves_the_keyboard_in_the_open_box,
    palette_child
);

#[gpui::test]
#[ignore = "child"]
fn palette_child(cx: &mut TestAppContext) {
    use myxterm_sessions::workspaces::{SavedPane, SavedTab, SavedWorkspace};
    keys(cx);
    let mut left = Vec::new();
    for choice in ["Zulu", "imported-000"] {
        let (ws, cx) = open(cx, 1);
        wide(&ws, cx);
        let _a = ssh_tab(&ws, "lab-a", cx);
        in_main_window(&ws, cx, |ws, window, cx| {
            let s = ws.snippets().expect("store");
            s.add("Zulu", "uptime").expect("add");
            let id = ws.saved_entries()[0].id.clone();
            let w = SavedWorkspace {
                tabs: vec![SavedTab {
                    panes: vec![SavedPane::session(&id, "imported-000", None)],
                    ..SavedTab::default()
                }],
                ..SavedWorkspace::default()
            };
            ws.add_cold_tabs(&w, false, false, window, cx);
            ws.open_editor(None, Vec::new(), window, cx);
        });
        cx.run_until_parked();
        chord("ctrl-shift-k", cx);
        cx.simulate_input(choice);
        chord("down", cx);
        enter(cx);
        cx.run_until_parked();
        assert!(box_open(&ws, cx), "the session window stays");
        let in_a_session = cx.update(|window, app| {
            let on = window.focused(app);
            ws.read(app).tabs.iter().any(|t| match t {
                Tab::Terminal(t) => {
                    let mut panes = t.panes.iter().map(|p| p.view.focus_handle(app));
                    panes.any(|h| Some(h) == on)
                }
                _ => false,
            })
        });
        if in_a_session {
            left.push(choice);
        }
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
    assert!(
        left.is_empty(),
        "the keyboard is behind the box after {left:?}"
    );
}

fn typing_in_a_field(cx: &mut VisualTestContext) -> bool {
    cx.update(|window, _| {
        let last = window.context_stack().last().cloned();
        last.is_some_and(|k| k.contains("TextInput"))
    })
}

/// What each of `terms` was sent.
fn got(terms: &[Term], cx: &mut VisualTestContext) -> Vec<String> {
    settle(cx);
    terms.iter().map(|t| t.typed()).collect()
}

/// A window with a terminal, and a split one in front of it that has the keyboard.
fn full(cx: &mut TestAppContext) -> (Entity<Workspace>, Vec<Term>, &mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(crate::bindings);
    cx.update(crate::text_input::bind_keys);
    let (ws, cx) = open(cx, 6);
    cx.simulate_resize(gpui::size(px(1200.0), px(760.0)));
    cx.update(|window, _| window.activate_window());
    let mut all = vec![ssh_tab(&ws, "lab-a", cx)];
    all.extend(tab(&ws, &[None, None], cx));
    ws.update(cx, |ws, cx| {
        ws.sidebar_open = true;
        cx.notify();
    });
    cx.run_until_parked();
    (ws, all, cx)
}

/// The Files dock of `t`'s pane shows a folder with two files.
fn dock(
    ws: &Entity<Workspace>,
    t: &Term,
    cx: &mut VisualTestContext,
) -> (Entity<FilesPanel>, Entity<FileConn>) {
    let dir = std::path::PathBuf::from(std::env::var("HOME").expect("home"));
    let names = ["report-a.txt", "report-b.txt"];
    let (files, fc) = in_main_window(ws, cx, |ws, window, cx| {
        let fc = cx.new(|_| FileConn::for_test("ops@lab-a", None, Conn::Ready, dir));
        let target = SshTarget {
            host: "lab-a".into(),
            user: Some("ops".into()),
            ..Default::default()
        };
        let files = cx.new(|cx| FilesPanel::new(fc.clone(), &target, cx));
        let ti = ws.tab_of_view(&t.view).expect("open");
        if let Some(Tab::Terminal(tt)) = ws.tabs.get_mut(ti) {
            let p = tt.panes.iter_mut().find(|p| p.view == t.view);
            let p = p.expect("pane");
            p.conn = Some(fc.clone());
            p.files = Some(files.clone());
            p.dock = Some(true);
        }
        ws.files_open = true;
        ws.wire_files(&t.view, &files, cx);
        files.update(cx, |p, cx| p.list_for_test(&names, window, cx));
        cx.notify();
        (files, fc)
    });
    cx.run_until_parked();
    // What it asked for when it was made is answered.
    let entries = names.map(|n| myxterm_files::FileEntry {
        name: n.to_string(),
        is_dir: false,
        is_symlink: false,
        size: 10,
        mtime: Some(1_700_000_000),
        permissions: Some(0o100644),
    });
    list(&fc, "/srv", entries.to_vec(), cx);
    (files, fc)
}

/// The server's answer: what is in folder `path`.
fn list(
    fc: &Entity<FileConn>,
    path: &str,
    entries: Vec<myxterm_files::FileEntry>,
    cx: &mut VisualTestContext,
) {
    fc.update(cx, |c, cx| {
        for generation in 0..=c.generation() + 1 {
            cx.emit(ConnEvent::Listing {
                generation,
                path: path.into(),
                entries: entries.clone(),
            });
        }
    });
    cx.run_until_parked();
}

// ----------------------------------------------------------------------- a menu opened by the press that goes there

child!(
    /// Right-click on a session > Delete…, answered; then Up and Enter to open the one above. The keys belong to the
    /// list, where the user is, and not to the terminal in front, whose shell would run its last command again.
    after_right_click_and_delete_the_keys_go_to_the_list,
    right_click_child
);

#[gpui::test]
#[ignore = "child"]
fn right_click_child(cx: &mut TestAppContext) {
    let (ws, terms, cx) = full(cx);
    let n = ws.read_with(cx, |ws, _| ws.saved_entries().len());
    let i = ws.update(cx, |ws, _| {
        ws.refresh_tree();
        let session = |i: &usize| {
            let key = ws.key_at(*i);
            matches!(key, Some(crate::session_tree::Key::Session(_)))
        };
        (0..ws.tree.rows.len()).rfind(session).expect("a session")
    });
    let row = bounds(format!("session-row-{i}"), cx);
    press(row.center(), MouseButton::Right, cx);
    // What the click on the menu's row does.
    in_main_window(&ws, cx, |ws, window, cx| {
        let Some(MenuTarget::Session(id)) = ws.menu.as_ref().map(|m| m.target.clone()) else {
            panic!("the session's menu");
        };
        ws.session_menu_key(&id, "d", window, cx);
    });
    cx.run_until_parked();
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    chord("tab", cx);
    chord("enter", cx);
    let (left, open) = ws.read_with(cx, |ws, _| {
        (ws.saved_entries().len(), ws.tree.confirm.is_some())
    });
    assert_eq!((left, open), (n - 1, false), "it is deleted");
    terms.iter().for_each(|t| t.clear());
    chord("up", cx);
    chord("enter", cx);
    assert_eq!(got(&terms, cx), ["", "", ""], "what the sessions got");
}

child!(
    /// The same in the Files dock: right-click on a file > Delete, and the question is answered with Tab and Enter, as
    /// its hint says.
    a_question_of_the_dock_opened_by_right_click_is_answered_by_the_keyboard,
    dock_menu_child
);

#[gpui::test]
#[ignore = "child"]
fn dock_menu_child(cx: &mut TestAppContext) {
    let (ws, terms, cx) = full(cx);
    wide(&ws, cx);
    let (files, _fc) = dock(&ws, &terms[1], cx);
    in_main_window(&ws, cx, |ws, window, cx| ws.refocus_active(window, cx));
    cx.run_until_parked();
    // A file, wherever the dock draws it.
    let on_a_file = |cx: &mut VisualTestContext| {
        ws.read_with(cx, |ws, cx| {
            let menu = ws.menu.as_ref().map(|m| &m.target);
            let rows = files.read(cx).menu_rows(cx);
            let rename = rows.iter().find(|r| r.act == FileAct::Rename);
            matches!(menu, Some(MenuTarget::Files(..)))
                && rename.is_some_and(|r| r.blocked.is_none())
        })
    };
    let found = (10..50).any(|y| {
        let at = gpui::point(px(1650.0), px(y as f32 * 12.0));
        press(at, MouseButton::Right, cx);
        HeldKeys::hands_off(cx);
        if on_a_file(cx) {
            return true;
        }
        in_main_window(&ws, cx, |ws, window, cx| {
            ws.dismiss_tab_menu(window, cx);
            ws.refocus_active(window, cx);
        });
        cx.run_until_parked();
        false
    });
    assert!(found, "a file's menu is open");
    // What the click on the menu's row does.
    in_main_window(&ws, cx, |ws, window, cx| {
        ws.run_files_menu(FileAct::Delete, window, cx)
    });
    cx.run_until_parked();
    let asks = |cx: &mut VisualTestContext| {
        let armed = files.read_with(cx, |p, _| p.delete_armed_for_test());
        armed.is_some()
    };
    assert!(asks(cx), "the dock asks");
    terms.iter().for_each(|t| t.clear());
    chord("tab", cx);
    chord("enter", cx);
    assert_eq!(got(&terms, cx), ["", "", ""], "what the sessions got");
    assert!(!asks(cx), "it is answered");
}

// ----------------------------------------------------------------------------- a field that goes away by itself

child!(
    /// The user types a file's new name in the dock, and the connection is lost: the field goes, and the rest of the name
    /// with its Enter must not be run by the session's shell. The other fields of the dock are no different.
    a_field_of_the_dock_that_is_lost_sends_nothing_to_the_session,
    lost_field_child
);

#[gpui::test]
#[ignore = "child"]
fn lost_field_child(cx: &mut TestAppContext) {
    let (ws, terms, cx) = full(cx);
    wide(&ws, cx);
    let mut wrong = Vec::new();
    for (name, field) in [
        ("rename", "f2"),
        ("new folder", "ctrl-shift-n"),
        ("path", "ctrl-l"),
        ("permissions", "ctrl-i"),
    ] {
        let (_files, fc) = dock(&ws, &terms[1], cx);
        // The first row goes up a folder.
        chord("down", cx);
        chord("down", cx);
        chord(field, cx);
        assert!(typing_in_a_field(cx), "{name}: it has the keyboard");
        cx.simulate_input("new");
        terms.iter().for_each(|t| t.clear());
        fc.update(cx, |c, cx| {
            c.conn = Conn::Unavailable("The server closed the channel".into());
            cx.emit(ConnEvent::State);
        });
        cx.run_until_parked();
        cx.simulate_input("name");
        enter(cx);
        HeldKeys::hands_off(cx);
        let got = got(&terms, cx);
        if got.iter().any(|g| !g.is_empty()) {
            wrong.push((name, got));
        }
    }
    assert!(wrong.is_empty(), "what the sessions got: {wrong:?}");
}

child!(
    /// The same when the dock follows the terminal's folder and another one's files arrive during a rename.
    another_folder_during_a_rename_sends_nothing_to_the_session,
    other_folder_child
);

#[gpui::test]
#[ignore = "child"]
fn other_folder_child(cx: &mut TestAppContext) {
    let (ws, terms, cx) = full(cx);
    wide(&ws, cx);
    let (_files, fc) = dock(&ws, &terms[1], cx);
    chord("down", cx);
    chord("down", cx);
    chord("f2", cx);
    assert!(typing_in_a_field(cx), "the name has the keyboard");
    cx.simulate_input("new");
    terms.iter().for_each(|t| t.clear());
    list(&fc, "/srv/www", Vec::new(), cx);
    cx.simulate_input("name");
    enter(cx);
    assert_eq!(got(&terms, cx), ["", "", ""], "what the sessions got");
}

// -------------------------------------------------------------------------------------------- Tab in a box

child!(
    /// Tab on the last control of a box goes to its first one, as in the session window, and Shift+Tab back.
    tab_goes_round_in_a_box,
    round_child
);

#[gpui::test]
#[ignore = "child"]
fn round_child(cx: &mut TestAppContext) {
    let (ws, _terms, cx) = full(cx);
    let mut stuck = Vec::new();
    for name in ["snippet", "history", "workspace name"] {
        for key in ["tab", "shift-tab"] {
            in_main_window(&ws, cx, |ws, window, cx| match name {
                "snippet" => ws.edit_snippet(None, "", window, cx),
                "history" => ws.open_history(window, cx),
                _ => ws.open_name_sheet(workspaces_view::NameMode::SaveWorkspace, window, cx),
            });
            cx.run_until_parked();
            let mut last = None;
            for _ in 0..12 {
                let on = cx.update(|window, cx| window.focused(cx));
                if on == last {
                    stuck.push((name, key));
                    break;
                }
                last = on;
                chord(key, cx);
            }
            chord("escape", cx);
        }
    }
    assert!(stuck.is_empty(), "no way on from here: {stuck:?}");
}

// ------------------------------------------------------------------- a press on a button beside the terminals

fn click_at(x: f32, y: f32, cx: &mut VisualTestContext) {
    press(gpui::point(px(x), px(y)), MouseButton::Left, cx);
    HeldKeys::hands_off(cx);
}

/// Types a letter: which of `terms` got it.
fn letter(terms: &[Term], cx: &mut VisualTestContext) -> Vec<String> {
    settle(cx);
    terms.iter().for_each(|t| t.clear());
    cx.simulate_input("k");
    HeldKeys::hands_off(cx);
    settle(cx);
    terms.iter().map(|t| t.typed()).collect()
}

/// A window of 1200 x 760 with a terminal, and a split one in front of it that has the keyboard.
fn with_bar(cx: &mut TestAppContext) -> (Entity<Workspace>, Vec<Term>, &mut VisualTestContext) {
    cx.executor().allow_parking();
    cx.update(crate::bindings);
    cx.update(crate::text_input::bind_keys);
    let (ws, cx) = open(cx, 6);
    cx.simulate_resize(gpui::size(px(1200.0), px(760.0)));
    cx.update(|window, _| window.activate_window());
    let mut all = vec![ssh_tab(&ws, "lab-a", cx)];
    all.extend(tab(&ws, &[None, None], cx));
    ws.update(cx, |ws, cx| {
        ws.bar_pinned = true;
        ws.sidebar_open = true;
        cx.notify();
    });
    cx.run_until_parked();
    (ws, all, cx)
}

child!(
    /// The search button of the toolbar, then Esc: the user is back in the terminal they came from.
    the_search_box_opened_from_the_toolbar_gives_the_keyboard_back,
    search_child
);

#[gpui::test]
#[ignore = "child"]
fn search_child(cx: &mut TestAppContext) {
    let (ws, terms, cx) = with_bar(cx);
    click_at(880.0, 18.0, cx);
    assert!(ws.read_with(cx, |ws, _| ws.palette.is_some()), "it is open");
    chord("escape", cx);
    assert!(ws.read_with(cx, |ws, _| ws.palette.is_none()));
    assert_eq!(letter(&terms, cx), ["", "k", ""], "what the sessions got");
}

child!(
    /// Multi-input is turned on with its button: what is typed next goes to both panes.
    multi_input_turned_on_in_the_toolbar_gets_what_is_typed,
    multi_child
);

#[gpui::test]
#[ignore = "child"]
fn multi_child(cx: &mut TestAppContext) {
    let (ws, terms, cx) = with_bar(cx);
    click_at(490.0, 18.0, cx);
    let on = |cx: &mut VisualTestContext| {
        ws.read_with(cx, |ws, _| {
            matches!(&ws.tabs[ws.active_of(ws.front_strip())], Tab::Terminal(t) if t.broadcast == crate::multi_input::Broadcast::On)
        })
    };
    assert!(on(cx), "it is on");
    assert_eq!(letter(&terms, cx), ["", "k", "k"], "what the sessions got");
}

child!(
    /// Edit > Clear in the menu bar: the terminal is cleared, and the user types on in it.
    a_command_of_the_menu_bar_gives_the_keyboard_back,
    menu_child
);

#[gpui::test]
#[ignore = "child"]
fn menu_child(cx: &mut TestAppContext) {
    let (ws, terms, cx) = with_bar(cx);
    let mut lost = Vec::new();
    let rows = crate::palette::commands();
    let rows = rows
        .iter()
        .filter(|c| c.section == crate::palette::EDIT && c.menu);
    for (n, c) in rows.enumerate() {
        if !["a-paste", "a-clear", "a-copy-output"].contains(&c.id) {
            continue;
        }
        in_main_window(&ws, cx, |ws, window, cx| ws.refocus_active(window, cx));
        cx.run_until_parked();
        click_at(90.0, 18.0, cx);
        let at = ws.read_with(cx, |ws, _| ws.menu.as_ref().map(|m| m.at));
        let at = at.expect("the menu is open");
        let row = f32::from(at.y) + 5.0 + 28.0 * n as f32 + 14.0;
        click_at(f32::from(at.x) + 60.0, row, cx);
        assert!(ws.read_with(cx, |ws, _| ws.menu.is_none()), "{}", c.id);
        if letter(&terms, cx) != ["", "k", ""] {
            lost.push(c.id);
        }
    }
    assert!(lost.is_empty(), "nothing can be typed after {lost:?}");
}

child!(
    /// The cross of a tab, and the question is answered: the user types in the tab that is in front then, also when they
    /// thought better of it.
    a_tab_closed_with_its_cross_gives_the_next_one_the_keyboard,
    cross_child
);

#[gpui::test]
#[ignore = "child"]
fn cross_child(cx: &mut TestAppContext) {
    let (ws, terms, cx) = with_bar(cx);
    let i = ws.read_with(cx, |ws, _| ws.active_of(ws.front_strip()));
    let mut got = Vec::new();
    for keys in [&["escape"][..], &["tab", "enter"]] {
        in_main_window(&ws, cx, |ws, window, cx| ws.refocus_active(window, cx));
        cx.run_until_parked();
        let pill = bounds(format!("tab-pill-{i}"), cx);
        click_at(
            f32::from(pill.right()) - 15.0,
            f32::from(pill.center().y),
            cx,
        );
        assert!(ws.read_with(cx, |ws, _| ws.pending_close.is_some()));
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        keys.iter().for_each(|k| chord(k, cx));
        got.push(letter(&terms, cx));
    }
    assert_eq!(
        got,
        [["", "k", ""], ["k", "", ""]],
        "what the sessions got after Esc, and after it was closed"
    );
}

child!(
    /// A banner is dismissed: the user types on in the terminal.
    a_banner_that_is_dismissed_gives_the_keyboard_back,
    banner_child
);

#[gpui::test]
#[ignore = "child"]
fn banner_child(cx: &mut TestAppContext) {
    let (ws, terms, cx) = with_bar(cx);
    ws.update(cx, |ws, cx| {
        ws.banner = Some("Something didn't work.".into());
        cx.notify();
    });
    cx.run_until_parked();
    let bar = bounds("banner-bar".into(), cx);
    click_at(f32::from(bar.right()) - 23.0, f32::from(bar.center().y), cx);
    assert!(ws.read_with(cx, |ws, _| ws.banner.is_none()), "it is gone");
    assert_eq!(letter(&terms, cx), ["", "k", ""], "what the sessions got");
}

child!(
    /// The user types in the find bar, looks at the command history and leaves it with Esc: the rest of the word belongs to
    /// the find bar, and not to the session, where Enter would run it.
    a_box_over_the_find_bar_gives_it_the_keyboard_back,
    find_child
);

#[gpui::test]
#[ignore = "child"]
fn find_child(cx: &mut TestAppContext) {
    let (ws, terms, cx) = with_bar(cx);
    cx.dispatch_action(crate::Find);
    cx.run_until_parked();
    cx.simulate_input("err");
    in_main_window(&ws, cx, |ws, window, cx| ws.open_history(window, cx));
    cx.run_until_parked();
    chord("escape", cx);
    assert!(ws.read_with(cx, |ws, _| ws.history_sheet.is_none()));
    settle(cx);
    terms.iter().for_each(|t| t.clear());
    cx.simulate_input("or");
    enter(cx);
    HeldKeys::hands_off(cx);
    settle(cx);
    let got: Vec<String> = terms.iter().map(|t| t.typed()).collect();
    assert_eq!(got, ["", "", ""], "what the sessions got");
}

child!(
    /// The settings are closed by key while one of their controls has the keyboard: the user types in the terminal that is
    /// in front then.
    settings_closed_by_key_give_the_terminal_the_keyboard,
    settings_child
);

#[gpui::test]
#[ignore = "child"]
fn settings_child(cx: &mut TestAppContext) {
    let (ws, terms, cx) = with_bar(cx);
    in_main_window(&ws, cx, |ws, window, cx| ws.open_settings(window, cx));
    cx.run_until_parked();
    chord("tab", cx);
    cx.dispatch_action(crate::CloseTab);
    cx.run_until_parked();
    let front = ws.read_with(cx, |ws, _| {
        matches!(ws.tabs[ws.active_of(ws.front_strip())], Tab::Terminal(_))
    });
    assert!(front, "a terminal is in front");
    assert_eq!(letter(&terms, cx), ["", "k", ""], "what the sessions got");
}

child!(
    /// The same for a tab that is closed by key while its Files dock has the keyboard.
    a_tab_closed_from_its_files_gives_the_next_one_the_keyboard,
    files_child
);

#[gpui::test]
#[ignore = "child"]
fn files_child(cx: &mut TestAppContext) {
    use crate::file_conn::{Conn, FileConn};
    let (ws, terms, cx) = with_bar(cx);
    let dir = std::path::PathBuf::from(std::env::var("HOME").expect("home"));
    in_main_window(&ws, cx, |ws, window, cx| {
        let ti = ws.tab_of_view(&terms[0].view).expect("open");
        ws.activate(ti, window, cx);
        let fc = cx.new(|_| FileConn::for_test("ops@lab-a", None, Conn::Ready, dir));
        let target = SshTarget {
            host: "lab-a".into(),
            user: Some("ops".into()),
            ..Default::default()
        };
        let files = cx.new(|cx| FilesPanel::new(fc.clone(), &target, cx));
        if let Some(Tab::Terminal(t)) = ws.tabs.get_mut(ti) {
            let p = &mut t.panes[0];
            (p.conn, p.files, p.dock) = (Some(fc), Some(files.clone()), Some(true));
        }
        ws.files_open = true;
        ws.wire_files(&terms[0].view, &files, cx);
        // Its list has the keyboard.
        files.update(cx, |p, cx| p.list_for_test(&["a.txt"], window, cx));
        cx.notify();
    });
    cx.run_until_parked();
    cx.dispatch_action(crate::CloseTab);
    cx.run_until_parked();
    assert!(ws.read_with(cx, |ws, _| ws.pending_close.is_some()));
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    chord("tab", cx);
    chord("enter", cx);
    assert_eq!(
        ws.read_with(cx, |ws, _| ws.tab_of_view(&terms[0].view)),
        None
    );
    assert_eq!(letter(&terms, cx), ["", "k", ""], "what the sessions got");
}
