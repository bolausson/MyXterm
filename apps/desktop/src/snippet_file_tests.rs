//! Snippets from a file, from the button to the terminal, in a throw-away profile.

use super::super::admin_ui_tests::local_pane;
use super::super::hosts_ui_tests::{in_profile, open};
use super::super::sidebar_history::Side;
use super::*;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use myxterm_snippets::file::FROM_FILE;

/// A test that holds it is a disk that doesn't answer.
pub(super) static HOLD: std::sync::Mutex<()> = std::sync::Mutex::new(());

type Ws<'a> = &'a Entity<Workspace>;

macro_rules! child {
    ($(#[$doc:meta])* $name:ident, $child:ident) => {
        $(#[$doc])*
        #[test]
        fn $name() {
            in_profile(concat!("workspace::snippet_file::tests::", stringify!($child)));
        }
    };
}

fn start(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.executor().allow_parking();
    let (ws, cx) = open(cx, 2);
    cx.update(|_, cx| cx.bind_keys(crate::text_input::key_bindings()));
    cx.simulate_resize(gpui::size(px(1100.0), px(900.0)));
    (ws, cx)
}

fn terminal(ws: Ws, cx: &mut VisualTestContext) -> Entity<TerminalView> {
    let v = ws.update_in(cx, |ws, window, cx| {
        let pane = local_pane(ws, false, window, cx);
        let view = pane.view.clone();
        ws.push_tab(MAIN_STRIP, Tab::Terminal(TermTab::single(pane, cx)));
        ws.activate(ws.tabs.len() - 1, window, cx);
        view
    });
    cx.run_until_parked();
    v
}

/// What the terminal got since the last time.
fn got(v: &Entity<TerminalView>, cx: &mut VisualTestContext) -> String {
    v.update(cx, |v, _| {
        let all = String::from_utf8_lossy(v.written_for_test()).into_owned();
        v.forget_written_for_test();
        all
    })
}

fn said(ws: Ws, cx: &mut VisualTestContext) -> String {
    ws.update(cx, |ws, _| {
        let last = (ws.toasts.pop_if(|t| !t.disclosure)).map(|t| t.text.to_string());
        let note = ws.snip.note.take();
        ws.info.take().or(note).or(last).unwrap_or_default()
    })
}

fn sum(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let sum = sha2::Sha256::digest(bytes);
    sum.iter().map(|b| format!("{b:02x}")).collect()
}

/// A snippet called "Load" with a button, from `path`, whose content is known.
fn from(ws: Ws, path: &Path, cx: &mut VisualTestContext) -> String {
    let sum = sum(&std::fs::read(path).unwrap_or_default());
    let path = path.to_str().expect("a name").to_owned();
    let id = ws.update(cx, |ws, cx| {
        let id = (ws.snippets().expect("store")).add("Load", FROM_FILE);
        let id = id.expect("added");
        ws.set_snippet_button(&id, true);
        ws.set_snippet_file(
            &id,
            "Load",
            Some(crate::snippet_sheet::Chosen { path, sum }),
        );
        cx.notify();
        id
    });
    cx.run_until_parked();
    id
}

/// The button was pressed.
fn press(ws: Ws, id: &str, cx: &mut VisualTestContext) {
    ws.update_in(cx, |ws, window, cx| ws.put_snippet(id, true, window, cx));
    cx.run_until_parked();
}

/// Until no file is being read.
fn done(ws: Ws, cx: &mut VisualTestContext) {
    for _ in 0..500 {
        cx.run_until_parked();
        if ws.read_with(cx, |ws, _| ws.snip.reading.is_empty()) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("still reading");
}

fn click(what: &'static str, cx: &mut VisualTestContext) {
    cx.run_until_parked();
    let at = cx.debug_bounds(what).expect(what).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

fn later(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
}

fn known(ws: Ws, id: &str, cx: &mut VisualTestContext) -> String {
    ws.read_with(cx, |ws, _| ws.snippet_bar.files[id].sum.clone())
}

fn asks(cx: &mut VisualTestContext) -> bool {
    cx.run_until_parked();
    cx.debug_bounds("file-change-send").is_some()
}

child!(
    /// The text goes as it is, without variables and without Enter; several lines wait on the card of every paste.
    the_file_is_inserted_as_it_is,
    plain_child
);

#[gpui::test]
#[ignore = "child"]
fn plain_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let v = terminal(&ws, cx);
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("MyBashrc");
    std::fs::write(&path, b"\xef\xbb\xbfecho {{x}} $PS1\r\n\r\n").expect("written");
    let id = from(&ws, &path, cx);
    press(&ws, &id, cx);
    done(&ws, cx);
    assert_eq!(got(&v, cx), "echo {{x}} $PS1");
    assert!(cx.debug_bounds("snippet-sheet").is_none());
    // The command box and the panel do the same.
    ws.update_in(cx, |ws, window, cx| ws.use_snippet(&id, window, cx));
    done(&ws, cx);
    assert_eq!(got(&v, cx), "echo {{x}} $PS1");
    assert_eq!(said(&ws, cx), "");

    let two = b"alias l=ls\r\nset -o vi\r\n";
    std::fs::write(&path, two).expect("written");
    ws.update(cx, |ws, _| {
        ws.snippet_file_known(&id, path.to_str().expect("name"), sum(two))
    });
    press(&ws, &id, cx);
    done(&ws, cx);
    assert!(!asks(cx));
    let waits = v.read_with(cx, |v, _| v.pending_paste_for_test());
    assert_eq!(waits.expect("the card").0, "alias l=ls\nset -o vi");
    later(cx);
    cx.simulate_keystrokes("enter");
    assert_eq!(got(&v, cx), "alias l=ls\nset -o vi");

    // Its own tooltip and its editor name the file; "Run command on hosts" doesn't take one.
    ws.update_in(cx, |ws, window, cx| {
        let tip = ws.snippet_buttons(window)[0].tip.clone();
        assert_eq!(tip.as_ref(), path.to_str().expect("name"));
        ws.edit_snippet(Some(&id), "", window, cx)
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("snippet-file").is_some());
    assert!(cx.debug_bounds("snippet-line-0").is_none());
    assert!(cx.debug_bounds("snippet-in-bar").is_some());
    assert!(cx.debug_bounds("snippet-enter").is_none());
    cx.simulate_keystrokes("escape");
    ws.update_in(cx, |ws, window, cx| ws.run_snippet_on(&id, window, cx));
    assert!(said(&ws, cx).contains("not a file"));
}

child!(
    /// Another content is asked about, once: what was shown is sent, and is the known one then.
    a_changed_file_is_asked_about,
    changed_child
);

#[gpui::test]
#[ignore = "child"]
fn changed_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    cx.update(|window, _| window.activate_window());
    let v = terminal(&ws, cx);
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("MyBashrc");
    std::fs::write(&path, "one").expect("written");
    let id = from(&ws, &path, cx);
    let first = known(&ws, &id, cx);
    std::fs::write(&path, "two").expect("written");
    let ask = |cx: &mut VisualTestContext| {
        press(&ws, &id, cx);
        done(&ws, cx);
        assert!(asks(cx));
        assert_eq!(got(&v, cx), "");
    };
    ask(cx);
    // What is typed on is no answer, and "Cancel" has the keyboard.
    cx.simulate_keystrokes("tab enter");
    assert!(asks(cx));
    later(cx);
    cx.simulate_keystrokes("enter");
    assert!(!asks(cx));
    assert_eq!((got(&v, cx), known(&ws, &id, cx)), (String::new(), first));
    ask(cx);
    later(cx);
    cx.simulate_keystrokes("escape");
    assert!(!asks(cx));

    // Changed once more while it is asked.
    ask(cx);
    std::fs::write(&path, "three").expect("written");
    later(cx);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(got(&v, cx), "two");
    assert_eq!(known(&ws, &id, cx), sum(b"two"));
    let kept = crate::app_settings::load().0.snippet_files;
    assert_eq!(kept[&id].sum, sum(b"two"));
    ask(cx);
    click("file-change-send", cx);
    assert_eq!(got(&v, cx), "three");
    press(&ws, &id, cx);
    done(&ws, cx);
    assert!(!asks(cx));
    assert_eq!(got(&v, cx), "three");

    // Two questions are one: several lines, and a checksum that is none.
    std::fs::write(&path, "a\nb").expect("written");
    ws.update(cx, |ws, _| {
        ws.snippet_bar.files.get_mut(&id).expect("file").sum = "damaged".into();
        ws.save_settings();
    });
    ask(cx);
    click("file-change-send", cx);
    assert_eq!(got(&v, cx), "a\nb");
}

child!(
    /// What can't be used is not inserted, and a note says why.
    a_file_that_cannot_be_used_is_said,
    refused_child
);

#[gpui::test]
#[ignore = "child"]
fn refused_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let v = terminal(&ws, cx);
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("MyBashrc");
    let id = from(&ws, &path, cx);
    let says = |ws: Ws, want: &str, cx: &mut VisualTestContext| {
        press(ws, &id, cx);
        done(ws, cx);
        let said = said(ws, cx);
        assert!(said.contains(want) && said.contains("MyBashrc"), "{said}");
        assert_eq!(got(&v, cx), "", "{want}");
    };
    says(&ws, "is not there", cx);
    std::fs::write(&path, b"caf\xe9").expect("written");
    says(&ws, "not a text file", cx);
    std::fs::write(&path, b"a\0b").expect("written");
    says(&ws, "not a text file", cx);
    std::fs::write(&path, "\r\n").expect("written");
    says(&ws, "is empty", cx);
    std::fs::write(&path, vec![b'x'; MAX_BYTES as usize + 1]).expect("written");
    says(&ws, "larger than 1 MB", cx);
    std::fs::remove_file(&path).expect("removed");
    std::fs::create_dir(&path).expect("made");
    says(&ws, "not a text file", cx);
}

child!(
    /// A disk that takes its time: that is said, a second click sends nothing twice, and a terminal that was closed or has
    /// another session by then gets nothing.
    a_slow_file_goes_once_and_only_where_it_was_meant,
    slow_child
);

#[gpui::test]
#[ignore = "child"]
fn slow_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let v = terminal(&ws, cx);
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("MyBashrc");
    std::fs::write(&path, "one").expect("written");
    let id = from(&ws, &path, cx);
    let hold = HOLD.lock().expect("held");
    press(&ws, &id, cx);
    assert_eq!(said(&ws, cx), "");
    later(cx);
    assert!(said(&ws, cx).contains("is being read"));
    press(&ws, &id, cx);
    assert!(said(&ws, cx).contains("is being read"));
    press(&ws, &id, cx);
    drop(hold);
    done(&ws, cx);
    assert_eq!(got(&v, cx), "one", "once");
    assert_eq!(said(&ws, cx), "", "the note is gone");

    // Ended meanwhile.
    let hold = HOLD.lock().expect("held");
    press(&ws, &id, cx);
    v.update(cx, |v, cx| v.exit_for_test(cx));
    drop(hold);
    done(&ws, cx);
    assert_eq!(got(&v, cx), "");
    assert!(said(&ws, cx).contains("its session ended"));
    // Closed meanwhile; the tab beside it gets nothing either.
    let (w, other) = (terminal(&ws, cx), terminal(&ws, cx));
    ws.update_in(cx, |ws, window, cx| {
        let i = ws.tab_of_view(&w).expect("open");
        ws.activate(i, window, cx);
    });
    let hold = HOLD.lock().expect("held");
    press(&ws, &id, cx);
    ws.update_in(cx, |ws, window, cx| {
        let i = ws.tab_of_view(&w).expect("open");
        ws.close_now(vec![i], window, cx);
    });
    drop(w);
    drop(hold);
    done(&ws, cx);
    assert_eq!(got(&other, cx), "");
    // Locked meanwhile.
    let hold = HOLD.lock().expect("held");
    press(&ws, &id, cx);
    app_lock::set_locked_for_test(true);
    drop(hold);
    done(&ws, cx);
    app_lock::set_locked_for_test(false);
    assert_eq!(got(&other, cx), "");
}

child!(
    /// The file is this computer's: nothing of it is in the list of snippets, which is what is synced, and a snippet that
    /// another computer changed or brought has none.
    the_file_stays_on_this_computer,
    sync_child
);

#[gpui::test]
#[ignore = "child"]
fn sync_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let v = terminal(&ws, cx);
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("MyBashrc");
    std::fs::write(&path, "one").expect("written");
    let id = from(&ws, &path, cx);
    let list = myxterm_sessions::data_dir()
        .expect("dir")
        .join("snippets.toml");
    let text = std::fs::read_to_string(&list).expect("the list");
    assert!(
        text.contains(FROM_FILE) && !text.contains("MyBashrc"),
        "{text}"
    );
    let works = |cx: &mut VisualTestContext| {
        press(&ws, &id, cx);
        done(&ws, cx);
        (
            got(&v, cx),
            said(&ws, cx).contains("on this computer first"),
        )
    };
    assert_eq!(works(cx), ("one".into(), false));
    // Another name from elsewhere, and a text and then a file again.
    let change = |name: &str, text: &str, cx: &mut VisualTestContext| {
        ws.update(cx, |ws, _| {
            let (id, name, text) = (id.clone(), name.to_owned(), text.to_owned());
            (ws.snippets()
                .expect("store")
                .update(Snippet { id, name, text }))
            .expect("changed");
        })
    };
    change("Restart", FROM_FILE, cx);
    assert_eq!(works(cx), (String::new(), true));
    ws.update_in(cx, |ws, window, cx| {
        ws.edit_snippet(Some(&id), "", window, cx)
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("snippet-file-choose").is_some());
    assert!(
        cx.debug_bounds("snippet-file-open").is_none(),
        "no file here"
    );
    click("snippet-save", cx);
    assert!(
        cx.debug_bounds("snippet-sheet").is_some(),
        "choose one first"
    );
    cx.simulate_keystrokes("escape");
    change("Load", "uptime", cx);
    assert_eq!(works(cx), ("uptime".into(), false));
}

child!(
    /// "New": from a file, chosen in the system's dialog. What was chosen then is the known content. A text takes its place
    /// again.
    a_file_is_chosen_in_the_sheet,
    sheet_child
);

#[gpui::test]
#[ignore = "child"]
fn sheet_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let _v = terminal(&ws, cx);
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("tmux.conf");
    ws.update(cx, |ws, cx| ws.toggle_side_panel(Side::Snippets, cx));
    click("snippets-new", cx);
    cx.simulate_input("Tmux");
    click("snippet-from-file", cx);
    click("snippet-save", cx);
    assert!(cx.debug_bounds("snippet-sheet").is_some(), "no file yet");
    let choose = |cx: &mut VisualTestContext| {
        click("snippet-file-choose", cx);
        let path = path.clone();
        cx.simulate_path_prompt_response(move |_| Some(vec![path]));
        for _ in 0..50 {
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    let note = |cx: &mut VisualTestContext| {
        ws.read_with(cx, |ws, cx| {
            let sheet = &ws.snip.sheet.as_ref().expect("a sheet").0;
            sheet
                .read(cx)
                .note_for_test()
                .unwrap_or_default()
                .to_owned()
        })
    };
    choose(cx);
    assert!(note(cx).contains("is not there"), "{}", note(cx));
    std::fs::write(&path, "set -g mouse on").expect("written");
    choose(cx);
    assert_eq!(note(cx), "");
    click("snippet-save", cx);
    assert!(cx.debug_bounds("snippet-sheet").is_none());
    let (id, f) = ws.read_with(cx, |ws, _| {
        let s = &ws.palette_snippets()[0];
        assert!(s.is_file() && s.name == "Tmux");
        (
            s.id.clone(),
            ws.snippet_bar.file_of(s).cloned().expect("its file"),
        )
    });
    assert_eq!(
        (f.path.as_str(), f.sum),
        (path.to_str().expect("name"), sum(b"set -g mouse on"))
    );
    // Chosen again after a change: that content is the known one.
    std::fs::write(&path, "set -g mouse off").expect("written");
    click("snippets-edit", cx);
    choose(cx);
    click("snippet-save", cx);
    assert_eq!(known(&ws, &id, cx), sum(b"set -g mouse off"));
    click("snippets-edit", cx);
    click("snippet-from-text", cx);
    click("snippet-line-0", cx);
    cx.simulate_input("uptime");
    click("snippet-save", cx);
    ws.read_with(cx, |ws, _| {
        assert_eq!(ws.palette_snippets()[0].text, "uptime");
        assert!(ws.snippet_bar.files.is_empty());
    });
}

child!(
    /// "Open with text editor": in a tab, never by running it. A sheet with changes stays at first, and a missing file is said.
    the_file_opens_in_the_text_editor,
    editor_child
);

#[gpui::test]
#[ignore = "child"]
fn editor_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let _v = terminal(&ws, cx);
    let dir = tempfile::tempdir().expect("dir");
    let (path, ran) = (dir.path().join("load.sh"), dir.path().join("ran"));
    std::fs::write(&path, format!("#!/bin/sh\ntouch '{}'\n", ran.display())).expect("written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(&path, mode).expect("a program");
    }
    let id = from(&ws, &path, cx);
    let editors = |cx: &mut VisualTestContext| {
        for _ in 0..50 {
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(2));
        }
        ws.read_with(cx, |ws, _| {
            ws.tabs
                .iter()
                .filter(|t| matches!(t, Tab::Editor(_)))
                .count()
        })
    };
    let edit = |cx: &mut VisualTestContext| {
        ws.update_in(cx, |ws, window, cx| {
            ws.edit_snippet(Some(&id), "", window, cx)
        });
        cx.run_until_parked();
    };
    edit(cx);
    cx.simulate_input("x");
    click("snippet-file-open", cx);
    assert_eq!(editors(cx), 0, "something isn't saved");
    assert!(cx.debug_bounds("snippet-sheet").is_some());
    click("snippet-file-open", cx);
    assert_eq!(editors(cx), 1);
    assert!(cx.debug_bounds("snippet-sheet").is_none());
    assert!(!ran.exists(), "it was not run");
    std::fs::remove_file(&path).expect("removed");
    edit(cx);
    click("snippet-file-open", cx);
    assert_eq!(editors(cx), 1);
    ws.read_with(cx, |ws, cx| {
        let sheet = &ws.snip.sheet.as_ref().expect("it stays").0;
        let note = sheet.read(cx).note_for_test().unwrap_or_default();
        assert!(note.contains("is not there"), "{note}");
    });
}

