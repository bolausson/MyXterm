//! "Send text" with sessions that keep what they are sent.

use super::super::hosts_ui_tests::{in_profile, open};
use super::super::strips::MAIN_STRIP;
use super::*;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use myxterm_terminal::{NoControl, Stream, StreamSpec};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

type Ws<'a> = &'a Entity<Workspace>;

struct Remote(Receiver<Vec<u8>>, Vec<u8>);

impl std::io::Read for Remote {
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

#[derive(Clone, Default)]
struct Got(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Got {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("got").extend_from_slice(b);
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A session that keeps what it is sent.
struct Term {
    view: Entity<TerminalView>,
    says: Sender<Vec<u8>>,
    got: Got,
}

impl Term {
    /// What arrived since the last time.
    fn got(&self, cx: &mut VisualTestContext) -> String {
        // Written by a thread of its own.
        let mut last = usize::MAX;
        for _ in 0..100 {
            cx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(5));
            let n = self.got.0.lock().expect("got").len();
            if n == last {
                break;
            }
            last = n;
        }
        let bytes = std::mem::take(&mut *self.got.0.lock().expect("got"));
        String::from_utf8(bytes).expect("text")
    }
}

/// Opens saved session `name` in a tab of the main window, over a stream of the test.
fn term(ws: Ws, name: &str, env: Option<&str>, cx: &mut VisualTestContext) -> Term {
    let t = term_after(ws, name, env, || (), cx);
    say(&t, "\r\nready$ ", cx);
    t.got(cx);
    t
}

/// The same, with a server that answers only once something comes from `waits`.
fn late_term(ws: Ws, name: &str, waits: Receiver<()>, cx: &mut VisualTestContext) -> Term {
    let wait = move || {
        let _ = waits.recv();
    };
    term_after(ws, name, None, wait, cx)
}

/// The same; the connection is made after `first`.
fn term_after(
    ws: Ws,
    name: &str,
    env: Option<&str>,
    first: impl FnOnce() + Send + 'static,
    cx: &mut VisualTestContext,
) -> Term {
    let (says, rx) = channel();
    let got = Got::default();
    let writer = got.clone();
    let spec = StreamSpec {
        connecting: None,
        connect: Box::new(move || {
            first();
            Ok(Stream {
                reader: Box::new(Remote(rx, Vec::new())),
                writer: Box::new(writer),
                control: Arc::new(NoControl),
                banner: None,
            })
        }),
    };
    let view = cx.update(|window, app| {
        ws.update(app, |ws, cx| {
            let store = ws.store.as_mut().expect("store");
            let e = store.entries().iter().find(|e| e.name == name);
            let mut e = e.expect("session").clone();
            e.environment = env.map(str::to_string);
            e.kind = myxterm_sessions::Kind::Telnet;
            (e.host, e.user) = (format!("{name}.example"), Some("ops".into()));
            let id = e.id.clone();
            store.update(e).expect("saved");
            let identity = Identity::Telnet {
                host: format!("{name}.example"),
                port: 23,
                via: None,
            };
            let view = TerminalView::open_stream(spec, identity, cx).expect("view");
            let pane = ws.wire_pane(view.clone(), Some(id), window, cx);
            let uid = next_tab_uid(cx);
            let tab = TermTab::new(uid, vec![pane], 0, Layout::Columns);
            let ti = ws.push_tab(MAIN_STRIP, Tab::Terminal(tab));
            ws.activate(ti, window, cx);
            view
        })
    });
    Term { view, says, got }
}

fn say(t: &Term, text: &str, cx: &mut VisualTestContext) {
    t.says.send(text.as_bytes().to_vec()).expect("open");
    let want = text.trim();
    for _ in 0..300 {
        cx.run_until_parked();
        if t.view
            .read_with(cx, |v, _| v.text_for_test())
            .contains(want)
        {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("never shown: {want}");
}

fn click(what: &'static str, cx: &mut VisualTestContext) {
    let at = cx.debug_bounds(what).unwrap_or_else(|| panic!("{what}"));
    cx.simulate_click(at.center(), Modifiers::none());
    cx.run_until_parked();
}

/// The last message, wherever it is shown.
fn banner(ws: Ws, cx: &mut VisualTestContext) -> Option<String> {
    ws.update(cx, |ws, _| {
        let toast = ws.toasts.pop_if(|t| !t.disclosure).map(|t| t.text);
        ws.banner.take().or(toast)
    })
}

fn answer(ws: Ws, stop: Stop, cx: &mut VisualTestContext) {
    cx.update(|window, app| ws.update(app, |ws, cx| ws.close_confirm(stop, window, cx)));
    cx.run_until_parked();
}

/// Their tabs are a group of tabs.
fn grouped(ws: Ws, name: &str, of: &[&Term], cx: &mut VisualTestContext) {
    ws.update(cx, |ws, cx| {
        let key = |ws: &Workspace, t: &Term| ws.tabs[ws.tab_of_view(&t.view).expect("open")].key();
        let first = key(ws, of[0]);
        let colour = myxterm_tab_groups::Colour::default();
        let g = ws.groups.create(name, "Group", colour, first);
        for t in of {
            let key = key(ws, t);
            ws.groups.join(key, g);
        }
        ws.settle(MAIN_STRIP);
        cx.notify();
    });
    cx.run_until_parked();
}

/// Both in one tab with multi-input on.
fn join(ws: Ws, a: &Term, b: &Term, cx: &mut VisualTestContext) {
    ws.update_in(cx, |ws, window, cx| {
        let key = |v| ws.tabs[ws.tab_of_view(v).expect("open")].key();
        let (to, from) = (key(&a.view), key(&b.view));
        ws.join_tab_into(from, to, window, cx);
        let i = ws.tab_of_view(&a.view).expect("open");
        ws.activate(i, window, cx);
        ws.start_multi_input(i, cx);
    });
    cx.run_until_parked();
    let (all, now) = (multi_input::Target::AllGuarded, std::time::Instant::now());
    let press = multi_input::Press {
        clicks: 1,
        repeat: false,
    };
    ws.update(cx, |ws, cx| {
        let s = MAIN_STRIP;
        ws.include_press(s, all, press, now, cx);
        let later = now + std::time::Duration::from_secs(1);
        ws.include_press(s, all, press, later, cx);
    });
}

#[test]
fn the_line_goes_where_it_says() {
    in_profile("workspace::send_line::tests::line_child");
}

#[gpui::test]
#[ignore = "runs in a throw-away profile, started by the_line_goes_where_it_says"]
fn line_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 4);
    cx.update(|_, cx| crate::text_input::bind_keys(cx));
    let a = term(&ws, "imported-000", None, cx);
    let b = term(&ws, "imported-001", None, cx);
    let p = term(&ws, "imported-002", Some("prod"), cx);
    cx.dispatch_action(ToggleSendText);
    cx.run_until_parked();
    assert!(crate::app_settings::load().0.send_text, "saved");
    let all = |cx: &mut VisualTestContext| (a.got(cx), b.got(cx), p.got(cx));
    let s = |a: &str, b: &str, p: &str| (a.to_string(), b.to_string(), p.to_string());
    let choose = |to: To, cx: &mut VisualTestContext| {
        click("send-to", cx);
        let i = ws.read_with(cx, |ws, _| {
            let menu = ws.send.menu.as_ref().expect("open");
            menu.rows.iter().position(|(t, _)| *t == to)
        });
        let i = i.expect("a row");
        click(["send-to-0", "send-to-1", "send-to-2", "send-to-3"][i], cx);
        assert_eq!(ws.read_with(cx, |ws, _| ws.send.to), to);
    };
    let counts = |cx: &mut VisualTestContext| {
        ws.read_with(cx, |ws, cx| {
            To::ALL.map(|to| ws.targets(MAIN_STRIP, to, cx).len())
        })
    };
    // No group of tabs, one visible session and one area: all three are the current session.
    assert_eq!(counts(cx), [1, 1, 1, 1, 3]);
    click("send-to", cx);
    ws.read_with(cx, |ws, _| {
        let menu = ws.send.menu.as_ref().expect("open");
        assert!(menu.rows.iter().all(|(t, _)| *t != To::Area));
    });
    cx.simulate_keystrokes("escape");
    // In two tab areas: what one area has, what the window has, and what both show.
    cx.update(|window, app| {
        ws.update(app, |ws, cx| {
            let ti = ws.tab_of_view(&p.view).expect("tab");
            ws.tab_to_new_area(ti, crate::tab_areas::Side::Right, window, cx)
        })
    });
    cx.run_until_parked();
    let front = ws.read_with(cx, |ws, cx| {
        To::ALL.map(|to| ws.targets(ws.front_strip(), to, cx).len())
    });
    assert_eq!(front, [1, 1, 1, 2, 3]);
    assert_eq!(counts(cx), [1, 1, 2, 2, 3]);
    cx.update(|window, app| {
        ws.update(app, |ws, cx| {
            let ti = ws.tab_of_view(&p.view).expect("tab");
            ws.tab_to_area(
                ti,
                crate::tab_areas::FIRST,
                myxterm_tab_groups::Onto::End,
                window,
                cx,
            )
        })
    });
    cx.run_until_parked();
    assert_eq!(counts(cx), [1, 1, 1, 1, 3]);
    grouped(&ws, "Ours", &[&a, &b, &p], cx);
    assert_eq!(counts(cx), [1, 3, 1, 1, 3]);
    cx.update(|window, app| {
        let line = ws.read(app).send.lines[&WinId::MAIN]
            .input
            .focus_handle(app);
        window.focus(&line, app)
    });

    // PROD in front: a question, and nothing before the answer. The line has the keyboard from the start.
    cx.simulate_input("uptime \\n");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(all(cx), s("", "", ""));
    let asked = ws.read_with(cx, |ws, _| {
        let c = ws.tree.confirm.as_ref().expect("asks");
        (c.lines.join("\n"), c.alt.is_some(), c.at)
    });
    assert!(
        asked.0.contains("uptime") && asked.0.contains("imported-002"),
        "{asked:?}"
    );
    assert_eq!((asked.1, asked.2), (false, Stop::Cancel));
    answer(&ws, Stop::Cancel, cx);
    assert_eq!(all(cx), s("", "", ""));
    // The line has the keyboard again: what is typed next is asked about, too, and no terminal gets it.
    cx.simulate_input("reboot");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(all(cx), s("", "", ""));
    // Nor does a second line take the place of the one that is asked about.
    cx.update(|window, app| {
        let other = "other".to_string();
        ws.update(app, |ws, cx| ws.send_to(other, To::TabGroup, window, cx))
    });
    let lines = ws.read_with(cx, |ws, _| {
        ws.tree.confirm.as_ref().expect("asks").lines.join(" ")
    });
    assert!(lines.contains("reboot"), "{lines}");
    answer(&ws, Stop::Cancel, cx);
    assert_eq!(all(cx), s("", "", ""));

    // All of them: only the others, or everyone. What is typed is sent as it is.
    choose(To::TabGroup, cx);
    assert_eq!(crate::app_settings::load().0.send_to, To::TabGroup, "saved");
    for (stop, want) in [
        (Stop::Alt, s("w \\n\r", "w \\n\r", "")),
        (Stop::Confirm, s("w \\n\r", "w \\n\r", "w \\n\r")),
    ] {
        click("send-line", cx);
        cx.simulate_input("w \\n");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(all(cx), s("", "", ""));
        answer(&ws, stop, cx);
        assert_eq!(all(cx), want);
    }

    // One that becomes PROD while the question is open wasn't asked about.
    let set_env = |name: &str, env: Option<&str>, cx: &mut VisualTestContext| {
        ws.update(cx, |ws, cx| {
            let e = ws.saved_entries().iter().find(|e| e.name == name);
            let mut e = e.expect("session").clone();
            e.environment = env.map(str::to_string);
            ws.store.as_mut().expect("store").update(e).expect("saved");
            cx.notify();
        });
        cx.run_until_parked();
    };
    click("send-line", cx);
    cx.simulate_input("ls");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    set_env("imported-001", Some("prod"), cx);
    answer(&ws, Stop::Confirm, cx);
    assert_eq!(all(cx), s("ls\r", "", "ls\r"));
    assert!(banner(&ws, cx).expect("said").contains("imported-001"));
    set_env("imported-001", None, cx);

    // Without PROD nothing is asked; the line keeps the keyboard, and Up and Down bring lines back.
    cx.update(|window, app| {
        ws.update(app, |ws, cx| {
            let ti = ws.tab_of_view(&b.view).expect("tab");
            ws.activate(ti, window, cx)
        })
    });
    choose(To::Current, cx);
    click("send-line", cx);
    for line in ["one", "two"] {
        cx.simulate_input(line);
        cx.simulate_keystrokes("enter");
        assert_eq!(all(cx), s("", &format!("{line}\r"), ""));
    }
    cx.simulate_input("draft");
    for (keys, want) in [
        ("up", "two"),
        ("up", "one"),
        ("up", "ls"),
        ("down", "one"),
        ("down", "two"),
        ("down", "draft"),
        ("down", "draft"),
        ("up", "two"),
    ] {
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
        let line = ws.update(cx, |ws, cx| ws.send_line(WinId::MAIN, cx).read(cx).text());
        assert_eq!(line, want);
    }
    cx.simulate_keystrokes("enter");
    assert_eq!(all(cx), s("", "two\r", ""));
    // An empty line is Enter.
    cx.simulate_keystrokes("enter");
    assert_eq!(all(cx), s("", "\r", ""));

    // A session at a password prompt gets nothing, and is named; the others do.
    set_env("imported-002", None, cx);
    say(&a, "\r\n[sudo] password for ops: ", cx);
    choose(To::TabGroup, cx);
    click("send-line", cx);
    cx.simulate_input("ls");
    cx.simulate_keystrokes("enter");
    assert_eq!(all(cx), s("", "ls\r", "ls\r"));
    assert!(banner(&ws, cx).expect("said").contains("imported-000"));
    // Nor at a question that a command would be the answer to.
    for (question, takes) in [
        ("lab login: ", false),
        ("Username: ", false),
        ("Are you sure (yes/no/[fingerprint])? ", false),
        ("Please type 'yes', 'no' or the fingerprint: ", false),
        ("ops@lab:~/login$ ", true),
        ("Last login: Mon Dec 1 08:00", true),
    ] {
        say(&a, &format!("\r\n{question}"), cx);
        let took = a.view.read_with(cx, |v, cx| v.takes_line(cx));
        assert_eq!(took, takes, "{question}");
    }
    say(&a, "\r\n[sudo] password for ops: ", cx);
    // Escape gives the keyboard back to the terminal; turned off, the row is gone.
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    let h = b.view.read_with(cx, |v, cx| v.focus_handle(cx));
    assert!(cx.update(|window, _| h.is_focused(window)));
    cx.dispatch_action(ToggleSendText);
    cx.run_until_parked();
    assert!(cx.debug_bounds("send-row").is_none());
}

#[test]
fn a_line_for_one_session_stays_out_of_its_group() {
    in_profile("workspace::send_line::tests::group_child");
}

/// Two panes with multi-input on: a line for the current session is not mirrored, one for the visible ones comes once to each.
#[gpui::test]
#[ignore = "runs in a throw-away profile, started by a_line_for_one_session_stays_out_of_its_group"]
fn group_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 2);
    let a = term(&ws, "imported-000", None, cx);
    let b = term(&ws, "imported-001", None, cx);
    join(&ws, &a, &b, cx);
    let send = |to: To, cx: &mut VisualTestContext| {
        ws.update_in(cx, |ws, window, cx| {
            ws.send_to("uptime".into(), to, window, cx)
        });
        (a.got(cx), b.got(cx))
    };
    let (one, two) = send(To::Current, cx);
    assert_eq!(format!("{one}{two}"), "uptime\r");
    let both = send(To::Visible, cx);
    assert_eq!(both, ("uptime\r".into(), "uptime\r".into()));
    // What is typed goes to both, as before.
    ws.update_in(cx, |ws, window, cx| ws.refocus_active(window, cx));
    cx.simulate_input("w");
    cx.run_until_parked();
    assert_eq!((a.got(cx), b.got(cx)), ("w".into(), "w".into()));
}

