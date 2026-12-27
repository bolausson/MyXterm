//! What is around the tab groups: the panel under the session list, boxes and questions, keys, remote desktops.

use super::*;
use crate::workspace::sidebar_history::Side as Panel;

macro_rules! child {
    ($(#[$doc:meta])* $name:ident, $child:ident) => {
        $(#[$doc])*
        #[test]
        fn $name() {
            in_profile(concat!("workspace::tab_group_tests::around::", stringify!($child)));
        }
    };
}

/// A terminal tab for `ops@host` over a stream of the test, active in the first group.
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
    /// The Snippets page names the terminal a snippet goes to. With two tab groups that must be the one it goes to.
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
        "(the terminal that the page names, what the first group's got, what the second group's got)"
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
        "(what the first group's terminal got, what the marked one got, the marked group)"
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
    /// A typed host without a user name asks for one in a tab. New tabs open in the marked group.
    a_tab_that_asks_who_signs_in_opens_in_the_marked_group,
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
        "((tabs in the first group, in the marked one), marked group)"
    );
}

child!(
    /// "+" opens a saved session that asks who signs in; "New tab group > On the right".
    a_new_group_with_a_session_that_asks_who_signs_in,
    who_group_child
);

#[gpui::test]
#[ignore = "child"]
fn who_group_child(cx: &mut TestAppContext) {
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
        ws.new_group(Side::Right, window, cx);
    });
    cx.run_until_parked();
    let groups = ws.read_with(cx, |ws, _| ws.groups.len());
    assert_eq!(groups, 2, "a new group was asked for");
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
    /// The tab in front of the first group is dropped on a terminal of the second one. The remote desktop that the first
    /// group shows then is on screen, so it must know that.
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
    to_group(&ws, 0, cx);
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
    assert!(shown, "the first group shows the desktop now");
    assert!(seen(cx), "and the desktop knows that it is on screen");
}

child!(
    /// "Move them here": a new split in the second group takes the terminal in front of the first one.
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
    to_group(&ws, 0, cx);
    let ids: Vec<String> = ws.read_with(cx, |ws, _| {
        ws.saved_entries().iter().map(|e| e.id.clone()).collect()
    });
    // Kept: the session ends without it.
    let _a = in_main_window(&ws, cx, |ws, window, cx| {
        let id = Identity::Local { shell: "sh".into() };
        let (p, t) = pane_as(ws, Some(ids[0].clone()), id, window, cx);
        let i = ws.push_tab(MAIN_STRIP, Tab::Terminal(TermTab::single(p, cx)));
        ws.activate(i, window, cx);
        t
    });
    to_group(&ws, 1, cx);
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
    /// "Split with an open tab..." is the way without a mouse for what dragging does: also over tab groups.
    split_with_an_open_tab_offers_the_tabs_of_other_groups,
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
    /// Issue #448: Shift+Right moves long names in the session list. With "Shift+arrow keys switch tabs" on, too.
    shift_arrows_belong_to_the_session_list_while_it_has_the_keyboard,
    shift_list_child
);

#[gpui::test]
#[ignore = "child"]
fn shift_list_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::bindings);
    cx.update(crate::text_input::bind_keys);
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let long =
        "a-session-with-a-name-that-is-much-longer-than-the-side-panel-can-ever-show-at-once";
    saved(
        &ws,
        Entry {
            name: long.into(),
            host: "192.0.2.9".into(),
            ..Entry::default()
        },
        cx,
    );
    let _a = one(&ws, cx);
    let _b = one(&ws, cx);
    in_main_window(&ws, cx, |ws, window, cx| {
        ws.shift_arrows = true;
        window.focus(&ws.tree.focus, cx);
        cx.notify();
    });
    cx.run_until_parked();
    let now = |cx: &mut VisualTestContext| {
        in_main_window(&ws, cx, |ws, window, _| {
            (
                ws.active_in(window),
                ws.tree.focus.is_focused(window),
                ws.tree.shift.at > 0.0,
            )
        })
    };
    let before = now(cx);
    assert!(
        ws.read_with(cx, |ws, _| ws.tree.shift.max > 0.0),
        "too short"
    );
    cx.simulate_keystrokes("shift-right");
    cx.run_until_parked();
    assert_eq!(
        now(cx),
        (before.0, true, true),
        "(tab in front, the list has the keyboard, its names moved)"
    );
}

