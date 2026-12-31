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

#[test]
fn a_password_typed_in_a_folder_with_a_sign_in_is_the_sessions_own() {
    alone("folder_own");
}

/// The session's folder has a login. The empty password field says that, a typed password needs a name to go with, and
/// Save gives the session a login of its own: the folder's keeps its password, and nobody agreed to send it there.
#[gpui::test]
#[ignore = "started by its parent in a throw-away profile"]
fn folder_own(cx: &mut TestAppContext) {
    use myxterm_sessions::{FolderSignIn, Op, SignInWith, Source};
    let (ws, cx) = start(cx);
    let folders = login("ops", "ops", &["127.0.0.1"], "pw-folder");
    let set = |with: SignInWith, cx: &mut VisualTestContext| {
        ws.update(cx, |ws, _| {
            let sign_in = Some(FolderSignIn {
                with: Some(with),
                ..Default::default()
            });
            let path = vec!["Lab".into()];
            let store = ws.store.as_mut().expect("store");
            store
                .apply(Op::SetFolderSignIn { path, sign_in })
                .expect("set");
        });
    };
    for with in [SignInWith::Login(folders.clone()), SignInWith::Keys] {
        set(with.clone(), cx);
        let mut e = ssh("pc", 1, None);
        (e.folder, e.user) = (vec!["Lab".into()], None);
        let id = add(&ws, e, cx);
        let ed = editor(&ws, &id, cx);
        ed.read_with(cx, |ed, cx| {
            assert!(ed.has_password_field(cx), "{with:?}");
            assert_eq!(ed.password_hint_for_test(cx), "set by the folder");
            let note = ed.password_note(cx).expect("a note");
            assert!(note.contains("a login of its own"), "{note}");
        });
        ed.update_in(cx, |ed, window, cx| {
            ed.password_for_new_session("pw-own", cx);
            if matches!(with, SignInWith::Login(_)) {
                ed.press_save_for_test(cx);
                let said = ed.error_for_test().expect("whose?");
                assert!(said.contains("user name"), "{said}");
            }
            ed.fill_in(Detail::User, "ann", window, cx);
            ed.press_save_for_test(cx);
        });
        let own = |cx: &mut VisualTestContext| saved(&ws, &id, cx).credential;
        assert!(within(5000, cx, |cx| own(cx).is_some()), "{with:?}");
        let e = saved(&ws, &id, cx);
        assert_ne!(e.credential.as_ref(), Some(&folders));
        assert!(e.agreed.is_none(), "the folder's login was not agreed to");
        ws.read_with(cx, |ws, _| {
            let store = ws.store.as_ref().expect("store");
            assert_eq!(store.resolve(&e).sign_in, Source::Own);
        });
        assert_eq!(would_send(&e, false).as_deref(), Some("pw-own"));
        let other = ssh("other", 1, Some(&folders));
        let other = Entry {
            id: add(&ws, other.clone(), cx),
            ..other
        };
        assert_eq!(would_send(&other, false).as_deref(), Some("pw-folder"));
    }
}

#[test]
fn ask_when_connecting_doesnt_fall_back_to_the_folders_login() {
    alone("folder_ask");
}

/// The user name was changed, and the former user's password isn't the new one's: "Ask when connecting". The folder's
/// login must not take its place without a word.
#[gpui::test]
#[ignore = "started by its parent in a throw-away profile"]
fn folder_ask(cx: &mut TestAppContext) {
    use myxterm_sessions::{FolderSignIn, Op, SignInWith, Source};
    let (ws, cx) = start(cx);
    let folders = login("ops", "ops", &["127.0.0.1"], "pw-folder");
    let anns = login("ann@pc", "ann", &["127.0.0.1"], "pw-ann");
    let mut e = ssh("pc", 1, Some(&anns));
    (e.folder, e.user) = (vec!["Lab".into()], Some("ann".into()));
    let id = add(&ws, e, cx);
    ws.update(cx, |ws, _| {
        let sign_in = Some(FolderSignIn {
            with: Some(SignInWith::Login(folders)),
            ..Default::default()
        });
        let path = vec!["Lab".into()];
        let store = ws.store.as_mut().expect("store");
        store
            .apply(Op::SetFolderSignIn { path, sign_in })
            .expect("set");
    });
    let ed = editor(&ws, &id, cx);
    ed.update_in(cx, |ed, window, cx| {
        ed.fill_in(Detail::User, "bob", window, cx);
        ed.press_save_for_test(cx)
    });
    cx.run_until_parked();
    ws.update_in(cx, |ws, window, cx| {
        ws.close_confirm(sidebar_tree::Stop::Alt, window, cx)
    });
    cx.run_until_parked();
    let e = saved(&ws, &id, cx);
    assert_eq!((e.user.as_deref(), &e.credential), (Some("bob"), &None));
    ws.read_with(cx, |ws, _| {
        let store = ws.store.as_ref().expect("store");
        assert_eq!(store.resolve(&e).sign_in, Source::Own);
    });
}