#[test]
fn locked_it_sends_nothing_and_isnt_read() {
    in_profile("workspace::send_line::tests::lock_child");
}

/// "Lock MyXterm" with a line half typed and a question open (APP-110).
#[gpui::test]
#[ignore = "runs in a throw-away profile, started by locked_it_sends_nothing_and_isnt_read"]
fn lock_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 2);
    cx.update(|_, cx| crate::text_input::bind_keys(cx));
    let a = term(&ws, "imported-000", None, cx);
    let p = term(&ws, "imported-001", Some("prod"), cx);
    grouped(&ws, "Ours", &[&a, &p], cx);
    cx.dispatch_action(ToggleSendText);
    cx.run_until_parked();
    cx.simulate_input("half typed");
    assert!(cx.debug_bounds("send-to").is_some());
    let typed = |cx: &mut VisualTestContext| {
        ws.read_with(cx, |ws, cx| {
            let line = ws.send.lines.values().next().expect("a line");
            line.input.read(cx).text()
        })
    };
    assert_eq!(typed(cx), "half typed");
    ws.update_in(cx, |ws, window, cx| {
        ws.send_to("reboot".into(), To::TabGroup, window, cx);
        assert!(ws.tree.confirm.is_some(), "PROD is asked about");
    });
    app_lock::tests::lock_for_test(&ws, cx);
    assert!(cx.debug_bounds("send-to").is_none(), "not drawn");
    cx.simulate_input("x");
    cx.simulate_keystrokes("enter");
    // That key was the answer to the lock: lock again, and try what doesn't pass the keyboard.
    app_lock::tests::lock_for_test(&ws, cx);
    ws.update_in(cx, |ws, window, cx| {
        ws.close_confirm(Stop::Confirm, window, cx);
        ws.send_to("ls".into(), To::TabGroup, window, cx);
    });
    assert_eq!((a.got(cx), p.got(cx)), (String::new(), String::new()));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(typed(cx), "half typed", "and it is there again");
    assert_eq!((a.got(cx), p.got(cx)), (String::new(), String::new()));
}

