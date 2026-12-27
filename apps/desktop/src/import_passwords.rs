//! The last step of "Import from Xshell…" (SESS-133): sessions saved with a password in Xshell get it as a saved
//! credential, if the user types Xshell's master password.
//!
//! - Shown after the sessions are saved. Skipping it loses nothing: importing the sessions again offers it again for
//!   the sessions that have no credential by then.
//! - A password belongs to the server and user of its session file. A saved session that was changed since then gets
//!   none ([`Login::fits`]), and a credential no session uses in the end is deleted again.
//! - The master password leaves its [`SecureInput`] once, as a zeroizing string for the background job, and is stored
//!   nowhere. The passwords exist opened only in that job, in zeroizing strings, and go to the OS secret store and
//!   nowhere else. Neither is shown or logged.
//! - One credential per user and password, only for the hosts of its sessions, never for any host. Each is marked as
//!   imported: MyXterm asks before it sends one, until a server has accepted it
//!   ([`myxterm_vault::credentials::IndexEntry::imported`]).

use crate::credentials_view::LoginIds;
use crate::secure_input::{SecureInput, problem_text};
use crate::theme::{self, c, color, size};
use crate::workspace::Workspace;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent, Task,
    Window, div, prelude::*, px,
};
use myxterm_l10n::{tr, trn};
use myxterm_sessions::Entry;
use myxterm_sessions::xshell::{port, same_server};
use myxterm_sessions::xshell_passwords::{Master, Sealed};
use myxterm_vault::credentials::{
    Credential, CredentialStore, Kind, MAX_LABEL, default_label, is_exact_host, short_label,
};
use myxterm_vault::{Secret, SecretStore, store_import};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use zeroize::Zeroizing;

/// A session as the import has it, and its password as Xshell saved it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Login {
    /// Its id, server and user; nothing else is set.
    at: Entry,
    sealed: Sealed,
    /// The saved session is PROD.
    prod: bool,
}

impl Login {
    pub(crate) fn new(e: &Entry, sealed: Sealed) -> Login {
        let at = Entry {
            credential: None,
            ..e.clone()
        };
        let prod = false;
        Login { at, sealed, prod }
    }

    /// With what the saved session is marked as by now.
    pub(crate) fn marked(self, prod: bool) -> Login {
        Login { prod, ..self }
    }

    pub(crate) fn prod(&self) -> bool {
        self.prod
    }

    pub(crate) fn id(&self) -> &str {
        &self.at.id
    }

    /// Whether `saved` is this session, still for the same server and user by the same way, and can take the password.
    pub(crate) fn fits(&self, saved: &Entry, logins: &LoginIds) -> bool {
        saved.id == self.at.id
            && takes_password(saved, logins)
            && saved.user == self.at.user
            && same_server(saved, &self.at)
            // The same address by another way is another machine (GHSA-46cm-f6wh-mw2h).
            && way(saved) == way(&self.at)
    }
}

/// How `e` is reached: its place without the server and the user, which are compared as people read them.
fn way(e: &Entry) -> String {
    crate::place::of(&Entry {
        host: String::new(),
        port: Some(1),
        user: None,
        ..e.clone()
    })
}

/// Whether `saved` has no way of its own to sign in with a password: no credential, or one that was deleted; not asked
/// for on connect, not marked as an account without one.
pub(crate) fn takes_password(saved: &Entry, logins: &LoginIds) -> bool {
    logins.lacks(saved) && !saved.ssh.ask_sign_in && !saved.desktop.blank_password
}

/// One credential to be: sessions with the same user and password.
struct Group {
    credential: Credential,
    ids: Vec<String>,
    password: Zeroizing<String>,
}

/// The credentials for the logins, and those that get none.
#[derive(Default)]
struct Groups {
    out: Vec<Group>,
    /// This master password doesn't open them.
    sealed: usize,
    /// Their host can't be the scope of a credential, or nobody knows whose they are.
    no_scope: usize,
}

/// Bytes a credential keeps free for the password it may have one day: a full one would refuse a longer one.
const ROOM: usize = 128;

fn groups(logins: &[Login], master: &Master) -> Groups {
    // The same user and password look the same in the files, too. The value is the group that still has room.
    let mut by_login: HashMap<(&Option<String>, &Sealed), usize> = HashMap::new();
    let mut all = Groups::default();
    for l in logins {
        let (host, user) = (&l.at.host, &l.at.user);
        // Without a user name the password would go out for whoever signs in: this computer's user, if nobody else.
        if !is_exact_host(host) || user.is_none() {
            all.no_scope += 1;
            continue;
        }
        let key = (user, &l.sealed);
        if let Some(g) = by_login.get(&key).and_then(|i| all.out.get_mut(*i)) {
            let hosts = &mut g.credential.hosts;
            let there = hosts.iter().any(|h| h.eq_ignore_ascii_case(host));
            if !there {
                hosts.push(host.clone());
            }
            if there || g.credential.fits(g.password.len().max(ROOM)) {
                g.ids.push(l.at.id.clone());
                continue;
            }
            // Full: this host starts another one.
            g.credential.hosts.pop();
        }
        let Some(password) = master.open(&l.sealed) else {
            all.sealed += 1;
            continue;
        };
        let port = Some(port(&l.at)).filter(|p| {
            *p != port(&Entry {
                port: None,
                ..l.at.clone()
            })
        });
        let mut credential =
            Credential::new(&default_label(user.as_deref(), host, port), Kind::Password);
        credential.username = user.clone();
        credential.hosts = vec![host.clone()];
        by_login.insert(key, all.out.len());
        all.out.push(Group {
            credential,
            ids: vec![l.at.id.clone()],
            password,
        });
    }
    for g in &mut all.out {
        // `ops@web1 +11`: eleven more hosts.
        let more = match g.credential.hosts.len() {
            0 | 1 => String::new(),
            n => format!(" +{}", n - 1),
        };
        let label = short_label(&g.credential.label);
        let room = MAX_LABEL.saturating_sub(more.len());
        let label: String = label.chars().take(room).collect();
        g.credential.label = format!("{}{more}", label.trim_end());
    }
    all
}