#[test]
fn a_login_that_a_folder_or_the_settings_name_is_never_renamed() {
    alone("named_elsewhere");
}

/// The only session with a login gets another user, with the same password. The login is also the one of a folder without
/// any other session in it, or "Login for new sessions": it stays its user's, and the session gets one of its own.
#[gpui::test]
#[ignore = "started by its parent in a throw-away profile"]
fn named_elsewhere(cx: &mut TestAppContext) {
    use myxterm_sessions::{FolderSignIn, Op, SignInWith};
    let (ws, cx) = start(cx);
    for folder in [true, false] {
        let ops = login("ops@a", "ops", &["127.0.0.1"], "pw-ops");
        ws.update(cx, |ws, _| {
            if !folder {
                ws.new_session_login = Some(ops.clone());
                return;
            }
            let sign_in = Some(FolderSignIn {
                with: Some(SignInWith::Login(ops.clone())),
                ..Default::default()
            });
            let path = vec!["Nobody in it".into()];
            let store = ws.store.as_mut().expect("store");
            (store.apply(Op::CreateFolder(path.clone()))).expect("made");
            (store.apply(Op::SetFolderSignIn { path, sign_in })).expect("set");
        });
        let id = add(&ws, ssh("a", 1, Some(&ops)), cx);
        let ed = editor(&ws, &id, cx);
        ed.update_in(cx, |ed, window, cx| {
            ed.fill_in(Detail::User, "root", window, cx);
            ed.press_save_for_test(cx)
        });
        cx.run_until_parked();
        ws.update_in(cx, |ws, window, cx| {
            assert!(ws.tree.confirm.is_some(), "asks");
            ws.close_confirm(sidebar_tree::Stop::Confirm, window, cx)
        });
        // The label of the login changes, or the session's login does.
        let whose = |id: &str| {
            crate::vault_io::read_details_blocking(&[id.to_string()]).expect("read");
            crate::vault_io::cached(id).and_then(|c| c.username)
        };
        within(3000, cx, |cx| {
            saved(&ws, &id, cx).credential.as_ref() != Some(&ops)
        });
        assert_eq!(whose(&ops).as_deref(), Some("ops"), "a folder: {folder}");
        let e = saved(&ws, &id, cx);
        let own = e.credential.clone().expect("its own");
        assert_ne!(own, ops);
        assert_eq!(whose(&own).as_deref(), Some("root"));
        assert_eq!(would_send(&e, false).as_deref(), Some("pw-ops"));
    }
}

#[test]
fn without_a_store_for_the_password_no_other_login_signs_in() {
    alone("not_stored");
}