#[test]
fn a_prod_session_gets_nothing_that_was_not_asked_about() {
    in_profile("workspace::send_line::tests::ready_child");
}

/// A PROD session is at a password prompt when Enter is pressed, so nothing is asked about it. Its prompt comes back
/// before the line goes out: it is named and gets nothing.
#[gpui::test]
#[ignore = "runs in a throw-away profile, started by a_prod_session_gets_nothing_that_was_not_asked_about"]
fn ready_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 2);
    let a = term(&ws, "imported-000", None, cx);
    let p = term(&ws, "imported-001", Some("prod"), cx);
    grouped(&ws, "Ours", &[&a, &p], cx);
    say(&p, "\r\n[sudo] password for ops: ", cx);
    let looked = ws.update(cx, |ws, cx| ws.looked_at(MAIN_STRIP, To::TabGroup, cx));
    say(&p, "\r\nready again$ ", cx);
    ws.update_in(cx, |ws, window, cx| {
        ws.send_targets("reboot".into(), looked, window, cx);
        assert!(ws.tree.confirm.is_none(), "nothing to ask about");
    });
    assert_eq!((a.got(cx), p.got(cx)), ("reboot\r".into(), String::new()));
    assert!(banner(&ws, cx).expect("said").contains("imported-001"));
}