child!(
    /// The user types on while the file is read. The card that comes up then takes no key meant for the terminal, and a single
    /// line doesn't land in what was typed: it is asked about.
    what_is_typed_while_it_is_read_is_no_answer,
    typed_child
);

#[gpui::test]
#[ignore = "child"]
fn typed_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    cx.update(|window, _| window.activate_window());
    let v = terminal(&ws, cx);
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("MyBashrc");
    std::fs::write(&path, "one\ntwo").expect("written");
    let id = from(&ws, &path, cx);
    press(&ws, &id, cx);
    done(&ws, cx);
    let waits =
        |cx: &mut VisualTestContext| v.read_with(cx, |v, _| v.pending_paste_for_test().is_some());
    assert!(waits(cx));
    cx.simulate_keystrokes("l s enter");
    assert!(waits(cx), "typed for the terminal");
    assert_eq!(got(&v, cx), "");
    later(cx);
    cx.simulate_keystrokes("enter");
    assert_eq!(got(&v, cx), "one\ntwo");

    std::fs::write(&path, "one").expect("written");
    let id = from(&ws, &path, cx);
    let hold = HOLD.lock().expect("held");
    press(&ws, &id, cx);
    v.update(cx, |v, cx| v.type_for_test(b"rm ", cx));
    got(&v, cx);
    drop(hold);
    done(&ws, cx);
    assert_eq!(got(&v, cx), "", "not behind what was typed");
    assert!(waits(cx));
    later(cx);
    cx.simulate_keystrokes("enter");
    assert_eq!(got(&v, cx), "one");
}

