//! The rows of the session editor's "Sign in with" list (and of its proxy password): every saved login, the ones for
//! the typed server first. The search finds them by label, user name and every server they may be used for.
//!
//! No secret and no OS store here: which servers a login is for comes from [`crate::vault_io::cached`], filled by a job
//! when the list opens. Until then a login is found by its label only.

use crate::list_picker::PickItem;
use gpui::SharedString;
use myxterm_l10n::tr;
use myxterm_vault::credentials::{Credential, Destination, Refusal};

/// The row that means "no saved login".
pub(crate) const NONE: &str = "";

/// Where the form would send a password: what it has now, maybe nothing yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pub host: String,
    pub encrypted: bool,
    pub prod: bool,
}

impl Target {
    /// Why `login` wouldn't be sent there: the vault's own rules.
    pub fn refuses(&self, login: &Credential) -> Option<Refusal> {
        login.refusal(&Destination {
            host: self.host.trim(),
            encrypted: self.encrypted,
            prod: self.prod,
            exact_scope: !self.encrypted,
            confirmed: false,
            // The list says itself whose a login is.
            user: None,
        })
    }
}

/// `none`: the label of the first row. `logins`: (id, label). `user`: what the form has now, maybe nothing.
pub(crate) fn items(
    none: &str,
    logins: &[(String, String)],
    target: Option<&Target>,
    user: &str,
    known: impl Fn(&str) -> Option<Credential>,
) -> Vec<PickItem> {
    let user = user.trim();
    let target = target.filter(|t| !t.host.trim().is_empty());
    let mut rows: Vec<(bool, bool, String, PickItem)> = logins
        .iter()
        .map(|(id, label)| {
            let login = known(id);
            let here = match (target, &login) {
                (Some(t), Some(c)) => t.refuses(c).is_none(),
                _ => false,
            };
            let name = login.as_ref().and_then(|c| c.username.as_deref());
            let same_user = !user.is_empty() && name == Some(user);
            let words = login.as_ref().map(|c| {
                let hosts = c.hosts.join(" ");
                format!("{} {hosts}", c.username.as_deref().unwrap_or_default())
            });
            let row = PickItem {
                id: id.clone().into(),
                label: label.clone().into(),
                detail: here.then(|| tr!("for this server").into()),
                swatch: None,
                font: None,
                icon: Some("key".into()),
                words: words.map(SharedString::from),
            };
            (!here, !same_user, label.to_lowercase(), row)
        })
        .collect();
    rows.sort_by(|a, b| (a.0, a.1, &a.2).cmp(&(b.0, b.1, &b.2)));
    let none = PickItem {
        id: NONE.into(),
        label: none.to_string().into(),
        detail: None,
        swatch: None,
        font: None,
        icon: None,
        words: None,
    };
    std::iter::once(none)
        .chain(rows.into_iter().map(|r| r.3))
        .collect()
}

/// The server `login` could be allowed for: it isn't sent there now, and would be with that server in its scope.
/// `None` while that isn't known, for a host that can't be named in a login, and where allowing it is not enough.
pub(crate) fn not_for(login: Option<&Credential>, target: &Target) -> Option<String> {
    let (login, host) = (login?, target.host.trim());
    // One in a password manager is never sent by itself.
    if login.source.is_some() {
        return None;
    }
    if !myxterm_vault::credentials::is_exact_host(host) || target.refuses(login).is_none() {
        return None;
    }
    let mut wider = login.clone();
    widen(&mut wider, host);
    target.refuses(&wider).is_none().then(|| host.to_string())
}

/// The login is for any server, whether it names some as well or not.
pub(crate) fn for_any_server(login: &Credential) -> bool {
    let any = |h: &String| h.bytes().all(|b| b == b'*');
    login.hosts.is_empty() || login.hosts.iter().any(any)
}

