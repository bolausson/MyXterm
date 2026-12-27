//! The transfers under the files (SFTP-110): their height, their handle and the scroll bars, in the real window.

use super::*;
use crate::commander::CommanderView;
use crate::file_conn::{ConflictCard, Conn, FileConn};
use crate::page_scroll::PageScroll;
use crate::transfers_pane::{Host, Kept, LEAST, Place, kept};

macro_rules! child {
    ($(#[$doc:meta])* $name:ident, $child:ident) => {
        $(#[$doc])*
        #[test]
        fn $name() {
            in_profile(concat!("workspace::tab_group_tests::around::side_handles::transfers::", stringify!($child)));
        }
    };
}

const HANDLE: &str = "transfers-handle";
const ARROW: &str = "transfers-arrow";
const ROWS: &str = "transfers-list";
const TITLE: &str = "transfers-title";

struct Files {
    panel: Entity<FilesPanel>,
    fc: Entity<FileConn>,
}

/// The tab of `t` has a Files panel with sixty files, which is open; the terminal has the keyboard.
fn with_files(ws: &Entity<Workspace>, t: &Term, cx: &mut VisualTestContext) -> Files {
    let i = place(ws, &t.view, cx).0;
    let dir = myxterm_sessions::data_dir().expect("the throw-away profile");
    let files = in_main_window(ws, cx, |ws, window, cx| {
        let fc = cx.new(|_| FileConn::for_test("ops@lab-a", None, Conn::Ready, dir));
        let target = SshTarget {
            host: "lab-a".into(),
            user: Some("ops".into()),
            ..Default::default()
        };
        let panel = cx.new(|cx| FilesPanel::new(fc.clone(), &target, cx));
        if let Some(Tab::Terminal(t)) = ws.tabs.get_mut(i) {
            let p = &mut t.panes[0];
            (p.conn, p.files) = (Some(fc.clone()), Some(panel.clone()));
        }
        ws.wire_files(&t.view, &panel, cx);
        ws.files_open = true;
        let names: Vec<String> = (0..60).map(|n| format!("file-{n:02}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        panel.update(cx, |p, cx| p.list_for_test(&names, window, cx));
        window.focus(&t.view.focus_handle(cx), cx);
        cx.notify();
        Files { panel, fc }
    });
    cx.run_until_parked();
    files
}

/// `n` running transfers.
fn run(fc: &Entity<FileConn>, n: u64, cx: &mut VisualTestContext) {
    fc.update(cx, |c, cx| {
        let items = (1..=n).map(|id| (id, format!("copy-{id}"), 10)).collect();
        let copy = myxterm_files::Mode::Copy;
        c.transfers.started(items, true, copy, "/srv".into());
        cx.notify();
    });
    cx.run_until_parked();
}

fn fail(fc: &Entity<FileConn>, id: u64, cx: &mut VisualTestContext) {
    fc.update(cx, |c, cx| {
        c.transfers.on_event(&myxterm_files::Event::TransferFailed {
            id,
            name: format!("copy-{id}"),
            message: "no space left".into(),
        });
        cx.notify();
    });
    cx.run_until_parked();
}

fn ask(fc: &Entity<FileConn>, id: u64, cx: &mut VisualTestContext) {
    fc.update(cx, |c, cx| {
        c.transfers.conflicts.push(ConflictCard {
            id,
            name: format!("copy-{id}"),
            upload: true,
            target: format!("/srv/copy-{id}"),
            local: (1, None),
            remote: (2, None),
            folder: None,
        });
        cx.notify();
    });
    cx.run_until_parked();
}

fn height(id: &str, cx: &mut VisualTestContext) -> f32 {
    f32::from(bounds(id.into(), cx).size.height)
}

fn now(place: Place, cx: &mut VisualTestContext) -> Kept {
    cx.run_until_parked();
    cx.update(|_, cx| kept(place, cx))
}

/// Takes the strip left of its arrow (or the arrow) to `y`; `see` looks before the button comes up.
fn take_to(
    what: &str,
    y: f32,
    cx: &mut VisualTestContext,
    see: impl FnOnce(&mut VisualTestContext),
) {
    let b = bounds(what.into(), cx);
    let x = match what {
        HANDLE => b.left() + px(20.0),
        _ => b.center().x,
    };
    let from = gpui::point(x, b.center().y);
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    for k in 1..=5 {
        let to = f32::from(from.y) + (y - f32::from(from.y)) * k as f32 / 5.0;
        cx.simulate_mouse_move(at(f32::from(x), to), MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
    }
    see(cx);
    cx.simulate_mouse_up(at(f32::from(x), y), MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

/// Where the handle must go for rows of `h` px.
fn for_rows(h: f32, cx: &mut VisualTestContext) -> f32 {
    let b = bounds("transfers-pane".into(), cx);
    f32::from(b.bottom()) - h - 24.0 - 4.0
}

fn typed(t: &Term, cx: &mut VisualTestContext) -> String {
    t.clear();
    types("k", cx);
    HeldKeys::hands_off(cx);
    t.typed()
}

/// The middle of the thumb of the bar beside what `handle` scrolls.
fn thumb(handle: &gpui::ScrollHandle) -> Option<Point<Pixels>> {
    let mut bar = PageScroll::new();
    bar.handle = handle.clone();
    bar.thumb_centre()
}

child!(
    /// Drag, down to the title row, back, limits, the usual height, and the next start.
    the_transfers_are_dragged_folded_and_opened,
    drag_child
);

#[gpui::test]
#[ignore = "child"]
fn drag_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let t = ssh_tab(&ws, "lab-a", cx);
    let f = with_files(&ws, &t, cx);
    assert!(!shown(HANDLE, cx), "nothing to show");
    run(&f.fc, 1, cx);
    assert!(height(ROWS, cx) < 60.0, "as high as it needs");
    f.fc.update(cx, |c, _| c.transfers.active.clear());
    run(&f.fc, 40, cx);
    assert_eq!(height(ROWS, cx), 150.0, "and no higher");
    let y = for_rows(220.0, cx);
    take_to(HANDLE, y, cx, |cx| {
        assert_eq!(height(ROWS, cx), 220.0);
        assert_eq!(
            crate::app_settings::load().0.transfers_height,
            None,
            "not yet"
        );
    });
    let saved = crate::app_settings::load().0;
    assert_eq!(
        (saved.transfers_height, saved.transfers_folded),
        (Some(220), false)
    );
    // Two rows stay until half of them would be left; then only the title does, at once.
    let y = for_rows(40.0, cx);
    take_to(HANDLE, y, cx, |_| {});
    assert_eq!(height(ROWS, cx), LEAST);
    let y = for_rows(220.0, cx);
    take_to(HANDLE, y, cx, |_| {});
    let y = for_rows(5.0, cx);
    take_to(HANDLE, y, cx, |cx| {
        assert!(!shown(ROWS, cx) && shown(TITLE, cx) && shown("transfers-pause", cx));
        assert!(!now(Place::Dock, cx).folded, "nothing holds yet");
    });
    let folded = Kept {
        height: Some(220.0),
        folded: true,
    };
    assert_eq!(now(Place::Dock, cx), folded);
    assert!(crate::app_settings::load().0.transfers_folded);
    // The arrow opens it at its last height and folds it.
    press_what(ARROW, cx);
    assert_eq!(height(ROWS, cx), 220.0);
    press_what(ARROW, cx);
    assert!(!shown(ROWS, cx));
    // Folded, the strip and the arrow can be dragged up.
    let y = for_rows(180.0, cx);
    take_to(ARROW, y, cx, |_| {});
    assert_eq!(height(ROWS, cx), 180.0);
    // As high as it gets: four files stay.
    take_to(HANDLE, 0.0, cx, |_| {});
    let list = f.panel.read_with(cx, |p, _| p.list_scroll_for_test());
    let files = f32::from(list.bounds().size.height);
    assert!((96.0..=100.0).contains(&files), "{files}");
    // A double click on the strip: as high as it needs.
    let b = bounds(HANDLE.into(), cx);
    for click_count in [1, 2] {
        cx.simulate_event(MouseDownEvent {
            position: gpui::point(b.left() + px(20.0), b.center().y),
            button: MouseButton::Left,
            click_count,
            ..Default::default()
        });
        cx.simulate_mouse_up(b.center(), MouseButton::Left, Modifiers::none());
    }
    assert_eq!(
        (now(Place::Dock, cx).height, height(ROWS, cx)),
        (None, 150.0)
    );
    // All of it by mouse: the terminal has the keyboard, and no file was chosen.
    assert_eq!(typed(&t, cx), "k");
    assert!(f.panel.read_with(cx, |p, _| p.marked_for_test().is_empty()));
    // The session list on the right and hidden: its arrow is at the window's edge, beside the bars and not on them.
    ws.update(cx, |ws, cx| {
        (ws.sidebar_right, ws.sidebar_open) = (true, false);
        cx.notify();
    });
    let edge = bounds(arrow(LIST), cx).left();
    let rows = f.panel.read_with(cx, |p, _| p.pane().scroll.clone());
    for (what, h) in [("files", &list), ("transfers", &rows)] {
        assert_eq!(h.bounds().right(), edge, "{what}");
    }
    // The next start.
    ws.update(cx, |ws, _| ws.save_settings());
    assert_eq!(crate::app_settings::load().0.transfers_height, None);
}

fn press_what(id: &str, cx: &mut VisualTestContext) {
    let b = bounds(id.into(), cx).center();
    click(b, cx);
}

child!(
    /// Heights from a settings file that somebody wrote by hand, and a window that gets low: two transfers and some files
    /// stay in sight, and nothing is drawn over the rest.
    odd_heights_and_low_windows_leave_room,
    odd_child
);

#[gpui::test]
#[ignore = "child"]
fn odd_child(cx: &mut TestAppContext) {
    let dir = myxterm_sessions::data_dir().expect("the throw-away profile");
    std::fs::create_dir_all(&dir).expect("its folder");
    let text = "transfers_height = 65535\ncommander_transfers_height = 0\n";
    std::fs::write(dir.join("settings.toml"), text).expect("settings");
    let (ws, cx) = start(cx);
    let t = ssh_tab(&ws, "lab-a", cx);
    let f = with_files(&ws, &t, cx);
    run(&f.fc, 40, cx);
    let list = f.panel.read_with(cx, |p, _| p.list_scroll_for_test());
    for h in [900.0, 600.0, 480.0] {
        cx.simulate_resize(gpui::size(px(1800.0), px(h)));
        cx.run_until_parked();
        let (dock, pane) = (
            bounds("files-dock-0".into(), cx),
            bounds("transfers-pane".into(), cx),
        );
        let files = list.bounds();
        assert!(files.size.height >= px(90.0), "{h}: {files:?}");
        assert!(height(ROWS, cx) >= LEAST, "{h}");
        assert!(
            files.bottom() <= pane.top() && pane.bottom() <= dock.bottom(),
            "{h}"
        );
    }
    // One step from what is seen, not from the number in the file.
    let seen = height(ROWS, cx);
    cx.dispatch_action(crate::ShorterTransfers);
    assert_eq!(
        now(Place::Dock, cx).height,
        Some((seen - 40.0).max(LEAST).round())
    );
    cx.simulate_resize(gpui::size(px(1800.0), px(900.0)));
    cx.update(|_, cx| {
        let none = Kept {
            height: Some(0.0),
            folded: false,
        };
        crate::transfers_pane::keep(Place::Dock, none, cx)
    });
    assert_eq!(height(ROWS, cx), LEAST);
}

child!(
    /// Folded, the title row says that a question waits and that something failed. The question takes no key that nobody
    /// sees arrive; a click on the word shows it.
    a_folded_list_says_what_happened,
    folded_child
);

#[gpui::test]
#[ignore = "child"]
fn folded_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let t = ssh_tab(&ws, "lab-a", cx);
    let f = with_files(&ws, &t, cx);
    run(&f.fc, 3, cx);
    press_what(ARROW, cx);
    assert!(!shown("transfers-asks", cx) && !shown("transfers-failed", cx));
    in_main_window(&ws, cx, |_, window, cx| {
        f.panel
            .update(cx, |p, cx| p.list_for_test(&["a"], window, cx))
    });
    ask(&f.fc, 1, cx);
    fail(&f.fc, 2, cx);
    assert!(shown("transfers-asks", cx) && shown("transfers-failed", cx));
    assert!(!shown(ROWS, cx) && shown("transfers-pause", cx));
    let keyboard = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.update(|window, cx| f.panel.read(cx).keyboard_for_test(window))
    };
    assert_eq!(keyboard(cx), (true, false), "stays in the list");
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(5));
    cx.simulate_keystrokes("tab");
    HeldKeys::hands_off(cx);
    cx.simulate_keystrokes("enter");
    HeldKeys::hands_off(cx);
    let waits = |cx: &mut VisualTestContext| f.fc.read_with(cx, |c, _| c.transfers.conflicts.len());
    assert_eq!(waits(cx), 1, "not answered unseen");
    press_what("transfers-asks", cx);
    assert!(shown(ROWS, cx) && !shown("transfers-asks", cx));
    assert!(height(ROWS, cx) >= 140.0, "all of the question");
    // It takes the keyboard from the list as always, and gives it back when it is folded away.
    assert_eq!(keyboard(cx), (false, true));
    press_what(ARROW, cx);
    assert_eq!(keyboard(cx), (true, false));
    assert_eq!(waits(cx), 1);
}

child!(
    /// The bars of both lists: there, where nothing else is, dragged and pressed beside the thumb; the terminal keeps the
    /// keyboard and no row is chosen. In a tab group that isn't the marked one, too.
    both_lists_have_a_bar_that_takes_no_keyboard,
    bars_child
);

#[gpui::test]
#[ignore = "child"]
fn bars_child(cx: &mut TestAppContext) {
    use crate::file_list::{INSET_X, PAD_X};
    // As wide as the thumb gets, it is beside the last column.
    const { assert!(crate::page_scroll::REACH <= INSET_X + PAD_X) };
    let (ws, cx) = start(cx);
    let a = ssh_tab(&ws, "lab-a", cx);
    let other = ssh_tab(&ws, "lab-b", cx);
    split_off(&ws, &other, Side::Right, cx);
    let f = with_files(&ws, &a, cx);
    run(&f.fc, 40, cx);
    in_main_window(&ws, cx, |ws, window, cx| ws.focus_group(1, window, cx));
    cx.run_until_parked();
    let (files, rows) = f.panel.read_with(cx, |p, _| {
        (p.list_scroll_for_test(), p.pane().scroll.clone())
    });
    for (what, h) in [("files", files), ("transfers", rows)] {
        let top = thumb(&h).unwrap_or_else(|| panic!("{what}: a bar"));
        cx.simulate_mouse_down(top, MouseButton::Left, Modifiers::none());
        for by in [20.0, 60.0] {
            let to = gpui::point(top.x, top.y + px(by));
            cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
            cx.run_until_parked();
        }
        cx.simulate_mouse_up(top, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        let dragged = h.offset().y;
        assert!(dragged < px(-50.0), "{what}: {dragged:?}");
        // Beside the thumb: a screen further.
        let b = h.bounds();
        click(gpui::point(top.x, b.bottom() - px(4.0)), cx);
        let paged = h.offset().y;
        assert!(paged < dragged, "{what}");
        let most = -h.max_offset().y;
        assert!(paged == most || dragged - paged == b.size.height, "{what}");
        assert_eq!(front(&ws, cx), 1, "{what}: the other group stays marked");
        assert_eq!(typed(&other, cx), "k", "{what}");
    }
    assert!(f.panel.read_with(cx, |p, _| p.marked_for_test().is_empty()));
    // The handle and its arrow leave the group in front, too.
    let y = for_rows(100.0, cx);
    take_to(HANDLE, y, cx, |_| {});
    press_what(ARROW, cx);
    assert_eq!((front(&ws, cx), typed(&other, cx)), (1, "k".into()));
}

child!(
    /// Nothing is drawn while nobody touches them.
    idle_transfers_draw_nothing,
    idle_child
);

#[gpui::test]
#[ignore = "child"]
fn idle_child(cx: &mut TestAppContext) {
    use crate::workspace::tab_window::hooks::renders;
    let (ws, cx) = start(cx);
    let t = ssh_tab(&ws, "lab-a", cx);
    let f = with_files(&ws, &t, cx);
    run(&f.fc, 40, cx);
    let main = ws.read_with(cx, |ws, _| ws.main).window_id();
    for _ in 0..2 {
        press_what(ARROW, cx);
        let wait = std::time::Duration::from_secs(20);
        cx.executor().advance_clock(wait);
        settle(cx);
        let before = (
            renders(main),
            f.panel.read_with(cx, |p, _| p.renders_for_test()),
        );
        cx.executor().advance_clock(wait);
        settle(cx);
        let after = (
            renders(main),
            f.panel.read_with(cx, |p, _| p.renders_for_test()),
        );
        assert_eq!(before, after);
    }
}

child!(
    /// The keyboard's commands, in the Files panel and in a Commander, which has a height of its own. A Commander's list
    /// gets the keyboard from a queue that folds; Shift+Tab unfolds it.
    the_commander_has_the_same_and_the_keyboard_does_it_all,
    commander_child
);

#[gpui::test]
#[ignore = "child"]
fn commander_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let t = ssh_tab(&ws, "lab-a", cx);
    cx.dispatch_action(crate::FoldTransfers);
    assert_eq!(now(Place::Dock, cx), Kept::default(), "there are none");
    assert!(ws.read_with(cx, |ws, _| ws.info.is_some() || !ws.toasts.is_empty()));
    let f = with_files(&ws, &t, cx);
    run(&f.fc, 40, cx);
    cx.dispatch_action(crate::TallerTransfers);
    assert_eq!(height(ROWS, cx), 190.0);
    cx.dispatch_action(crate::FoldTransfers);
    assert!(!shown(ROWS, cx));
    cx.dispatch_action(crate::ShorterTransfers);
    assert_eq!(height(ROWS, cx), 190.0, "shown first");
    cx.dispatch_action(crate::ShorterTransfers);
    assert_eq!(height(ROWS, cx), 150.0);
    assert_eq!(typed(&t, cx), "k");
    let v = in_main_window(&ws, cx, |ws, window, cx| {
        let v =
            cx.new(|cx| CommanderView::new(f.fc.clone(), t.view.downgrade(), "lab-a".into(), cx));
        let i = ws.push_tab(MAIN_STRIP, Tab::Commander(v.clone()));
        ws.activate(i, window, cx);
        v
    });
    cx.run_until_parked();
    assert_eq!(height("cmd-queue", cx), 140.0, "its own");
    let y = for_rows(200.0, cx);
    take_to(HANDLE, y, cx, |_| {});
    assert_eq!(height("cmd-queue", cx), 200.0);
    assert_eq!(now(Place::Dock, cx).height, Some(150.0));
    let saved = crate::app_settings::load().0;
    assert_eq!(
        (saved.transfers_height, saved.commander_transfers_height),
        (Some(150), Some(200))
    );
    assert!(thumb(&v.read_with(cx, |v, _| v.pane().scroll.clone())).is_some());
    let in_queue = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.update(|window, cx| v.read(cx).queue_has_keyboard_for_test(window))
    };
    in_main_window(&ws, cx, |_, window, cx| {
        v.update(cx, |v, cx| assert!(v.enter_queue_for_test(window, cx)))
    });
    assert!(in_queue(cx));
    press_what(ARROW, cx);
    assert!(!shown("cmd-queue", cx) && !in_queue(cx));
    assert!(cx.update(|window, cx| v.read(cx).list_has_keyboard_for_test(window, cx)));
    in_main_window(&ws, cx, |_, window, cx| {
        v.update(cx, |v, cx| assert!(v.enter_queue_for_test(window, cx)))
    });
    assert!(shown("cmd-queue", cx) && in_queue(cx));
}

/// A click at `p` as the system sends it, the second one of a double click (`n` = 2) with its count.
fn quick_clicks(p: Point<Pixels>, n: usize, cx: &mut VisualTestContext) {
    for click_count in 1..=n {
        cx.simulate_event(MouseDownEvent {
            position: p,
            button: MouseButton::Left,
            click_count,
            ..Default::default()
        });
        cx.run_until_parked();
        cx.simulate_event(gpui::MouseUpEvent {
            position: p,
            button: MouseButton::Left,
            click_count,
            ..Default::default()
        });
        cx.run_until_parked();
    }
}

child!(
    /// A click on "1 QUESTION" shows the question. The second press of a double click is for nothing, as on the arrow:
    /// what is under the pointer now nobody has read.
    a_double_click_on_the_word_answers_no_question,
    double_child
);

#[gpui::test]
#[ignore = "child"]
fn double_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let t = ssh_tab(&ws, "lab-a", cx);
    let f = with_files(&ws, &t, cx);
    let mut got = Vec::new();
    for clicks in [1, 2] {
        for width in [240.0, 280.0, 320.0] {
            for height in [156.0, 170.0, 184.0, 212.0] {
                ws.update(cx, |ws, cx| {
                    ws.files_width = Some(width);
                    cx.notify();
                });
                f.fc.update(cx, |c, cx| {
                    c.transfers = Default::default();
                    cx.notify();
                });
                run(&f.fc, 3, cx);
                ask(&f.fc, 1, cx);
                cx.update(|_, cx| {
                    let folded = Kept {
                        height: Some(height),
                        folded: true,
                    };
                    crate::transfers_pane::keep(Place::Dock, folded, cx)
                });
                let word = bounds("transfers-asks".into(), cx).center();
                quick_clicks(word, clicks, cx);
                assert!(shown(ROWS, cx), "{clicks} shows it");
                let answers = f.fc.update(cx, |c, _| std::mem::take(&mut c.test_answers));
                if !answers.is_empty() {
                    got.push(format!(
                        "{clicks} clicks, {width} wide, {height} high: {answers:?}"
                    ));
                }
            }
        }
    }
    assert_eq!(got, Vec::<String>::new(), "nobody has read the question");
}

child!(
    /// A question is as high as it needs, also where the dock is low: with a tab group below it in a window of 800 px. Its
    /// buttons are in sight then, and it has the keyboard.
    a_question_is_in_sight_beside_a_tab_group_below,
    low_question_child
);

#[gpui::test]
#[ignore = "child"]
fn low_question_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let t = ssh_tab(&ws, "lab-a", cx);
    let other = ssh_tab(&ws, "lab-b", cx);
    let f = with_files(&ws, &t, cx);
    cx.simulate_resize(gpui::size(px(1500.0), px(800.0)));
    let mut got = Vec::new();
    for groups in [1, 2] {
        if groups == 2 {
            split_off(&ws, &other, Side::Below, cx);
            to_group(&ws, 0, cx);
        }
        f.fc.update(cx, |c, cx| {
            c.transfers = Default::default();
            cx.notify();
        });
        run(&f.fc, 3, cx);
        in_main_window(&ws, cx, |ws, window, cx| {
            let i = ws.tab_of_view(&t.view).expect("open");
            ws.activate(i, window, cx);
            f.panel
                .update(cx, |p, cx| p.list_for_test(&["a", "b"], window, cx))
        });
        ask(&f.fc, 1, cx);
        let on_the_card = cx.update(|window, cx| f.panel.read(cx).keyboard_for_test(window).1);
        got.push((groups, on_the_card, height(ROWS, cx) >= 134.0));
    }
    assert_eq!(
        got,
        [(1, true, true), (2, true, true)],
        "(tab groups, the question has the keyboard, all of it is in sight)"
    );
}