#[test]
fn a_password_prompt_in_tmux_gets_nothing_and_up_forgets_the_line() {
    in_profile("workspace::send_line::tests::tmux_child");
}

/// The prompt is on the alternate screen, as in tmux or screen. What it refused was a password, maybe: Up has it no more.
#[gpui::test]
#[ignore = "runs in a throw-away profile, started by a_password_prompt_in_tmux_gets_nothing_and_up_forgets_the_line"]
fn tmux_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 2);
    cx.update(|_, cx| crate::text_input::bind_keys(cx));
    let a = term(&ws, "imported-000", None, cx);
    cx.dispatch_action(ToggleSendText);
    cx.run_until_parked();
    let line = |text: &str, cx: &mut VisualTestContext| {
        cx.simulate_input(text);
        cx.simulate_keystrokes("enter");
        a.got(cx)
    };
    // `say` reads the other screen.
    let draw = |text: &str, asks: bool, cx: &mut VisualTestContext| {
        a.says.send(text.as_bytes().to_vec()).expect("open");
        for _ in 0..300 {
            cx.run_until_parked();
            let (alt, now) = (a.view).read_with(cx, |v, _| (v.on_alt_screen(), v.at_secret()));
            if alt && now == asks {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("never shown: {text}");
    };
    draw("\x1b[?1049h\x1b[2;1Hops@lab:~$ ", false, cx);
    assert_eq!(line("uptime", cx), "uptime\r");
    draw("\x1b[3;1H[sudo] password for ops: ", true, cx);
    assert_eq!(line("made-up-secret", cx), "");
    assert!(banner(&ws, cx).expect("said").contains("imported-000"));
    cx.simulate_keystrokes("up");
    cx.run_until_parked();
    let shown = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        ws.update(cx, |ws, cx| ws.send_line(WinId::MAIN, cx).read(cx).text())
    };
    assert_eq!(shown(cx), "uptime");
    // A line that another session got stays.
    let b = term(&ws, "imported-001", None, cx);
    grouped(&ws, "Ours", &[&a, &b], cx);
    ws.update_in(cx, |ws, window, cx| {
        ws.send.to = To::TabGroup;
        let line = ws.send_line(WinId::MAIN, cx);
        line.update(cx, |l, cx| l.set_text("", cx));
        window.focus(&line.focus_handle(cx), cx);
    });
    assert_eq!(line("hostname", cx), "");
    assert_eq!(b.got(cx), "hostname\r");
    cx.simulate_keystrokes("up");
    assert_eq!(shown(cx), "hostname");
}

