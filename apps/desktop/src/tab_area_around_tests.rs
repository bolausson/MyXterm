//! What is around the tab areas: the panel under the session list, tabs that ask who signs in, remote desktops.

use super::*;
use crate::workspace::sidebar_history::Side as Panel;
use myxterm_sessions::workspaces::{SavedGroup, SavedPane, SavedTab, SavedWorkspace};

macro_rules! child {
    ($(#[$doc:meta])* $name:ident, $child:ident) => {
        $(#[$doc])*
        #[test]
        fn $name() {
            in_profile(concat!("workspace::tab_area_tests::around::", stringify!($child)));
        }
    };
}

/// A terminal tab for `ops@host` over a stream of the test, active in the first area.
fn ssh_tab(ws: &Entity<Workspace>, host: &str, cx: &mut VisualTestContext) -> Term {
    let host = host.to_string();
    let r = in_main_window(ws, cx, |ws, window, cx| {
        let target = SshTarget {
            host,
            user: Some("ops".into()),
            ..Default::default()
        };
        let (p, t) = pane_as(ws, None, Identity::Ssh(target), window, cx);
        let i = ws.push_tab(MAIN_STRIP, Tab::Terminal(TermTab::single(p, cx)));
        ws.activate(i, window, cx);
        t
    });
    cx.run_until_parked();
    r
}

fn double_click(what: &str, cx: &mut VisualTestContext) {
    let at = bounds(what.to_string(), cx).center();
    for n in [1, 2] {
        cx.simulate_event(MouseDownEvent {
            position: at,
            button: MouseButton::Left,
            modifiers: Modifiers::none(),
            click_count: n,
            first_mouse: false,
        });
        cx.simulate_event(gpui::MouseUpEvent {
            position: at,
            button: MouseButton::Left,
            modifiers: Modifiers::none(),
            click_count: n,
        });
        cx.run_until_parked();
    }
}

// ------------------------------------------------------------------------------------- the panel under the list

child!(
    /// The Snippets page names the terminal a snippet goes to. With two tab areas that must be the one it goes to.
    the_snippets_page_names_the_terminal_that_gets_the_snippet,
    snippets_child
);

#[gpui::test]
#[ignore = "child"]
fn snippets_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let a = ssh_tab(&ws, "lab-a", cx);
    let b = ssh_tab(&ws, "prod-b", cx);
    split_off(&ws, &b, Side::Right, cx); // a | b, b has the keyboard
    ws.update(cx, |ws, cx| {
        let s = ws.snippets().expect("store");
        s.add("Load", "uptime").expect("add");
        ws.toggle_side_panel(Panel::Snippets, cx);
    });
    cx.run_until_parked();
    let named = ws.update(cx, |ws, cx| ws.snippets_body(cx).0);
    double_click("side-snippet-row-0", cx);
    settle(cx);
    let got = (a.typed(), b.typed());
    assert_eq!(
        (named.as_str(), got.0.as_str(), got.1.as_str()),
        ("ops@prod-b", "", "uptime"),
        "(the terminal that the page names, what the first area's got, what the second area's got)"
    );
}

child!(
    /// "Commands shows the commands you ran in the terminal in front ... Enter puts one into that terminal".
    the_commands_page_is_about_the_terminal_in_front,
    commands_child
);

#[gpui::test]
#[ignore = "child"]
fn commands_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let a = ssh_tab(&ws, "lab-a", cx);
    let b = ssh_tab(&ws, "prod-b", cx);
    split_off(&ws, &b, Side::Right, cx); // a | b, b has the keyboard
    for (t, cmd) in [(&a, "only-in-a"), (&b, "only-in-b")] {
        ws.update(cx, |ws, cx| {
            let (source, label, prod) = ws.history_source(&t.view, cx);
            crate::cmd_history::record(cmd, source, label, prod, None, cx);
            cx.notify();
        });
    }
    ws.update(cx, |ws, cx| ws.toggle_side_panel(Panel::Commands, cx));
    cx.run_until_parked();
    let main = main_of(&ws, cx);
    assert!(focused_in(&b.view, main, cx) && front(&ws, cx) == 1);
    double_click("side-history-row-0", cx);
    settle(cx);
    assert_eq!(
        (a.typed(), b.typed(), front(&ws, cx)),
        (String::new(), "only-in-b".to_string(), 1),
        "(what the first area's terminal got, what the marked one got, the marked area)"
    );
}