/// Adds `host` to the servers `login` may be used for; it stays good for all it was good for before. Whether that
/// changed anything.
fn widen(login: &mut Credential, host: &str) -> bool {
    if login.hosts.iter().any(|h| h.eq_ignore_ascii_case(host)) {
        return false;
    }
    // An empty list means any server: with only `host` in it, the login would be good for that one alone.
    if login.hosts.is_empty() {
        login.hosts.push("*".into());
    }
    login.hosts.push(host.to_string());
    true
}

/// Adds `host` to the servers login `id` may be used for. `open`: the form said that it may be sent unencrypted; if that
/// changed meanwhile (another MyXterm), nothing is allowed. Blocking: only in a job on the vault thread.
pub(crate) fn allow_blocking(id: &str, host: &str, open: bool) -> Result<(), String> {
    let _one_at_a_time = crate::vault_io::write_lock();
    let mut store = crate::credentials_view::open_store()?;
    let (login, allowed) = allow(&mut store, id, host, open).map_err(|e| e.to_string())?;
    crate::vault_io::remember_details(&login);
    if !allowed {
        return Err(tr!("the login was changed meanwhile: look at it again").into());
    }
    Ok(())
}

/// The login as it is now, and whether `host` is one of its servers; not added if `open` isn't what the login says.
fn allow<S: myxterm_vault::SecretStore>(
    store: &mut myxterm_vault::CredentialStore<S>,
    id: &str,
    host: &str,
    open: bool,
) -> myxterm_vault::Result<(Credential, bool)> {
    let mut login = store.details(id)?;
    if login.allow_unencrypted != open {
        return Ok((login, false));
    }
    if widen(&mut login, host) {
        store.update(id, login.clone())?;
    }
    Ok((login, true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list_picker::filter;
    use myxterm_vault::credentials::Kind;

    fn login(id: &str, user: &str, hosts: &[&str]) -> Credential {
        let mut c = Credential::new(&format!("{user}@{}", hosts[0]), Kind::Password);
        c.id = id.into();
        c.username = Some(user.into());
        c.hosts = hosts.iter().map(|h| h.to_string()).collect();
        c
    }

    fn ssh(host: &str) -> Target {
        Target {
            host: host.into(),
            encrypted: true,
            prod: false,
        }
    }

    #[test]
    fn every_login_is_listed_and_those_for_the_server_come_first() {
        let all: Vec<Credential> = (0..60)
            .map(|i| login(&format!("c-{i}"), "ops", &[&format!("web{i:02}")]))
            .chain([
                login("root", "root", &["gw", "db1"]),
                login("ops", "ops", &["gw", "db1"]),
            ])
            .collect();
        let index: Vec<(String, String)> = all
            .iter()
            .map(|c| (c.id.clone(), c.label.clone()))
            .collect();
        let known = |id: &str| all.iter().find(|c| c.id == id).cloned();
        let rows = items("Keys", &index, Some(&ssh(" db1 ")), "ops", known);
        assert_eq!(rows.len(), 63, "none is cut off");
        let first: Vec<&str> = rows[..3].iter().map(|r| r.id.as_ref()).collect();
        assert_eq!(first, [NONE, "ops", "root"]);
        assert!(rows[1].detail.is_some() && rows[3].detail.is_none());
        // By a server that is not in the label, and by user and server together.
        let found = |q: &str| -> Vec<&str> {
            filter(&rows, q)
                .iter()
                .map(|&i| rows[i].id.as_ref())
                .collect()
        };
        assert_eq!(found("DB1"), ["ops", "root"]);
        assert_eq!(found("root db"), ["root"]);
        assert_eq!(found("web59"), ["c-59"]);
        // Before the store has answered: by label, and nothing claims to be for this server.
        let rows = items("Keys", &index, Some(&ssh("db1")), "ops", |_| None);
        assert!(rows.iter().all(|r| r.detail.is_none()));
        assert_eq!(filter(&rows, "web59").len(), 1);
    }

    #[test]
    fn a_login_for_other_servers_is_named_and_can_be_allowed() {
        let c = login("c", "ops", &["web1"]);
        assert_eq!(not_for(Some(&c), &ssh(" db1 ")).as_deref(), Some("db1"));
        for (login, host) in [
            (None, "db1"),
            (Some(&c), "WEB1"),
            (Some(&c), ""),
            (Some(&c), "*"),
        ] {
            assert_eq!(not_for(login, &ssh(host)), None, "{host}");
        }
        let mut elsewhere = c.clone();
        elsewhere.source = Some(myxterm_vault::ExternalRef::OnePassword {
            item_ref: "op://made-up/item/password".into(),
        });
        assert_eq!(not_for(Some(&elsewhere), &ssh("db1")), None);
        // Any host is enough for a server, but not for a PROD one; unencrypted, one more server doesn't help.
        let mut any = c.clone();
        any.hosts.clear();
        let prod = Target {
            prod: true,
            ..ssh("db1")
        };
        assert_eq!(not_for(Some(&any), &ssh("db1")), None);
        assert_eq!(not_for(Some(&any), &prod).as_deref(), Some("db1"));
        let telnet = Target {
            encrypted: false,
            ..ssh("web1")
        };
        assert!(telnet.refuses(&c).is_some());
        assert_eq!(not_for(Some(&c), &telnet), None);
        let open = Credential {
            allow_unencrypted: true,
            ..c.clone()
        };
        assert_eq!(telnet.refuses(&open), None);
        // Telnet to another server: allowing it helps a login that may be sent unencrypted, no other, and never on PROD.
        let other = Target {
            host: "sw2".into(),
            ..telnet.clone()
        };
        assert_eq!(not_for(Some(&open), &other).as_deref(), Some("sw2"));
        assert_eq!(not_for(Some(&c), &other), None);
        let other = Target {
            prod: true,
            ..other
        };
        assert_eq!(not_for(Some(&open), &other), None);
        let dir = std::env::temp_dir().join(format!("myxterm-pick-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let memory = myxterm_vault::MemoryStore::new();
        let file = dir.join("credentials.toml");
        let mut store = myxterm_vault::CredentialStore::load(file, memory).unwrap();
        let secret = myxterm_vault::Secret::from_slice(b"sample");
        let id = store.add(c, &secret).unwrap();
        for _ in 0..2 {
            let (after, allowed) = allow(&mut store, &id, "db1", false).unwrap();
            assert!(allowed);
            assert_eq!(after.hosts, ["web1", "db1"], "once");
        }
        // The form didn't say that it may be sent unencrypted, or no longer rightly: nothing is allowed.
        let (after, allowed) = allow(&mut store, &id, "db9", true).unwrap();
        assert!(!allowed && after.hosts.len() == 2);
        let sent = |h: &str| store.release_for_host(&id, h).map(|r| r.secret.len()).ok();
        assert_eq!(
            (sent("db1"), sent("web1"), sent("db2")),
            (Some(6), Some(6), None)
        );
        // A login for any server stays one: only the PROD server it was allowed for comes on top.
        let id = store.add(any, &secret).unwrap();
        let sent = |store: &myxterm_vault::CredentialStore<_>, host: &str, prod: bool| {
            let to = Destination {
                host,
                encrypted: true,
                prod,
                exact_scope: false,
                confirmed: false,
                user: None,
            };
            store.release_to(&id, &to).is_ok()
        };
        assert!(sent(&store, "lab1", false) && !sent(&store, "db1", true));
        allow(&mut store, &id, "db1", false).unwrap();
        assert!(
            sent(&store, "db1", true),
            "the PROD server it was allowed for"
        );
        assert!(sent(&store, "lab1", false), "every other one as before");
        assert!(!sent(&store, "db2", true), "no other PROD server");
        assert!(for_any_server(&store.details(&id).unwrap()));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