child!(
    /// "New command set": the keyboard goes to Cancel with Tab, and Enter there cancels.
    enter_on_cancel_of_the_new_set_cancels,
    set_name_child
);

#[gpui::test]
#[ignore = "child"]
fn set_name_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::bindings);
    cx.update(crate::text_input::bind_keys);
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    cx.dispatch_action(ToggleQuickCommands);
    cx.run_until_parked();
    let press_on = |what: &str, cx: &mut VisualTestContext| {
        let at = bounds(what.to_string(), cx).center();
        click(at, cx);
    };
    press_on("quick-set", cx);
    press_on("bar-menu-1", cx);
    assert!(ws.read_with(cx, |ws, _| ws.quick.sheet_open()));
    let before = ws.read_with(cx, |ws, _| ws.quick.set.clone());
    cx.simulate_input("abc");
    let field = cx.update(|window, cx| window.focused(cx));
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    let on = cx.update(|window, cx| window.focused(cx));
    assert_ne!(field, on, "the keyboard left the field");
    enter(cx);
    let (set, open) = ws.read_with(cx, |ws, _| (ws.quick.set.clone(), ws.quick.sheet_open()));
    assert_eq!((set, open), (before, false), "(shown set, the box is open)");
}

// ------------------------------------------------------------------------------------- the list

child!(
    /// The compact list: every row is as high as its place, a folder's heading as well.
    a_heading_in_the_compact_list_is_as_high_as_a_row,
    heading_child
);

#[gpui::test]
#[ignore = "child"]
fn heading_child(cx: &mut TestAppContext) {
    use crate::session_tree::Key;
    let (ws, cx) = open(cx, 250);
    ws.update(cx, |ws, cx| {
        ws.session_list = crate::app_settings::SessionList::Compact;
        for i in 0..3 {
            ws.set_collapsed(&[format!("Imported {i}")], true);
        }
        cx.notify();
    });
    cx.run_until_parked();
    ws.update_in(cx, |ws, window, cx| {
        ws.start_heading(&["Imported 1".to_string()], window, cx)
    });
    cx.simulate_keystrokes("l a b enter");
    cx.run_until_parked();
    let (i, h) = ws.update(cx, |ws, _| {
        ws.refresh_tree();
        let key = Key::Folder(vec!["Imported 1".to_string()]);
        let i = (0..ws.tree.rows.len())
            .find(|i| ws.key_at(*i).as_ref() == Some(&key))
            .expect("the folder");
        (i, ws.row_h())
    });
    let folder = bounds(format!("folder-row-{i}"), cx);
    let heading = bounds(format!("heading-row-{}", i - 1), cx);
    assert_eq!(f32::from(folder.size.height), h);
    assert!(
        heading.bottom() <= folder.top() + px(0.5),
        "the heading ends at {:?}, its folder begins at {:?}",
        heading.bottom(),
        folder.top()
    );
}

// ------------------------------------------------------------------------------------- an ended pane

child!(
    /// The connection is lost while `less` or `top` runs: the user presses q, looks at the bar and presses Enter, which
    /// "reconnects". It must not close the tab.
    enter_long_after_a_q_reconnects,
    q_child
);

#[gpui::test]
#[ignore = "child"]
fn q_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let a = one(&ws, cx);
    a.view.update(cx, |v, cx| v.drop_for_test(cx));
    cx.run_until_parked();
    a.view.update(cx, |v, _| v.ended_before_for_test());
    cx.simulate_keystrokes("q");
    cx.run_until_parked();
    // A long look at the bar.
    a.view.update(cx, |v, _| v.ended_before_for_test());
    let tabs = ws.read_with(cx, |ws, _| ws.tabs.len());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let attempts = a.view.read_with(cx, |v, _| v.link().attempts());
    assert_eq!(
        (ws.read_with(cx, |ws, _| ws.tabs.len()), attempts),
        (tabs, 1),
        "(open tabs, times it connected again)"
    );
}