/// The typed password can't be stored. The session asks when it connects, as the message says: neither the former user's
/// login nor the one of its folder is sent.
#[gpui::test]
#[ignore = "started by its parent in a throw-away profile"]
fn not_stored(cx: &mut TestAppContext) {
    use myxterm_sessions::{FolderSignIn, Op, SignInWith, Source};
    let (ws, cx) = start(cx);
    let anns = login("ann@files", "ann", &["files.example"], "pw-ann");
    let folders = login("ops", "ops", &["files.example"], "pw-folder");
    ws.update(cx, |ws, _| {
        let sign_in = Some(FolderSignIn {
            with: Some(SignInWith::Login(folders)),
            ..Default::default()
        });
        let path = vec!["Lab".into()];
        let store = ws.store.as_mut().expect("store");
        (store.apply(Op::SetFolderSignIn { path, sign_in })).expect("set");
    });
    let mut wrong = Vec::new();
    for (kind, its) in [(Kind::Ftp, Some(&anns)), (Kind::Ssh, None)] {
        let e = Entry {
            user: Some("ann".into()),
            host: "files.example".into(),
            folder: vec!["Lab".into()],
            kind,
            ..ssh("files", 1, its.map(String::as_str))
        };
        let id = add(&ws, e, cx);
        let ed = editor(&ws, &id, cx);
        ed.update_in(cx, |ed, window, cx| {
            ed.fill_in(Detail::User, "bob", window, cx);
            ed.password_for_new_session("pw-bob", cx);
        });
        let file = crate::credentials_view::store_place().expect("place").0;
        let file = file.join("credentials.toml");
        let list = std::fs::read(&file).expect("the list");
        std::fs::write(&file, "not a list of logins = [").expect("written");
        ws.update(cx, |ws, _| ws.banner = None);
        ed.update(cx, |ed, cx| ed.press_save_for_test(cx));
        let said = within(5000, cx, |cx| {
            banner(&ws, cx).contains("its password isn't")
        });
        std::fs::write(&file, list).expect("back");
        assert!(said, "{}", banner(&ws, cx));
        let e = saved(&ws, &id, cx);
        assert_eq!(e.user.as_deref(), Some("bob"));
        ws.read_with(cx, |ws, _| {
            let signs = ws.store.as_ref().expect("store").resolve(&e);
            if signs.credential.is_some() || matches!(signs.sign_in, Source::Folder { .. }) {
                wrong.push((kind, signs.sign_in));
            }
        });
    }
    assert!(wrong.is_empty(), "another login signs in: {wrong:?}");
}

#[test]
fn a_login_is_read_after_the_field_and_save_waits_for_it() {
    alone("read_later");
}

/// The first letter in the user name opens no keyring. Save right from that field still asks whether the new user has the
/// same password.
#[gpui::test]
#[ignore = "started by its parent in a throw-away profile"]
fn read_later(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    cx.update(|window, _| window.activate_window());
    for leave in [false, true] {
        let anns = login("ann@pc", "ann", &["127.0.0.1"], "pw-ann");
        let mut e = ssh("pc", 1, Some(&anns));
        e.user = Some("ann".into());
        let id = add(&ws, e, cx);
        let ed = editor(&ws, &id, cx);
        crate::vault_io::forget_details(&anns);
        // First the field has the keyboard, then it is typed in.
        for name in ["ann", "bob"] {
            ed.update_in(cx, |ed, window, cx| {
                ed.fill_in(Detail::User, name, window, cx)
            });
            cx.run_until_parked();
        }
        let read = |_: &mut VisualTestContext| crate::vault_io::is_cached(&anns);
        assert!(!within(200, cx, read), "read while it was typed");
        if leave {
            ed.update_in(cx, |ed, window, cx| {
                ed.fill_in(Detail::Port, "2", window, cx)
            });
            assert!(within(5000, cx, read), "read once the field is left");
        }
        ed.update(cx, |ed, cx| ed.press_save_for_test(cx));
        let asks = |cx: &mut VisualTestContext| ws.read_with(cx, |ws, _| ws.tree.confirm.is_some());
        assert!(within(5000, cx, asks), "left: {leave}");
        ws.update_in(cx, |ws, window, cx| {
            ws.close_confirm(sidebar_tree::Stop::Alt, window, cx)
        });
        cx.run_until_parked();
    }
}

#[test]
fn where_the_logins_own_name_signs_in_only_a_changed_one_is_another_user() {
    alone("own_name");
}