child!(
    /// The host monitor is about "the Linux host whose SSH tab is in front".
    the_monitor_page_is_about_the_terminal_in_front,
    monitor_child
);

#[gpui::test]
#[ignore = "child"]
fn monitor_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let _a = ssh_tab(&ws, "lab-a", cx);
    let b = ssh_tab(&ws, "prod-b", cx);
    split_off(&ws, &b, Side::Right, cx);
    ws.update(cx, |ws, cx| ws.toggle_side_panel(Panel::Monitor, cx));
    cx.run_until_parked();
    assert_eq!(front(&ws, cx), 1);
    let named = ws.update(cx, |ws, cx| ws.monitor_body(cx).0);
    assert_eq!(named, "ops@prod-b");
}

// ------------------------------------------------------------------------------------- where new tabs open

child!(
    /// A typed host without a user name asks for one in a tab. New tabs open in the marked area.
    a_tab_that_asks_who_signs_in_opens_in_the_marked_area,
    who_child
);

#[gpui::test]
#[ignore = "child"]
fn who_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let _a = one(&ws, cx);
    let b = one(&ws, cx);
    split_off(&ws, &b, Side::Right, cx);
    assert_eq!(front(&ws, cx), 1);
    in_main_window(&ws, cx, |ws, window, cx| {
        ws.ask_quick_user = true;
        let target = crate::connect::parse("web-9.example").expect("target");
        ws.open_quick(target, false, window, cx);
    });
    cx.run_until_parked();
    let n = ws.read_with(cx, |ws, _| {
        (ws.strip_range(0).len(), ws.strip_range(1).len())
    });
    assert_eq!(
        (n, front(&ws, cx)),
        ((2, 2), 1),
        "((tabs in the first area, in the marked one), marked area)"
    );
}

child!(
    /// "+" opens a saved session that asks who signs in; "New tab area > On the right".
    a_new_area_with_a_session_that_asks_who_signs_in,
    who_area_child
);

#[gpui::test]
#[ignore = "child"]
fn who_area_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let _a = one(&ws, cx);
    let mut e = Entry {
        name: "jump".into(),
        kind: Kind::Ssh,
        host: "192.0.2.40".into(),
        ..Entry::default()
    };
    e.ssh.ask_sign_in = true;
    let id = saved(&ws, e, cx);
    in_main_window(&ws, cx, |ws, window, cx| {
        ws.plus_opens = crate::app_settings::PlusOpens::Saved;
        ws.plus_session = Some(id);
        ws.new_area(Side::Right, window, cx);
    });
    cx.run_until_parked();
    let areas = ws.read_with(cx, |ws, _| ws.areas.len());
    assert_eq!(areas, 2, "a new area was asked for");
}

child!(
    /// `myxterm --session x` while MyXterm runs: the notification's "Show" goes to the tab that was added.
    show_on_the_command_line_note_goes_to_the_new_tab,
    handed_child
);

#[gpui::test]
#[ignore = "child"]
fn handed_child(cx: &mut TestAppContext) {
    use myxterm_open_running::Item;
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 2);
    wide(&ws, cx);
    let _a = one(&ws, cx);
    let b = one(&ws, cx);
    split_off(&ws, &b, Side::Right, cx);
    assert_eq!(front(&ws, cx), 1);
    let (tab, shows) = in_main_window(&ws, cx, |ws, window, cx| {
        ws.open_handed(&[Item::Session("imported-001".into())], window, cx);
        let tab = ws
            .tabs
            .iter()
            .find_map(|t| matches!(t, Tab::Cold(_)).then(|| t.key()));
        let shows = ws.toasts.iter().flat_map(|t| &t.actions).find_map(|a| {
            if let crate::workspace::toasts::ToastAction::ShowTab(key) = a {
                Some(*key)
            } else {
                None
            }
        });
        (tab, shows)
    });
    assert!(tab.is_some());
    assert_eq!(shows, tab, "(the tab that Show goes to, the added tab)");
}

// ------------------------------------------------------------------------------------- joining tabs

child!(
    /// The tab in front of the first area is dropped on a terminal of the second one. The remote desktop that the first
    /// area shows then is on screen, so it must know that.
    a_remote_desktop_that_a_joined_tab_uncovers_is_shown,
    join_child
);