#[test]
fn the_open_tabs_group_gets_the_line() {
    in_profile("workspace::send_line::tests::tab_group_child");
}

/// A group of a split tab and a PROD one, folded, and a tab outside. The group is the one of the open tab: where that has
/// none, the line goes to that tab alone, and the button says so.
#[gpui::test]
#[ignore = "runs in a throw-away profile, started by the_open_tabs_group_gets_the_line"]
fn tab_group_child(cx: &mut TestAppContext) {
    use myxterm_tab_groups::Colour;
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 4);
    let a = term(&ws, "imported-000", None, cx);
    let b = term(&ws, "imported-001", None, cx);
    let p = term(&ws, "imported-002", Some("prod"), cx);
    let out = term(&ws, "imported-003", None, cx);
    let show = |t: &Term, cx: &mut VisualTestContext| {
        ws.update_in(cx, |ws, window, cx| {
            let i = ws.tab_of_view(&t.view).expect("open");
            ws.activate(i, window, cx);
        });
        cx.run_until_parked();
    };
    let group = ws.update_in(cx, |ws, window, cx| {
        let key = |ws: &Workspace, t: &Term| ws.tabs[ws.tab_of_view(&t.view).expect("open")].key();
        let (ka, kb, kp) = (key(ws, &a), key(ws, &b), key(ws, &p));
        ws.join_tab_into(kb, ka, window, cx);
        let g = (ws.groups).create("Enterprise", "Group", Colour::default(), ka);
        ws.groups.join(kp, g);
        ws.groups.set_folded(g, true);
        ws.settle(MAIN_STRIP);
        ws.send.to = To::TabGroup;
        g
    });
    // The label of the row, if there is one, and how many get a line.
    let row = |s: usize, cx: &mut VisualTestContext| {
        ws.read_with(cx, |ws, cx| {
            let n = ws.targets(s, To::TabGroup, cx).len();
            let there = ws.destination(s, To::TabGroup, cx) == To::TabGroup;
            (there.then(|| ws.label_of(s, To::TabGroup, n)), n)
        })
    };
    let send = |cx: &mut VisualTestContext| {
        ws.update_in(cx, |ws, window, cx| {
            ws.send_to("uptime".into(), ws.send.to, window, cx)
        });
        cx.run_until_parked();
    };
    let all = |cx: &mut VisualTestContext| [&a, &b, &p, &out].map(|t| t.got(cx));
    show(&a, cx);
    let label = Some("Tab group \u{201c}Enterprise\u{201d} (3)".to_string());
    assert_eq!(row(MAIN_STRIP, cx), (label.clone(), 3));
    send(cx);
    let asked = ws.read_with(cx, |ws, _| {
        let c = ws.tree.confirm.as_ref().expect("asks about PROD");
        (c.title.clone(), c.lines.join("\n"))
    });
    assert!(asked.0.contains("3 sessions"), "{asked:?}");
    assert!(asked.1.contains("imported-002"), "{asked:?}");
    assert!(!asked.1.contains("imported-003"), "{asked:?}");
    answer(&ws, Stop::Alt, cx);
    assert_eq!(all(cx), ["uptime\r", "uptime\r", "", ""]);
    send(cx);
    answer(&ws, Stop::Confirm, cx);
    assert_eq!(all(cx), ["uptime\r", "uptime\r", "uptime\r", ""]);

    // A tab without a group.
    show(&out, cx);
    assert_eq!(row(MAIN_STRIP, cx), (None, 1));
    send(cx);
    assert_eq!(all(cx), ["", "", "", "uptime\r"]);
    // Kept without the name of a group.
    ws.update(cx, |ws, _| ws.save_settings());
    assert_eq!(crate::app_settings::load().0.send_to, To::TabGroup);

    // Another window has its own.
    ws.update_in(cx, |ws, window, cx| {
        let i = ws.tab_of_view(&out.view).expect("open");
        let key = ws.tabs[i].key();
        ws.groups.create("Lab", "Group", Colour::default(), key);
        ws.move_tab_to_new_window(i, window, cx);
    });
    cx.run_until_parked();
    let s = ws.read_with(cx, |ws, _| {
        ws.strip_of(ws.tab_of_view(&out.view).expect("open"))
    });
    assert_ne!(s, MAIN_STRIP);
    let lab = Some("Tab group \u{201c}Lab\u{201d} (1)".to_string());
    assert_eq!(row(s, cx), (lab, 1));
    show(&p, cx);
    assert_eq!(row(MAIN_STRIP, cx), (label, 3));
    assert!(ws.read_with(cx, |ws, _| ws.groups.group(group).is_some_and(|g| g.folded)));
}

