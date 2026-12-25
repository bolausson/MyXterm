//! The key step of "Import from Xshell…" (SESS-133): sessions name a key in Xshell's own key store, so the keys they use
//! are copied to `~/.ssh` as OpenSSH keys and the sessions point at the copies.
//!
//! - Shown after Import was pressed for the sessions, before anything is saved. Cancel saves no session and names the
//!   keys that were copied by then (a private key is never deleted here); "Sessions without keys" imports the sessions
//!   alone.
//! - A key that is in `~/.ssh` already is used as it is, and the sheet says so, with or without a passphrase, before it
//!   asks for a new one.
//! - The key folder is found next to the chosen folder ([`nsssh::find_dir`]) or chosen here. All file work runs in the
//!   background: the folder may be on a network drive or in a cloud folder that downloads files when they are read.
//! - Keys are copied as they are: one with a passphrase keeps it, one without has none, and the sheet says how many
//!   those are (Xshell's master password does not protect its key files). One new passphrase for all is the other choice.
//! - Passphrases stay in [`SecureInput`] fields and leave them only as zeroizing strings for the background job. No key
//!   and no passphrase is shown or logged. Nothing in `~/.ssh` is ever overwritten.

use crate::secure_input::{SecureInput, problem_text};
use crate::theme::{self, c, color, size};
use crate::workspace::Workspace;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent, Task,
    Window, div, prelude::*, px,
};
use myxterm_l10n::{tr, trn};
use myxterm_ssh::keys::{MIN_PASSPHRASE_CHARS, display_safe};
use myxterm_ssh::nsssh::{self, Found, Imported};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use zeroize::Zeroizing;

/// Key names listed in one line before "and N more".
const NAMES_SHOWN: usize = 8;

/// One key the sessions use.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    name: String,
    /// Sessions that use it.
    sessions: usize,
    found: Found,
    /// This sheet has copied it.
    copied: bool,
}

impl Row {
    /// The key's file in `~/.ssh`, once it is there.
    fn file(&self) -> Option<String> {
        match &self.found {
            Found::InPlace { file, .. } => Some(file.clone()),
            _ => self.copied.then(|| nsssh::copy_name(&self.name)),
        }
    }

    fn linked(&self) -> bool {
        self.file().is_some()
    }

    /// It has a passphrase in Xshell, which is needed to copy it.
    fn locked(&self) -> bool {
        matches!(
            self.found,
            Found::Ready {
                encrypted: true,
                ..
            }
        )
    }
}

/// The keys of `stored` (session id, key name), by name, with how many sessions use each. Nothing looked up yet.
fn rows(stored: &[(String, String)]) -> Vec<Row> {
    let mut used: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, key) in stored {
        *used.entry(key).or_default() += 1;
    }
    used.into_iter()
        .map(|(name, sessions)| Row {
            name: name.to_string(),
            sessions,
            found: Found::Missing,
            copied: false,
        })
        .collect()
}

/// `names` for a line of text: made safe to show (they come from files) and cut to the first few.
pub(crate) fn listed<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let all: Vec<String> = names.map(display_safe).collect();
    let shown = all[..all.len().min(NAMES_SHOWN)].join(", ");
    match all.len().saturating_sub(NAMES_SHOWN) {
        0 => shown,
        more => tr!("{names} and {more} more", names = shown, more = more),
    }
}

/// How the key step ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum KeysEvent {
    /// Import the sessions. `linked`: (key name, file in `~/.ssh`) of the keys that are there now.
    Finished { linked: Vec<(String, String)> },
    /// Save no session. `copied`: files this sheet had already put in `~/.ssh`; they stay.
    Cancelled { copied: Vec<String> },
}

/// The sheet's Tab stops.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stop {
    Folder,
    Current,
    AsIs,
    OnePassphrase,
    New,
    Again,
    Cancel,
    Without,
    Import,
}

const ALL_STOPS: [Stop; 9] = [
    Stop::Folder,
    Stop::Current,
    Stop::AsIs,
    Stop::OnePassphrase,
    Stop::New,
    Stop::Again,
    Stop::Cancel,
    Stop::Without,
    Stop::Import,
];

pub(crate) struct KeySheet {
    dest: PathBuf,
    /// A key folder was found or chosen.
    dir: Option<PathBuf>,
    rows: Vec<Row>,
    /// Why keys were not imported by the last try.
    failed: Vec<String>,
    /// The key folder is being read.
    looking: bool,
    /// The folder dialog is open.
    choosing: bool,
    /// Set by Cancel while keys are copied: the job ends after the key it is at.
    stop: Arc<AtomicBool>,
    /// Every copy keeps what its key has in Xshell: its passphrase, or none. Else all get the new one.
    as_is: bool,
    current: Entity<SecureInput>,
    new: Entity<SecureInput>,
    again: Entity<SecureInput>,
    buttons: [FocusHandle; 6],
    focus: FocusHandle,
    busy: bool,
    error: Option<String>,
    _task: Option<Task<()>>,
}

impl EventEmitter<KeysEvent> for KeySheet {}