/// Types `keys` into an ended pane, each after its pause: (tabs open before, after, times it connected again).
fn after_the_end(keys: &[(&str, u64)], cx: &mut TestAppContext) -> (usize, usize, u32) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let a = one(&ws, cx);
    a.view.update(cx, |v, cx| v.drop_for_test(cx));
    cx.run_until_parked();
    a.view.update(cx, |v, _| v.ended_before_for_test());
    let tabs = |cx: &mut VisualTestContext| ws.read_with(cx, |ws, _| ws.tabs.len());
    let before = tabs(cx);
    for (key, pause) in keys {
        std::thread::sleep(std::time::Duration::from_millis(*pause));
        cx.simulate_keystrokes(key);
        crate::held_key::HeldKeys::hands_off(cx);
        cx.run_until_parked();
    }
    let again = a.view.read_with(cx, |v, _| v.link().attempts());
    (before, tabs(cx), again)
}

child!(
    /// q for the `less` that is gone, a look at the bar, and two seconds later the Enter that it offers.
    enter_two_seconds_after_a_q_reconnects,
    q_soon_child
);

#[gpui::test]
#[ignore = "child"]
fn q_soon_child(cx: &mut TestAppContext) {
    let got = after_the_end(&[("q", 0), ("enter", 2000)], cx);
    assert_eq!(got, (2, 2, 1), "(tabs before, after, connected again)");
}

child!(
    /// `exit` means one thing only, however long the user waits before Enter.
    exit_and_a_late_enter_close_the_pane,
    exit_late_child
);

#[gpui::test]
#[ignore = "child"]
fn exit_late_child(cx: &mut TestAppContext) {
    let word = [("e", 0), ("x", 50), ("i", 50), ("t", 50), ("enter", 3300)];
    let got = after_the_end(&word, cx);
    assert_eq!(got, (2, 1, 0), "(tabs before, after, connected again)");
}

// ------------------------------------------------------------------------------------- anything in any order

child!(
    /// The walk of the tab groups with all that is around them: tabs dropped on terminals of any group, tabs that
    /// ask who signs in, tabs from the command line, the side panel's pages, the sidebar's side, ended panes and Ctrl+D.
    a_random_walk_with_all_that_is_around_the_groups,
    walk_child
);