#[test]
fn the_visible_sessions_are_there_when_there_are_two() {
    in_profile("workspace::send_line::tests::visible_child");
}

/// "Visible sessions" is chosen. With one that is the current session, the choice stays, and a second window brings it
/// back.
#[gpui::test]
#[ignore = "runs in a throw-away profile, started by the_visible_sessions_are_there_when_there_are_two"]
fn visible_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 2);
    let a = term(&ws, "imported-000", None, cx);
    let b = term(&ws, "imported-001", None, cx);
    cx.dispatch_action(ToggleSendText);
    ws.update(cx, |ws, _| ws.send.to = To::Visible);
    cx.run_until_parked();
    // (the rows of the menu, the choice)
    let now = |cx: &mut VisualTestContext| {
        click("send-to", cx);
        let got = ws.read_with(cx, |ws, _| {
            let rows = &ws.send.menu.as_ref().expect("open").rows;
            let rows: Vec<String> = rows.iter().map(|(_, l)| l.clone()).collect();
            (rows.join(", "), ws.send.to)
        });
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        got
    };
    let send = |cx: &mut VisualTestContext| {
        // From the main window, whichever drew last.
        cx.update(|window, app| {
            ws.update(app, |ws, cx| {
                ws.send_to("uptime".into(), ws.send.to, window, cx)
            })
        });
        (a.got(cx), b.got(cx))
    };
    let line = || "uptime\r".to_string();
    assert_eq!(
        now(cx),
        ("Current session (1), All sessions (2)".into(), To::Visible)
    );
    assert_eq!(send(cx), (String::new(), line()));
    ws.update(cx, |ws, _| ws.save_settings());
    assert_eq!(crate::app_settings::load().0.send_to, To::Visible);
    ws.update_in(cx, |ws, window, cx| {
        let i = ws.tab_of_view(&b.view).expect("open");
        ws.move_tab_to_new_window(i, window, cx);
    });
    cx.run_until_parked();
    let rows = "Current session (1), Visible sessions (2), All sessions (2)";
    assert_eq!(now(cx), (rows.into(), To::Visible));
    assert_eq!(send(cx), (line(), line()));
    // All of them, in the other window, too. When only one is connected that is the current session.
    ws.update(cx, |ws, _| ws.send.to = To::All);
    assert_eq!(send(cx), (line(), line()));
    b.view.update(cx, |v, cx| v.exit_for_test(cx));
    cx.run_until_parked();
    assert_eq!(now(cx), ("Current session (1)".into(), To::All));
    assert_eq!(send(cx), (line(), String::new()));
}