/// FTPS and S3 sign in with the name that the login has, so a session that always had another one is no mistake. A name
/// changed in the form is another user.
#[gpui::test]
#[ignore = "started by its parent in a throw-away profile"]
fn own_name(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let anns = login("ann@files", "ann", &["127.0.0.1"], "pw-ann");
    for (kind, other) in [(Kind::Ftp, false), (Kind::S3, false), (Kind::Ssh, true)] {
        let e = Entry {
            user: Some("bob".into()),
            kind,
            ..ssh("files", 1, Some(&anns))
        };
        let id = add(&ws, e, cx);
        let ed = editor(&ws, &id, cx);
        let another =
            |cx: &mut VisualTestContext| ed.read_with(cx, |ed, cx| ed.password_note(cx).is_some());
        assert_eq!(another(cx), other, "{kind:?}");
        ed.update_in(cx, |ed, window, cx| {
            ed.fill_in(Detail::User, "eve", window, cx)
        });
        cx.run_until_parked();
        assert!(another(cx), "{kind:?}: changed here");
    }
}

#[test]
fn a_name_alone_allows_nothing_of_the_folder() {
    alone("only_renamed");
}

/// "Become root" is set for the folder and nobody allowed it for this session. Another MyXterm saves a login with the
/// session while its form is open. Save of a new name says nothing about root.
#[gpui::test]
#[ignore = "started by its parent in a throw-away profile"]
fn only_renamed(cx: &mut TestAppContext) {
    use myxterm_sessions::{BecomeRoot, FolderSignIn, Op};
    let (ws, cx) = start(cx);
    ws.update(cx, |ws, _| {
        let sign_in = Some(FolderSignIn {
            with: None,
            root: Some(BecomeRoot::Sudo),
        });
        let path = vec!["Lab".into()];
        let store = ws.store.as_mut().expect("store");
        (store.apply(Op::SetFolderSignIn { path, sign_in })).expect("set");
    });
    let mut e = ssh("pc", 1, None);
    e.folder = vec!["Lab".into()];
    let id = add(&ws, e, cx);
    let ed = editor(&ws, &id, cx);
    let late = login("ops@pc", "ops", &["127.0.0.1"], "pw");
    ws.update(cx, |ws, _| {
        let store = ws.store.as_mut().expect("store");
        let mut e = store.get(&id).expect("there").clone();
        e.credential = Some(late.clone());
        store.update(e).expect("saved");
    });
    ed.update_in(cx, |ed, window, cx| {
        ed.fill_in(Detail::Name, "renamed", window, cx);
        ed.press_save_for_test(cx);
    });
    cx.run_until_parked();
    let e = saved(&ws, &id, cx);
    assert_eq!((e.name.as_str(), &e.credential), ("renamed", &Some(late)));
    assert!(e.agreed.is_none(), "{:?}", e.agreed);
}

#[test]
fn ftps_keeps_no_login_that_nobody_could_read_for_another_user() {
    alone("unread_ftp");
}

/// The saved login can't be read, and the user name is changed. FTPS signs in with the login's own name, so bob would be
/// ann without a word: the session asks instead. SSH sends the login to nobody but its own user.
#[gpui::test]
#[ignore = "started by its parent in a throw-away profile"]
fn unread_ftp(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    for (kind, name, keeps) in [
        (Kind::Ftp, "bob", false),
        (Kind::Ftp, "ann", true),
        (Kind::Ssh, "bob", true),
    ] {
        let anns = login("ann@files", "ann", &["127.0.0.1"], "pw-ann");
        let e = Entry {
            user: Some("ann".into()),
            kind,
            ..ssh("files", 1, Some(&anns))
        };
        let id = add(&ws, e, cx);
        let ed = editor(&ws, &id, cx);
        crate::vault_io::forget_details(&anns);
        let file = crate::credentials_view::store_place().expect("place").0;
        let file = file.join("credentials.toml");
        let list = std::fs::read(&file).expect("the list");
        std::fs::write(&file, "not a list of logins = [").expect("written");
        ed.update_in(cx, |ed, window, cx| {
            ed.fill_in(Detail::User, name, window, cx);
            ed.fill_in(Detail::Name, "renamed", window, cx);
        });
        let done = |cx: &mut VisualTestContext| {
            ed.update(cx, |ed, cx| ed.press_save_for_test(cx));
            saved(&ws, &id, cx).name == "renamed"
        };
        let done = within(5000, cx, done);
        std::fs::write(&file, list).expect("back");
        assert!(done, "{kind:?}");
        let e = saved(&ws, &id, cx);
        assert_eq!(e.user.as_deref(), Some(name));
        assert_eq!(e.credential.is_some(), keeps, "{kind:?} {name}");
    }
}