#[gpui::test]
#[ignore = "child"]
fn walk_child(cx: &mut TestAppContext) {
    use myxterm_open_running::Item;
    cx.executor().allow_parking();
    cx.update(crate::bindings);
    cx.update(crate::text_input::bind_keys);
    let (ws, cx) = open(cx, 4);
    wide(&ws, cx);
    let env = |name: &str, or: u64| -> u64 {
        std::env::var(name)
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(or)
    };
    let (first, seeds) = (env("AROUND_SEED", 1), env("AROUND_SEEDS", 3));
    let steps = env("AROUND_STEPS", 120) as usize;
    let (vnc, _) = vnc_tab(&ws, cx);
    let mut terms: Vec<Term> = Vec::new();
    for seed in first..first + seeds {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut roll = move |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 20) as usize % n.max(1)
        };
        let mut log = vec![format!("seed {seed}")];
        for step in 0..steps {
            let (open_tabs, main_n) = ws.read_with(cx, |ws, _| {
                let n = ws
                    .main_strips()
                    .map(|s| ws.strip_range(s).len())
                    .sum::<usize>();
                (ws.tabs.len(), n)
            });
            let i = roll(main_n);
            let what = roll(24);
            log.push(format!("{step}: op {what} tab {i} of {main_n}/{open_tabs}"));
            let sides = [Side::Right, Side::Left, Side::Above, Side::Below];
            match what {
                0..=2 if open_tabs < 14 => {
                    let n = 1 + roll(2);
                    let made = in_main_window(&ws, cx, |ws, window, cx| {
                        let (mut out, mut panes) = (Vec::new(), Vec::new());
                        for _ in 0..n {
                            let id = Identity::Local { shell: "sh".into() };
                            let (p, t) = pane_as(ws, None, id, window, cx);
                            panes.push(p);
                            out.push(t);
                        }
                        let uid = next_tab_uid(cx);
                        let tab = Tab::Terminal(TermTab::new(uid, panes, 0, Layout::Columns));
                        let at = ws.push_tab(ws.strip_in(window), tab);
                        ws.activate(at, window, cx);
                        out
                    });
                    terms.extend(made);
                }
                3 | 4 => {
                    let side = sides[roll(4)];
                    in_main_window(&ws, cx, |ws, window, cx| {
                        ws.tab_to_new_group(i, side, window, cx)
                    });
                }
                5 => {
                    let ids = ws.read_with(cx, |ws, _| ws.groups.ids());
                    let g = ids[roll(ids.len())];
                    in_main_window(&ws, cx, |ws, window, cx| {
                        ws.tab_to_group(i, g, None, window, cx)
                    });
                }
                6 | 7 => {
                    // As a drop on a pane does it.
                    let (j, at) = (roll(main_n), roll(4));
                    let layout = [Layout::Columns, Layout::Rows][roll(2)];
                    in_main_window(&ws, cx, |ws, window, cx| {
                        let (src, dst) = (ws.tabs[i].key(), ws.tabs[j].key());
                        let place = pane_move::JoinPlace { at, layout };
                        ws.join_tab_at(src, dst, Some(place), window, cx);
                    });
                }
                8 | 9 => {
                    // The same with the mouse.
                    ws.update(cx, |ws, cx| {
                        ws.toasts.clear();
                        cx.notify();
                    });
                    cx.run_until_parked();
                    let id: &'static str = Box::leak(format!("tab-pill-{i}").into_boxed_str());
                    let (ids, own) = ws.read_with(cx, |ws, _| {
                        (ws.groups.ids(), ws.strips[ws.strip_of(i)].group)
                    });
                    if ids.len() > 1
                        && let Some(from) = cx.debug_bounds(id)
                        // All of it can be seen (the test platform can't move the window by what is beside it).
                        && let Some(b) = cx.debug_bounds(Box::leak(format!("tab-group-{own}").into_boxed_str()))
                        && from.bottom() < b.bottom()
                        && from.right() + px(60.0) < b.right()
                    {
                        let b = group(ids[roll(ids.len())], cx);
                        let to = gpui::point(
                            b.left() + b.size.width * [0.1, 0.4, 0.9][roll(3)],
                            b.top()
                                + px(40.0)
                                + (b.size.height - px(40.0)) * [0.1, 0.5, 0.9][roll(3)],
                        );
                        log.push(format!(
                            "{step}: drag tab {i} at {from:?} to {to:?} in {b:?}"
                        ));
                        drag(from.center(), to, cx);
                        in_main_window(&ws, cx, |ws, window, cx| ws.refocus_active(window, cx));
                    }
                }
                10 if open_tabs < 14 => in_main_window(&ws, cx, |ws, window, cx| {
                    ws.ask_quick_user = true;
                    let target = crate::connect::parse("web-9.example").expect("target");
                    ws.open_quick(target, false, window, cx);
                }),
                11 if open_tabs < 14 => {
                    let name = format!("imported-{:03}", roll(4));
                    in_main_window(&ws, cx, |ws, window, cx| {
                        ws.open_handed(&[Item::Session(name)], window, cx)
                    });
                }
                12 | 13 => {
                    // The session in front ends; Ctrl+D closes its tab, or its pane.
                    let v =
                        ws.read_with(cx, |ws, _| match &ws.tabs[ws.active_of(ws.front_strip())] {
                            Tab::Terminal(t) => Some(t.pane().view.clone()),
                            _ => None,
                        });
                    if let Some(v) = v {
                        in_main_window(&ws, cx, |ws, window, cx| ws.refocus_active(window, cx));
                        v.update(cx, |v, cx| v.drop_for_test(cx));
                        cx.run_until_parked();
                        v.update(cx, |v, _| v.ended_before_for_test());
                        cx.simulate_keystrokes("ctrl-d");
                        cx.run_until_parked();
                        assert!(
                            ws.read_with(cx, |ws, _| ws.tab_of_view(&v).is_none()),
                            "Ctrl+D closes it {log:#?}"
                        );
                        crate::held_key::HeldKeys::hands_off(cx);
                    }
                }
                14 => {
                    // One somewhere else goes by itself.
                    let v = (!terms.is_empty()).then(|| terms[roll(terms.len())].view.clone());
                    if let Some(v) = v {
                        v.update(cx, |_, cx| cx.emit(TerminalEvent::CloseRequested));
                    }
                }
                15 => in_main_window(&ws, cx, |ws, window, cx| {
                    if matches!(ws.tabs[i], Tab::Terminal(_)) {
                        ws.move_tab_to_new_window(i, window, cx)
                    }
                }),
                16 => {
                    let w = ws.read_with(cx, |ws, _| {
                        let s = ws.main_strips().end;
                        let h = ws.strips.get(s).and_then(|x| x.handle);
                        h.map(|h| (h, ws.strip_range(s).start))
                    });
                    if let Some((h, at)) = w {
                        cx.cx.update(|app| {
                            let _ = h.update(app, |_, window, app| {
                                ws.update(app, |ws, cx| ws.move_tab_to_main(at, window, cx))
                            });
                        });
                    }
                }
                17 => {
                    let t = in_main_window(&ws, cx, |ws, window, cx| {
                        let n =
                            matches!(&ws.tabs[i], Tab::Terminal(t) if t.panes.len() < MAX_PANES);
                        if !n {
                            return None;
                        }
                        let id = Identity::Local { shell: "sh".into() };
                        let (p, t) = pane_as(ws, None, id, window, cx);
                        ws.insert_pane(i, 1, p, Some(Layout::Rows), cx);
                        ws.activate(i, window, cx);
                        Some(t)
                    });
                    terms.extend(t);
                }
                18 => in_main_window(&ws, cx, |ws, window, cx| ws.pane_to_new_tab(i, window, cx)),
                19 => {
                    let n = roll(9);
                    log.push(format!("{step}: look {n}"));
                    ws.update(cx, |ws, cx| {
                        match n {
                            0 => ws.toggle_side_panel(Panel::Commands, cx),
                            1 => ws.toggle_side_panel(Panel::Monitor, cx),
                            2 => ws.toggle_side_panel(Panel::Snippets, cx),
                            3 => ws.toggle_side_panel(Panel::Details, cx),
                            4 => ws.sidebar_open = !ws.sidebar_open,
                            5 => ws.sidebar_right = !ws.sidebar_right,
                            6 => ws.toggle_quick_commands(cx),
                            // (Not the pinned bar: the test platform can't move a window by its tab bar.)
                            7 => ws.hold_docks(cx),
                            _ => {
                                ws.session_list = crate::app_settings::SessionList::Compact;
                            }
                        }
                        cx.notify();
                    });
                }
                20 => {
                    let (w, h) = ([700.0, 1100.0, 1800.0][roll(3)], [900.0, 1300.0][roll(2)]);
                    log.push(format!("{step}: window {w} x {h}"));
                    cx.simulate_resize(gpui::size(px(w), px(h)));
                }
                21 => in_main_window(&ws, cx, |ws, window, cx| {
                    let mine = matches!(&ws.tabs[i], Tab::Vnc(v) if *v == vnc);
                    if !matches!(ws.tabs[i], Tab::Home) && !mine {
                        ws.close_now(vec![i], window, cx)
                    }
                }),
                22 => in_main_window(&ws, cx, |ws, window, cx| ws.activate(i, window, cx)),
                _ => in_main_window(&ws, cx, |ws, window, cx| ws.step_group(false, window, cx)),
            }
            cx.run_until_parked();
            let tail = &log[log.len().saturating_sub(12)..];
            let (seen, on) = ws.read_with(cx, |ws, cx| {
                let i = ws
                    .tabs
                    .iter()
                    .position(|t| matches!(t, Tab::Vnc(v) if *v == vnc));
                (
                    vnc.read(cx).visible_for_test(),
                    ws.is_shown(i.expect("open")),
                )
            });
            assert_eq!(
                seen, on,
                "(the desktop thinks it is shown, it is) {tail:#?}"
            );
            crate::held_key::HeldKeys::hands_off(cx);
            in_main_window(&ws, cx, |ws, window, cx| {
                // Where the keyboard rests after a click in the sidebar isn't this walk's topic.
                ws.refocus_active(window, cx)
            });
            check(&ws, &terms, &log, cx);
        }
    }
}