#[test]
fn only_connected_sessions_count_and_get_it() {
    in_profile("workspace::send_line::tests::connected_child");
}

/// In one group: a connected session, one that ended, one whose server hasn't answered yet, one that waits for its first
/// sign-in, and one at a password prompt. Only the last one is named; the three without a connection are neither counted
/// nor mentioned. Where nothing is connected, a note says that.
#[gpui::test]
#[ignore = "runs in a throw-away profile, started by only_connected_sessions_count_and_get_it"]
fn connected_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 5);
    let a = term(&ws, "imported-000", None, cx);
    let ended = term(&ws, "imported-001", None, cx);
    let asks = term(&ws, "imported-002", None, cx);
    let prompt = term(&ws, "imported-003", None, cx);
    let (answers, waits) = channel::<()>();
    let late = late_term(&ws, "imported-004", waits, cx);
    grouped(&ws, "Ours", &[&a, &ended, &asks, &prompt, &late], cx);
    say(&prompt, "\r\n[sudo] password for ops: ", cx);
    ended.view.update(cx, |v, cx| v.exit_for_test(cx));
    asks.view.update(cx, |v, cx| v.signs_in_for_test(cx));
    cx.run_until_parked();
    let show = |t: &Term, cx: &mut VisualTestContext| {
        ws.update_in(cx, |ws, window, cx| {
            let i = ws.tab_of_view(&t.view).expect("open");
            ws.activate(i, window, cx);
        });
        cx.run_until_parked();
    };
    let count = |cx: &mut VisualTestContext| {
        ws.read_with(cx, |ws, cx| ws.targets(MAIN_STRIP, To::TabGroup, cx).len())
    };
    let send = |to: To, cx: &mut VisualTestContext| {
        ws.update_in(cx, |ws, window, cx| {
            ws.send_to("uptime".into(), to, window, cx)
        });
        cx.run_until_parked();
        banner(&ws, cx).unwrap_or_default()
    };
    show(&a, cx);
    assert_eq!(count(cx), 2);
    let everywhere =
        |ws: &mut Workspace, cx: &mut Context<Workspace>| ws.targets(MAIN_STRIP, To::All, cx).len();
    assert_eq!(ws.update(cx, everywhere), 2);
    let said = send(To::TabGroup, cx);
    assert_eq!(a.got(cx), "uptime\r");
    assert!(said.contains("imported-003"), "{said}");
    for left in ["000", "001", "002", "004"] {
        assert!(!said.contains(&format!("imported-{left}")), "{said}");
    }
    say(&prompt, "\r\nready again$ ", cx);
    assert_eq!(
        send(To::TabGroup, cx),
        "",
        "nothing to say about the others"
    );
    assert_eq!(
        (a.got(cx), prompt.got(cx)),
        ("uptime\r".into(), "uptime\r".into())
    );
    for t in [&ended, &late, &asks] {
        show(t, cx);
        assert_eq!(
            send(To::Current, cx),
            "Not sent: no session there is connected."
        );
        assert_eq!(t.got(cx), "");
    }
    // A reconnect that is only being tried is no connection: the button doesn't jump with every try.
    asks.view.update(cx, |v, cx| v.try_for_test(7, cx));
    show(&a, cx);
    assert_eq!(count(cx), 2);
    // The server answers: that one is there as well.
    answers.send(()).expect("waits");
    say(&late, "\r\nready$ ", cx);
    assert_eq!(count(cx), 3);
}