/// What became of the passwords.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Stored {
    /// (entry id, credential id)
    pub links: Vec<(String, String)>,
    /// Passwords this master password doesn't open.
    pub sealed: usize,
    /// Passwords that can't be a credential: the name of their server, or their length.
    pub refused: usize,
    /// Why the secret store took no more of them.
    pub failed: Option<String>,
}

/// Whether a store that works would take it.
fn can_be_stored(credential: &Credential, secret: &Secret) -> bool {
    credential.check(secret).is_ok()
}

/// Puts the groups in the secret store, as one import. One that can't be a credential is left out; a store that fails
/// ends it. `done` counts them. Blocking: only inside the step's job.
fn store_all<S: SecretStore>(
    store: &mut CredentialStore<S>,
    groups: Groups,
    count: &AtomicUsize,
) -> Result<Stored, String> {
    let mut done = Stored {
        sealed: groups.sealed,
        refused: groups.no_scope,
        ..Stored::default()
    };
    let (mut list, mut sessions) = (Vec::new(), Vec::new());
    for g in groups.out {
        let secret = Secret::from_slice(g.password.as_bytes());
        // The credential itself, not the store: a user name or a password no credential can have.
        if can_be_stored(&g.credential, &secret) {
            list.push((g.credential, secret));
            sessions.push(g.ids);
        } else {
            done.refused += g.ids.len();
        }
    }
    if list.is_empty() {
        return Ok(done);
    }
    let batch = batch_id("xshell")?;
    let items = match store.begin_import(&batch, &list) {
        Ok(items) => items,
        Err(e) => {
            done.failed = Some(e.to_string());
            return Ok(done);
        }
    };
    let mut stored = Vec::new();
    for (item, ids) in items.iter().zip(&sessions) {
        let (id, refused) = store_import(store.secrets(), std::slice::from_ref(item));
        stored.extend(id);
        if let Some(e) = refused {
            done.failed = Some(e.to_string());
            break;
        }
        count.fetch_add(ids.len(), Ordering::Relaxed);
    }
    let (kept, orphan) = store.finish_import(&batch, &stored);
    done.failed = done.failed.or(orphan.map(|e| e.to_string()));
    for ((item, ids), (mut credential, _)) in items.iter().zip(sessions).zip(list) {
        let id = item.id().to_string();
        if kept.contains(&id) {
            credential.id = id.clone();
            crate::vault_io::remember_details(&credential);
            done.links
                .extend(ids.into_iter().map(|session| (session, id.clone())));
        }
    }
    Ok(done)
}

/// A name for this import's credentials, of its own. `from`: where they come from.
pub(crate) fn batch_id(from: &str) -> Result<String, String> {
    let secs = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH))
        .map_or(0, |d| d.as_secs());
    let mut unique = [0u8; 4];
    getrandom::fill(&mut unique).map_err(|e| e.to_string())?;
    Ok(format!("{from}-{secs}-{:08x}", u32::from_le_bytes(unique)))
}

/// Deletes credentials this import made and no session uses.
pub(crate) fn forget(ids: Vec<String>) {
    if ids.is_empty() {
        return;
    }
    // Nobody waits for it: one that stays is listed under Credentials, used by no session.
    drop(crate::vault_io::spawn(move || {
        let _one_at_a_time = crate::vault_io::write_lock();
        let Ok(mut store) = crate::credentials_view::open_store() else {
            return;
        };
        for id in ids {
            if store.get(&id).is_some() && store.delete(&id).is_ok() {
                crate::vault_io::forget_details(&id);
            }
        }
    }));
}

/// What the sheet tells the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PasswordsEvent {
    /// They are in the secret store: link the sessions, then say so with [`PasswordSheet::finish`].
    Stored(Stored),
    /// The sheet is hidden while the store takes its time. The job goes on.
    Hidden,
    /// Nothing was stored, and the sheet is hidden.
    Failed(String),
    /// `n` passwords stay in Xshell only.
    Skipped { n: usize },
    /// The result was read.
    Closed,
}

/// A result, or a question of the workspace, is on screen at least this long before Enter answers it.
pub(crate) const UNREAD: std::time::Duration = std::time::Duration::from_millis(700);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stop {
    Master,
    Prod,
    Skip,
    Import,
}

pub(crate) struct PasswordSheet {
    logins: Vec<Login>,
    /// "Also for PROD sessions" is ticked.
    prod: bool,
    prod_focus: FocusHandle,
    /// Opens the credential store, in the job.
    store: fn() -> Result<crate::credentials_view::Store, String>,
    /// What else there is to say about the import.
    notes: Vec<String>,
    /// How many passwords the store has taken so far.
    count: Arc<AtomicUsize>,
    /// Out of sight, while the job goes on.
    hidden: bool,
    /// How it ended, and since when; only Close is left.
    result: Option<(String, std::time::Instant)>,
    master: Entity<SecureInput>,
    buttons: [FocusHandle; 2],
    focus: FocusHandle,
    busy: Option<String>,
    error: Option<String>,
    _task: Option<Task<()>>,
}