// ------------------------------------------------------------------------------------- boxes and the keyboard

child!(
    /// "An open question also keeps the keyboard when you ... switch tabs": also one about sessions.
    a_question_about_sessions_keeps_the_keyboard_when_tabs_are_switched,
    question_child
);

#[gpui::test]
#[ignore = "child"]
fn question_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::bindings);
    cx.update(crate::text_input::bind_keys);
    let (ws, cx) = open(cx, 2);
    wide(&ws, cx);
    let _a = one(&ws, cx);
    let b = one(&ws, cx);
    types("rm -rf /srv/www", cx);
    b.clear();
    in_main_window(&ws, cx, |ws, window, cx| {
        let confirm = sidebar_tree::Confirm {
            title: "Delete 2 sessions?".into(),
            lines: Vec::new(),
            prod: 0,
            button: "Delete".into(),
            alt: None,
            action: sidebar_tree::ConfirmAction::OpenAll(Vec::new()),
            at: sidebar_tree::Stop::Cancel,
        };
        ws.ask(confirm, window, cx);
    });
    cx.run_until_parked();
    // There and back again.
    cx.simulate_keystrokes("ctrl-tab ctrl-shift-tab");
    cx.run_until_parked();
    crate::held_key::HeldKeys::hands_off(cx);
    crate::workspace::hosts_ui_tests::read_question(cx);
    cx.simulate_keystrokes("enter");
    settle(cx);
    let open = ws.read_with(cx, |ws, _| ws.tree.confirm.is_some());
    assert_eq!(
        (open, b.typed()),
        (false, String::new()),
        "(the question is still open, what the session behind it got)"
    );
}