#[test]
fn the_line_reaches_no_more_than_the_button_says() {
    in_profile("workspace::send_line::tests::drawn_child");
}

/// A session in a background tab gets its connection while nothing is drawn. Enter goes to what the button named, and the
/// next line to both.
#[gpui::test]
#[ignore = "runs in a throw-away profile, started by the_line_reaches_no_more_than_the_button_says"]
fn drawn_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 2);
    cx.update(|_, cx| crate::text_input::bind_keys(cx));
    let (answers, waits) = channel::<()>();
    let late = late_term(&ws, "imported-001", waits, cx);
    let a = term(&ws, "imported-000", None, cx);
    cx.dispatch_action(ToggleSendText);
    ws.update(cx, |ws, cx| {
        ws.send.to = To::All;
        cx.notify();
    });
    cx.run_until_parked();
    cx.simulate_input("uptime");
    answers.send(()).expect("waits");
    for _ in 0..300 {
        if late.view.read_with(cx, |v, cx| v.is_connected(cx)) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(late.view.read_with(cx, |v, cx| v.is_connected(cx)));
    cx.simulate_keystrokes("enter");
    let got = (a.got(cx), late.got(cx));
    assert_eq!(got, ("uptime\r".into(), String::new()));
    cx.simulate_input("uptime");
    cx.simulate_keystrokes("enter");
    let got = (a.got(cx), late.got(cx));
    assert_eq!(got, ("uptime\r".into(), "uptime\r".into()));
}

#[test]
fn system_ssh_counts_from_its_first_output() {
    in_profile("workspace::send_line::tests::system_child");
}

/// Until system OpenSSH says something, nobody knows whether there is a connection, and a line would wait and run after
/// the sign-in.
#[gpui::test]
#[ignore = "runs in a throw-away profile, started by system_ssh_counts_from_its_first_output"]
fn system_child(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 1);
    let t = term_after(&ws, "imported-000", None, || (), cx);
    t.view.update(cx, |v, _| {
        let mut target = SshTarget {
            host: "imported-000.example".into(),
            ..SshTarget::default()
        };
        target.options.engine = Some(myxterm_sessions::Engine::System);
        v.identity_for_test(Identity::Ssh(target))
    });
    t.got(cx);
    let there = |cx: &mut VisualTestContext| t.view.read_with(cx, |v, cx| v.is_connected(cx));
    assert!(!there(cx));
    say(&t, "\r\nready$ ", cx);
    assert!(there(cx));
}