child!(
    /// Save while a newly chosen file is still being read waits for it, and doesn't keep the former one.
    save_waits_for_the_file_that_was_chosen,
    save_child
);

#[gpui::test]
#[ignore = "child"]
fn save_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let _v = terminal(&ws, cx);
    let dir = tempfile::tempdir().expect("dir");
    let (a, b) = (dir.path().join("a"), dir.path().join("b"));
    std::fs::write(&a, "one").expect("written");
    std::fs::write(&b, "two").expect("written");
    let id = from(&ws, &a, cx);
    ws.update_in(cx, |ws, window, cx| {
        ws.edit_snippet(Some(&id), "", window, cx)
    });
    let hold = HOLD.lock().expect("held");
    click("snippet-file-choose", cx);
    let chosen = b.clone();
    cx.simulate_path_prompt_response(move |_| Some(vec![chosen]));
    cx.run_until_parked();
    click("snippet-save", cx);
    let open = cx.debug_bounds("snippet-sheet").is_some();
    drop(hold);
    for _ in 0..50 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(2));
    }
    let path = ws.read_with(cx, |ws, _| ws.snippet_bar.files[&id].path.clone());
    assert_eq!(
        (path.as_str(), known(&ws, &id, cx)),
        (b.to_str().expect("name"), sum(b"two"))
    );
    assert!(
        open && cx.debug_bounds("snippet-sheet").is_none(),
        "saved once it was read"
    );

    // Typing on takes a waiting Save back, and so does Esc.
    for key in ["x", "escape"] {
        ws.update_in(cx, |ws, window, cx| {
            ws.edit_snippet(Some(&id), "", window, cx)
        });
        let hold = HOLD.lock().expect("held");
        click("snippet-file-choose", cx);
        let chosen = a.clone();
        cx.simulate_path_prompt_response(move |_| Some(vec![chosen]));
        cx.run_until_parked();
        ws.update_in(cx, |ws, window, cx| {
            let sheet = ws.snip.sheet.as_ref().expect("open").0.clone();
            sheet.update(cx, |s, cx| s.save_from_name_for_test(window, cx));
        });
        cx.run_until_parked();
        cx.simulate_keystrokes(key);
        drop(hold);
        for _ in 0..50 {
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(cx.debug_bounds("snippet-sheet").is_some(), "{key}");
        ws.update_in(cx, |ws, window, cx| {
            ws.snip.sheet = None;
            ws.refocus_active(window, cx);
        });
        cx.run_until_parked();
    }
}