impl Focusable for KeySheet {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl KeySheet {
    /// `stored`: which session uses which key; `chosen`: the folder the sessions came from; `dest`: `~/.ssh`.
    pub(crate) fn new(
        stored: &[(String, String)],
        chosen: &Path,
        dest: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> KeySheet {
        let field =
            |hint: &'static str, cx: &mut Context<Self>| cx.new(|cx| SecureInput::new(hint, cx));
        let rows = rows(stored);
        let mut sheet = KeySheet {
            dest,
            dir: None,
            rows,
            failed: Vec::new(),
            looking: false,
            choosing: false,
            stop: Arc::default(),
            as_is: true,
            current: field(tr!("passphrase (optional)"), cx),
            new: field(tr!("new passphrase"), cx),
            again: field(tr!(ctx = "password field", "type it again"), cx),
            buttons: std::array::from_fn(|_| cx.focus_handle()),
            focus: cx.focus_handle(),
            busy: false,
            error: None,
            _task: None,
        };
        // The button says how many keys come along, which depends on whether there is a passphrase for the locked ones.
        cx.observe(&sheet.current, |_, _, cx| cx.notify()).detach();
        window.focus(&sheet.focus, cx);
        let chosen = chosen.to_path_buf();
        sheet.look(move || nsssh::find_dir(&chosen), window, cx);
        sheet
    }

    /// Finds the key folder with `find` and looks the keys up in it, in the background.
    fn look(
        &mut self,
        find: impl FnOnce() -> Option<PathBuf> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.looking = true;
        self.error = None;
        self.failed.clear();
        let dest = self.dest.clone();
        let names: Vec<String> = self.rows.iter().map(|r| r.name.clone()).collect();
        let work = cx.background_spawn(async move {
            let dir = find()?;
            let found = nsssh::look_up(&dir, &dest, &names).map_err(|e| e.to_string());
            Some((dir, found))
        });
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |s, window, cx| s.looked_up(result, window, cx));
        }));
        cx.notify();
    }

    fn looked_up(
        &mut self,
        result: Option<(PathBuf, Result<Vec<Found>, String>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.looking = false;
        match result {
            None => {}
            Some((dir, Err(why))) => {
                self.error = Some(tr!(
                    "{folder} can't be read: {why}",
                    folder = dir.display(),
                    why = why
                ));
            }
            Some((dir, Ok(found))) => {
                if self.dir.is_some() && found.iter().all(|f| *f == Found::Missing) {
                    self.error = Some(tr!(
                        "No key of these sessions in {folder}.",
                        folder = dir.display()
                    ));
                }
                for (row, found) in self.rows.iter_mut().zip(found) {
                    // The folder just chosen wins where it has the key; what it lacks or can't offer stays as it is.
                    let better = matches!(found, Found::Ready { .. } | Found::InPlace { .. });
                    let usable = matches!(row.found, Found::Ready { .. }) || row.linked();
                    if !row.copied && (better || !usable) && found != Found::Missing {
                        row.found = found;
                    }
                }
                self.dir.get_or_insert(dir);
            }
        }
        // Only from where the look-up was started: not out of a field or off a button chosen meanwhile.
        if self.focus.is_focused(window) || self.focused(window, cx) == Some(Stop::Folder) {
            self.take_focus(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.is_focused(window) || self.focused(window, cx).is_some()
    }

    /// Puts the keyboard on the first field to fill, if it is in this sheet (work in the background never takes it
    /// from anywhere else).
    fn focus_first(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_focus(window, cx) {
            window.focus(&self.handle(self.first_stop(), cx), cx);
        }
    }

    /// Back to this sheet: something else tried to open while it is waiting for an answer.
    pub(crate) fn take_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.handle(self.first_stop(), cx), cx);
    }

    /// Keys that can be copied and are not yet.
    fn open(&self) -> impl Iterator<Item = &Row> {
        self.rows
            .iter()
            .filter(|r| !r.copied && matches!(r.found, Found::Ready { .. }))
    }

    fn needs_current(&self) -> bool {
        self.open().any(Row::locked)
    }

    /// Keys the Import button takes: all, or without a passphrase for the locked ones those that need none.
    fn to_copy(&self, cx: &App) -> Vec<&Row> {
        let skip = self.current.read(cx).is_empty() && self.open().any(|r| !r.locked());
        self.open().filter(|r| !(skip && r.locked())).collect()
    }

    fn stops(&self) -> Vec<Stop> {
        let any = self.open().next().is_some();
        ALL_STOPS
            .into_iter()
            .filter(|s| match s {
                Stop::Folder | Stop::Cancel | Stop::Without => true,
                Stop::Current => self.needs_current(),
                Stop::AsIs | Stop::OnePassphrase | Stop::Import => any,
                Stop::New | Stop::Again => any && !self.as_is,
            })
            .collect()
    }

    /// Where the keyboard starts: the first field to fill; without one, the button that goes on if there are keys, else
    /// the folder button.
    fn first_stop(&self) -> Stop {
        let stops = self.stops();
        [Stop::Current, Stop::New, Stop::Import]
            .into_iter()
            .find(|s| stops.contains(s))
            .unwrap_or(if self.rows.iter().any(Row::linked) {
                Stop::Without
            } else {
                Stop::Folder
            })
    }

    fn handle(&self, s: Stop, cx: &App) -> FocusHandle {
        match s {
            Stop::Current => self.current.focus_handle(cx),
            Stop::New => self.new.focus_handle(cx),
            Stop::Again => self.again.focus_handle(cx),
            Stop::Folder => self.buttons[0].clone(),
            Stop::AsIs => self.buttons[1].clone(),
            Stop::OnePassphrase => self.buttons[2].clone(),
            Stop::Cancel => self.buttons[3].clone(),
            Stop::Without => self.buttons[4].clone(),
            Stop::Import => self.buttons[5].clone(),
        }
    }

    fn focused(&self, window: &Window, cx: &App) -> Option<Stop> {
        ALL_STOPS
            .into_iter()
            .find(|s| self.handle(*s, cx).is_focused(window))
    }

    fn step(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let stops = self.stops();
        let n = stops.len();
        let at = self
            .focused(window, cx)
            .and_then(|f| stops.iter().position(|s| *s == f));
        let to = match at {
            Some(i) => stops[if back { (i + n - 1) % n } else { (i + 1) % n }],
            None => self.first_stop(),
        };
        window.focus(&self.handle(to, cx), cx);
    }

    fn wipe(&self, cx: &mut Context<Self>) {
        for f in [&self.current, &self.new, &self.again] {
            f.update(cx, |t, cx| t.clear(cx));
        }
    }

    /// Cancel. While keys are being copied it stops after the current one and then ends the sheet.
    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.wipe(cx);
        if self.busy {
            self.stop.store(true, Ordering::Relaxed);
            cx.notify();
            return;
        }
        let copied = self.rows.iter().filter(|r| r.copied);
        let copied = copied.filter_map(Row::file).collect();
        cx.emit(KeysEvent::Cancelled { copied });
    }

    /// The sessions are imported with the keys that are there by now.
    fn finish(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.wipe(cx);
        let linked = self.rows.iter();
        let linked = linked
            .filter_map(|r| Some((r.name.clone(), r.file()?)))
            .collect();
        cx.emit(KeysEvent::Finished { linked });
    }

    fn set_as_is(&mut self, as_is: bool, cx: &mut Context<Self>) {
        self.as_is = as_is;
        self.error = None;
        if as_is {
            self.new.update(cx, |t, cx| t.clear(cx));
            self.again.update(cx, |t, cx| t.clear(cx));
        }
        cx.notify();
    }

    fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.looking || self.choosing {
            return;
        }
        self.choosing = true;
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr!("Xshell's key folder (UserKeys)").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let answer = rx.await;
            let _ = this.update_in(cx, |s, window, cx| {
                s.choosing = false;
                if let Ok(Ok(Some(paths))) = answer
                    && let Some(dir) = paths.into_iter().next()
                {
                    s.use_folder(dir, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn use_folder(&mut self, chosen: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // The data folder or SECSH is as good as UserKeys itself.
        let find = move || {
            let inside = ["SECSH/UserKeys", "UserKeys"].map(|sub| chosen.join(sub));
            Some(inside.into_iter().find(|d| d.is_dir()).unwrap_or(chosen))
        };
        self.look(find, window, cx);
    }

    fn refuse(&mut self, why: String, at: Stop, window: &mut Window, cx: &mut Context<Self>) {
        self.error = Some(why);
        window.focus(&self.handle(at, cx), cx);
        cx.notify();
    }

    /// Copies the keys on a background thread. The passphrase fields are wiped at once.
    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.looking || self.choosing || self.open().next().is_none() {
            return;
        }
        let new = if self.as_is {
            None
        } else {
            if let Err(why) = self.new.read(cx).check_again(self.again.read(cx)) {
                let why = match why {
                    crate::secure_input::Again::Empty => tr!(
                        "Type a new passphrase for the copied keys, or choose \u{201c}Copy as they are\u{201d}."
                    ),
                    crate::secure_input::Again::Mismatch => {
                        tr!("The two passphrases don't match. Type them again.")
                    }
                    other => problem_text(other),
                };
                self.new.update(cx, |t, cx| t.clear(cx));
                self.again.update(cx, |t, cx| t.clear(cx));
                return self.refuse(why.into(), Stop::New, window, cx);
            }
            if self.new.read(cx).char_count() < MIN_PASSPHRASE_CHARS {
                let why = tr!("Use at least {n} characters.", n = MIN_PASSPHRASE_CHARS);
                self.new.update(cx, |t, cx| t.clear(cx));
                self.again.update(cx, |t, cx| t.clear(cx));
                return self.refuse(why, Stop::New, window, cx);
            }
            Some(())
        };
        let needs_current = self.needs_current();
        if needs_current && let Some(why) = self.current.read(cx).input_problem() {
            return self.refuse(problem_text(why).into(), Stop::Current, window, cx);
        }
        let to_copy = self.to_copy(cx);
        if self.current.read(cx).is_empty() && to_copy.iter().all(|r| r.locked()) {
            let why = tr!("Type the passphrase, or import the sessions without these keys.");
            return self.refuse(why.into(), Stop::Current, window, cx);
        }
        let jobs: Vec<(String, PathBuf)> = to_copy
            .into_iter()
            .filter_map(|r| match &r.found {
                Found::Ready { path, .. } => Some((r.name.clone(), path.clone())),
                _ => None,
            })
            .collect();
        let take = |f: &Entity<SecureInput>, cx: &mut Context<Self>| -> Zeroizing<String> {
            f.update(cx, |t, cx| t.take_zeroizing(cx))
        };
        let new = new.map(|()| take(&self.new, cx));
        let current = Some(take(&self.current, cx)).filter(|p| needs_current && !p.is_empty());
        self.again.update(cx, |t, cx| t.clear(cx));
        let dest = self.dest.clone();
        self.busy = true;
        self.error = None;
        self.failed.clear();
        self.stop = Arc::default();
        let stop = self.stop.clone();
        let work = cx.background_spawn(async move {
            let one = |(name, path): (String, PathBuf)| {
                let r = nsssh::import(&path, &name, &dest, current.as_ref(), new.as_ref());
                (name, r)
            };
            let go_on = |_: &(String, PathBuf)| !stop.load(Ordering::Relaxed);
            jobs.into_iter()
                .take_while(go_on)
                .map(one)
                .collect::<Vec<_>>()
        });
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let results = work.await;
            let _ = this.update_in(cx, |s, window, cx| s.imported(results, window, cx));
        }));
        cx.notify();
    }

    fn imported(
        &mut self,
        results: Vec<(String, Result<Imported, String>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        // A key that turned up in `~/.ssh` meanwhile, without the passphrase it should have: shown before going on.
        let mut surprise = false;
        for (name, r) in results {
            let Some(row) = self.rows.iter_mut().find(|r| r.name == name) else {
                continue;
            };
            match r {
                Ok(Imported::Written { .. }) => row.copied = true,
                Ok(Imported::InPlace { file, encrypted }) => {
                    surprise |= !encrypted && (!self.as_is || row.locked());
                    row.found = Found::InPlace { file, encrypted };
                }
                Err(why) => self.failed.push(format!("{}: {why}", display_safe(&name))),
            }
        }
        if self.stop.load(Ordering::Relaxed) {
            return self.cancel(cx);
        }
        if self.failed.is_empty() && !surprise {
            return self.finish(cx);
        }
        self.focus_first(window, cx);
        cx.notify();
    }

    /// A held key is one press: the Enter that opened the sheet doesn't answer it. Before the buttons see the repeat:
    /// they would click when it is released. A space held in a passphrase field is text.
    fn on_repeat(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let in_field = matches!(
            self.focused(window, cx),
            Some(Stop::Current | Stop::New | Stop::Again)
        );
        let answers = match ev.keystroke.key.as_str() {
            "enter" | "escape" => true,
            "space" => !in_field,
            _ => false,
        };
        if ev.is_held && answers {
            cx.stop_propagation();
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let at = self.focused(window, cx);
        match (k.key.as_str(), at) {
            ("escape", _) => self.cancel(cx),
            ("tab", _) => self.step(k.modifiers.shift, window, cx),
            ("enter" | "space", Some(Stop::Cancel)) => self.cancel(cx),
            ("enter" | "space", Some(Stop::Without)) => self.finish(cx),
            // The button's own click, on release: answering the press too would open two dialogs.
            ("enter" | "space", Some(Stop::Folder)) => return,
            ("enter" | "space", Some(Stop::AsIs)) => self.set_as_is(true, cx),
            ("enter" | "space", Some(Stop::OnePassphrase)) => self.set_as_is(false, cx),
            ("space", Some(Stop::Import)) | ("enter", _) => self.import(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// What was found, as short lines: (text, whether it is a warning).
    fn lines(&self) -> Vec<(String, bool)> {
        if self.looking {
            return vec![(tr!("Looking for the keys\u{2026}").into(), false)];
        }
        let names = |f: &dyn Fn(&&Row) -> bool| -> Vec<&str> {
            self.rows
                .iter()
                .filter(f)
                .map(|r| r.name.as_str())
                .collect()
        };
        let mut out = Vec::new();
        let ready = names(&|r| r.copied || matches!(r.found, Found::Ready { .. }));
        // Where the keys to copy are; without any, where they were looked for first.
        let mut folders: Vec<String> = Vec::new();
        let from = self.rows.iter().filter_map(|r| match &r.found {
            Found::Ready { path, .. } => path.parent(),
            _ => None,
        });
        for d in from {
            let d = d.display().to_string();
            if !folders.contains(&d) {
                folders.push(d);
            }
        }
        if folders.is_empty() {
            folders.extend(self.dir.iter().map(|d| d.display().to_string()));
        }
        match folders.is_empty() {
            false if ready.is_empty() => out.push((
                tr!("No key to copy in {folder}.", folder = folders.join(", ")),
                false,
            )),
            false => out.push((
                trn!(
                    n = ready.len(),
                    one = "{n} key to copy found in {folder}: {names}.",
                    other = "{n} keys to copy found in {folder}: {names}.",
                    folder = folders.join(", "),
                    names = listed(ready.iter().copied())
                ),
                false,
            )),
            true if self.error.is_none() => out.push((
                tr!("Xshell's key folder was not found. Choose it: it is called UserKeys, in the SECSH folder of Xshell's data folder.").into(),
                true,
            )),
            true => {}
        }
        if !ready.is_empty() {
            out.push((
                tr!(
                    "They are copied to {folder} as OpenSSH keys. Nothing there is overwritten, and Xshell's own files stay as they are.",
                    folder = self.dest.display()
                ),
                false,
            ));
        }
        let renamed: Vec<String> = ready
            .iter()
            .filter(|n| nsssh::copy_name(n) != **n)
            .map(|n| format!("{n} \u{2192} {}", nsssh::copy_name(n)))
            .collect();
        if !renamed.is_empty() {
            out.push((
                tr!(
                    "Copied under another name, because SSH tools use keys called id\u{2026} for every server: {names}.",
                    names = listed(renamed.iter().map(String::as_str))
                ),
                false,
            ));
        }
        // By file name: the user looks for them in ~/.ssh.
        let files = |only_open: bool| -> Vec<&str> {
            let mut all = Vec::new();
            for r in &self.rows {
                if let Found::InPlace { file, encrypted } = &r.found
                    && !(only_open && *encrypted)
                {
                    all.push(file.as_str());
                }
            }
            all
        };
        let own: Vec<&str> = self
            .rows
            .iter()
            .filter(|r| !r.copied && matches!(r.found, Found::Ready { own: true, .. }))
            .map(|r| r.name.as_str())
            .collect();
        if !own.is_empty() {
            out.push((
                tr!(
                    "In {folder} there is already: {names}. The file doesn't say which key it is, so it may be the same one.",
                    folder = self.dest.display(),
                    names = listed(own.into_iter())
                ),
                true,
            ));
        }
        let there = files(false);
        if !there.is_empty() {
            out.push((
                trn!(
                    n = there.len(),
                    one = "{n} key is in {folder} already. It is used as it is: {names}.",
                    other = "{n} keys are in {folder} already. They are used as they are: {names}.",
                    folder = self.dest.display(),
                    names = listed(there.into_iter())
                ),
                false,
            ));
        }
        let open = files(true);
        if open.len() > 1 && open.len() == files(false).len() {
            out.push((
                tr!("None of these has a passphrase, which stays so.").into(),
                true,
            ));
        } else if !open.is_empty() {
            out.push((
                tr!(
                    "Of these, without a passphrase, which stays so: {names}.",
                    names = listed(open.into_iter())
                ),
                true,
            ));
        }
        let gone = names(&|r| !r.copied && r.found == Found::Missing);
        if !gone.is_empty() && self.dir.is_some() {
            out.push((
                trn!(
                    n = gone.len(),
                    one = "{n} key is not in that folder. Its sessions are imported without a key: {names}.",
                    other = "{n} keys are not in that folder. Their sessions are imported without a key: {names}.",
                    names = listed(gone.into_iter())
                ),
                true,
            ));
        }
        let broken: Vec<String> = self
            .rows
            .iter()
            .filter_map(|r| match &r.found {
                Found::Unusable(why) => Some(format!("{}: {why}", display_safe(&r.name))),
                _ => None,
            })
            .collect();
        let more = broken.len().saturating_sub(NAMES_SHOWN);
        out.extend(broken.into_iter().take(NAMES_SHOWN).map(|l| (l, true)));
        if more > 0 {
            out.push((
                trn!(
                    n = more,
                    one = "{n} more key can't be used.",
                    other = "{n} more keys can't be used."
                ),
                true,
            ));
        }
        out
    }
}

/// `entries` whose key is among `linked` (key name, file) point at its copy.
pub(crate) fn link(
    entries: &mut [myxterm_sessions::Entry],
    stored: &[(String, String)],
    linked: &[(String, String)],
) {
    let files: BTreeMap<&str, &str> = linked
        .iter()
        .map(|(key, file)| (key.as_str(), file.as_str()))
        .collect();
    let by_id: BTreeMap<&str, &str> = stored
        .iter()
        .filter_map(|(id, key)| Some((id.as_str(), *files.get(key.as_str())?)))
        .collect();
    for e in entries {
        if let Some(file) = by_id.get(e.id.as_str()) {
            e.identity_file = Some(format!("~/.ssh/{file}"));
        }
    }
}

impl Render for KeySheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = |s: String, col| {
            div()
                .text_size(px(size::UI_SECONDARY))
                .text_color(c(col))
                .child(s)
        };
        let field = |e: &Entity<SecureInput>| div().w(px(220.0)).child(e.clone());
        let any = self.open().next().is_some();
        let mut body = div().flex().flex_col().gap_2();
        for (l, warn) in self.lines() {
            let col = if warn {
                color::WARN
            } else {
                color::TEXT_SECONDARY
            };
            body = body.child(text(l, col));
        }
        body = body.child(
            div().flex().child(
                Workspace::button(
                    "keys-folder",
                    "folder",
                    if self.rows.iter().any(|r| r.found == Found::Missing) {
                        tr!(button, "Choose key folder\u{2026}")
                    } else {
                        tr!(button, "Use another key folder\u{2026}")
                    },
                    false,
                )
                .track_focus(&self.buttons[0])
                .on_click(cx.listener(|s, _, window, cx| s.choose_folder(window, cx))),
            ),
        );
        if self.needs_current() {
            body = body
                .child(text(
                    {
                        let locked: Vec<&str> = self
                            .open()
                            .filter(|r| r.locked())
                            .map(|r| r.name.as_str())
                            .collect();
                        let why = trn!(
                            n = locked.len(),
                            one = "{n} key is locked with a passphrase: {names}. Xshell has its own key format, and converting a locked key takes its passphrase.",
                            other = "{n} keys are locked with a passphrase: {names}. Xshell has its own key format, and converting a locked key takes its passphrase. Type one to convert the keys it opens.",
                            names = listed(locked.iter().copied())
                        );
                        // With no other key to import, going on without them is the other button.
                        if self.open().any(|r| !r.locked()) {
                            tr!(
                                "{why} Leave this empty to import without; importing again offers it once more.",
                                why = why
                            )
                        } else {
                            why
                        }
                    },
                    color::TEXT_SECONDARY,
                ))
                .child(field(&self.current));
        }
        if any {
            let choice = |id: &'static str, label: &'static str, on: bool, at: usize| {
                Workspace::button(id, if on { "check" } else { "" }, label, false)
                    .track_focus(&self.buttons[at])
                    .aria_selected(on)
            };
            body = body.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        choice("keys-as-is", tr!("Copy as they are"), self.as_is, 1)
                            .on_click(cx.listener(|s, _, _, cx| s.set_as_is(true, cx))),
                    )
                    .child(
                        choice(
                            "keys-one-pass",
                            tr!("Set one new passphrase for all"),
                            !self.as_is,
                            2,
                        )
                        .on_click(cx.listener(|s, _, _, cx| s.set_as_is(false, cx))),
                    ),
            );
            let bare = self.open().filter(|r| !r.locked()).count();
            body = if self.as_is {
                body.when(bare > 0, |d| {
                    d.child(text(
                        trn!(
                            n = bare,
                            one = "{n} key has no passphrase in Xshell, and neither will its copy: anyone who gets the file can sign in with it.",
                            other = "{n} keys have no passphrase in Xshell, and neither will their copies: anyone who gets the files can sign in with them."
                        ),
                        color::TEXT_SECONDARY,
                    ))
                })
            } else {
                body.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(field(&self.new))
                        .child(field(&self.again)),
                )
                .child(text(
                    tr!("Only the copies get it; Xshell and your servers need no change. Connecting then asks for it, unless an SSH agent holds the key.").into(),
                    color::TEXT_TERTIARY,
                ))
            };
        }
        if self.busy {
            let s = if self.stop.load(Ordering::Relaxed) {
                tr!("Stopping after this key\u{2026}")
            } else {
                tr!("Copying the keys\u{2026}")
            };
            body = body.child(
                div()
                    .id("keys-busy")
                    .role(gpui::Role::Status)
                    .aria_label(s)
                    .child(text(s.into(), color::TEXT_SECONDARY)),
            );
        }
        let mut problems: Vec<String> = self.error.iter().cloned().collect();
        problems.extend(self.failed.iter().take(NAMES_SHOWN).cloned());
        let more = self.failed.len().saturating_sub(NAMES_SHOWN);
        if more > 0 {
            problems.push(trn!(
                n = more,
                one = "{n} more key could not be copied.",
                other = "{n} more keys could not be copied."
            ));
        }
        if !problems.is_empty() {
            let mut list = div()
                .id("keys-error")
                .role(gpui::Role::Alert)
                .aria_label(problems.join(" "))
                .flex()
                .flex_col();
            for p in problems {
                list = list.child(text(p, color::WARN));
            }
            body = body.child(list);
        }
        let linked = self.rows.iter().any(Row::linked);
        let mut buttons = div()
            .flex()
            .flex_wrap()
            .justify_end()
            .gap_2()
            .child(
                Workspace::button(
                    "keys-cancel",
                    "",
                    tr!(button, ctx = "key import", "Cancel import"),
                    false,
                )
                .track_focus(&self.buttons[3])
                .on_click(cx.listener(|s, _, _, cx| s.cancel(cx))),
            )
            .child(
                Workspace::button(
                    "keys-without",
                    "",
                    if linked && any {
                        tr!(button, "Go on without the others")
                    } else if linked {
                        tr!(button, "Go on with these keys")
                    } else {
                        tr!(button, "Sessions without keys")
                    },
                    false,
                )
                .track_focus(&self.buttons[4])
                .on_click(cx.listener(|s, _, _, cx| s.finish(cx))),
            );
        if any {
            let n = self.to_copy(cx).len();
            buttons = buttons.child(
                Workspace::button_kind(
                    "keys-import",
                    "key",
                    trn!(
                        n = n,
                        one = "Import with {n} key",
                        other = "Import with {n} keys"
                    ),
                    crate::workspace::ButtonKind::Primary,
                )
                .track_focus(&self.buttons[5])
                .on_click(cx.listener(|s, _, window, cx| s.import(window, cx))),
            );
        }
        let title = tr!("SSH keys of the imported sessions");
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
                    .id("keys-sheet")
                    .track_focus(&self.focus)
                    .role(gpui::Role::Dialog)
                    .aria_label(title)
                    .capture_key_down(cx.listener(Self::on_repeat))
                    .on_key_down(cx.listener(Self::on_key))
                    .on_action(cx.listener(|s, _: &crate::FocusNextControl, window, cx| {
                        s.step(false, window, cx)
                    }))
                    .on_action(cx.listener(|s, _: &crate::FocusPrevControl, window, cx| {
                        s.step(true, window, cx)
                    }))
                    .w(px(560.0))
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
                    .child(buttons),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};
    use std::cell::RefCell;
    use std::rc::Rc;

    fn stored() -> Vec<(String, String)> {
        [("a", "lab"), ("b", "lab"), ("c", "id_old"), ("d", "gone")]
            .map(|(id, key)| (id.to_string(), key.to_string()))
            .to_vec()
    }

    fn ready(encrypted: bool) -> Found {
        Found::Ready {
            path: "/nowhere/k.pri".into(),
            encrypted,
            own: false,
        }
    }

    type Events = Rc<RefCell<Vec<KeysEvent>>>;

    /// A sheet whose folder holds `lab` and `id_old` as given, but not `gone`.
    fn sheet(
        lab: Found,
        id_old: Found,
        cx: &mut TestAppContext,
    ) -> (Entity<KeySheet>, Events, &mut VisualTestContext) {
        let (sheet, cx) = cx.add_window_view(|window, cx| {
            let nowhere = Path::new("/nowhere/Sessions");
            KeySheet::new(&stored(), nowhere, "/nowhere/ssh".into(), window, cx)
        });
        let events = Events::default();
        let seen = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&sheet, move |_, ev: &KeysEvent, _| {
                seen.borrow_mut().push(ev.clone())
            })
            .detach()
        });
        cx.run_until_parked();
        look(
            &sheet,
            "/nowhere/UserKeys",
            [Found::Missing, id_old, lab],
            cx,
        );
        (sheet, events, cx)
    }

    /// The background look-up found this, in the order of the names: gone, id_old, lab.
    fn look(sheet: &Entity<KeySheet>, dir: &str, found: [Found; 3], cx: &mut VisualTestContext) {
        let result = Some((dir.into(), Ok(found.to_vec())));
        sheet.update_in(cx, |s, window, cx| s.looked_up(result, window, cx));
        cx.run_until_parked();
    }

    fn imported(
        sheet: &Entity<KeySheet>,
        results: Vec<(&str, Result<Imported, String>)>,
        cx: &mut VisualTestContext,
    ) {
        let results = results.into_iter().map(|(n, r)| (n.to_string(), r));
        let results = results.collect();
        sheet.update_in(cx, |s, window, cx| {
            s.busy = true;
            s.imported(results, window, cx);
        });
        cx.run_until_parked();
    }

    fn type_into(sheet: &Entity<KeySheet>, stop: Stop, text: &str, cx: &mut VisualTestContext) {
        let field = sheet.read_with(cx, |s, _| match stop {
            Stop::Current => s.current.clone(),
            Stop::New => s.new.clone(),
            _ => s.again.clone(),
        });
        cx.update(|window, cx| window.focus(&field.focus_handle(cx), cx));
        cx.run_until_parked();
        field.update_in(cx, |f, window, cx| {
            gpui::EntityInputHandler::replace_text_in_range(f, None, text, window, cx)
        });
        cx.run_until_parked();
    }

    fn at(sheet: &Entity<KeySheet>, cx: &mut VisualTestContext) -> Option<Stop> {
        sheet.update_in(cx, |s, window, cx| s.focused(window, cx))
    }

    fn text(sheet: &Entity<KeySheet>, cx: &mut VisualTestContext) -> String {
        let lines = sheet.read_with(cx, |s, _| s.lines());
        let lines: Vec<String> = lines.into_iter().map(|(l, _)| l).collect();
        lines.join("\n")
    }

    const WRITTEN: Result<Imported, String> = Ok(Imported::Written { encrypted: true });

    #[test]
    fn keys_are_listed_once_with_their_sessions() {
        let r = rows(&stored());
        let got: Vec<(&str, usize)> = r.iter().map(|r| (r.name.as_str(), r.sessions)).collect();
        assert_eq!(got, [("gone", 1), ("id_old", 1), ("lab", 2)]);
        assert!(r.iter().all(|r| r.found == Found::Missing && !r.linked()));
    }

    #[test]
    fn only_sessions_whose_key_is_there_point_at_it() {
        let mut entries: Vec<_> = ["a", "b", "c", "x"]
            .map(|id| myxterm_sessions::Entry {
                id: id.into(),
                ..Default::default()
            })
            .into();
        let linked = [("lab", "lab"), ("id_old", "xshell-id_old")];
        let linked = linked.map(|(k, f)| (k.to_string(), f.to_string()));
        link(&mut entries, &stored(), &linked);
        let got: Vec<Option<&str>> = entries.iter().map(|e| e.identity_file.as_deref()).collect();
        let lab = Some("~/.ssh/lab");
        assert_eq!(got, [lab, lab, Some("~/.ssh/xshell-id_old"), None]);
        link(&mut entries[3..], &stored(), &[]);
        assert_eq!(entries[3].identity_file, None);
    }

    #[test]
    fn names_from_files_are_safe_and_few() {
        assert_eq!(listed(["a", "b\u{202e}"].into_iter()), "a, b\u{fffd}");
        let many: Vec<String> = (0..2000).map(|i| format!("key{i}")).collect();
        let line = listed(many.iter().map(String::as_str));
        assert!(line.len() < 100 && line.contains("1992"), "{line}");
    }

    #[gpui::test]
    fn keys_are_copied_as_they_are_unless_one_passphrase_is_wanted(cx: &mut TestAppContext) {
        let (sheet, events, cx) = sheet(ready(false), ready(false), cx);
        // Nothing to type: Enter copies.
        assert_eq!(at(&sheet, cx), Some(Stop::Import));
        sheet.read_with(cx, |s, _| assert!(!s.stops().contains(&Stop::New)));
        sheet.update(cx, |s, cx| s.set_as_is(false, cx));
        // Nothing typed, two different entries, too short: refused, nothing started, fields empty again.
        for (a, b) in [("", ""), ("abcdefg", "abcdefX"), ("abc", "abc")] {
            type_into(&sheet, Stop::New, a, cx);
            type_into(&sheet, Stop::Again, b, cx);
            cx.simulate_keystrokes("enter");
            sheet.read_with(cx, |s, cx| {
                assert!(s.error.is_some(), "{a:?} {b:?}");
                assert!(!s.busy, "{a:?} {b:?}");
                assert!(s.new.read(cx).is_empty() && s.again.read(cx).is_empty());
            });
            assert_eq!(at(&sheet, cx), Some(Stop::New));
        }
        // Back to the default: the fields are gone.
        sheet.update(cx, |s, cx| s.set_as_is(true, cx));
        sheet.read_with(cx, |s, _| {
            assert!(!s.stops().contains(&Stop::New));
            assert!(s.stops().contains(&Stop::Import));
        });
        assert!(events.borrow().is_empty());
    }

    #[gpui::test]
    fn a_protected_key_asks_for_its_passphrase_first(cx: &mut TestAppContext) {
        let (sheet, _, cx) = sheet(ready(false), ready(true), cx);
        assert_eq!(at(&sheet, cx), Some(Stop::Current));
        sheet.update(cx, |s, cx| s.set_as_is(false, cx));
        // Tab walks every stop once and stays inside the sheet.
        let stops = sheet.read_with(cx, |s, _| s.stops());
        assert_eq!(stops, ALL_STOPS);
        let mut seen = Vec::new();
        for _ in 0..stops.len() {
            seen.extend(at(&sheet, cx));
            cx.simulate_keystrokes("tab");
        }
        assert_eq!(seen.len(), ALL_STOPS.len());
        assert!(ALL_STOPS.iter().all(|s| seen.contains(s)), "{seen:?}");
        assert_eq!(at(&sheet, cx), Some(Stop::Current));
    }

    /// What is in `~/.ssh` already is said before a passphrase is typed that wouldn't reach it.
    #[gpui::test]
    fn keys_that_are_there_already_are_named_and_linked(cx: &mut TestAppContext) {
        let there = Found::InPlace {
            file: "lab".into(),
            encrypted: false,
        };
        let (sheet, events, cx) = sheet(there, ready(false), cx);
        let t = text(&sheet, cx);
        assert!(t.contains("already. It is used as it is: lab"), "{t}");
        assert!(
            t.contains("without a passphrase, which stays so: lab"),
            "{t}"
        );
        assert!(t.contains("id_old \u{2192} xshell-id_old"), "{t}");
        assert!(
            t.contains("not in that folder") && t.contains(": gone"),
            "{t}"
        );
        let open: usize = sheet.read_with(cx, |s, _| s.open().count());
        assert_eq!(open, 1, "only id_old is copied");
        imported(&sheet, vec![("id_old", WRITTEN)], cx);
        let linked = [("id_old", "xshell-id_old"), ("lab", "lab")];
        let linked = linked.map(|(k, f)| (k.to_string(), f.to_string())).to_vec();
        assert_eq!(*events.borrow(), [KeysEvent::Finished { linked }]);
    }

    #[gpui::test]
    fn escape_cancels_and_wipes(cx: &mut TestAppContext) {
        let (sheet, events, cx) = sheet(ready(false), ready(false), cx);
        sheet.update(cx, |s, cx| s.set_as_is(false, cx));
        type_into(&sheet, Stop::New, "typed", cx);
        cx.simulate_keystrokes("escape");
        let copied = Vec::new();
        assert_eq!(*events.borrow(), [KeysEvent::Cancelled { copied }]);
        assert!(cx.update(|_, cx| sheet.read(cx).new.read(cx).is_empty()));
    }

    #[gpui::test]
    fn a_failed_key_keeps_the_sheet_open_and_the_rest_counts(cx: &mut TestAppContext) {
        let (sheet, events, cx) = sheet(ready(false), ready(true), cx);
        let wrong = Err("the passphrase is wrong".to_string());
        imported(&sheet, vec![("lab", WRITTEN), ("id_old", wrong)], cx);
        sheet.read_with(cx, |s, _| {
            assert_eq!(s.failed, ["id_old: the passphrase is wrong"]);
            let left: Vec<&str> = s.open().map(|r| r.name.as_str()).collect();
            assert_eq!(left, ["id_old"], "only the failed key is tried again");
        });
        assert!(events.borrow().is_empty());
        // Cancelled now, the copied key is named; it is not deleted.
        sheet.update(cx, |s, cx| s.cancel(cx));
        let copied = vec!["lab".to_string()];
        assert_eq!(*events.borrow(), [KeysEvent::Cancelled { copied }]);
    }

    /// A key that has a passphrase in Xshell is in `~/.ssh` by now without one: the sheet stays and says so.
    #[gpui::test]
    fn a_copy_weaker_than_its_key_is_shown_first(cx: &mut TestAppContext) {
        let bare = |file: &str| {
            Ok(Imported::InPlace {
                file: file.into(),
                encrypted: false,
            })
        };
        let (sheet, events, cx) = sheet(ready(false), ready(true), cx);
        imported(&sheet, vec![("id_old", bare("id_old"))], cx);
        assert!(events.borrow().is_empty());
        assert!(text(&sheet, cx).contains("which stays so: id_old"));
        // One that has none in Xshell either is no news.
        imported(&sheet, vec![("lab", bare("lab"))], cx);
        let t = text(&sheet, cx);
        assert!(t.contains("None of these has a passphrase"), "{t}");
        assert!(t.contains("No key to copy in /nowhere/UserKeys."), "{t}");
        assert_eq!(events.borrow().len(), 1);
    }

    /// Nobody has to type a passphrase to get the other keys.
    #[gpui::test]
    fn locked_keys_can_be_left_out(cx: &mut TestAppContext) {
        let (sheet, events, cx) = sheet(ready(false), ready(true), cx);
        let names = |cx: &mut VisualTestContext| -> Vec<String> {
            sheet.read_with(cx, |s, cx| {
                s.to_copy(cx).iter().map(|r| r.name.clone()).collect()
            })
        };
        assert_eq!(names(cx), ["lab"]);
        type_into(&sheet, Stop::Current, "typed", cx);
        assert_eq!(names(cx), ["id_old", "lab"]);
        sheet.update(cx, |s, cx| s.current.update(cx, |t, cx| t.clear(cx)));
        // The button does what it says: only the key without a passphrase is tried (there is no file here).
        cx.executor().allow_parking();
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        sheet.read_with(cx, |s, _| {
            assert_eq!(s.failed.len(), 1, "{:?}", s.failed);
            assert!(s.failed[0].starts_with("lab: "), "{:?}", s.failed);
        });
        sheet.update(cx, |s, _| s.failed.clear());
        imported(&sheet, vec![("lab", WRITTEN)], cx);
        let linked = vec![("lab".to_string(), "lab".to_string())];
        assert_eq!(*events.borrow(), [KeysEvent::Finished { linked }]);
    }

    /// With locked keys only, an empty field is asked about, not taken as an answer.
    #[gpui::test]
    fn only_locked_keys_need_a_passphrase(cx: &mut TestAppContext) {
        let (sheet, events, cx) = sheet(ready(true), Found::Missing, cx);
        cx.simulate_keystrokes("enter");
        sheet.read_with(cx, |s, _| assert!(s.error.is_some() && !s.busy));
        assert_eq!(at(&sheet, cx), Some(Stop::Current));
        assert!(events.borrow().is_empty());
    }

    #[gpui::test]
    fn cancel_while_copying_stops_after_the_current_key(cx: &mut TestAppContext) {
        let (sheet, events, cx) = sheet(ready(false), ready(false), cx);
        sheet.update(cx, |s, cx| {
            s.busy = true;
            s.finish(cx);
            s.cancel(cx);
            assert!(s.stop.load(Ordering::Relaxed));
        });
        assert!(events.borrow().is_empty(), "a key is being written");
        imported(&sheet, vec![("lab", WRITTEN)], cx);
        let copied = vec!["lab".to_string()];
        assert_eq!(*events.borrow(), [KeysEvent::Cancelled { copied }]);
    }

    #[gpui::test]
    fn a_second_folder_adds_keys_and_takes_none_back(cx: &mut TestAppContext) {
        let (sheet, _, cx) = sheet(ready(false), Found::Missing, cx);
        look(
            &sheet,
            "/usb/UserKeys",
            [ready(false), ready(false), Found::Missing],
            cx,
        );
        assert_eq!(sheet.read_with(cx, |s, _| s.open().count()), 3);
        // A folder that can't be read says so and changes nothing.
        let result = Some(("/locked".into(), Err("Permission denied".to_string())));
        sheet.update_in(cx, |s, window, cx| s.looked_up(result, window, cx));
        sheet.read_with(cx, |s, _| {
            assert_eq!(s.open().count(), 3);
            assert!(s.error.as_deref().unwrap().contains("Permission denied"));
        });
    }

    #[gpui::test]
    fn work_in_the_background_never_takes_the_keyboard(cx: &mut TestAppContext) {
        let (sheet, _, cx) = sheet(ready(false), ready(true), cx);
        let elsewhere = cx.update(|window, cx| {
            let h = cx.focus_handle();
            window.focus(&h, cx);
            h
        });
        look(
            &sheet,
            "/usb/UserKeys",
            [ready(false), ready(true), ready(false)],
            cx,
        );
        imported(&sheet, vec![("lab", Err("no".into()))], cx);
        assert!(cx.update(|window, _| elsewhere.is_focused(window)));
    }

    /// Enter on the folder button is its own click; a held Enter or Esc is not a second press.
    #[gpui::test]
    fn one_press_is_one_answer(cx: &mut TestAppContext) {
        let (sheet, events, cx) = sheet(Found::Missing, Found::Missing, cx);
        assert_eq!(at(&sheet, cx), Some(Stop::Folder));
        let press = |key: &'static str, held: bool, cx: &mut VisualTestContext| {
            let ev = KeyDownEvent {
                keystroke: gpui::Keystroke::parse(key).unwrap(),
                is_held: held,
                prefer_character_input: false,
            };
            sheet.update_in(cx, |s, window, cx| s.on_key(&ev, window, cx));
        };
        press("enter", false, cx);
        assert!(
            !sheet.read_with(cx, |s, _| s.choosing),
            "left to the button"
        );
        press("escape", false, cx);
        assert_eq!(events.borrow().len(), 1);
    }
    /// A folder the user chooses corrects a key found elsewhere, but not one that is copied already.
    #[gpui::test]
    fn the_chosen_folder_wins(cx: &mut TestAppContext) {
        let (sheet, _, cx) = sheet(ready(false), ready(false), cx);
        let chosen = |own: bool| Found::Ready {
            path: "/usb/k.pri".into(),
            encrypted: true,
            own,
        };
        sheet.update(cx, |s, _| s.rows[2].copied = true);
        let there = [Found::Missing, chosen(true), chosen(false)];
        look(&sheet, "/usb/UserKeys", there, cx);
        sheet.read_with(cx, |s, _| {
            assert_eq!(s.rows[1].found, chosen(true));
            assert_eq!(
                s.rows[2].found,
                ready(false),
                "copied from the first folder"
            );
        });
        let t = text(&sheet, cx);
        assert!(
            t.contains("may be the same one") && t.contains("already: id_old"),
            "{t}"
        );
        // Only the folders keys come from are named, each once.
        assert!(t.contains("found in /usb, /nowhere: id_old, lab."), "{t}");
    }

    /// A folder read later never makes anything worse, and leaves the keyboard in the field being filled.
    #[gpui::test]
    fn a_second_folder_with_a_broken_file_changes_nothing(cx: &mut TestAppContext) {
        let (sheet, _, cx) = sheet(ready(false), Found::Missing, cx);
        sheet.update(cx, |s, cx| s.set_as_is(false, cx));
        type_into(&sheet, Stop::New, "half typed", cx);
        let broken = Found::Unusable("the key file is damaged".into());
        look(
            &sheet,
            "/usb/UserKeys",
            [Found::Missing, broken.clone(), broken],
            cx,
        );
        sheet.read_with(cx, |s, _| {
            assert_eq!(s.open().count(), 1, "lab is still there");
            assert_eq!(s.error, None, "the reasons are listed, not a missing key");
        });
        assert_eq!(at(&sheet, cx), Some(Stop::New));
        assert!(text(&sheet, cx).contains("id_old: the key file is damaged"));
    }

    /// Repeats of a held key reach neither the sheet nor its buttons.
    #[gpui::test]
    fn a_held_key_answers_nothing(cx: &mut TestAppContext) {
        let there = |file: &str| Found::InPlace {
            file: file.into(),
            encrypted: true,
        };
        let (sheet, events, cx) = sheet(there("lab"), there("id_old"), cx);
        assert_eq!(at(&sheet, cx), Some(Stop::Without), "nothing left to copy");
        for key in ["enter", "space", "escape"] {
            let keystroke = gpui::Keystroke::parse(key).unwrap();
            let down = KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: true,
                prefer_character_input: false,
            };
            let up = gpui::KeyUpEvent { keystroke };
            cx.update(|window, cx| {
                window.dispatch_event(gpui::PlatformInput::KeyDown(down), cx);
                window.dispatch_event(gpui::PlatformInput::KeyUp(up), cx);
            });
            cx.run_until_parked();
            assert!(events.borrow().is_empty(), "{key}");
        }
        cx.simulate_keystrokes("enter");
        let linked = [("id_old", "id_old"), ("lab", "lab")];
        let linked = linked.map(|(k, f)| (k.to_string(), f.to_string())).to_vec();
        assert_eq!(*events.borrow(), [KeysEvent::Finished { linked }]);
    }
}