#[gpui::test]
#[ignore = "child"]
fn join_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let (vnc, _) = vnc_tab(&ws, cx);
    let b = one(&ws, cx);
    split_off(&ws, &b, Side::Right, cx);
    to_area(&ws, 0, cx);
    let a = one(&ws, cx); // Hosts vnc a | b
    let seen = |cx: &mut VisualTestContext| vnc.read_with(cx, |v, _| v.visible_for_test());
    assert!(!seen(cx), "behind a");
    // Its pill to the right half of b.
    let i = place(&ws, &a.view, cx).0;
    let from = bounds(format!("tab-pill-{i}"), cx).center();
    let to = body(1, cx) + gpui::point(px(150.0), px(0.0));
    drag(from, to, cx);
    let panes = ws.read_with(cx, |ws, _| {
        ws.tabs
            .iter()
            .map(|t| match t {
                Tab::Terminal(t) => t.panes.len(),
                _ => 0,
            })
            .max()
    });
    assert_eq!(panes, Some(2), "joined");
    let shown = ws.read_with(cx, |ws, _| {
        matches!(ws.tabs.get(ws.active_of(0)), Some(Tab::Vnc(_)))
    });
    assert!(shown, "the first area shows the desktop now");
    assert!(seen(cx), "and the desktop knows that it is on screen");
}

child!(
    /// "Move them here": a new split in the second area takes the terminal in front of the first one.
    a_remote_desktop_that_a_moved_pane_uncovers_is_shown,
    move_here_child
);

#[gpui::test]
#[ignore = "child"]
fn move_here_child(cx: &mut TestAppContext) {
    use crate::workspace::workspaces_view::{PARKED_PANES, Why};
    PARKED_PANES.with(|p| p.set(true));
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 2);
    wide(&ws, cx);
    let (vnc, _) = vnc_tab(&ws, cx);
    let b = one(&ws, cx);
    split_off(&ws, &b, Side::Right, cx);
    to_area(&ws, 0, cx);
    let ids: Vec<String> = ws.read_with(cx, |ws, _| {
        ws.saved_entries().iter().map(|e| e.id.clone()).collect()
    });
    // Kept: the session ends without it.
    let _a = in_main_window(&ws, cx, |ws, window, cx| {
        let entry = ws.entry_by_id(&ids[0]).expect("saved");
        let id = Identity::Ssh(target_from_entry(entry).expect("a target"));
        let (p, t) = pane_as(ws, Some(ids[0].clone()), id, window, cx);
        let i = ws.push_tab(MAIN_STRIP, Tab::Terminal(TermTab::single(p, cx)));
        ws.activate(i, window, cx);
        t
    });
    to_area(&ws, 1, cx);
    let seen = |cx: &mut VisualTestContext| vnc.read_with(cx, |v, _| v.visible_for_test());
    assert!(!seen(cx), "behind the session");
    in_main_window(&ws, cx, |ws, window, cx| {
        ws.open_many_cold = true;
        ws.open_split_now(&ids[..2], &[], false, true, window, cx);
        ws.connect_cold(ws.active_in(window), Why::Asked, window, cx);
    });
    cx.run_until_parked();
    let (shown, moved) = ws.read_with(cx, |ws, _| {
        (
            matches!(ws.tabs.get(ws.active_of(0)), Some(Tab::Vnc(_))),
            matches!(ws.tabs.get(ws.active_of(1)), Some(Tab::Terminal(t)) if t.panes.len() == 2),
        )
    });
    assert_eq!((moved, shown), (true, true));
    assert!(seen(cx), "the desktop knows that it is on screen");
}

child!(
    /// "Split with an open tab..." is the way without a mouse for what dragging does: also over tab areas.
    split_with_an_open_tab_offers_the_tabs_of_other_areas,
    join_menu_child
);

#[gpui::test]
#[ignore = "child"]
fn join_menu_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let a = one(&ws, cx);
    let b = one(&ws, cx);
    split_off(&ws, &b, Side::Right, cx);
    let keys = ws.read_with(cx, |ws, _| {
        [&a, &b].map(|t| ws.tabs[ws.tab_of_view(&t.view).expect("open")].key())
    });
    cx.dispatch_action(SplitWithTab);
    cx.run_until_parked();
    let (offers, says) = ws.read_with(cx, |ws, cx| {
        let offers: Vec<u64> = ws
            .join_targets(keys[1], cx)
            .into_iter()
            .map(|t| t.0)
            .collect();
        let says: Vec<String> = ws.toasts.iter().map(|t| t.text.clone()).collect();
        (offers, says)
    });
    assert_eq!(offers, [keys[0]], "said instead: {says:?}");
}