#[test]
fn on_another_server_the_form_asks_for_the_password_of_its_own_user() {
    alone("new_host");
}

/// FTPS signed in as ann, whom the login names, in a session that says bob. On a new server a typed password is stored
/// for bob: the form must not ask for the one of ann.
#[gpui::test]
#[ignore = "started by its parent in a throw-away profile"]
fn new_host(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let anns = login("ann@files", "ann", &["127.0.0.1"], "pw-ann");
    let e = Entry {
        user: Some("bob".into()),
        kind: Kind::Ftp,
        ..ssh("files", 1, Some(&anns))
    };
    let id = add(&ws, e, cx);
    let ed = editor(&ws, &id, cx);
    ed.update_in(cx, |ed, window, cx| {
        ed.fill_in(Detail::Host, "127.0.0.2", window, cx)
    });
    cx.run_until_parked();
    let note = ed
        .read_with(cx, |ed, cx| ed.password_note(cx))
        .expect("a note");
    assert!(note.contains("password of bob"), "{note}");
}

#[test]
fn a_second_press_of_save_doesnt_answer_the_question() {
    alone("second_press");
}

/// Ctrl+Enter twice in a row: the second one is no answer to what the first one asked. And "Ask when connecting" says
/// nothing about a folder where there is none: an older MyXterm can't read that.
#[gpui::test]
#[ignore = "started by its parent in a throw-away profile"]
fn second_press(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    cx.update(|window, _| window.activate_window());
    let anns = login("ann@pc", "ann", &["127.0.0.1"], "pw-ann");
    let mut e = ssh("pc", 1, Some(&anns));
    (e.user, e.identity_file) = (Some("ann".into()), Some("/nowhere/key".into()));
    let id = add(&ws, e, cx);
    let ed = editor(&ws, &id, cx);
    ed.update_in(cx, |ed, window, cx| {
        ed.fill_in(Detail::User, "bob", window, cx);
        ed.press_save_for_test(cx)
    });
    cx.run_until_parked();
    let asks = |cx: &mut VisualTestContext| ws.read_with(cx, |ws, _| ws.tree.confirm.is_some());
    assert!(asks(cx));
    cx.simulate_keystrokes("ctrl-enter enter");
    assert!(asks(cx), "still there");
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    ws.update_in(cx, |ws, window, cx| {
        ws.close_confirm(sidebar_tree::Stop::Alt, window, cx)
    });
    cx.run_until_parked();
    let e = saved(&ws, &id, cx);
    assert_eq!((e.user.as_deref(), &e.credential), (Some("bob"), &None));
    assert!(!e.own.sign_in);
}

#[test]
fn save_goes_on_when_the_store_never_answers() {
    alone("store_hangs");
}

/// Neither the login nor "Change password..." gets an answer: Save says one after the other and doesn't go to and fro.
#[gpui::test]
#[ignore = "started by its parent in a throw-away profile"]
fn store_hangs(cx: &mut TestAppContext) {
    let (ws, cx) = start(cx);
    let anns = login("ann@pc", "ann", &["127.0.0.1"], "pw-ann");
    let mut e = ssh("pc", 1, Some(&anns));
    e.user = Some("ann".into());
    let id = add(&ws, e, cx);
    let ed = editor(&ws, &id, cx);
    crate::vault_io::forget_details(&anns);
    ed.update_in(cx, |ed, window, cx| {
        ed.fill_in(Detail::User, "bob", window, cx);
        ed.store_hangs_for_test();
    });
    let mut said = Vec::new();
    for _ in 0..3 {
        ed.update(cx, |ed, cx| ed.press_save_for_test(cx));
        cx.run_until_parked();
        said.extend(ed.read_with(cx, |ed, _| ed.error_for_test()));
    }
    assert_eq!(said.len(), 2, "{said:?}");
    assert_eq!(saved(&ws, &id, cx).user.as_deref(), Some("bob"));
}