child!(
    /// The card of a changed file that shows only its beginning says how much is missing, and opens the file for that. Nothing
    /// is sent by it, and the next click reads the file again.
    a_long_changed_file_can_be_looked_at,
    long_child
);

#[gpui::test]
#[ignore = "child"]
fn long_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    cx.update(|window, _| window.activate_window());
    let v = terminal(&ws, cx);
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("MyBashrc");
    std::fs::write(&path, "one").expect("written");
    let id = from(&ws, &path, cx);
    let long = "true\n".repeat(crate::paste_guard::PREVIEW_LINES + 7);
    std::fs::write(&path, long).expect("written");
    press(&ws, &id, cx);
    done(&ws, cx);
    assert!(asks(cx));
    assert!(cx.debug_bounds("file-change-open").is_some());
    later(cx);
    // From "Cancel" back.
    cx.simulate_keystrokes("left enter");
    for _ in 0..50 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(2));
    }
    ws.read_with(cx, |ws, _| {
        assert!(ws.tabs.iter().any(|t| matches!(t, Tab::Editor(_))));
    });
    // It can be edited there: the text on the card would be the one from before.
    assert!(v.read_with(cx, |v, _| v.pending_paste_for_test().is_none()));
    assert_eq!(got(&v, cx), "");
    std::fs::write(&path, "two").expect("written");
    ws.update_in(cx, |ws, window, cx| {
        let i = ws.tab_of_view(&v).expect("open");
        ws.activate(i, window, cx);
    });
    press(&ws, &id, cx);
    done(&ws, cx);
    click("file-change-send", cx);
    assert_eq!(got(&v, cx), "two");
}