const BOXES: [&str; 5] = [
    "session window",
    "quick command",
    "command set",
    "snippet",
    "question",
];

/// A box is open over a terminal tab. The previous tab comes to the front (Ctrl+Shift+Tab), and the user types on.
/// What is typed must not reach the session that is behind the box.
#[test]
fn what_is_typed_over_a_box_reaches_no_session() {
    use crate::workspace::hosts_ui_tests::in_profile_with;
    let leaks: Vec<&str> = BOXES
        .into_iter()
        .filter(|name| {
            let child = "workspace::tab_group_tests::around::box_child";
            std::panic::catch_unwind(|| in_profile_with(child, &[("TEST_BOX", name)])).is_err()
        })
        .collect();
    assert!(leaks.is_empty(), "typed into the session behind: {leaks:?}");
}

#[gpui::test]
#[ignore = "child"]
fn box_child(cx: &mut TestAppContext) {
    let what = std::env::var("TEST_BOX").expect("which box");
    cx.executor().allow_parking();
    cx.update(crate::bindings);
    cx.update(crate::text_input::bind_keys);
    let (ws, cx) = open(cx, 2);
    wide(&ws, cx);
    let a = one(&ws, cx);
    let b = one(&ws, cx);
    let press_on = |what: &str, cx: &mut VisualTestContext| {
        let at = bounds(what.to_string(), cx).center();
        click(at, cx);
    };
    match what.as_str() {
        "session window" => in_main_window(&ws, cx, |ws, window, cx| {
            ws.open_editor(None, Vec::new(), window, cx)
        }),
        "quick command" | "command set" => {
            cx.dispatch_action(ToggleQuickCommands);
            cx.run_until_parked();
            if what == "quick command" {
                press_on("quick-add", cx);
            } else {
                press_on("quick-set", cx);
                press_on("bar-menu-1", cx);
            }
            assert!(ws.read_with(cx, |ws, _| ws.quick.sheet_open()));
        }
        "snippet" => in_main_window(&ws, cx, |ws, window, cx| {
            ws.edit_snippet(None, "", window, cx)
        }),
        _ => in_main_window(&ws, cx, |ws, window, cx| {
            let confirm = sidebar_tree::Confirm {
                title: "Delete 2 sessions?".into(),
                lines: Vec::new(),
                prod: 0,
                button: "Delete".into(),
                alt: None,
                action: sidebar_tree::ConfirmAction::OpenAll(Vec::new()),
                at: sidebar_tree::Stop::Cancel,
            };
            ws.ask(confirm, window, cx);
        }),
    }
    cx.run_until_parked();
    types("x", cx);
    assert_eq!(
        (a.typed(), b.typed()),
        (String::new(), String::new()),
        "at first"
    );
    cx.simulate_keystrokes("ctrl-shift-tab");
    cx.run_until_parked();
    types("hunter2", cx);
    assert_eq!((a.typed(), b.typed()), (String::new(), String::new()));
}