child!(
    /// Folded, the title row still has Pause in reach, whatever it says besides (the usual width, English).
    the_folded_title_row_keeps_pause_in_reach,
    title_child
);

#[gpui::test]
#[ignore = "child"]
fn title_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let t = ssh_tab(&ws, "lab-a", cx);
    let f = with_files(&ws, &t, cx);
    let mut got = Vec::new();
    for (folded, asks) in [(false, true), (true, false), (true, true)] {
        f.fc.update(cx, |c, cx| {
            c.transfers = Default::default();
            cx.notify();
        });
        run(&f.fc, 6, cx);
        if asks {
            for id in [5, 6] {
                fail(&f.fc, id, cx);
            }
            f.fc.update(cx, |c, cx| {
                for h in c.transfers.history.iter_mut() {
                    let again = crate::file_conn::Again::Upload("/tmp/x".into(), "/srv".into());
                    h.again = Some(again);
                }
                cx.notify();
            });
            ask(&f.fc, 1, cx);
        }
        cx.update(|_, cx| {
            let to = Kept {
                height: None,
                folded,
            };
            crate::transfers_pane::keep(Place::Dock, to, cx)
        });
        let dock = bounds("files-dock-0".into(), cx);
        let pause = bounds("transfers-pause".into(), cx);
        got.push((folded, asks, pause.right() <= dock.right()));
    }
    assert_eq!(
        got,
        [(false, true, true), (true, false, true), (true, true, true)],
        "(folded, a question and two failures, Pause is in the dock)"
    );
}