child!(
    /// Another MyXterm chose another file for the snippet: that one is used, not the one this window remembers.
    a_file_chosen_in_another_myxterm_counts,
    other_program_child
);

#[gpui::test]
#[ignore = "child"]
fn other_program_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let v = terminal(&ws, cx);
    let dir = tempfile::tempdir().expect("dir");
    let (a, b) = (dir.path().join("former"), dir.path().join("latter"));
    std::fs::write(&a, "one").expect("written");
    std::fs::write(&b, "two").expect("written");
    let id = from(&ws, &a, cx);
    let settings = myxterm_paths::config_dir()
        .expect("dir")
        .join("settings.toml");
    let text = std::fs::read_to_string(&settings).expect("settings");
    assert!(text.contains("former"), "{text}");
    let text = text
        .replace("former", "latter")
        .replace(&sum(b"one"), &sum(b"two"));
    std::fs::write(&settings, text).expect("written");
    press(&ws, &id, cx);
    done(&ws, cx);
    assert_eq!(got(&v, cx), "two");
    // It chooses once more. What is saved here then, for another reason, leaves that.
    let text = std::fs::read_to_string(&settings).expect("settings");
    std::fs::write(&settings, text.replace("latter", "third")).expect("written");
    ws.update(cx, |ws, cx| ws.toggle_snippet_bar(cx));
    let text = std::fs::read_to_string(&settings).expect("settings");
    assert!(text.contains("third"), "{text}");
}