/// The names of all four pages, the button that hides the panel and the PROD mark fit in the sidebar at its usual width.
#[test]
fn the_pages_of_the_side_panel_fit_in_the_sidebar() {
    use crate::workspace::hosts_ui_tests::in_profile_with;
    for lang in ["en", "de", "es", "fr", "pt-BR", "ru", "uk", "zh-CN"] {
        let child = "workspace::tab_group_tests::around::pages_child";
        in_profile_with(child, &[("MYXTERM_LANG", lang)]);
    }
}

#[gpui::test]
#[ignore = "child"]
fn pages_child(cx: &mut TestAppContext) {
    let lang = std::env::var("MYXTERM_LANG").expect("which language");
    cx.executor().allow_parking();
    crate::lang::install_at_start();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let id = prod(&ws, "a-host-with-a-long-name-in-production", cx);
    in_main_window(&ws, cx, |ws, window, cx| {
        let target = SshTarget {
            host: "a-host-with-a-long-name-in-production.example".into(),
            user: Some("ops".into()),
            ..Default::default()
        };
        let (p, _) = pane_as(ws, Some(id), Identity::Ssh(target), window, cx);
        let i = ws.push_tab(MAIN_STRIP, Tab::Terminal(TermTab::single(p, cx)));
        ws.activate(i, window, cx);
        ws.toggle_side_panel(Panel::Snippets, cx);
    });
    cx.run_until_parked();
    let panel = bounds("side-history".into(), cx);
    let close = bounds("side-history-close".into(), cx);
    let plate = bounds("side-prod".into(), cx);
    for b in [close, plate] {
        assert!(
            b.left() >= panel.left() && b.right() <= panel.right(),
            "{lang}: {b:?}"
        );
    }
    for page in [
        "side-commands",
        "side-monitor",
        "side-snippets",
        "side-details",
    ] {
        let b = bounds(page.into(), cx);
        assert!(
            b.left() >= panel.left() && b.right() <= close.left() && b.bottom() <= plate.top(),
            "{lang}: {page} at {b:?}, the close button at {close:?}, PROD at {plate:?}"
        );
    }
}

child!(
    /// View > "Commands, monitor, snippets" after the session's details were shown (and hidden) last.
    the_command_for_commands_monitor_and_snippets_shows_one_of_them,
    details_child
);

#[gpui::test]
#[ignore = "child"]
fn details_child(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    for _ in 0..2 {
        cx.dispatch_action(ToggleSessionDetails);
        cx.run_until_parked();
    }
    cx.dispatch_action(ToggleHistoryPanel);
    cx.run_until_parked();
    let shown = ws.read_with(cx, |ws, _| {
        [
            Panel::Commands,
            Panel::Monitor,
            Panel::Snippets,
            Panel::Details,
        ]
        .map(|p| ws.side_shown(p))
    });
    assert_eq!(shown, [true, false, false, false]);
}

child!(
    /// `myxterm --session portal` for a web session, while MyXterm runs: a tab is added, and nothing says so.
    a_web_session_from_the_command_line_is_announced,
    web_child
);

#[gpui::test]
#[ignore = "child"]
fn web_child(cx: &mut TestAppContext) {
    use myxterm_open_running::Item;
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let e = Entry {
        name: "portal".into(),
        kind: Kind::Web,
        host: "https://portal.example/".into(),
        ..Entry::default()
    };
    saved(&ws, e, cx);
    let before = ws.read_with(cx, |ws, _| ws.tabs.len());
    in_main_window(&ws, cx, |ws, window, cx| {
        ws.open_handed(&[Item::Session("portal".into())], window, cx)
    });
    let (after, said) = ws.read_with(cx, |ws, _| {
        let shows = |t: &toasts::Toast| {
            let mut all = t.actions.iter();
            all.any(|a| matches!(a, toasts::ToastAction::ShowTab(_)))
        };
        (ws.tabs.len(), ws.toasts.iter().any(shows))
    });
    assert_eq!(
        (after - before, said),
        (1, true),
        "(tabs added, a note with Show)"
    );
}