child!(
    /// A press on the Commander's handle leaves mark and keyboard where they are, also where the Commander is narrow and
    /// low: beside a tab group in a window of 360 px (the least is 300).
    the_handle_of_a_low_commander_leaves_the_keyboard_alone,
    low_commander_child
);

#[gpui::test]
#[ignore = "child"]
fn low_commander_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let t = ssh_tab(&ws, "lab-a", cx);
    let beside = ssh_tab(&ws, "lab-b", cx);
    split_off(&ws, &beside, Side::Right, cx);
    let f = with_files(&ws, &t, cx);
    run(&f.fc, 40, cx);
    in_main_window(&ws, cx, |ws, window, cx| {
        let v =
            cx.new(|cx| CommanderView::new(f.fc.clone(), t.view.downgrade(), "lab-a".into(), cx));
        let i = ws.insert_tab(MAIN_STRIP, 2, Tab::Commander(v));
        ws.activate(i, window, cx);
    });
    let mut got = Vec::new();
    for high in [480.0, 360.0] {
        cx.simulate_resize(gpui::size(px(1800.0), px(high)));
        to_group(&ws, 1, cx);
        let b = bounds(HANDLE.into(), cx);
        click(gpui::point(b.left() + px(20.0), b.center().y), cx);
        got.push((high, front(&ws, cx), typed(&beside, cx)));
    }
    assert_eq!(
        got,
        [(480.0, 1, "k".to_string()), (360.0, 1, "k".to_string())],
        "(height of the window, marked group, what the terminal beside it got)"
    );
}