impl EventEmitter<PasswordsEvent> for PasswordSheet {}

impl Focusable for PasswordSheet {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl PasswordSheet {
    /// `take_focus`: the keyboard is the import's, so it goes to the field.
    pub(crate) fn new(
        logins: Vec<Login>,
        notes: Vec<String>,
        take_focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PasswordSheet {
        let master = cx.new(|cx| SecureInput::new(tr!("Xshell's master password"), cx));
        // Never left in a terminal behind it: the master password would be typed there. Elsewhere until now, the
        // keyboard goes to the sheet, where typing does nothing.
        let focus = cx.focus_handle();
        let to = if take_focus {
            master.focus_handle(cx)
        } else {
            focus.clone()
        };
        window.focus(&to, cx);
        PasswordSheet {
            logins,
            prod: false,
            prod_focus: cx.focus_handle(),
            store: crate::credentials_view::open_store,
            notes,
            count: Arc::default(),
            hidden: false,
            result: None,
            master,
            buttons: std::array::from_fn(|_| cx.focus_handle()),
            focus,
            busy: None,
            error: None,
            _task: None,
        }
    }

    /// Those to import: without the PROD sessions, unless their box is ticked.
    pub(crate) fn logins(&self) -> Vec<Login> {
        let chosen = |l: &&Login| self.prod || !l.prod;
        self.logins.iter().filter(chosen).cloned().collect()
    }

    fn prod_sessions(&self) -> usize {
        self.logins.iter().filter(|l| l.prod).count()
    }

    pub(crate) fn hidden(&self) -> bool {
        self.hidden
    }

    /// Whether passwords are being stored.
    pub(crate) fn busy(&self) -> bool {
        self.busy.is_some()
    }

    /// The box "Also for PROD sessions".
    #[cfg(test)]
    pub(crate) fn tick_prod_for_test(&mut self) {
        self.prod = !self.prod;
    }

    #[cfg(test)]
    pub(crate) fn hide_for_test(&mut self, cx: &mut Context<Self>) {
        self.busy = Some(String::new());
        self.leave(cx);
    }

    /// The result is on screen for a moment only: an Enter now was meant for something else.
    fn unread(&self) -> bool {
        let shown = self.result.as_ref();
        shown.is_some_and(|(_, at)| at.elapsed() < UNREAD)
    }

    /// The sheet's Tab stops now.
    fn stops(&self) -> &'static [Stop] {
        if self.result.is_some() || self.busy() {
            &[Stop::Skip]
        } else if self.prod_sessions() > 0 {
            &[Stop::Master, Stop::Prod, Stop::Skip, Stop::Import]
        } else {
            &[Stop::Master, Stop::Skip, Stop::Import]
        }
    }

    fn handle(&self, s: Stop, cx: &App) -> FocusHandle {
        match s {
            Stop::Master => self.master.focus_handle(cx),
            Stop::Prod => self.prod_focus.clone(),
            Stop::Skip => self.buttons[0].clone(),
            Stop::Import => self.buttons[1].clone(),
        }
    }

    fn focused(&self, window: &Window, cx: &App) -> Option<Stop> {
        [Stop::Master, Stop::Prod, Stop::Skip, Stop::Import]
            .into_iter()
            .find(|s| self.handle(*s, cx).is_focused(window))
    }

    pub(crate) fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.is_focused(window) || self.focused(window, cx).is_some()
    }