// ------------------------------------------------------------------------------------- keys

child!(
    /// What a program or a command that ended tells is marked on a tab nobody sees: the tab in front of another area is
    /// seen. A menu's check marks and the Files dock are those of the marked area.
    a_tab_in_front_of_its_area_has_no_alert_mark,
    alerts_child
);

#[gpui::test]
#[ignore = "child"]
fn alerts_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let a = ssh_tab(&ws, "lab-a", cx);
    let behind = ssh_tab(&ws, "lab-behind", cx);
    let b = ssh_tab(&ws, "lab-b", cx);
    split_off(&ws, &b, Side::Right, cx); // a, behind | b
    let shown = |t: &Term, cx: &mut VisualTestContext| {
        let i = place(&ws, &t.view, cx).0;
        ws.read_with(cx, |ws, _| ws.is_shown(i))
    };
    let first = if shown(&a, cx) { &a } else { &behind };
    let other = if shown(&a, cx) { &behind } else { &a };
    cx.update(|window, _| window.activate_window());
    let marked = |t: &Term, cx: &mut VisualTestContext| {
        t.view.update(cx, |v, cx| {
            let minute = std::time::Duration::from_secs(60);
            v.alerts_for_test(|a| a.command_for_tests(minute, Some(0)), cx)
        });
        cx.run_until_parked();
        let i = place(&ws, &t.view, cx).0;
        ws.read_with(cx, |ws, _| ws.tab_alert(&ws.tabs[i]).is_some())
    };
    let seen = (marked(first, cx), marked(other, cx), marked(&b, cx));
    assert_eq!(
        seen,
        (false, true, false),
        "(first area, behind it, second)"
    );
    // On top of its area again: the mark goes.
    let i = place(&ws, &other.view, cx).0;
    in_main_window(&ws, cx, |ws, window, cx| ws.activate(i, window, cx));
    cx.run_until_parked();
    ws.read_with(cx, |ws, _| assert!(ws.tab_alert(&ws.tabs[i]).is_none()));
}

child!(
    /// The first area holds what is no terminal: also a session that opens files only, whether that is saved in it or was
    /// asked for once.
    a_session_for_files_only_opens_in_the_first_area,
    files_child
);

#[gpui::test]
#[ignore = "child"]
fn files_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 2);
    wide(&ws, cx);
    let _a = ssh_tab(&ws, "lab-a", cx);
    let b = ssh_tab(&ws, "lab-b", cx);
    split_off(&ws, &b, Side::Right, cx);
    let places = in_main_window(&ws, cx, |ws, _, cx| {
        let store = ws.store.as_mut().expect("store");
        let ids: Vec<String> = store.entries().iter().map(|e| e.id.clone()).collect();
        let mut e = store.get(&ids[0]).expect("saved").clone();
        e.ssh.files_only = true;
        store.update(e).expect("saved");
        let mut at = |id: &String, once: bool| {
            let saved = SavedTab {
                panes: vec![SavedPane::session(id, "s", None)],
                ..SavedTab::default()
            };
            let mut t = ws.new_cold(saved, cx);
            t.files_once = once;
            ws.strip_for_cold(&t)
        };
        [at(&ids[0], false), at(&ids[1], true), at(&ids[1], false)]
    });
    assert_eq!(
        places,
        [0, 0, 1],
        "(files only, files this once, a terminal)"
    );
}

/// What `t` got of a typed "k".
fn gets_k(t: &Term, cx: &mut VisualTestContext) -> String {
    t.clear();
    cx.simulate_input("k");
    settle(cx);
    t.typed()
}

child!(
    /// APP-126: the list of tabs at the side has every area under a heading, the marked one's in the accent colour. Its
    /// rows and headings bring an area forward and take a dropped tab; the areas have no bar then, but a mark.
    the_list_at_the_side_has_every_area,
    side_list_child
);