child!(
    /// A backup has the file and its checksum: after a restore the button goes on. Where the file holds something else, it asks.
    a_backup_keeps_the_file,
    backup_child
);

#[gpui::test]
#[ignore = "child"]
fn backup_child(cx: &mut TestAppContext) {
    use myxterm_backup::{Reason, Snapshot};
    let (ws, cx) = start(cx);
    let v = terminal(&ws, cx);
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("MyBashrc");
    std::fs::write(&path, "one").expect("written");
    let id = from(&ws, &path, cx);
    let data = myxterm_sessions::data_dir().expect("dir");
    let taken = Snapshot::take(&data, "0", Reason::Manual, 1).expect("a backup");
    let bytes = taken.to_bytes().expect("its file");
    let file = dir.path().join("backup.json");
    std::fs::write(&file, bytes).expect("written");
    // Gone, and back from the file.
    ws.update(cx, |ws, _| ws.set_snippet_file(&id, "Load", None));
    let settings = myxterm_paths::config_dir()
        .expect("dir")
        .join("settings.toml");
    let back = Snapshot::read(&file).expect("read");
    std::fs::write(&settings, back.text("settings.toml").expect("in it")).expect("written");
    press(&ws, &id, cx);
    done(&ws, cx);
    assert_eq!(got(&v, cx), "one");
    std::fs::write(&path, "two").expect("written");
    press(&ws, &id, cx);
    done(&ws, cx);
    assert!(asks(cx));
}

