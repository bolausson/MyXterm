//! What becomes of a session's login when it is saved from the session window: made-up data, a throw-away profile, and the
//! passwords are in memory only.

use super::hosts_ui_tests::in_profile_with;
use super::*;
use crate::session_editor::Detail;
use gpui::{TestAppContext, VisualTestContext};
use myxterm_vault::{Credential, Secret};

pub(super) fn alone(name: &str) {
    let name = format!("workspace::saved_login_tests::{name}");
    in_profile_with(&name, &[("MYXTERM_DEMO", "1")]);
}

/// Waits until `done`, at most `ms`. Whether it was.
pub(super) fn within(
    ms: u64,
    cx: &mut VisualTestContext,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) -> bool {
    for _ in 0..ms / 10 {
        cx.run_until_parked();
        if done(cx) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    false
}

pub(super) fn start(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    let demo = std::env::var_os("MYXTERM_DEMO").is_some();
    assert!(demo, "never the real store");
    cx.executor().allow_parking();
    let (ws, cx) = cx.add_window_view(Workspace::new);
    cx.simulate_resize(gpui::size(px(1600.0), px(900.0)));
    cx.run_until_parked();
    ws.update(cx, |ws, _| ws.banner = None);
    (ws, cx)
}

pub(super) fn editor(
    ws: &Entity<Workspace>,
    id: &str,
    cx: &mut VisualTestContext,
) -> Entity<SessionEditor> {
    ws.update_in(cx, |ws, window, cx| {
        ws.close_editor(window, cx);
        ws.open_editor(Some(id.to_string()), Vec::new(), window, cx)
    });
    cx.run_until_parked();
    ws.read_with(cx, |ws, _| ws.editor.clone())
        .expect("the editor")
}

pub(super) fn add(ws: &Entity<Workspace>, e: Entry, cx: &mut VisualTestContext) -> String {
    ws.update(cx, |ws, _| {
        ws.store.as_mut().expect("store").add(e).expect("added")
    })
}

pub(super) fn saved(ws: &Entity<Workspace>, id: &str, cx: &mut VisualTestContext) -> Entry {
    ws.read_with(cx, |ws, _| ws.entry_by_id(id).cloned())
        .expect("saved")
}

pub(super) fn banner(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> String {
    ws.read_with(cx, |ws, _| ws.banner.clone().unwrap_or_default())
}

pub(super) fn ssh(name: &str, port: u16, login: Option<&str>) -> Entry {
    Entry {
        name: name.into(),
        host: "127.0.0.1".into(),
        port: Some(port),
        user: Some("ops".into()),
        kind: Kind::Ssh,
        credential: login.map(str::to_string),
        ..Entry::default()
    }
}

pub(super) fn login(label: &str, user: &str, hosts: &[&str], password: &str) -> String {
    let mut c = Credential::new(label, myxterm_vault::Kind::Password);
    c.username = Some(user.into());
    c.hosts = hosts.iter().map(|h| h.to_string()).collect();
    let mut store = crate::credentials_view::open_store().expect("store");
    let id = (store.add(c, &Secret::from_slice(password.as_bytes()))).expect("added");
    crate::vault_io::read_details_blocking(std::slice::from_ref(&id)).expect("read");
    id
}

pub(super) fn to(host: &str, exact_scope: bool) -> myxterm_vault::Destination<'_> {
    myxterm_vault::Destination {
        host,
        encrypted: true,
        prod: false,
        exact_scope,
        confirmed: true,
        user: None,
    }
}

/// What a sign-in of session `e` as it is saved now sends to its server, by itself or after a yes on the card
/// (`confirmed`).
pub(super) fn would_send(e: &Entry, confirmed: bool) -> Option<String> {
    let id = e.credential.as_deref()?;
    let mut to = to(&e.host, false);
    to.user = e.user.as_deref();
    to.confirmed = confirmed;
    let sent = crate::ssh_tab::release_to(id, &crate::place::still(e, id), &to).ok()?;
    Some(String::from_utf8(sent.secret.expose().to_vec()).expect("text"))
}

/// The sessions file as another running MyXterm has it.
pub(super) fn another(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> Store {
    let path = ws.read_with(cx, |ws, _| ws.store.as_ref().expect("store").path().into());
    let path: std::path::PathBuf = path;
    Store::load(path).expect("the other MyXterm")
}

#[test]
fn a_form_that_is_saved_late_takes_no_login_of_another_machine() {
    alone("late_form");
}

/// The form of a session is open. Another MyXterm sends that session to another machine (another port of the same
/// address, or the same address behind a gateway) and saves that one's password with it. Save in the open form brings the
/// first machine back, and must not give it the other one's password.
#[gpui::test]
#[ignore = "started by its parent in a throw-away profile"]
fn late_form(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    type Edit = fn(&mut Entry);
    let elsewhere: [(&str, Edit); 2] = [
        ("another port", |e| e.port = Some(2202)),
        ("another way", |e| e.jump = Some("ops@gw.example".into())),
    ];
    let mut wrong = Vec::new();
    for (what, change) in elsewhere {
        let id = add(&ws, ssh(what, 2201, None), cx);
        let ed = editor(&ws, &id, cx);
        let theirs = login("the other machine", "ops", &["127.0.0.1"], "pw-of-b");
        let mut other = another(&ws, cx);
        let mut e = other.get(&id).expect("there").clone();
        change(&mut e);
        e.credential = Some(theirs);
        assert!(other.update(e).expect("saved there"));
        ed.update_in(cx, |ed, window, cx| {
            ed.fill_in(Detail::Name, "renamed", window, cx)
        });
        // The first press is told that another MyXterm changed it: "make the change again".
        for _ in 0..2 {
            if ws.read_with(cx, |ws, _| ws.editor.is_some()) {
                ed.update(cx, |ed, cx| ed.press_save_for_test(cx));
                cx.run_until_parked();
            }
        }
        let e = saved(&ws, &id, cx);
        assert_eq!(
            (e.name.as_str(), e.port, &e.jump),
            ("renamed", Some(2201), &None),
            "{}",
            banner(&ws, cx)
        );
        if let Some(sent) = would_send(&e, false) {
            wrong.push(format!("{what}: 127.0.0.1:2201 gets {sent}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn a_desktop_behind_a_gateway_of_the_same_user_signs_in_with_the_typed_password() {
    alone("same_user_gateway");
}

/// An RDP session goes through a gateway that gets the computer's password, too. The password is typed in the session
/// window, which says that the session signs in with it. The gateway asks first: the login has to be for it as well, as
/// the one of "Remember this password" on the tab's card is.
#[gpui::test]
#[ignore = "started by its parent in a throw-away profile"]
fn same_user_gateway(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let mut e = Entry {
        name: "pc".into(),
        host: "192.0.2.10".into(),
        user: Some("ann".into()),
        kind: Kind::Rdp,
        ..Entry::default()
    };
    // In a tab, also where no RDP engine is installed.
    e.desktop.embed = Some(true);
    e.desktop.gateway = Some(myxterm_sessions::RdpGateway {
        host: "rdgw.example".into(),
        port: None,
        same_user: true,
        user: None,
        credential: None,
    });
    let id = add(&ws, e, cx);
    let ed = editor(&ws, &id, cx);
    if !ed.read_with(cx, |ed, cx| ed.has_password_field(cx)) {
        return; // Not offered: then nothing is promised either.
    }
    ed.update(cx, |ed, cx| ed.password_for_new_session("pw-ann", cx));
    let says = ed.read_with(cx, |ed, cx| ed.password_note(cx));
    assert!(says.is_some_and(|s| s.contains("for this computer and its gateway")));
    ed.update(cx, |ed, cx| ed.press_save_for_test(cx));
    assert!(
        within(5000, cx, |cx| saved(&ws, &id, cx).credential.is_some()),
        "{}",
        banner(&ws, cx)
    );
    let login = saved(&ws, &id, cx).credential.expect("a login");
    let store = crate::credentials_view::open_store().expect("store");
    let hosts = store.details(&login).expect("its record").hosts;
    // As `rdp_view::gateway::release` asks for it.
    let gateway = store.release_to(&login, &to("rdgw.example", true));
    assert!(
        gateway.is_ok(),
        "the gateway never gets the saved password: {:?}, it is for {hosts:?}",
        gateway.err()
    );
}

#[test]
fn save_asks_about_another_user_also_at_another_port() {
    alone("user_and_port");
}

/// User name and port are changed in one go. The form says "Left empty, Save asks if bob has the same one": it does.
#[gpui::test]
#[ignore = "started by its parent in a throw-away profile"]
fn user_and_port(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let anns = login("ann@pc", "ann", &["127.0.0.1"], "pw-ann");
    for kind in [Kind::Ssh, Kind::Rdp, Kind::Ftp] {
        let mut e = Entry {
            user: Some("ann".into()),
            kind,
            ..ssh("pc", 3390, Some(&anns))
        };
        // RDP in a tab, also where no engine is installed. (FTP is FTPS.)
        e.desktop.embed = (kind == Kind::Rdp).then_some(true);
        let id = add(&ws, e, cx);
        let ed = editor(&ws, &id, cx);
        ed.update_in(cx, |ed, window, cx| {
            ed.fill_in(Detail::User, "bob", window, cx);
            ed.fill_in(Detail::Port, "3391", window, cx);
            assert!(
                ed.has_password_field(cx),
                "{kind:?}: a login for another user"
            );
            ed.press_save_for_test(cx)
        });
        cx.run_until_parked();
        let title = ws.read_with(cx, |ws, _| {
            ws.tree.confirm.as_ref().map(|c| c.title.clone())
        });
        assert_eq!(
            title.as_deref(),
            Some("Use the same password for bob?"),
            "{kind:?}"
        );
        // "Ask when connecting": bob doesn't have ann's login.
        ws.update_in(cx, |ws, window, cx| {
            ws.close_confirm(sidebar_tree::Stop::Alt, window, cx)
        });
        cx.run_until_parked();
        let e = saved(&ws, &id, cx);
        assert_eq!(
            (e.user.as_deref(), e.port, e.credential),
            (Some("bob"), Some(3391), None),
            "{kind:?}"
        );
    }
}

#[test]
fn a_kept_password_is_called_after_its_new_user_and_port() {
    alone("kept_name");
}

/// "Keep the same password" after user and port were changed in one go: a name that MyXterm made follows, one that the
/// user gave stays.
#[gpui::test]
#[ignore = "started by its parent in a throw-away profile"]
fn kept_name(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    for (old, new) in [
        ("ann@127.0.0.1:2201", "bob@127.0.0.1:2202"),
        ("ann@127.0.0.1:2201 (2)", "bob@127.0.0.1:2202 (2)"),
        ("ann@127.0.0.1", "bob@127.0.0.1:2202 (3)"),
        ("ann@127.0.0.1:home", "ann@127.0.0.1:home"),
        ("Datacenter", "Datacenter"),
    ] {
        let its = login(old, "ann", &["127.0.0.1"], "pw");
        let e = Entry {
            user: Some("ann".into()),
            ..ssh(old, 2201, Some(&its))
        };
        let id = add(&ws, e, cx);
        let ed = editor(&ws, &id, cx);
        ed.update_in(cx, |ed, window, cx| {
            ed.fill_in(Detail::User, "bob", window, cx);
            ed.fill_in(Detail::Port, "2202", window, cx);
            ed.press_save_for_test(cx)
        });
        cx.run_until_parked();
        ws.update_in(cx, |ws, window, cx| {
            ws.close_confirm(sidebar_tree::Stop::Confirm, window, cx)
        });
        let named = |_: &mut VisualTestContext| {
            let store = crate::credentials_view::open_store().expect("store");
            let c = store.details(&its).expect("its record");
            (c.username, c.label)
        };
        // The name is written first, then the list with the label.
        let done =
            |cx: &mut VisualTestContext| named(cx) == (Some("bob".to_string()), new.to_string());
        assert!(
            within(5000, cx, done),
            "{old}: {:?} {}",
            named(cx),
            banner(&ws, cx)
        );
        cx.run_until_parked();
    }
}

#[test]
fn the_form_promises_a_question_only_where_save_asks() {
    alone("promised");
}

/// The user name is changed, and the saved login is another user's. One of a password manager can't be copied for the new
/// one: the form doesn't say that Save asks, and it doesn't.
#[gpui::test]
#[ignore = "started by its parent in a throw-away profile"]
fn promised(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let own = login("ann@pc", "ann", &["127.0.0.1"], "pw-ann");
    let mut c = Credential::new("ann in the manager", myxterm_vault::Kind::Password);
    c.username = Some("ann".into());
    c.hosts = vec!["127.0.0.1".into()];
    c.source = Some(myxterm_vault::ExternalRef::OnePassword {
        item_ref: "op://lab/pc/password".into(),
    });
    let mut store = crate::credentials_view::open_store().expect("store");
    let kept = store.add_external(c).expect("added");
    crate::vault_io::read_details_blocking(std::slice::from_ref(&kept)).expect("read");
    for (its, asks) in [(own, true), (kept, false)] {
        let e = Entry {
            user: Some("ann".into()),
            ..ssh("pc", 2201, Some(&its))
        };
        let id = add(&ws, e, cx);
        let ed = editor(&ws, &id, cx);
        ed.update_in(cx, |ed, window, cx| {
            ed.fill_in(Detail::User, "bob", window, cx)
        });
        let says = ed.read_with(cx, |ed, cx| ed.password_note(cx));
        let says = says.expect("whose it is");
        assert!(says.contains("is for ann"), "{says}");
        assert_eq!(says.contains("Save asks"), asks, "{says}");
        ed.update(cx, |ed, cx| ed.press_save_for_test(cx));
        cx.run_until_parked();
        let asked = ws.read_with(cx, |ws, _| ws.tree.confirm.is_some());
        assert_eq!(asked, asks);
        ws.update_in(cx, |ws, window, cx| {
            ws.close_confirm(sidebar_tree::Stop::Cancel, window, cx)
        });
    }
}