#[gpui::test]
#[ignore = "child"]
fn side_list_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let (a, b, d) = (one(&ws, cx), one(&ws, cx), one(&ws, cx));
    split_off(&ws, &d, Side::Right, cx);
    let wide = ws.update_in(cx, |ws, window, _| ws.strip_width(0, window));
    ws.update(cx, |ws, cx| ws.set_tabs_side(true, cx));
    cx.run_until_parked();
    let now = ws.update_in(cx, |ws, window, _| ws.strip_width(0, window));
    assert!(now < wide, "the list takes its width from the areas");
    let rows = ["tab-list-area-0", "tab-pill-0", "tab-pill-1", "tab-pill-2"];
    let rows = (rows.into_iter().chain(["tab-list-area-1", "tab-pill-3"]))
        .map(|r| bounds(r.into(), cx))
        .collect::<Vec<_>>();
    let list = bounds("tab-list".into(), cx);
    for w in rows.windows(2) {
        assert!(w[0].bottom() <= w[1].top(), "{rows:?}");
    }
    assert!(rows.iter().all(|r| list.contains(&r.center())));
    assert!(cx.debug_bounds("area-mark-1-true").is_some() && front(&ws, cx) == 1);
    let click = |what: &'static str, cx: &mut VisualTestContext| {
        let at = bounds(what.into(), cx).center();
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
    };
    click("tab-list-area-0", cx);
    assert!(cx.debug_bounds("area-mark-0-true").is_some() && front(&ws, cx) == 0);
    click("tab-pill-3", cx);
    assert_eq!((front(&ws, cx), gets_k(&d, cx).as_str()), (1, "k"));
    // Dropped on the heading of the other area, and on a tab there.
    let drop = |from: &'static str, to: &'static str, cx: &mut VisualTestContext| {
        let (from, to) = (
            bounds(from.into(), cx).center(),
            bounds(to.into(), cx).center(),
        );
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        for k in 1..=4 {
            let at = from + (to - from) * (k as f32 / 4.0);
            cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::none());
        }
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
    };
    drop("tab-pill-1", "tab-list-area-1", cx);
    assert_eq!(place(&ws, &a.view, cx), (3, 1));
    drop("tab-pill-2", "tab-pill-1", cx);
    assert_eq!(place(&ws, &d.view, cx), (1, 0), "before the tab it fell on");
    assert_eq!(place(&ws, &b.view, cx), (2, 0));
    // One area: no heading.
    drop("tab-pill-3", "tab-list-area-0", cx);
    assert!(cx.debug_bounds("tab-list-area-0").is_none());
    assert_eq!(ws.read_with(cx, |ws, _| ws.strips.len()), 1);
}

child!(
    /// APP-126: a group of tabs is in one area. A tab that goes to another area leaves it, or joins the one it is dropped
    /// into there; the last one takes the group along; saved and opened again the group is whole.
    a_group_of_tabs_is_in_one_area,
    coloured_child
);

#[gpui::test]
#[ignore = "child"]
fn coloured_child(cx: &mut TestAppContext) {
    use myxterm_tab_groups::{Colour, Onto};
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let (a, b, d) = (one(&ws, cx), one(&ws, cx), one(&ws, cx));
    let key = |t: &Term, cx: &mut VisualTestContext| {
        let i = place(&ws, &t.view, cx).0;
        ws.read_with(cx, |ws, _| ws.tabs[i].key())
    };
    let (ka, kb) = (key(&a, cx), key(&b, cx));
    let g = ws.update(cx, |ws, _| {
        let g = ws.groups.create("Ours", "Group", Colour::default(), ka);
        ws.groups.join(kb, g);
        g
    });
    let group = |k: u64, cx: &mut VisualTestContext| {
        ws.read_with(cx, |ws, _| ws.groups.group_of(k).map(|g| g.id))
    };
    split_off(&ws, &d, Side::Right, cx);
    let go = |k: u64, area: u64, onto: Onto, cx: &mut VisualTestContext| {
        in_main_window(&ws, cx, |ws, window, cx| {
            let i = ws.tab_index(k).expect("open");
            ws.tab_to_area(i, area, onto, window, cx)
        });
        cx.run_until_parked();
    };
    go(ka, 1, Onto::End, cx);
    assert_eq!((group(ka, cx), group(kb, cx)), (None, Some(g)), "it left");
    go(kb, 1, Onto::End, cx);
    assert_eq!(group(kb, cx), Some(g), "the last one takes it along");
    go(ka, 0, Onto::End, cx);
    go(ka, 1, Onto::Group(g), cx);
    assert_eq!(group(ka, cx), Some(g));
    assert_eq!(ws.read_with(cx, |ws, _| ws.group_strip(g)), Some(1));

    // Opened from a file it is in the marked area, or as a whole in the first one if one of its tabs can only be there.
    let desk = Entry {
        name: "desk".into(),
        host: "192.0.2.7".into(),
        kind: Kind::Rdp,
        ..Entry::default()
    };
    let desk = saved(&ws, desk, cx);
    let file = |second: &str| SavedWorkspace {
        tabs: ["gone", second]
            .map(|id| SavedTab {
                panes: vec![SavedPane::session(id, "web-01", None)],
                group: Some(0),
                ..SavedTab::default()
            })
            .to_vec(),
        groups: vec![SavedGroup {
            name: "Saved".into(),
            colour: "blue".into(),
            folded: false,
        }],
        ..SavedWorkspace::default()
    };
    for (second, there) in [("gone-too", 1), (desk.as_str(), 0)] {
        to_area(&ws, 1, cx);
        let keys = ws.update_in(cx, |ws, window, cx| {
            ws.add_cold_tabs(&file(second), false, false, window, cx)
        });
        cx.run_until_parked();
        ws.read_with(cx, |ws, _| {
            assert_eq!(keys.len(), 2);
            for k in &keys {
                let i = ws.tab_index(*k).expect("open");
                assert_eq!(
                    (ws.strip_of(i), ws.groups.group_of(*k).is_some()),
                    (there, true)
                );
            }
        });
    }
    // The areas aren't windows of their own in the file.
    let w = ws.read_with(cx, |ws, cx| ws.snapshot(true, cx));
    assert!(w.tabs.len() >= 4 && w.windows.is_empty());
    assert!(w.tabs.iter().all(|t| t.window.is_none()));
}