child!(
    /// While the file of one snippet is being read, another one is chosen for the second: that stays.
    a_file_chosen_meanwhile_is_kept,
    meanwhile_child
);

#[gpui::test]
#[ignore = "child"]
fn meanwhile_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let v = terminal(&ws, cx);
    let dir = tempfile::tempdir().expect("dir");
    let at = |n: &str| dir.path().join(n);
    for name in ["x", "former", "latter"] {
        std::fs::write(at(name), name).expect("written");
    }
    let (x, y) = (from(&ws, &at("x"), cx), from(&ws, &at("former"), cx));
    let hold = HOLD.lock().expect("held");
    press(&ws, &x, cx);
    // It has read which files there are.
    std::thread::sleep(Duration::from_millis(100));
    let chosen = crate::snippet_sheet::Chosen {
        path: at("latter").to_str().expect("name").to_owned(),
        sum: sum(b"latter"),
    };
    ws.update(cx, |ws, _| ws.set_snippet_file(&y, "Load", Some(chosen)));
    drop(hold);
    done(&ws, cx);
    assert_eq!(got(&v, cx), "x");
    assert_eq!(known(&ws, &y, cx), sum(b"latter"));
    press(&ws, &y, cx);
    done(&ws, cx);
    assert_eq!(got(&v, cx), "latter");
}