child!(
    /// The same where the dock is narrow by itself: beside a tab group in a window of 1500 px it has 276 px, and the
    /// question needs more lines.
    a_question_is_in_sight_beside_a_tab_group,
    narrow_question_child
);

#[gpui::test]
#[ignore = "child"]
fn narrow_question_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let other = ssh_tab(&ws, "lab-b", cx);
    // In front: the one with the files.
    let t = ssh_tab(&ws, "lab-a", cx);
    let f = with_files(&ws, &t, cx);
    cx.simulate_resize(gpui::size(px(1500.0), px(900.0)));
    let mut got = Vec::new();
    for groups in [1, 2] {
        if groups == 2 {
            split_off(&ws, &other, Side::Right, cx);
            to_group(&ws, 0, cx);
        }
        f.fc.update(cx, |c, cx| {
            c.transfers = Default::default();
            cx.notify();
        });
        run(&f.fc, 3, cx);
        ask(&f.fc, 1, cx);
        let rows = bounds(ROWS.into(), cx);
        let mut in_sight = 0;
        for i in 0..4 {
            let b = bounds(format!("card-button-{i}"), cx);
            in_sight += usize::from(b.top() >= rows.top() && b.bottom() <= rows.bottom());
        }
        got.push((groups, in_sight));
    }
    assert_eq!(
        got,
        [(1, 4), (2, 4)],
        "(tab groups side by side, how many of the question's four buttons are in sight)"
    );
}