child!(
    /// APP-110: locked, no area is drawn; unlocked, the marked one has the keyboard again.
    the_lock_keeps_the_mark,
    lock_child
);

#[gpui::test]
#[ignore = "child"]
fn lock_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let (a, b) = (one(&ws, cx), one(&ws, cx));
    split_off(&ws, &b, Side::Below, cx);
    app_lock::tests::lock_for_test(&ws, cx);
    assert!(cx.debug_bounds("tab-area-0").is_none() && cx.debug_bounds("tab-area-1").is_none());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(cx.debug_bounds("tab-area-1").is_some());
    assert_eq!((front(&ws, cx), gets_k(&b, cx).as_str()), (1, "k"));
    assert_eq!(a.typed(), "");
}

child!(
    /// APP-126: "Close this tab area" asks when a pinned tab is among its tabs, also if nothing runs in them.
    an_area_with_a_pinned_tab_asks_before_it_closes,
    pinned_child
);

#[gpui::test]
#[ignore = "child"]
fn pinned_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let _a = one(&ws, cx);
    let b = one(&ws, cx);
    split_off(&ws, &b, Side::Right, cx);
    // Two tabs that connect to nothing take the place of the terminal there.
    let tab = || SavedTab {
        panes: vec![SavedPane::session("gone", "web-01", None)],
        ..SavedTab::default()
    };
    let w = SavedWorkspace {
        tabs: vec![tab(), tab()],
        ..SavedWorkspace::default()
    };
    ws.update_in(cx, |ws, window, cx| {
        ws.add_cold_tabs(&w, false, false, window, cx);
        let b = ws.tab_of_view(&b.view).expect("open");
        ws.close_now(vec![b], window, cx);
    });
    cx.run_until_parked();
    let close = |cx: &mut VisualTestContext| {
        cx.dispatch_action(CloseTabArea);
        cx.run_until_parked();
        let asks = ws.read_with(cx, |ws, cx| {
            Some(ws.close_sheet_text(&ws.pending_tabs()?, cx)).map(|s| (s.title, s.body))
        });
        (asks, ws.read_with(cx, |ws, _| ws.strips.len()))
    };
    let pin = |cx: &mut VisualTestContext| {
        ws.update(cx, |ws, cx| ws.toggle_pin(ws.strip_start(1), cx));
        cx.run_until_parked();
    };
    pin(cx);
    let (asks, left) = close(cx);
    let (title, body) = asks.expect("asks");
    assert!(
        title.contains("2 tabs") && body.ends_with("1 of them is pinned."),
        "{title} {body}"
    );
    assert_eq!(left, 2);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    pin(cx);
    assert_eq!(close(cx), (None, 1), "nothing runs there: it closes");
}