child!(
    /// A card that comes up in a tab behind another one marks that tab, and takes no key for a moment once the user is there.
    a_card_in_the_background_waits_for_the_user,
    background_child
);

#[gpui::test]
#[ignore = "child"]
fn background_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    cx.update(|window, _| window.activate_window());
    let v = terminal(&ws, cx);
    let other = terminal(&ws, cx);
    let show = |v: &Entity<TerminalView>, cx: &mut VisualTestContext| {
        ws.update_in(cx, |ws, window, cx| {
            let i = ws.tab_of_view(v).expect("open");
            ws.activate(i, window, cx);
        });
        cx.run_until_parked();
    };
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("MyBashrc");
    std::fs::write(&path, "one\ntwo").expect("written");
    let id = from(&ws, &path, cx);
    show(&v, cx);
    let hold = HOLD.lock().expect("held");
    press(&ws, &id, cx);
    show(&other, cx);
    drop(hold);
    done(&ws, cx);
    assert!(v.read_with(cx, |v, cx| v.needs_attention(cx)));
    later(cx);
    show(&v, cx);
    cx.simulate_keystrokes("enter");
    assert!(v.read_with(cx, |v, _| v.pending_paste_for_test().is_some()));
    later(cx);
    cx.simulate_keystrokes("enter");
    assert_eq!(got(&v, cx), "one\ntwo");
    assert_eq!(got(&other, cx), "");
}

child!(
    /// The editor is asked for in one sheet, which is closed before the disk answers, and another one is open by then.
    another_sheet_stays_when_a_file_opens,
    other_sheet_child
);

#[gpui::test]
#[ignore = "child"]
fn other_sheet_child(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let _v = terminal(&ws, cx);
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("MyBashrc");
    std::fs::write(&path, "one").expect("written");
    let id = from(&ws, &path, cx);
    let edit = |id: Option<&str>, cx: &mut VisualTestContext| {
        ws.update_in(cx, |ws, window, cx| ws.edit_snippet(id, "", window, cx));
        cx.run_until_parked();
    };
    let wait = |cx: &mut VisualTestContext| {
        for _ in 0..50 {
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    edit(Some(&id), cx);
    let hold = HOLD.lock().expect("held");
    click("snippet-file-open", cx);
    cx.simulate_keystrokes("escape");
    edit(None, cx);
    cx.simulate_input("New one");
    drop(hold);
    wait(cx);
    assert!(cx.debug_bounds("snippet-sheet").is_some(), "another one");
    cx.simulate_keystrokes("escape escape");
    // Changed in the same sheet since: it asks.
    edit(Some(&id), cx);
    let hold = HOLD.lock().expect("held");
    click("snippet-file-open", cx);
    click("snippet-from-text", cx);
    drop(hold);
    wait(cx);
    assert!(cx.debug_bounds("snippet-sheet").is_some(), "it has changes");
}

/// Only these start the user's editor or a tab with the file: nothing here asks the system to open it by its type.
#[test]
fn nothing_here_opens_a_file_by_its_type() {
    let text = include_str!("snippet_file.rs");
    for call in ["open_path", "open_url", "reveal_path", "Command::new"] {
        assert!(!text.contains(call), "{call}");
    }
}