child!(
    /// A hand that slips by three pixels on the handle leaves the list folded, however many lines its title row has.
    a_slip_on_the_handle_unfolds_nothing,
    slip_child
);

#[gpui::test]
#[ignore = "child"]
fn slip_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let t = ssh_tab(&ws, "lab-a", cx);
    let f = with_files(&ws, &t, cx);
    run(&f.fc, 6, cx);
    for id in [5, 6] {
        fail(&f.fc, id, cx);
    }
    f.fc.update(cx, |c, cx| {
        for h in c.transfers.history.iter_mut() {
            let again = crate::file_conn::Again::Upload("/tmp/x".into(), "/srv".into());
            h.again = Some(again);
        }
        cx.notify();
    });
    ask(&f.fc, 1, cx);
    let folded = Kept {
        height: None,
        folded: true,
    };
    let mut got = Vec::new();
    // As wide as it is by itself, and beside a tab group in a window of 1366 px.
    for width in [380.0, 246.0] {
        ws.update(cx, |ws, cx| {
            ws.files_width = Some(width);
            cx.notify();
        });
        cx.update(|_, cx| crate::transfers_pane::keep(Place::Dock, folded, cx));
        let y = f32::from(bounds(HANDLE.into(), cx).center().y);
        take_to(HANDLE, y - 3.0, cx, |_| {});
        got.push((width, now(Place::Dock, cx)));
    }
    assert_eq!(
        got,
        [(380.0, folded), (246.0, folded)],
        "(width of the dock, the list after the slip)"
    );
}