    /// Back to this sheet: something else tried to open while it is waiting for an answer.
    pub(crate) fn take_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        // Never on a button while it works: an Enter meant for the field would press it.
        let to = match self.stops() {
            [Stop::Master, ..] => self.handle(Stop::Master, cx),
            _ => self.focus.clone(),
        };
        window.focus(&to, cx);
    }

    fn step(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let stops = self.stops();
        let n = stops.len();
        let at = self
            .focused(window, cx)
            .and_then(|f| stops.iter().position(|s| *s == f));
        let to = at.map_or(0, |i| if back { i + n - 1 } else { i + 1 } % n);
        window.focus(&self.handle(stops[to], cx), cx);
    }

    /// Skip, Hide or Close: the job runs to its end in any case, and its sessions must learn of it.
    fn leave(&mut self, cx: &mut Context<Self>) {
        self.master.update(cx, |t, cx| t.clear(cx));
        cx.emit(if self.result.is_some() {
            PasswordsEvent::Closed
        } else if self.busy() {
            self.hidden = true;
            PasswordsEvent::Hidden
        } else {
            let n = self.logins.len();
            PasswordsEvent::Skipped { n }
        });
        cx.notify();
    }

    /// The sessions are linked: shows `text` until it is closed.
    pub(crate) fn finish(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.result = Some((text, std::time::Instant::now()));
        if self.has_focus(window, cx) {
            self.take_focus(window, cx);
        }
        cx.notify();
    }

    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || self.result.is_some() {
            return;
        }
        let logins = self.logins();
        if logins.is_empty() {
            self.error = Some(
                tr!("These are all PROD sessions: tick the box to import their passwords, or skip them.")
                    .into(),
            );
            return cx.notify();
        }
        let problem = self.master.read(cx).input_problem();
        if let Some(why) = problem.map(problem_text).or_else(|| {
            let empty = self.master.read(cx).is_empty();
            empty.then(|| tr!("Type Xshell's master password, or skip the passwords."))
        }) {
            self.error = Some(why.into());
            self.take_focus(window, cx);
            cx.notify();
            return;
        }
        let master = self.master.update(cx, |t, cx| t.take_zeroizing(cx));
        self.error = None;
        self.busy = Some(tr!("Storing the passwords\u{2026}").into());
        // Typing goes nowhere until there is a field again.
        self.take_focus(window, cx);
        self.count = Arc::default();
        let (count, so_far) = (self.count.clone(), self.count.clone());
        let n = logins.len();
        let open_store = self.store;
        let job = move || {
            let groups = {
                let opened = Master::new(&master);
                drop(master);
                groups(&logins, &opened)
            };
            if groups.out.is_empty() {
                // Nothing to store: the secret store isn't touched.
                return Ok(Stored {
                    sealed: groups.sealed,
                    refused: groups.no_scope,
                    ..Stored::default()
                });
            }
            let _one_at_a_time = crate::vault_io::write_lock();
            let mut store = open_store()?;
            store_all(&mut store, groups, &count)
        };
        self._task = Some(crate::password_change::run_job(
            window,
            cx,
            job,
            move |s: &mut Self, cx| {
                s.watch(so_far, n, cx);
            },
            |s, result, window, cx| s.stored(result, window, cx),
        ));
        cx.notify();
    }

    /// The store takes its time: says how far it is, every other second.
    fn watch(&mut self, so_far: Arc<AtomicUsize>, n: usize, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                let goes_on = this.update(cx, |s, cx| {
                    // Not for a try that ended, also when the next one runs already.
                    if !s.busy() || !Arc::ptr_eq(&so_far, &s.count) {
                        return false;
                    }
                    s.busy = Some(match so_far.load(Ordering::Relaxed) {
                        0 => crate::vault_io::slow_text(crate::credentials_view::store_name()),
                        done => tr!(
                            "{done} of {n} passwords are stored by now. You can hide this; it goes on.",
                            done = done,
                            n = n
                        ),
                    });
                    cx.notify();
                    true
                });
                if !goes_on.unwrap_or(false) {
                    break;
                }
                let pause = std::time::Duration::from_secs(2);
                cx.background_executor().timer(pause).await;
            }
        })
        .detach();
    }

    fn stored(
        &mut self,
        result: Result<Stored, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let end = match result {
            Ok(done) if !done.links.is_empty() => {
                // Still busy until the sessions are linked: `finish` ends it.
                cx.emit(PasswordsEvent::Stored(done));
                self.busy = None;
                return cx.notify();
            }
            Ok(Stored {
                failed: Some(why), ..
            })
            | Err(why) => tr!("No password was stored: {why}", why = why),
            Ok(Stored { sealed: 0, .. }) => {
                tr!("None of these passwords can be stored: the names of their servers can't be used for that.")
                    .into()
            }
            Ok(_) => tr!("This master password opens none of them. Passwords that Xshell saved without a master password can't be read here.")
                .into(),
        };
        self.busy = None;
        if self.hidden {
            return cx.emit(PasswordsEvent::Failed(end));
        }
        self.error = Some(end);
        if self.has_focus(window, cx) {
            self.take_focus(window, cx);
        }
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        match (k.key.as_str(), self.focused(window, cx)) {
            // One press is one answer.
            ("escape" | "enter", _) if ev.is_held => {}
            // An Enter meant for the field doesn't close a result nobody has read yet.
            ("enter" | "space", _) if self.unread() => {}
            ("escape", _) | ("enter" | "space", Some(Stop::Skip)) => self.leave(cx),
            ("tab", _) => self.step(k.modifiers.shift, window, cx),
            ("enter", _) if self.result.is_some() => self.leave(cx),
            // Its own click handler answers.
            ("enter" | "space", Some(Stop::Prod)) => return,
            ("space", Some(Stop::Import)) | ("enter", _) => self.import(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Render for PasswordSheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = |s: String, col| {
            div()
                .text_size(px(size::UI_SECONDARY))
                .text_color(c(col))
                .child(s)
        };
        let title = tr!("Passwords from Xshell");
        let n = self.logins.len();
        let mut body = div().flex().flex_col().gap_2();
        if let Some((result, _)) = &self.result {
            body = body.child(
                div()
                    .id("xpw-result")
                    .role(gpui::Role::Status)
                    .aria_label(result.clone())
                    .child(text(result.clone(), color::TEXT)),
            );
        } else {
            // While it works there is nothing to type.
            body = body.when(!self.busy(), |d| d.child(text(
                trn!(
                    n = n,
                    one = "{n} session has a password saved in Xshell. Type Xshell's master password to bring it along.",
                    other = "{n} sessions have a password saved in Xshell. Type Xshell's master password to bring them along."
                ),
                color::TEXT,
            )));
            if !self.busy() {
                body = body.child(div().w(px(300.0)).child(self.master.clone()));
                let prod = self.prod_sessions();
                if prod > 0 {
                    body = body.child(crate::rdp_view::checkbox(
                        "xpw-prod",
                        &self.prod_focus,
                        self.prod,
                        tr!(safety, "Also for PROD sessions: {n}", n = prod),
                        |s: &mut Self, _| {
                            s.prod = !s.prod;
                            s.error = None;
                        },
                        cx,
                    ));
                }
            }
            body = body.child(text(
                tr!(
                    "They are stored in the {store}, each for its own servers only, and MyXterm asks before it sends one for the first time. The master password is used once and not stored.",
                    store = crate::credentials_view::store_name()
                ),
                color::TEXT_SECONDARY,
            ));
        }
        for note in &self.notes {
            body = body.child(text(note.clone(), color::TEXT_SECONDARY));
        }
        if let Some(busy) = &self.busy {
            body = body.child(
                div()
                    .id("xpw-busy")
                    .role(gpui::Role::Status)
                    .aria_label(busy.clone())
                    .child(text(busy.clone(), color::TEXT_SECONDARY)),
            );
        }
        if let Some(e) = &self.error {
            body = body.child(
                div()
                    .id("xpw-error")
                    .role(gpui::Role::Alert)
                    .aria_label(e.clone())
                    .child(text(e.clone(), color::WARN)),
            );
        }
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::scrim())
            .occlude()
            .child(
                div()
                    .id("xpw-sheet")
                    .track_focus(&self.focus)
                    .role(gpui::Role::Dialog)
                    .aria_label(title)
                    .on_key_down(cx.listener(Self::on_key))
                    .on_action(cx.listener(|s, _: &crate::FocusNextControl, window, cx| {
                        s.step(false, window, cx)
                    }))
                    .on_action(cx.listener(|s, _: &crate::FocusPrevControl, window, cx| {
                        s.step(true, window, cx)
                    }))
                    .w(px(520.0))
                    .max_w(gpui::relative(0.92))
                    .max_h(gpui::relative(0.92))
                    .overflow_y_scroll()
                    .p_4()
                    .bg(c(color::SURFACE))
                    .border_1()
                    .border_color(c(color::SEPARATOR_STRONG))
                    .rounded(px(size::R_XL))
                    .shadow(theme::elevation(3))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(color::TEXT))
                            .child(title),
                    )
                    .child(body)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_end()
                            .gap_2()
                            .child(
                                Workspace::button(
                                    "xpw-skip",
                                    "",
                                    if self.result.is_some() {
                                        tr!(ctx = "password step", "Close")
                                    } else if self.busy() {
                                        tr!("Hide this window")
                                    } else {
                                        tr!("Skip the passwords")
                                    },
                                    false,
                                )
                                .track_focus(&self.buttons[0])
                                .on_click(cx.listener(
                                    |s, ev: &gpui::ClickEvent, _, cx| {
                                        // A button is pressed when the key goes up again.
                                        if !(s.unread()
                                            && matches!(ev, gpui::ClickEvent::Keyboard(_)))
                                        {
                                            s.leave(cx)
                                        }
                                    },
                                )),
                            )
                            .when(self.stops().contains(&Stop::Import), |d| {
                                d.child(
                                    Workspace::button_kind(
                                        "xpw-import",
                                        "key",
                                        tr!("Import the passwords"),
                                        crate::workspace::ButtonKind::Primary,
                                    )
                                    .track_focus(&self.buttons[1])
                                    .on_click(cx.listener(|s, _, window, cx| s.import(window, cx))),
                                )
                            }),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};
    use std::cell::RefCell;
    use std::rc::Rc;

    const MASTER: &str = "made-up master";

    /// Values as Xshell 8 writes them, for [`MASTER`]: "sample-1", "sample-2" and, for another one, "sample-3".
    const ONE: &str = "tDibKo7gJ/EImc2Fb7qbExBQE1E4zYfF5SIvCgZXuUcwkBmI1cq9uw==";
    const TWO: &str = "tDibKo7gJ/Ir6f7JHCx+S0D+2w0r8R2g9v5KcEeUbjvUkqc3fnxhVA==";
    const OTHER: &str = "OuzfbuuW8t9zAUZxMD/YI1NRsKXoqoxsbRnK9w0NE5AEVK/eAIPSpA==";

    fn entry(id: &str, user: &str, host: &str) -> Entry {
        Entry {
            id: id.into(),
            user: Some(user.into()),
            host: host.into(),
            port: Some(22),
            ..Entry::default()
        }
    }

    fn login(id: &str, user: &str, host: &str, value: &str) -> Login {
        let sealed = Sealed::parse(value).expect("a saved password");
        Login::new(&entry(id, user, host), sealed)
    }

    fn stored(store: &mut CredentialStore<myxterm_vault::MemoryStore>, logins: &[Login]) -> Stored {
        let groups = groups(logins, &Master::new(MASTER));
        store_all(store, groups, &AtomicUsize::new(0)).expect("a name for the import")
    }

    /// The password goes to the server and user of its file, never to what the session was changed to.
    #[test]
    fn only_the_same_server_and_user_fit() {
        let l = login("a", "ops", "web1", ONE);
        let same = Entry {
            port: None,
            name: "renamed".into(),
            ..entry("a", "ops", "WEB1")
        };
        let logins = LoginIds::only(&["c-1"]);
        assert!(l.fits(&same, &logins));
        let own = Entry {
            credential: Some("c-1".into()),
            ..same.clone()
        };
        // Its login was deleted: it lacks a password again.
        let deleted = Entry {
            credential: Some("c-2".into()),
            ..same.clone()
        };
        assert!(l.fits(&deleted, &logins));
        let port = Entry {
            port: Some(2222),
            ..same.clone()
        };
        let rdp = Entry {
            kind: myxterm_sessions::Kind::Rdp,
            ..same
        };
        let mut asks = entry("a", "ops", "web1");
        asks.ssh.ask_sign_in = true;
        let mut without = entry("a", "ops", "web1");
        without.desktop.blank_password = true;
        let nobody = Entry {
            user: None,
            ..entry("a", "ops", "web1")
        };
        // The same address behind a gateway is another machine.
        let behind = Entry {
            jump: Some("ops@gw.example".into()),
            ..entry("a", "ops", "web1")
        };
        for other in [
            behind,
            own,
            port,
            asks,
            without,
            rdp,
            nobody,
            entry("a", "root", "web1"),
            entry("a", "ops", "web2"),
            entry("b", "ops", "web1"),
        ] {
            assert!(!l.fits(&other, &logins), "{other:?}");
        }
    }

    /// As for passwords from MobaXterm (VAULT-103): sent only after the user agrees, until a server accepted it once.
    #[test]
    fn an_imported_password_is_marked_until_a_server_accepted_it() {
        let (mut store, dir) = store();
        stored(&mut store, &[login("a", "ops", "web1", ONE)]);
        let marked = store.list().iter().all(|e| e.asks_first());
        std::fs::remove_dir_all(dir).unwrap();
        assert!(marked);
    }

    /// A session without a user name: Xshell asks for the name and then uses the saved password. A login without a name
    /// would send it for this computer's user (or ssh's), so there is none.
    #[test]
    fn a_password_without_a_user_name_gets_no_login() {
        let nobody = Entry {
            user: None,
            ..entry("a", "", "web1")
        };
        let l = Login::new(&nobody, Sealed::parse(ONE).expect("a saved password"));
        let (mut store, dir) = store();
        let done = stored(&mut store, &[l]);
        let there = store.list().len();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!((done.links.len(), done.refused, there), (0, 1, 0));
    }

    fn store() -> (
        CredentialStore<myxterm_vault::MemoryStore>,
        std::path::PathBuf,
    ) {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("myxterm-xpw-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let memory = myxterm_vault::MemoryStore::new();
        let store = CredentialStore::load(dir.join("credentials.toml"), memory).unwrap();
        (store, dir)
    }

    #[test]
    fn one_credential_per_user_and_password_for_its_own_hosts() {
        let logins = [
            login("a", "ops", "web1", ONE),
            login("b", "ops", "WEB1", ONE),
            login("c", "ops", "web2", ONE),
            login("d", "root", "web1", ONE),
            login("e", "ops", "db1", TWO),
            login("f", "ops", "db2", OTHER),
            login("g", "ops", "*.example", ONE),
        ];
        let (mut store, dir) = store();
        let done = stored(&mut store, &logins);
        assert_eq!((done.sealed, done.refused, &done.failed), (1, 1, &None));
        let of = |id: &str| {
            let link = done.links.iter().find(|(s, _)| s == id);
            link.map(|(_, c)| c.clone())
        };
        assert_eq!((of("a"), of("a")), (of("b"), of("c")));
        assert!(of("a") != of("d") && of("a") != of("e") && of("d") != of("e"));
        assert_eq!((of("f"), of("g")), (None, None));
        assert_eq!(store.list().len(), 3);
        let a = of("a").unwrap();
        let c = store.details(&a).unwrap();
        assert_eq!((c.label.as_str(), c.hosts.len()), ("ops@web1 +1", 2));
        assert_eq!(c.username.as_deref(), Some("ops"));
        assert!(c.allows_host("web2") && !c.allows_host("db1") && !c.allow_unencrypted);
        let send = |id: &str, host: &str, confirmed: bool| {
            let to = myxterm_vault::Destination {
                host,
                encrypted: true,
                prod: false,
                exact_scope: false,
                confirmed,
                user: None,
            };
            store
                .release_to(id, &to)
                .map(|r| r.secret.expose().to_vec())
        };
        let sent = |id: &str, host: &str| send(id, host, true).ok();
        // Nothing goes out by itself before a server has accepted it.
        assert!(store.list().iter().all(|c| c.asks_first()));
        assert!(matches!(
            send(&a, "web2", false),
            Err(myxterm_vault::Error::NotAccepted(_))
        ));
        assert_eq!(sent(&a, "web2").as_deref(), Some(&b"sample-1"[..]));
        assert_eq!(sent(&a, "db1"), None, "only to its own hosts");
        let e = of("e").unwrap();
        assert_eq!(sent(&e, "db1").as_deref(), Some(&b"sample-2"[..]));
        // The index file holds labels only.
        let index = std::fs::read_to_string(dir.join("credentials.toml")).unwrap();
        assert!(!index.contains("sample"), "{index}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// One credential has room for so many hosts, fewer with long names: more sessions get more credentials, and nothing
    /// keeps the passwords behind them from being stored.
    #[test]
    fn many_or_long_hosts_are_split_and_stop_nothing() {
        for (n, len) in [(150, 4), (70, 41), (30, 250)] {
            let mut logins: Vec<Login> = (0..n)
                .map(|i| {
                    login(
                        &i.to_string(),
                        "ops",
                        &format!("h{i:0>w$}", w = len - 1),
                        ONE,
                    )
                })
                .collect();
            logins.push(login("last", "ops", "db1", TWO));
            let (mut store, dir) = store();
            let done = stored(&mut store, &logins);
            assert_eq!(
                (done.links.len(), done.refused),
                (n + 1, 0),
                "{len}: {done:?}"
            );
            for e in store.list() {
                let hosts = store.details(&e.id).unwrap().hosts.len();
                let more = format!("+{}", hosts - 1);
                assert!(hosts == 1 || e.label.ends_with(&more), "{}", e.label);
            }
            std::fs::remove_dir_all(dir).unwrap();
        }
        // A user name no credential can have: only its own session goes without.
        let logins = [
            login("odd", &"u".repeat(300), "web1", ONE),
            login("a", "ops", "web1", ONE),
        ];
        let (mut store, dir) = store();
        let done = stored(&mut store, &logins);
        assert_eq!((done.links.len(), done.refused), (1, 1));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A credential can take a longer password later, also a full one.
    #[test]
    fn there_is_room_for_the_next_password() {
        let logins: Vec<Login> = (0..200)
            .map(|i| login(&i.to_string(), "ops", &format!("h{i:0>40}"), ONE))
            .collect();
        let (mut store, dir) = store();
        assert_eq!(stored(&mut store, &logins).links.len(), 200);
        let ids: Vec<String> = store.list().iter().map(|e| e.id.clone()).collect();
        for id in ids {
            let long = Secret::from_slice(&[b'x'; ROOM]);
            store.rotate(&id, &long).expect("fits");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A store that is broken is not the fault of a server's name.
    #[test]
    fn a_damaged_store_ends_it_and_says_why() {
        let (mut store, dir) = store();
        std::fs::write(dir.join("credentials.toml"), "not a list [").unwrap();
        let done = stored(&mut store, &[login("a", "ops", "web1", ONE)]);
        assert!(done.links.is_empty() && done.refused == 0, "{done:?}");
        assert!(done.failed.is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[gpui::test]
    fn the_keyboard_never_stays_behind_the_sheet(cx: &mut TestAppContext) {
        let (sheet, cx) = cx.add_window_view(|window, cx| {
            let logins = vec![login("a", "ops", "web1", ONE)];
            PasswordSheet::new(logins, Vec::new(), false, window, cx)
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("x");
        sheet.update_in(cx, |s, window, cx| {
            assert!(s.has_focus(window, cx) && s.focused(window, cx).is_none());
            assert!(s.master.read(cx).is_empty());
        });
    }

    #[test]
    fn a_label_names_a_port_that_is_not_the_usual_one() {
        let mut odd = login("a", "ops", "gw", ONE);
        odd.at.port = Some(2222);
        let (mut store, dir) = store();
        stored(&mut store, &[odd, login("b", "ops", "gw", TWO)]);
        let labels: Vec<String> = store.list().iter().map(|e| e.label.clone()).collect();
        assert_eq!(labels, ["ops@gw:2222", "ops@gw"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    type Events = Rc<RefCell<Vec<PasswordsEvent>>>;

    fn sheet(cx: &mut TestAppContext) -> (Entity<PasswordSheet>, Events, &mut VisualTestContext) {
        let (sheet, cx) = cx.add_window_view(|window, cx| {
            let logins = vec![
                login("a", "ops", "web1", ONE),
                login("f", "ops", "db2", OTHER),
            ];
            let mut s = PasswordSheet::new(logins, Vec::new(), true, window, cx);
            // Never the system's own store.
            s.store = || {
                let dir = store().1;
                let memory: Box<dyn SecretStore> = Box::new(myxterm_vault::MemoryStore::new());
                CredentialStore::load(dir.join("credentials.toml"), memory)
                    .map_err(|e| e.to_string())
            };
            s
        });
        let events = Events::default();
        let seen = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&sheet, move |_, ev: &PasswordsEvent, _| {
                seen.borrow_mut().push(ev.clone())
            })
            .detach()
        });
        cx.run_until_parked();
        (sheet, events, cx)
    }

    #[gpui::test]
    fn an_empty_field_asks_and_escape_skips(cx: &mut TestAppContext) {
        let (sheet, events, cx) = sheet(cx);
        let at =
            |cx: &mut VisualTestContext| sheet.update_in(cx, |s, window, cx| s.focused(window, cx));
        assert_eq!(at(cx), Some(Stop::Master));
        cx.simulate_keystrokes("enter");
        sheet.read_with(cx, |s, _| assert!(s.error.is_some() && s.busy.is_none()));
        for want in [Stop::Skip, Stop::Import, Stop::Master] {
            cx.simulate_keystrokes("tab");
            assert_eq!(at(cx), Some(want));
        }
        assert!(events.borrow().is_empty());
        cx.simulate_keystrokes("escape");
        assert_eq!(*events.borrow(), [PasswordsEvent::Skipped { n: 2 }]);
    }

    /// PROD sessions get their passwords only after their box is ticked.
    #[gpui::test]
    fn prod_sessions_wait_for_their_box(cx: &mut TestAppContext) {
        let (sheet, events, cx) = sheet(cx);
        let chosen = |cx: &mut VisualTestContext| {
            let logins = sheet.read_with(cx, |s, _| s.logins());
            logins
                .iter()
                .map(|l| l.id().to_string())
                .collect::<Vec<_>>()
        };
        sheet.update_in(cx, |s, window, cx| {
            s.logins[0].prod = true;
            s.take_focus(window, cx);
        });
        cx.run_until_parked();
        assert_eq!(chosen(cx), ["f"]);
        cx.simulate_keystrokes("tab");
        let at = sheet.update_in(cx, |s, window, cx| s.focused(window, cx));
        assert_eq!(at, Some(Stop::Prod));
        // Enter there starts nothing; Space ticks.
        cx.simulate_keystrokes("enter");
        crate::held_key::HeldKeys::hands_off(cx);
        assert_eq!(chosen(cx), ["f"]);
        cx.simulate_keystrokes("space");
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("space").unwrap(),
        });
        cx.run_until_parked();
        assert_eq!(chosen(cx), ["a", "f"]);
        // Nothing but PROD sessions, and the box isn't ticked: it says so.
        sheet.update_in(cx, |s, window, cx| {
            s.logins[1].prod = true;
            s.prod = false;
            s.import(window, cx);
            assert!(s.error.as_ref().is_some_and(|e| e.contains("PROD")) && !s.busy());
        });
        assert!(events.borrow().is_empty());
    }

    fn type_master(sheet: &Entity<PasswordSheet>, text: &str, cx: &mut VisualTestContext) {
        let field = sheet.read_with(cx, |s, _| s.master.clone());
        field.update_in(cx, |f, window, cx| {
            gpui::EntityInputHandler::replace_text_in_range(f, None, text, window, cx)
        });
        cx.run_until_parked();
    }

    /// Waits for the job, which runs on a thread of its own.
    fn job_ends(sheet: &Entity<PasswordSheet>, events: &Events, cx: &mut VisualTestContext) {
        for _ in 0..500 {
            cx.run_until_parked();
            if !sheet.read_with(cx, |s, _| s.busy()) || !events.borrow().is_empty() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the job never ended");
    }

    /// The whole way, with what is typed: wrong, then right.
    #[gpui::test]
    fn the_typed_master_password_opens_what_it_can(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (sheet, events, cx) = sheet(cx);
        type_master(&sheet, "not it", cx);
        cx.simulate_keystrokes("enter");
        job_ends(&sheet, &events, cx);
        sheet.read_with(cx, |s, cx| {
            assert!(s.error.as_ref().unwrap().contains("opens none of them"));
            assert!(s.master.read(cx).is_empty());
        });
        type_master(&sheet, MASTER, cx);
        cx.simulate_keystrokes("enter");
        // The keyboard is out of the field at once: the rest of a second try goes nowhere.
        let field = sheet.read_with(cx, |s, _| s.master.clone());
        assert!(!field.update_in(cx, |f, window, cx| f.focus_handle(cx).is_focused(window)));
        job_ends(&sheet, &events, cx);
        let PasswordsEvent::Stored(done) = events.borrow()[0].clone() else {
            panic!("{events:?}");
        };
        assert_eq!((done.links.len(), done.sealed), (1, 1));
        assert_eq!(done.links[0].0, "a");
        // The result stays until it is closed.
        sheet.update_in(cx, |s, window, cx| s.finish("done".into(), window, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("x tab enter");
        assert_eq!(events.borrow().len(), 1, "too soon to have been read");
        sheet.update(cx, |s, _| {
            let (text, at) = s.result.take().unwrap();
            s.result = Some((text, at - UNREAD));
        });
        cx.simulate_keystrokes("x tab enter");
        assert_eq!(events.borrow().last(), Some(&PasswordsEvent::Closed));
    }

    /// Repeats of a held key answer nothing, and while it works Escape only hides the sheet.
    #[gpui::test]
    fn held_keys_and_hiding(cx: &mut TestAppContext) {
        let (sheet, events, cx) = sheet(cx);
        for key in ["enter", "escape"] {
            let ev = KeyDownEvent {
                keystroke: gpui::Keystroke::parse(key).unwrap(),
                is_held: true,
                prefer_character_input: false,
            };
            sheet.update_in(cx, |s, window, cx| s.on_key(&ev, window, cx));
            sheet.read_with(cx, |s, _| assert!(s.error.is_none(), "{key}"));
        }
        assert!(events.borrow().is_empty());
        // As it is once Import was pressed.
        sheet.update_in(cx, |s, window, cx| {
            s.busy = Some("storing".into());
            s.take_focus(window, cx);
        });
        cx.simulate_keystrokes("escape");
        assert_eq!(*events.borrow(), [PasswordsEvent::Hidden]);
        assert!(sheet.read_with(cx, |s, _| s.hidden()));
        // What goes wrong then is told to the workspace.
        sheet.update_in(cx, |s, window, cx| {
            s.stored(Err("no keyring".into()), window, cx)
        });
        cx.run_until_parked();
        let last = events.borrow().last().cloned();
        assert!(matches!(last, Some(PasswordsEvent::Failed(why)) if why.contains("no keyring")));
    }

    #[gpui::test]
    fn a_wrong_master_password_can_be_typed_again(cx: &mut TestAppContext) {
        let (sheet, events, cx) = sheet(cx);
        let end = |result: Result<Stored, String>, cx: &mut VisualTestContext| {
            sheet.update_in(cx, |s, window, cx| {
                s.busy = Some("storing".into());
                s.stored(result, window, cx);
            });
            cx.run_until_parked();
            sheet.read_with(cx, |s, _| s.error.clone().unwrap_or_default())
        };
        let none = Stored {
            sealed: 1,
            ..Stored::default()
        };
        assert!(end(Ok(none.clone()), cx).contains("opens none of them"));
        let locked = Stored {
            failed: Some("the keyring is locked".into()),
            ..none
        };
        assert!(end(Ok(locked), cx).contains("the keyring is locked"));
        assert!(end(Err("no keyring".into()), cx).contains("no keyring"));
        assert!(events.borrow().is_empty());
        let some = Stored {
            links: vec![("a".into(), "c-1".into())],
            ..Stored::default()
        };
        end(Ok(some.clone()), cx);
        assert_eq!(*events.borrow(), [PasswordsEvent::Stored(some)]);
    }
}