/// The panel under the list at its smallest height still shows two rows above its buttons, also where the names of the
/// pages take two lines.
#[test]
fn the_smallest_panel_still_shows_two_rows() {
    use crate::workspace::hosts_ui_tests::in_profile_with;
    for lang in ["en", "ru", "zh-CN"] {
        let child = "workspace::tab_group_tests::around::small_child";
        in_profile_with(child, &[("MYXTERM_LANG", lang)]);
    }
}

#[gpui::test]
#[ignore = "child"]
fn small_child(cx: &mut TestAppContext) {
    let lang = std::env::var("MYXTERM_LANG").expect("which language");
    cx.executor().allow_parking();
    crate::lang::install_at_start();
    let (ws, cx) = open(cx, 0);
    wide(&ws, cx);
    let a = ssh_tab(&ws, "lab-a", cx);
    ws.update(cx, |ws, cx| {
        let s = ws.snippets().expect("store");
        s.add("Load", "uptime").expect("add");
        s.add("Disk", "df -h").expect("add");
        let (source, label, prod) = ws.history_source(&a.view, cx);
        for text in ["uptime", "df -h"] {
            crate::cmd_history::record(text, source.clone(), label.clone(), prod, None, cx);
        }
        ws.history.height = Some(1.0);
    });
    for (page, name) in [(Panel::Commands, "history"), (Panel::Snippets, "snippet")] {
        ws.update(cx, |ws, cx| ws.toggle_side_panel(page, cx));
        cx.run_until_parked();
        let panel = bounds("side-history".into(), cx);
        let end = match name {
            "snippet" => bounds("snippets-new".into(), cx).top(),
            _ => panel.bottom(),
        };
        let row = cx.debug_bounds(match name {
            "snippet" => "side-snippet-row-1",
            _ => "side-history-row-1",
        });
        assert!(
            row.is_some_and(|r| r.bottom() <= end),
            "{lang}, {name}: the second row {row:?} ends below {end:?}, panel {panel:?}"
        );
    }
}

child!(
    /// A window that is too low for the session list and the panel under it: the panel gives way, three sessions stay, and
    /// nothing is drawn below the window. In a higher one the panel takes no more than its share.
    the_session_list_keeps_three_rows_in_a_low_window,
    low_child
);

#[gpui::test]
#[ignore = "child"]
fn low_child(cx: &mut TestAppContext) {
    let (ws, cx) = open(cx, 9);
    for (page, height) in [
        (Panel::Commands, 700.0),
        (Panel::Commands, 420.0),
        (Panel::Snippets, 340.0),
        (Panel::Monitor, 300.0),
    ] {
        cx.simulate_resize(gpui::size(px(700.0), px(height)));
        ws.update(cx, |ws, cx| {
            ws.sidebar_open = true;
            ws.history.height = Some(900.0);
            if !ws.side_shown(page) {
                ws.toggle_side_panel(page, cx);
            }
            cx.notify();
        });
        cx.run_until_parked();
        let row = ws.read_with(cx, |ws, _| ws.row_h());
        let list = bounds("session-tree".into(), cx);
        let panel = bounds("side-history".into(), cx);
        let seen = (list, panel);
        assert!(
            f32::from(list.size.height) >= 3.0 * row,
            "{height}: {seen:?}"
        );
        assert!(panel.top() >= list.bottom() - px(1.0), "{height}: {seen:?}");
        assert!(panel.bottom() <= px(height), "{height}: {seen:?}");
        assert!(
            f32::from(panel.size.height) <= height * 0.6,
            "{height}: {seen:?}"
        );
    }
}

child!(
    /// What a program or a command that ended tells is marked on a tab nobody sees: the tab in front of another group is
    /// seen. A menu's check marks and the Files dock are those of the marked group.
    a_tab_in_front_of_its_group_has_no_alert_mark,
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
        "(first group, behind it, second)"
    );
    // On top of its group again: the mark goes.
    let i = place(&ws, &other.view, cx).0;
    in_main_window(&ws, cx, |ws, window, cx| ws.activate(i, window, cx));
    cx.run_until_parked();
    ws.read_with(cx, |ws, _| assert!(ws.tab_alert(&ws.tabs[i]).is_none()));
}

#[path = "keyboard_tests.rs"]
mod keyboard;

#[path = "tab_group_joined_tests.rs"]
mod joined_tab;

#[path = "side_handle_tests.rs"]
mod side_handles;