child!(
    /// Narrow and low at once: beside one tab group and above another in a window of 1366 x 768. There isn't room for all of
    /// the question; it scrolls, and nothing of it is cut off at the end of the panel. In a higher window it is whole again.
    a_question_scrolls_where_there_is_no_room_for_it,
    crowded_child
);

#[gpui::test]
#[ignore = "child"]
fn crowded_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let below = ssh_tab(&ws, "lab-c", cx);
    let beside = ssh_tab(&ws, "lab-b", cx);
    let t = ssh_tab(&ws, "lab-a", cx);
    let f = with_files(&ws, &t, cx);
    split_off(&ws, &beside, Side::Right, cx);
    to_group(&ws, 0, cx);
    split_off(&ws, &below, Side::Below, cx);
    to_group(&ws, 0, cx);
    in_main_window(&ws, cx, |ws, window, cx| {
        let i = ws.tab_of_view(&t.view).expect("open");
        ws.activate(i, window, cx)
    });
    run(&f.fc, 3, cx);
    ask(&f.fc, 1, cx);
    let whole = |cx: &mut VisualTestContext| {
        let rows = bounds(ROWS.into(), cx);
        let last = bounds("card-button-3".into(), cx);
        last.bottom() <= rows.bottom()
    };
    let inside = |cx: &mut VisualTestContext| {
        let dock = bounds("files-dock-0".into(), cx);
        bounds(ROWS.into(), cx).bottom() <= dock.bottom()
    };
    assert!(whole(cx) && inside(cx), "a large window");
    for (w, h, all) in [(1366.0, 600.0, false), (1366.0, 1400.0, true)] {
        cx.simulate_resize(gpui::size(px(w), px(h)));
        cx.run_until_parked();
        assert!(inside(cx), "{w} x {h}");
        assert_eq!(whole(cx), all, "{w} x {h}");
        if !all {
            let h = f.panel.read_with(cx, |p, _| p.pane().scroll.clone());
            assert!(thumb(&h).is_some(), "it scrolls");
        }
    }
}
