//! Import from MobaXterm / PuTTY / SecureCRT / Xshell (REG-025, MOBA-129): read and parse the chosen file or
//! folder, show what would be saved (counts, folders, what is skipped and why), and write only after Import (RC1 S12.01: the
//! import used to be saved as soon as the file was chosen, with the counts only in a toast afterwards). Passwords are
//! never read from the import file, except Xshell's, still encrypted, for the step that asks for its master password
//! ([`crate::import_passwords`]); imported log settings can't point outside the app's log folder.

use super::*;
use crate::import_keys::KeysEvent;
use crate::import_passwords::{Login, PasswordSheet, PasswordsEvent, Stored};
use myxterm_l10n::{tr, trn};
use myxterm_sessions::mobaxterm::Skipped;
use myxterm_sessions::xshell::Beside;
use myxterm_sessions::xshell_passwords::Sealed;
use myxterm_ssh::keys::display_safe;
use std::collections::{HashMap, HashSet};

/// A parsed import waiting for Import / Cancel. Nothing of it is saved until then.
#[derive(Clone)]
pub(super) struct PendingImport {
    pub source: ImportSource,
    pub entries: Vec<Entry>,
    pub skipped: Vec<Skipped>,
    pub unsupported: Vec<String>,
    /// Settings that come along and act on connect (agent forwarding, port forwards): named before anything is saved.
    pub carried: Vec<String>,
    pub passwords: usize,
    /// (entry id, key name): sessions whose SSH key is still in the other program's key store (Xshell).
    pub stored_keys: Vec<(String, String)>,
    /// How many of them belong to sessions that are saved already, without a key.
    pub late_keys: usize,
    /// (entry id, password): what the source saved, still encrypted, for sessions that will have no credential
    /// (Xshell).
    pub sealed: Vec<(String, Sealed)>,
    /// New sessions with the folder and name of a saved one, but another server (Xshell).
    pub beside: Vec<Beside>,
    /// Sessions that are saved with another user name than in the import (Xshell).
    pub other_user: usize,
    /// The folder the sessions were read from, if it isn't the one that was chosen.
    pub read_from: Option<std::path::PathBuf>,
    /// The file or folder the sessions came from.
    pub chosen: std::path::PathBuf,
}

/// Skipped entries the program could have imported, had they been usable: what is wrong is said, not "not yet".
fn unusable(s: &Skipped) -> bool {
    matches!(
        s.kind.as_str(),
        "SSH" | "RDP" | "VNC" | "malformed" | "limit"
    )
}

/// So many sessions that come in beside a saved one are named in the question.
const BESIDE_SHOWN: usize = 3;

/// Unusable sessions named in the question before "and N more".
const UNUSABLE_SHOWN: usize = 5;

/// "2 can't be imported: DC/web (host is empty); …"; nothing if there is no such session.
fn unusable_line(skipped: &[Skipped]) -> Option<String> {
    let broken: Vec<&Skipped> = skipped.iter().filter(|s| unusable(s)).collect();
    let shown: Vec<String> = broken
        .iter()
        .take(UNUSABLE_SHOWN)
        .map(|s| format!("{} ({})", display_safe(&s.name), display_safe(&s.reason)))
        .collect();
    let shown = shown.join("; ");
    let more = broken.len().saturating_sub(UNUSABLE_SHOWN);
    let list = if more > 0 {
        tr!("{shown}; and {more} more", shown = shown, more = more)
    } else {
        shown
    };
    (!broken.is_empty()).then(|| {
        trn!(
            n = broken.len(),
            one = "{n} can't be imported: {list}.",
            other = "{n} can't be imported: {list}.",
            list = list
        )
    })
}

/// Which folder was read, if it isn't the one that was chosen.
fn read_from_line(p: &PendingImport) -> Option<String> {
    let folder = p.read_from.as_ref()?.display().to_string();
    Some(tr!("Read from {folder}.", folder = display_safe(&folder)))
}

fn other_user_line(p: &PendingImport) -> String {
    trn!(
        n = p.other_user,
        one = "The user name of {n} saved session differs from the import. It stays as it is.",
        other =
            "The user names of {n} saved sessions differ from the import. They stay as they are."
    )
}

/// What becomes of the passwords the source saved.
fn passwords_line(p: &PendingImport) -> Option<String> {
    let xshell = matches!(p.source, ImportSource::Xshell);
    if !p.sealed.is_empty() {
        Some(trn!(
            n = p.sealed.len(),
            one = "{n} session has a saved password: the last step can bring it along, with {source}'s master password.",
            other = "{n} sessions have a saved password: the last step can bring them along, with {source}'s master password.",
            source = p.source.name()
        ))
    } else if p.passwords > 0 {
        Some(trn!(
            n = p.passwords,
            one = "{n} saved password in the file was not read: add them as credentials.",
            other = "{n} saved passwords in the file were not read: add them as credentials."
        ))
    } else if xshell {
        None
    } else {
        Some(tr!("Passwords are never imported.").to_string())
    }
}

fn late_keys_line(p: &PendingImport) -> String {
    trn!(
        n = p.late_keys,
        one = "{n} saved session has no key yet: the next step can add it. It is tried before a saved password.",
        other = "{n} saved sessions have no key yet: the next step can add them. They are tried before a saved password."
    )
}

/// The summary's lines, before anything is saved. `preview`: what the store would do with the entries.
pub(super) fn summary_lines(
    p: &PendingImport,
    preview: &myxterm_sessions::ImportPreview,
) -> Vec<String> {
    let n = preview.counts.added;
    // Only keys to add: what the sessions bring along, lose or skip was said when they were imported.
    if n == 0 && p.late_keys > 0 {
        let mut lines = vec![late_keys_line(p)];
        lines.extend(read_from_line(p));
        if p.other_user > 0 {
            lines.push(other_user_line(p));
        }
        lines.extend(unusable_line(&p.skipped));
        if p.sealed.is_empty() {
            lines.push(tr!("Nothing else about your saved sessions changes.").into());
        } else {
            lines.extend(passwords_line(p));
        }
        return lines;
    }
    let mut lines = Vec::new();
    let folders = &preview.folders;
    let sessions = trn!(
        ctx = "import summary",
        n = n,
        one = "{n} new session",
        other = "{n} new sessions"
    );
    let first = if folders.is_empty() {
        tr!("{sessions}, at the top level.", sessions = sessions)
    } else {
        let names: Vec<String> = folders.iter().take(3).map(|f| f.join(" / ")).collect();
        let more = folders.len().saturating_sub(3);
        let names = names.join(", ");
        let names = if more > 0 {
            tr!("{names} and {more} more", names = names, more = more)
        } else {
            names
        };
        let place = trn!(
            n = folders.len(),
            one = "in {n} folder: {names}.",
            other = "in {n} folders: {names}.",
            names = names
        );
        tr!(
            ctx = "import summary",
            "{sessions} {place}",
            sessions = sessions,
            place = place
        )
    };
    lines.push(first);
    lines.extend(read_from_line(p));
    if !p.carried.is_empty() {
        lines.push(tr!(
            "Comes along, check that you want it: {list}.",
            list = p.carried.join("; ")
        ));
    }
    if !p.beside.is_empty() {
        let list = p.beside.iter().take(BESIDE_SHOWN).map(|b| {
            tr!(
                "{name} (saved: {saved}, in the import: {imported})",
                name = display_safe(&b.name),
                saved = display_safe(&b.saved),
                imported = display_safe(&b.imported)
            )
        });
        let shown = list.collect::<Vec<_>>().join("; ");
        let more = p.beside.len().saturating_sub(BESIDE_SHOWN);
        let list = if more > 0 {
            tr!("{shown}; and {more} more", shown = shown, more = more)
        } else {
            shown
        };
        lines.push(trn!(
            n = p.beside.len(),
            one = "{n} of them has the folder and name of a saved session, but another server, and comes in beside it: {list}.",
            other = "{n} of them have the folder and name of a saved session, but another server, and come in beside it: {list}.",
            list = list
        ));
    }
    if p.other_user > 0 {
        lines.push(other_user_line(p));
    }
    // Those that can get a key have a line of their own.
    let dup = preview.counts.duplicates.saturating_sub(p.late_keys);
    if dup > 0 {
        lines.push(trn!(
            n = dup,
            one = "{n} already saved: left as it is.",
            other = "{n} already saved: left as they are."
        ));
    }
    lines.extend(unusable_line(&p.skipped));
    let other: Vec<&Skipped> = p.skipped.iter().filter(|s| !unusable(s)).collect();
    if !other.is_empty() {
        // "2 Serial, 1 Telnet, 1 malformed", most first, then by name.
        let mut kinds: std::collections::BTreeMap<&str, usize> = Default::default();
        for s in &other {
            *kinds.entry(s.kind.as_str()).or_default() += 1;
        }
        let mut kinds: Vec<(&str, usize)> = kinds.into_iter().collect();
        kinds.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        let list: Vec<String> = kinds.iter().map(|(k, c)| format!("{c} {k}")).collect();
        lines.push(trn!(
            n = other.len(),
            one = "{n} skipped ({kinds}): these session types aren't imported yet.",
            other = "{n} skipped ({kinds}): these session types aren't imported yet.",
            kinds = list.join(", ")
        ));
    }
    if p.late_keys > 0 {
        lines.push(late_keys_line(p));
    }
    if p.stored_keys.len() > p.late_keys {
        lines.push(trn!(
            n = p.stored_keys.len() - p.late_keys,
            one = "{n} session uses an SSH key from {source}: the next step can copy it.",
            other = "{n} sessions use SSH keys from {source}: the next step can copy them.",
            source = p.source.name()
        ));
    }
    if !p.unsupported.is_empty() {
        // Xshell's list is short and says what a session loses: all of it.
        let most = match p.source {
            ImportSource::Xshell => usize::MAX,
            _ => 3,
        };
        let all = &p.unsupported;
        let more = all.len().saturating_sub(most);
        let shown = &all[..all.len() - more];
        let shown = shown.join("; ");
        let list = if more > 0 {
            tr!("{shown}; and {more} more", shown = shown, more = more)
        } else {
            shown
        };
        lines.push(tr!("Not applied: {list}.", list = list));
    }
    let logs = preview.counts.log_reset;
    if logs > 0 {
        lines.push(trn!(
            n = logs,
            one = "{n} log setting pointed outside the app's log folder: reset to it.",
            other = "{n} log settings pointed outside the app's log folder: reset to it."
        ));
    }
    lines.extend(passwords_line(p));
    lines
}

impl Workspace {
    pub(super) fn import_mobaxterm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.import_sessions(ImportSource::MobaXterm, window, cx)
    }

    /// File > Import: MobaXterm (.mxtsessions / MobaXterm.ini), PuTTY (registry export .reg, or the ~/.putty
    /// sessions folder), SecureCRT (XML export, or its Config folder), Xshell (its Sessions folder).
    /// Parsed, then summarised.
    pub(super) fn import_sessions(
        &mut self,
        source: ImportSource,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        if self.keys_sheet_waits(cx) {
            return;
        }
        let (files, directories, prompt) = match source {
            ImportSource::MobaXterm => (true, false, tr!("Import MobaXterm sessions")),
            ImportSource::Putty => (
                true,
                true,
                tr!("Import PuTTY sessions (.reg or sessions folder)"),
            ),
            ImportSource::SecureCrt => (
                true,
                true,
                tr!("Import SecureCRT sessions (XML or Config folder)"),
            ),
            ImportSource::Xshell => (false, true, tr!("Import Xshell sessions (Sessions folder)")),
        };
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files,
            directories,
            multiple: false,
            prompt: Some(gpui::SharedString::new_static(prompt)),
        });
        // The import's question is the main window's (issue #342, Fable M-5: not tied to the window that asked).
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            use myxterm_sessions::{mobaxterm, putty, securecrt, xshell};
            // Many small files, often in a cloud folder that downloads them on reading: never on the UI thread.
            let from_xshell = match source {
                ImportSource::Xshell => {
                    let dir = path.clone();
                    let work = cx.background_spawn(async move {
                        // The keys are looked for from where the sessions really are.
                        let root = xshell::sessions_root(&dir);
                        (
                            root.unwrap_or_else(|_| dir.clone()),
                            xshell::parse_dir(&dir),
                        )
                    });
                    Some(work.await)
                }
                _ => None,
            };
            let parsed: Result<PendingImport, String> = match source {
                ImportSource::MobaXterm => std::fs::read(&path)
                    .map_err(|e| tr!("Couldn't read {path}: {e}", path = path.display(), e = e))
                    .map(|bytes| {
                        let p = mobaxterm::parse(&mobaxterm::decode_bytes(&bytes));
                        PendingImport {
                            source,
                            entries: p.entries,
                            skipped: p.skipped,
                            unsupported: p.unsupported_fields,
                            carried: Vec::new(),
                            passwords: 0,
                            stored_keys: Vec::new(),
                            late_keys: 0,
                            sealed: Vec::new(),
                            beside: Vec::new(),
                            other_user: 0,
                            read_from: None,
                            chosen: path.clone(),
                        }
                    }),
                ImportSource::Putty | ImportSource::SecureCrt | ImportSource::Xshell => {
                    let mut chosen = path.clone();
                    let result = if let Some((root, done)) = from_xshell {
                        chosen = root;
                        done
                    } else if path.is_dir() {
                        match source {
                            ImportSource::Putty => putty::parse_unix_dir(&path),
                            _ => securecrt::parse_ini_dir(&path),
                        }
                    } else {
                        match std::fs::read(&path) {
                            Err(e) => {
                                let _ = this.update(cx, |ws, cx| {
                                    ws.banner = Some(tr!(
                                        "Couldn't read {path}: {e}",
                                        path = path.display(),
                                        e = e
                                    ));
                                    cx.notify();
                                });
                                return;
                            }
                            Ok(bytes) => match source {
                                ImportSource::Putty => putty::parse_reg(&bytes),
                                _ => securecrt::parse_xml(&bytes),
                            },
                        }
                    };
                    result
                        .map(|p| PendingImport {
                            source,
                            entries: p.entries,
                            skipped: p.skipped,
                            unsupported: match source {
                                // Its passwords have a step, or a line, of their own.
                                ImportSource::Xshell => p
                                    .unsupported_fields
                                    .into_iter()
                                    .filter(|l| !l.starts_with("saved passwords")) // l10n: not-ui crate text
                                    .collect(),
                                _ => p.unsupported_fields,
                            },
                            carried: p.carried,
                            // Those with a step of their own aren't counted.
                            passwords: p.saved_passwords.saturating_sub(p.sealed.len()),
                            stored_keys: p.stored_keys,
                            late_keys: 0,
                            sealed: p.sealed,
                            beside: Vec::new(),
                            other_user: 0,
                            read_from: (chosen != path).then(|| chosen.clone()),
                            chosen,
                        })
                        .map_err(|e| {
                            tr!("Couldn't import {path}: {e}", path = path.display(), e = e)
                        })
                }
            };
            let _ = this.update(cx, |ws, cx| {
                ws.in_main(cx, move |ws, window, cx| match parsed {
                    Ok(p) => ws.ask_import(p, window, cx),
                    Err(e) => {
                        ws.banner = Some(e);
                        cx.notify();
                    }
                })
            });
        })
        .detach();
    }

    /// Shows what the import would save, with Import / Cancel (Cancel has the keyboard). Nothing new to save: says
    /// so and asks nothing.
    fn ask_import(&mut self, mut p: PendingImport, window: &mut Window, cx: &mut Context<Self>) {
        if self.keys_sheet_waits(cx) {
            return;
        }
        let Some(store) = self.store.as_ref() else {
            self.banner = Some(tr!("Saved sessions are unavailable.").into());
            cx.notify();
            return;
        };
        if let ImportSource::Xshell = p.source {
            p.beside = myxterm_sessions::xshell::tell_apart(
                store.entries(),
                &mut p.entries,
                p.stored_keys
                    .iter_mut()
                    .map(|(id, _)| id)
                    .chain(p.sealed.iter_mut().map(|(id, _)| id)),
            );
        }
        let preview = store.import_preview(&p.entries);
        let n = preview.counts.added;
        let saved: HashMap<&str, &Entry> =
            store.entries().iter().map(|e| (e.id.as_str(), e)).collect();
        // Keys only for sessions that will use them: new ones, and saved ones that can use one and still sign in as the
        // user the key is for.
        let users: HashMap<&str, &Option<String>> =
            p.entries.iter().map(|e| (e.id.as_str(), &e.user)).collect();
        // A session with a credential gets a key only if Xshell had both, too: the key is tried first there as well as
        // here. The question says so.
        let with_password: HashSet<String> = p.sealed.iter().map(|(id, _)| id.clone()).collect();
        let takes_key = |old: &Entry| {
            old.identity_file.is_none()
                && (old.credential.is_none() || with_password.contains(&old.id))
        };
        let mut not_theirs = HashSet::new();
        p.stored_keys.retain(|(id, _)| {
            let Some(old) = saved.get(id.as_str()) else {
                return true;
            };
            let same_user = users.get(id.as_str()).is_some_and(|u| **u == old.user);
            if takes_key(old) && !same_user {
                not_theirs.insert(id.clone());
            }
            takes_key(old) && same_user
        });
        // Passwords the same way: for new sessions, and saved ones of the same user that have none.
        p.sealed.retain(|(id, _)| {
            let Some(old) = saved.get(id.as_str()) else {
                return true;
            };
            let same_user = users.get(id.as_str()).is_some_and(|u| **u == old.user);
            if old.credential.is_none() && !same_user {
                not_theirs.insert(id.clone());
            }
            old.credential.is_none() && same_user
        });
        // A name on one side only is worth a word when it costs the session its key or password.
        let renamed = |e: &&Entry| {
            let Some(old) = saved.get(e.id.as_str()) else {
                return false;
            };
            let both = old.user.is_some() && e.user.is_some();
            old.user != e.user && (both || not_theirs.contains(&e.id))
        };
        p.other_user = match p.source {
            ImportSource::Xshell => p.entries.iter().filter(renamed).count(),
            _ => 0,
        };
        let is_saved = |(id, _): &&(String, String)| saved.contains_key(id.as_str());
        p.late_keys = p.stored_keys.iter().filter(is_saved).count();
        // A store that can't be written would leave them in the keychain for nothing.
        if n == 0 && p.late_keys == 0 && !p.sealed.is_empty() && self.can_save() {
            // Only passwords to add: their step says so itself, and what else there is to say.
            let mut notes: Vec<String> = read_from_line(&p).into_iter().collect();
            if p.other_user > 0 {
                notes.push(other_user_line(&p));
            }
            notes.extend(unusable_line(&p.skipped));
            let logins = logins(&p);
            return self.ask_passwords(logins, notes, true, window, cx);
        }
        if n == 0 && p.late_keys == 0 {
            let m = tr!(
                "{source} import: nothing new to save ({dup} already saved, {skipped} skipped).",
                source = p.source.name(),
                dup = preview.counts.duplicates,
                skipped = p.skipped.len()
            );
            let m = match read_from_line(&p) {
                Some(line) => format!("{m} {line}"),
                None => m,
            };
            let m = if p.other_user > 0 {
                format!("{m} {}", other_user_line(&p))
            } else {
                m
            };
            let m = if p.passwords > 0 && !matches!(p.source, ImportSource::Xshell) {
                tr!(
                    ctx = "import summary",
                    "{summary} Passwords are never imported.",
                    summary = m
                )
            } else {
                m
            };
            self.info = Some(m);
            // What couldn't be imported stays on screen until it is dismissed.
            self.banner = unusable_line(&p.skipped).or(self.banner.take());
            cx.notify();
            return;
        }
        self.ask(
            sidebar_tree::Confirm {
                title: if n == 0 {
                    trn!(
                        n = p.late_keys,
                        one = "Add the SSH key of {n} saved session?",
                        other = "Add the SSH keys of {n} saved sessions?"
                    )
                } else {
                    trn!(
                        n = n,
                        one = "Import {n} session from {source}?",
                        other = "Import {n} sessions from {source}?",
                        source = p.source.name()
                    )
                },
                lines: summary_lines(&p, &preview),
                prod: 0,
                button: if n == 0 {
                    tr!(button, "Choose keys\u{2026}").into()
                } else {
                    tr!(button, "Import {n}", n = n)
                },
                alt: None,
                action: sidebar_tree::ConfirmAction::Import(Box::new(p)),
                at: sidebar_tree::Stop::Cancel,
            },
            window,
            cx,
        );
    }

    /// Whether an import is at its key or password step. It gets the keyboard back: a second import would replace it, or leave it
    /// open while the keys typed for it go elsewhere.
    fn keys_sheet_waits(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(sheet) = self.passwords_sheet.clone() {
            if sheet.read(cx).hidden() {
                self.info =
                    Some(tr!("The passwords of the last import are still being stored.").into());
                cx.notify();
                return true;
            }
            self.in_main(cx, move |_, window, cx| {
                sheet.update(cx, |s, cx| s.take_focus(window, cx));
            });
            return true;
        }
        let Some((sheet, _)) = &self.keys_sheet else {
            return false;
        };
        let sheet = sheet.clone();
        self.in_main(cx, move |_, window, cx| {
            sheet.update(cx, |s, cx| s.take_focus(window, cx));
        });
        true
    }

    /// Import pressed: sessions that use keys of the other program first go through the key step, which can still
    /// cancel everything. Nothing is saved before it ends.
    pub(super) fn import_confirmed(
        &mut self,
        p: PendingImport,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A store that can't be written says so right away, before a key is copied for nothing.
        let writable = self.can_save();
        let dest = myxterm_ssh::default_ssh_dir().filter(|_| writable && !p.stored_keys.is_empty());
        let Some(dest) = dest else {
            return self.finish_import(p, true, window, cx);
        };
        let sheet = cx.new(|cx| {
            crate::import_keys::KeySheet::new(&p.stored_keys, &p.chosen, dest, window, cx)
        });
        let sub = self.hub_subscribe(
            &sheet,
            cx,
            |ws, sheet, ev: &KeysEvent, window, cx| {
                let Some((_, mut p)) = ws.keys_sheet.take() else {
                    return;
                };
                // The end of a background copy leaves the keyboard alone if the user is elsewhere by then.
                let focused = sheet.read(cx).has_focus(window, cx);
                if focused {
                    ws.refocus_active(window, cx);
                }
                match ev {
                    KeysEvent::Finished { linked } => {
                        crate::import_keys::link(&mut p.entries, &p.stored_keys, linked);
                        ws.finish_import(p, focused, window, cx);
                    }
                    KeysEvent::Cancelled { copied } if !copied.is_empty() => {
                        ws.info = Some(tr!(
                            "Import cancelled, no session was saved. Keys copied before that stay in ~/.ssh: {names}.",
                            names = crate::import_keys::listed(copied.iter().map(String::as_str))
                        ));
                    }
                    KeysEvent::Cancelled { .. } => {}
                }
                cx.notify();
            },
        );
        self._subs.push(sub);
        self.keys_sheet = Some((sheet, p));
        cx.notify();
    }

    fn can_save(&self) -> bool {
        let store = self.store.as_ref();
        store.is_some_and(|s| s.locked().is_none() && !s.read_only())
    }

    /// Import pressed, and the key step done if there is one: one write, then the counts as a toast (or the error as a
    /// banner). `focused`: the keyboard is the import's.
    pub(super) fn finish_import(
        &mut self,
        p: PendingImport,
        focused: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let logins = logins(&p);
        let last_line = passwords_line(&p).filter(|_| logins.is_empty());
        let PendingImport {
            source,
            entries,
            skipped,
            unsupported,
            stored_keys,
            passwords,
            ..
        } = p;
        // Saved sessions without a key get theirs too; new ones have it in their entry.
        let uses_key: HashSet<&str> = stored_keys.iter().map(|(id, _)| id.as_str()).collect();
        let late: Vec<(String, String)> = entries
            .iter()
            .filter(|e| uses_key.contains(e.id.as_str()))
            .filter_map(|e| Some((e.id.clone(), e.identity_file.clone()?)))
            .collect();
        let known: HashSet<String> = match &self.store {
            Some(s) if !late.is_empty() => s.entries().iter().map(|e| e.id.clone()).collect(),
            _ => HashSet::new(),
        };
        let new_with_key = late.iter().filter(|(id, _)| !known.contains(id)).count();
        let broken = unusable_line(&skipped);
        let skipped = skipped.iter().filter(|s| !unusable(s)).count();
        let unsupported = unsupported.len();
        let saved = self.store.as_mut().map(|s| {
            let (added, dup) = s.import(entries)?;
            // The sessions are saved by now: a second write that fails is about the keys only.
            let linked = s.set_missing_keys(&late);
            Ok::<_, myxterm_sessions::Error>((added, dup, linked))
        });
        let (message, warning) = match saved {
            Some(Ok((added, dup, linked))) => {
                let added_text = trn!(
                    ctx = "import result",
                    n = added,
                    one = "{n} session added",
                    other = "{n} sessions added"
                );
                let unsupported_text = trn!(
                    ctx = "import result",
                    n = unsupported,
                    one = "{n} unsupported setting not applied",
                    other = "{n} unsupported settings not applied"
                );
                let counts = tr!(
                    "{source} import: {sessions}, {dup} already present, {skipped} skipped (session types not imported yet), {unsupported}.",
                    source = source.name(),
                    sessions = added_text,
                    dup = dup,
                    skipped = skipped,
                    unsupported = unsupported_text
                );
                // The password step, if there is one, says what becomes of them.
                let tail = match last_line {
                    Some(_) if passwords > 0 => trn!(
                        n = passwords,
                        one = "{n} saved password(s) were not imported: add them as credentials.",
                        other = "{n} saved password(s) were not imported: add them as credentials."
                    ),
                    line => line.unwrap_or_default(),
                };
                let failed = linked.is_err();
                let tail = match linked {
                    _ if stored_keys.is_empty() => tail,
                    Ok(linked) => {
                        let keys = trn!(
                            n = new_with_key + linked,
                            one = "{n} session uses a key in ~/.ssh.",
                            other = "{n} sessions use keys in ~/.ssh."
                        );
                        format!("{keys} {tail}")
                    }
                    Err(e) => {
                        let why = tr!(
                            "The sessions saved before did not get their keys: {e}.",
                            e = e
                        );
                        format!("{why} {tail}")
                    }
                };
                let text = tr!(
                    ctx = "import result",
                    "{counts} {tail}",
                    counts = counts,
                    tail = tail
                );
                let logins: Vec<Login> = self.still_same(&logins).cloned().collect();
                if !logins.is_empty() {
                    self.ask_passwords(logins, Vec::new(), focused, window, cx);
                }
                (text.trim_end().to_string(), failed)
            }
            Some(Err(e)) => (tr!("Couldn't save imported sessions: {e}", e = e), true),
            None => (tr!("Saved sessions are unavailable.").to_string(), true),
        };
        if warning {
            self.banner = Some(message);
        } else {
            self.info = Some(message);
            // One line, until it is dismissed: which sessions could not be imported, and why.
            self.banner = broken.or(self.banner.take());
        }
        cx.notify();
    }

    /// Those of `logins` whose session is saved as the import has it, and has no credential.
    fn still_same<'a>(&self, logins: &'a [Login]) -> impl Iterator<Item = &'a Login> {
        let entries = self.store.as_ref().map(|s| s.entries()).unwrap_or_default();
        let saved: HashMap<&str, &Entry> = entries.iter().map(|e| (e.id.as_str(), e)).collect();
        logins
            .iter()
            .filter(move |l| saved.get(l.id()).is_some_and(|e| l.fits(e)))
    }

    /// The last step: the passwords of sessions that are saved by now.
    fn ask_passwords(
        &mut self,
        logins: Vec<Login>,
        notes: Vec<String>,
        focused: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sheet = cx.new(|cx| PasswordSheet::new(logins, notes, focused, window, cx));
        let sub = self.hub_subscribe(
            &sheet,
            cx,
            |ws, sheet, ev: &PasswordsEvent, window, cx| {
                if let PasswordsEvent::Stored(done) = ev {
                    let logins = sheet.read(cx).logins().to_vec();
                    let (text, complete) = ws.link_passwords(done, &logins, cx);
                    if !sheet.read(cx).hidden() {
                        return sheet.update(cx, |s, cx| s.finish(text, window, cx));
                    }
                    // Nobody is looking at it: what is missing stays on screen until it is dismissed.
                    ws.passwords_sheet = None;
                    if complete {
                        ws.info = Some(text);
                    } else {
                        ws.banner = Some(text);
                    }
                    return cx.notify();
                }
                if sheet.read(cx).has_focus(window, cx) {
                    ws.refocus_active(window, cx);
                }
                match ev {
                    PasswordsEvent::Hidden => return cx.notify(),
                    PasswordsEvent::Failed(why) => ws.banner = Some(why.clone()),
                    PasswordsEvent::Skipped { n } => {
                        ws.info = Some(trn!(
                            n = *n,
                            one = "{n} password was not imported. Import the same folder again to add it.",
                            other = "{n} passwords were not imported. Import the same folder again to add them."
                        ));
                    }
                    PasswordsEvent::Stored(_) | PasswordsEvent::Closed => {}
                }
                ws.passwords_sheet = None;
                cx.notify();
            },
        );
        self._subs.push(sub);
        self.passwords_sheet = Some(sheet);
        cx.notify();
    }

    /// The passwords are in the secret store: their sessions use them from now on. Returns what happened, and whether
    /// every session has its password.
    fn link_passwords(
        &mut self,
        done: &Stored,
        logins: &[Login],
        cx: &mut Context<Self>,
    ) -> (String, bool) {
        let link = |ws: &mut Self| {
            // As the sessions are now: another MyXterm, or the user, may have changed them meanwhile.
            let theirs: HashSet<&str> = ws.still_same(logins).map(Login::id).collect();
            let links = done.links.iter();
            let links: Vec<(String, String)> = links
                .filter(|(id, _)| theirs.contains(id.as_str()))
                .cloned()
                .collect();
            let saved = match ws.store.as_mut() {
                Some(s) => s.set_missing_credentials(&links).map_err(|e| e.to_string()),
                None => Err(tr!("saved sessions are unavailable").to_string()),
            };
            saved.map(|_| links)
        };
        // A file that another MyXterm changed refuses the first time; by then its changes are known here.
        let linked = link(self).or_else(|_| link(self));
        crate::import_passwords::forget(unused(done, &self.credential_usage()));
        self.credentials_changed(cx);
        let linked = linked.as_ref().map(Vec::len);
        let complete = linked == Ok(logins.len());
        (result_text(linked, done), complete)
    }
}

/// The new credentials no saved session uses, however it got it: by this import, or chosen by hand meanwhile.
fn unused(done: &Stored, usage: &HashMap<String, usize>) -> Vec<String> {
    let mut ids: Vec<String> = done.links.iter().map(|(_, c)| c.clone()).collect();
    ids.retain(|c| !usage.contains_key(c));
    ids.dedup();
    ids
}

/// The passwords of `p` with the server and user each belongs to.
fn logins(p: &PendingImport) -> Vec<Login> {
    let entries: HashMap<&str, &Entry> = p.entries.iter().map(|e| (e.id.as_str(), e)).collect();
    let login = |(id, sealed): &(String, Sealed)| {
        let e = entries.get(id.as_str())?;
        Some(Login::new(e, sealed.clone()))
    };
    p.sealed.iter().filter_map(login).collect()
}

/// What to say once the passwords are stored. `linked`: how many sessions use theirs.
fn result_text(linked: Result<usize, &String>, done: &Stored) -> String {
    let n = match linked {
        Ok(n) => n,
        Err(e) => {
            return tr!(
                "No password was imported, because the sessions can't be saved: {e}. Import the same folder again later.",
                e = e
            );
        }
    };
    let mut text = trn!(
        n = n,
        one = "{n} session signs in with its password from Xshell now.",
        other = "{n} sessions sign in with their passwords from Xshell now."
    );
    let mut add = |line: String| {
        text.push(' ');
        text.push_str(&line);
    };
    if let Some(why) = &done.failed {
        add(tr!(
            "Then the {store} took no more: {why}. Import the same folder again for the rest.",
            store = crate::credentials_view::store_name(),
            why = why
        ));
    }
    let changed = done.links.len().saturating_sub(n);
    if changed > 0 {
        add(trn!(
            n = changed,
            one = "{n} session was changed meanwhile and did not get its password.",
            other = "{n} sessions were changed meanwhile and did not get their passwords."
        ));
    }
    if done.sealed > 0 {
        add(trn!(
            n = done.sealed,
            one = "{n} password could not be opened with this master password.",
            other = "{n} passwords could not be opened with this master password."
        ));
    }
    if done.refused > 0 {
        add(trn!(
            n = done.refused,
            one = "{n} password can't be stored because of its length or the name of its server.",
            other = "{n} passwords can't be stored because of their length or the names of their servers."
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skipped(kind: &str) -> Skipped {
        Skipped {
            name: "x".into(),
            kind: kind.into(),
            reason: "not SSH".into(),
        }
    }

    /// RC1 S12.01: before anything is saved the user reads what will happen: counts, folders, what is skipped and
    /// why, settings not applied, log folders reset and passwords not read.
    #[test]
    fn the_summary_says_what_will_be_saved_and_what_not() {
        let p = PendingImport {
            source: ImportSource::MobaXterm,
            entries: Vec::new(),
            skipped: vec![skipped("Serial"), skipped("Telnet"), skipped("Serial")],
            unsupported: vec![
                "X11 forwarding (2 sessions)".into(),
                "Compression (1 session)".into(),
                "Keepalive (4 sessions)".into(),
                "Font (5 sessions)".into(),
            ],
            carried: vec!["agent forwarding (3 sessions)".into()],
            passwords: 2,
            stored_keys: ["a", "b", "c"].map(|id| (id.into(), "k".into())).into(),
            late_keys: 1,
            sealed: Vec::new(),
            beside: Vec::new(),
            other_user: 0,
            read_from: None,
            chosen: "/x".into(),
        };
        let preview = myxterm_sessions::ImportPreview {
            counts: myxterm_sessions::Imported {
                added: 5,
                // One of them can get a key: a line of its own.
                duplicates: 2,
                log_reset: 1,
            },
            folders: vec![
                vec!["DC".into(), "Core".into()],
                vec!["Lab".into()],
                vec!["Lab".into(), "Old".into()],
                vec!["Z".into()],
            ],
        };
        assert_eq!(
            summary_lines(&p, &preview),
            [
                "5 new sessions in 4 folders: DC / Core, Lab, Lab / Old and 1 more.",
                "Comes along, check that you want it: agent forwarding (3 sessions).",
                "1 already saved: left as it is.",
                "3 skipped (2 Serial, 1 Telnet): these session types aren't imported yet.",
                "1 saved session has no key yet: the next step can add it. It is tried before a saved password.",
                "2 sessions use SSH keys from MobaXterm: the next step can copy them.",
                "Not applied: X11 forwarding (2 sessions); Compression (1 session); Keepalive (4 sessions); and 1 more.",
                "1 log setting pointed outside the app's log folder: reset to it.",
                "2 saved passwords in the file were not read: add them as credentials.",
            ]
        );
        let plain = PendingImport {
            skipped: Vec::new(),
            unsupported: Vec::new(),
            carried: Vec::new(),
            passwords: 0,
            stored_keys: Vec::new(),
            late_keys: 0,
            sealed: Vec::new(),
            beside: Vec::new(),
            other_user: 0,
            read_from: None,
            ..p
        };
        let one = myxterm_sessions::ImportPreview {
            counts: myxterm_sessions::Imported {
                added: 1,
                ..Default::default()
            },
            folders: Vec::new(),
        };
        assert_eq!(
            summary_lines(&plain, &one),
            [
                "1 new session, at the top level.",
                "Passwords are never imported.",
            ]
        );
    }

    /// A session that could have come in says what is wrong with it; Xshell's list of left-out settings is complete.
    #[test]
    fn unusable_sessions_are_named_with_their_reason() {
        let bad = |name: &str| Skipped {
            name: name.into(),
            kind: "SSH".into(),
            reason: "host is empty".into(),
        };
        let p = PendingImport {
            source: ImportSource::Xshell,
            entries: Vec::new(),
            skipped: vec![bad("DC/web\u{202e}"), skipped("SERIAL")],
            unsupported: ["a", "b", "c", "d", "e"].map(String::from).into(),
            carried: Vec::new(),
            passwords: 0,
            stored_keys: Vec::new(),
            late_keys: 0,
            sealed: Vec::new(),
            beside: Vec::new(),
            other_user: 0,
            read_from: None,
            chosen: "/x".into(),
        };
        let mut preview = myxterm_sessions::ImportPreview::default();
        preview.counts.added = 1;
        let lines = summary_lines(&p, &preview);
        assert_eq!(
            lines[1..4],
            [
                "1 can't be imported: DC/web\u{fffd} (host is empty).",
                "1 skipped (1 SERIAL): these session types aren't imported yet.",
                "Not applied: a; b; c; d; e.",
            ]
        );
        let many = PendingImport {
            skipped: (0..2000).map(|i| bad(&i.to_string())).collect(),
            ..p
        };
        let lines = summary_lines(&many, &preview);
        assert!(lines[1].contains("and 1995 more") && lines[1].len() < 400);
        // Only keys to add: what can't be imported is said, what saved sessions lost earlier isn't.
        let keys_only = PendingImport {
            stored_keys: vec![("a".into(), "k".into())],
            late_keys: 1,
            sealed: Vec::new(),
            beside: Vec::new(),
            other_user: 0,
            read_from: None,
            ..many
        };
        preview.counts.added = 0;
        let lines = summary_lines(&keys_only, &preview);
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines[1].contains("2000 can't be imported"), "{lines:?}");
        // Saved passwords are said once, in the last line.
        let passwords = PendingImport {
            unsupported: vec!["a".into()],
            passwords: 2,
            skipped: Vec::new(),
            beside: vec![Beside {
                name: "web".into(),
                saved: "192.0.2.1:22".into(),
                imported: "192.0.2.9:22".into(),
            }],
            ..keys_only
        };
        preview.counts.added = 1;
        let text = summary_lines(&passwords, &preview).join("\n");
        assert!(
            text.contains("Not applied: a.")
                && text.contains("web (saved: 192.0.2.1:22, in the import: 192.0.2.9:22)"),
            "{text}"
        );
    }

    use crate::workspace::hosts_ui_tests::{in_profile, open};
    use gpui::{TestAppContext, VisualTestContext};

    fn pending(hosts: &[&str]) -> PendingImport {
        let entries: Vec<Entry> = hosts
            .iter()
            .map(|h| Entry {
                id: format!("xshell:{h}"),
                name: h.to_string(),
                host: h.to_string(),
                ..Entry::default()
            })
            .collect();
        PendingImport {
            source: ImportSource::Xshell,
            stored_keys: entries
                .iter()
                .map(|e| (e.id.clone(), "lab".into()))
                .collect(),
            entries,
            skipped: Vec::new(),
            unsupported: Vec::new(),
            carried: Vec::new(),
            passwords: 0,
            late_keys: 0,
            sealed: Vec::new(),
            beside: Vec::new(),
            other_user: 0,
            read_from: None,
            chosen: "/nowhere".into(),
        }
    }

    type Ws<'a> = &'a Entity<Workspace>;

    /// The question for `hosts`, answered with Import: the key step is open afterwards.
    fn to_key_step(ws: Ws, hosts: &[&str], cx: &mut VisualTestContext) {
        ws.update_in(cx, |ws, window, cx| {
            ws.ask_import(pending(hosts), window, cx);
            ws.close_confirm(sidebar_tree::Stop::Confirm, window, cx);
        });
        cx.run_until_parked();
        assert!(ws.read_with(cx, |ws, _| ws.keys_sheet.is_some()));
    }

    /// The key step ends with `ev`.
    fn answer(ws: Ws, ev: KeysEvent, cx: &mut VisualTestContext) {
        let sheet = ws.read_with(cx, |ws, _| ws.keys_sheet.as_ref().unwrap().0.clone());
        sheet.update(cx, |_, cx| cx.emit(ev));
        cx.run_until_parked();
        assert!(ws.read_with(cx, |ws, _| ws.keys_sheet.is_none()));
    }

    /// What the sessions file holds: (host, key file).
    fn on_disk() -> Vec<(String, Option<String>)> {
        let file = myxterm_sessions::data_dir().unwrap().join("sessions.toml");
        let store = myxterm_sessions::Store::load(file).unwrap();
        let all = store.entries().iter();
        all.map(|e| (e.host.clone(), e.identity_file.clone()))
            .collect()
    }

    /// The newest message (a toast by the time the window is drawn).
    fn info(ws: Ws, cx: &mut VisualTestContext) -> String {
        ws.read_with(cx, |ws, _| {
            let toast = ws.toasts.last().map(|t| t.text.clone());
            ws.info.clone().or(toast).unwrap_or_default()
        })
    }

    fn with_keys() -> KeysEvent {
        KeysEvent::Finished {
            linked: vec![("lab".into(), "lab".into())],
        }
    }

    #[test]
    fn an_import_with_keys_is_saved_only_at_the_end() {
        in_profile("workspace::import_view::tests::import_with_keys");
    }

    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by an_import_with_keys_is_saved_only_at_the_end"]
    fn import_with_keys(cx: &mut TestAppContext) {
        let (ws, cx) = open(cx, 0);
        let key = Some("~/.ssh/lab".to_string());
        let host = |h: &str, key: &Option<String>| (h.to_string(), key.clone());

        // Cancel saves nothing and names the keys that stay.
        to_key_step(&ws, &["a.example"], cx);
        assert!(
            on_disk().is_empty(),
            "nothing is saved before the key step ends"
        );
        let copied = vec!["lab".to_string()];
        answer(&ws, KeysEvent::Cancelled { copied }, cx);
        assert!(on_disk().is_empty());
        assert!(info(&ws, cx).contains("stay in ~/.ssh: lab"));

        // Without keys: saved, no key file.
        to_key_step(&ws, &["a.example"], cx);
        answer(&ws, KeysEvent::Finished { linked: Vec::new() }, cx);
        assert_eq!(on_disk(), [host("a.example", &None)]);
        assert!(info(&ws, cx).contains("0 sessions use keys"));

        // The same session again and a new one: both get the key, and the count is true.
        to_key_step(&ws, &["a.example", "b.example"], cx);
        answer(&ws, with_keys(), cx);
        assert_eq!(
            on_disk(),
            [host("a.example", &key), host("b.example", &key)]
        );
        assert!(
            info(&ws, cx).contains("2 sessions use keys"),
            "{}",
            info(&ws, cx)
        );

        // Another server under the same folder and name: beside the saved one, with a key of its own.
        ws.update_in(cx, |ws, window, cx| {
            let mut p = pending(&["a.example"]);
            p.entries[0].host = "other.example".into();
            p.stored_keys[0].1 = "customer2".into();
            ws.ask_import(p, window, cx);
            let lines = ws.tree.confirm.as_ref().expect("asked").lines.join("\n");
            assert!(
                lines.contains("saved: a.example:22, in the import: other.example:22"),
                "{lines}"
            );
            ws.close_confirm(sidebar_tree::Stop::Confirm, window, cx);
        });
        cx.run_until_parked();
        let linked = vec![("customer2".into(), "customer2".into())];
        answer(&ws, KeysEvent::Finished { linked }, cx);
        let other = Some("~/.ssh/customer2".to_string());
        let all = [
            host("a.example", &key),
            host("b.example", &key),
            host("other.example", &other),
        ];
        assert_eq!(on_disk(), all);

        // Saved with another user name: it keeps its own, and that is said, with and without anything new to save.
        let as_user = |user: &str, hosts: &[&str]| {
            let mut p = pending(hosts);
            p.stored_keys.clear();
            p.entries[0].user = Some(user.into());
            p
        };
        ws.update_in(cx, |ws, window, cx| {
            ws.ask_import(as_user("alice", &["c.example"]), window, cx);
            let lines = ws.tree.confirm.as_ref().expect("asked").lines.join("\n");
            assert!(!lines.contains("differs from the import"), "{lines}");
            assert!(!lines.contains("Read from"), "{lines}");
            ws.close_confirm(sidebar_tree::Stop::Confirm, window, cx);
        });
        cx.run_until_parked();
        ws.update_in(cx, |ws, window, cx| {
            let mut p = as_user("admin", &["c.example", "d.example"]);
            p.read_from = Some("/old/Xshell/Sessions".into());
            ws.ask_import(p, window, cx);
            let lines = ws.tree.confirm.as_ref().expect("asked").lines.join("\n");
            assert!(
                lines.contains("The user name of 1 saved session differs"),
                "{lines}"
            );
            assert!(lines.contains("Read from /old/Xshell/Sessions."), "{lines}");
            ws.close_confirm(sidebar_tree::Stop::Cancel, window, cx);
        });
        cx.run_until_parked();
        ws.update_in(cx, |ws, window, cx| {
            ws.ask_import(as_user("admin", &["c.example"]), window, cx);
            assert!(ws.tree.confirm.is_none(), "nothing new");
        });
        assert!(info(&ws, cx).contains("differs from the import"));
        assert_eq!(on_disk().len(), 4);
        // Without a name in the import, too, if the session doesn't get its key because of it.
        ws.update_in(cx, |ws, window, cx| {
            let mut p = pending(&["c.example"]);
            p.read_from = Some("/old/Xshell/Sessions".into());
            ws.ask_import(p, window, cx);
            assert!(ws.tree.confirm.is_none(), "nothing new, no key");
        });
        let said = info(&ws, cx);
        assert!(said.contains("differs from the import"), "{said}");
        assert!(said.contains("Read from /old/Xshell/Sessions."), "{said}");

        // Something that can't be imported stays on screen, also when nothing is new.
        ws.update_in(cx, |ws, window, cx| {
            let mut p = pending(&["a.example"]);
            p.skipped = vec![Skipped {
                name: "bad".into(),
                kind: "SSH".into(),
                reason: "host is empty".into(),
            }];
            ws.ask_import(p, window, cx);
            let shown = ws.banner.take().expect("banner");
            assert!(shown.contains("bad (host is empty)"), "{shown}");
        });

        // Everything saved with its key: nothing is asked.
        ws.update_in(cx, |ws, window, cx| {
            ws.ask_import(pending(&["a.example"]), window, cx);
            assert!(ws.tree.confirm.is_none());
        });
    }

    #[test]
    fn passwords_are_offered_after_the_import_and_again_later() {
        in_profile("workspace::import_view::tests::import_with_passwords");
    }

    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by passwords_are_offered_after_the_import_and_again_later"]
    fn import_with_passwords(cx: &mut TestAppContext) {
        use crate::import_passwords::Stored;
        const SEALED: usize = 48;
        let (ws, cx) = open(cx, 0);
        let with = |hosts: &[&str]| {
            let mut p = pending(hosts);
            p.stored_keys.clear();
            let sealed = |e: &Entry| (e.id.clone(), Sealed::parse(&"A".repeat(SEALED)).unwrap());
            p.sealed = p.entries.iter().map(sealed).collect();
            p
        };
        let sheet = |cx: &mut VisualTestContext| {
            ws.read_with(cx, |ws, _| ws.passwords_sheet.clone().expect("asked"))
        };
        let end = |ev: PasswordsEvent, cx: &mut VisualTestContext| {
            let sheet = sheet(cx);
            sheet.update(cx, |_, cx| cx.emit(ev));
            cx.run_until_parked();
            // A result is shown until it is closed.
            if ws.read_with(cx, |ws, _| ws.passwords_sheet.is_some()) {
                sheet.update(cx, |_, cx| cx.emit(PasswordsEvent::Closed));
                cx.run_until_parked();
            }
            assert!(ws.read_with(cx, |ws, _| ws.passwords_sheet.is_none()));
        };
        let credentials = |cx: &mut VisualTestContext| -> Vec<Option<String>> {
            ws.read_with(cx, |ws, _| {
                let entries = ws.store.as_ref().unwrap().entries();
                entries.iter().map(|e| e.credential.clone()).collect()
            })
        };
        // The question says it, the sessions are saved first, and skipping keeps them.
        ws.update_in(cx, |ws, window, cx| {
            ws.ask_import(with(&["a.example", "b.example"]), window, cx);
            let lines = ws.tree.confirm.as_ref().expect("asked").lines.join("\n");
            assert!(
                lines.contains("2 sessions have a saved password"),
                "{lines}"
            );
            assert!(ws.passwords_sheet.is_none());
            ws.close_confirm(sidebar_tree::Stop::Confirm, window, cx);
        });
        cx.run_until_parked();
        assert_eq!(
            on_disk().len(),
            2,
            "saved before the passwords are asked for"
        );
        end(PasswordsEvent::Skipped { n: 2 }, cx);
        assert!(info(&ws, cx).contains("2 passwords were not imported"));
        assert_eq!(credentials(cx), [None, None]);
        // Again: nothing new but the passwords, so only they are asked for. The store takes one of two.
        let again = |cx: &mut VisualTestContext| {
            ws.update_in(cx, |ws, window, cx| {
                ws.ask_import(with(&["a.example", "b.example"]), window, cx);
                assert!(ws.tree.confirm.is_none());
            });
            cx.run_until_parked();
        };
        again(cx);
        // Meanwhile a second import has to wait: it gives the keyboard back to this step.
        ws.update_in(cx, |ws, window, cx| {
            ws.ask_import(with(&["c.example"]), window, cx);
            assert!(ws.tree.confirm.is_none(), "one import at a time");
        });
        // A session that was changed meanwhile gets nothing: the password is for the server of its file.
        let change = |host: &str, cx: &mut VisualTestContext| {
            ws.update(cx, |ws, _| {
                let store = ws.store.as_mut().unwrap();
                let mut e = store.get("xshell:b.example").unwrap().clone();
                e.host = host.into();
                store.update(e).unwrap();
            })
        };
        change("new.example", cx);
        let both = Stored {
            links: ["a", "b"]
                .map(|x| (format!("xshell:{x}.example"), format!("c-{x}")))
                .to_vec(),
            failed: Some("it is locked".into()),
            ..Stored::default()
        };
        let text = ws.update(cx, |ws, cx| {
            let logins = ws
                .passwords_sheet
                .as_ref()
                .unwrap()
                .read(cx)
                .logins()
                .to_vec();
            let (text, complete) = ws.link_passwords(&both, &logins, cx);
            assert!(!complete);
            text
        });
        assert!(
            text.contains("1 session signs in") && text.contains("it is locked"),
            "{text}"
        );
        assert!(text.contains("1 session was changed meanwhile"), "{text}");
        assert_eq!(credentials(cx), [Some("c-a".into()), None]);
        ws.read_with(cx, |ws, _| {
            assert_eq!(
                unused(&both, &ws.credential_usage()),
                ["c-b"],
                "a.example uses c-a"
            );
        });
        change("b.example", cx);
        end(PasswordsEvent::Closed, cx);
        // The rest, and then nothing is left to ask.
        again(cx);
        let rest = Stored {
            links: vec![("xshell:b.example".into(), "c-2".into())],
            sealed: 1,
            ..Stored::default()
        };
        end(PasswordsEvent::Stored(rest), cx);
        assert_eq!(credentials(cx), [Some("c-a".into()), Some("c-2".into())]);
        again(cx);
        assert!(ws.read_with(cx, |ws, _| ws.passwords_sheet.is_none()));
        assert!(info(&ws, cx).contains("nothing new to save"));
        // Another server under a saved name comes in beside it, and its password with it.
        ws.update_in(cx, |ws, window, cx| {
            let mut p = with(&["a.example"]);
            p.entries[0].host = "other.example".into();
            ws.ask_import(p, window, cx);
            ws.close_confirm(sidebar_tree::Stop::Confirm, window, cx);
        });
        cx.run_until_parked();
        let ids: Vec<String> = sheet(cx).read_with(cx, |s, _| {
            s.logins().iter().map(|l| l.id().to_string()).collect()
        });
        assert_eq!(ids, ["xshell:a.example-2"]);
        // Hidden, it is out of the way until the store is done; then it says how it went.
        let s = sheet(cx);
        s.update(cx, |s, cx| s.hide_for_test(cx));
        cx.run_until_parked();
        assert!(
            ws.read_with(cx, |ws, _| ws.passwords_sheet.is_some()),
            "it goes on"
        );
        let done = Stored {
            links: vec![("xshell:a.example-2".into(), "c-3".into())],
            ..Stored::default()
        };
        end(PasswordsEvent::Stored(done.clone()), cx);
        assert!(info(&ws, cx).contains("1 session signs in"));
        // Not all of it worked, and the sheet is hidden: that stays on screen.
        ws.update_in(cx, |ws, window, cx| {
            let e = ws
                .store
                .as_ref()
                .unwrap()
                .get("xshell:b.example")
                .unwrap()
                .clone();
            let sealed = Sealed::parse(&"A".repeat(SEALED)).unwrap();
            ws.ask_passwords(vec![Login::new(&e, sealed)], Vec::new(), true, window, cx);
        });
        sheet(cx).update(cx, |s, cx| s.hide_for_test(cx));
        cx.run_until_parked();
        end(PasswordsEvent::Stored(done), cx);
        let banner = ws.update(cx, |ws, _| ws.banner.take().expect("stays"));
        assert!(
            banner.contains("1 session was changed meanwhile"),
            "{banner}"
        );
        assert_eq!(credentials(cx)[2].as_deref(), Some("c-3"));
        // A key left out at the first import is offered again, although the session has its password by now.
        ws.update_in(cx, |ws, window, cx| {
            let mut p = with(&["b.example"]);
            p.stored_keys = vec![("xshell:b.example".into(), "lab".into())];
            ws.ask_import(p, window, cx);
            let title = ws.tree.confirm.as_ref().expect("asked").title.clone();
            assert!(
                title.contains("Add the SSH key of 1 saved session"),
                "{title}"
            );
            ws.close_confirm(sidebar_tree::Stop::Cancel, window, cx);
        });
    }

    #[test]
    fn a_long_question_scrolls_and_keeps_its_buttons() {
        in_profile("workspace::import_view::tests::long_question");
    }

    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by a_long_question_scrolls_and_keeps_its_buttons"]
    fn long_question(cx: &mut TestAppContext) {
        let (ws, cx) = open(cx, 0);
        cx.simulate_resize(gpui::size(gpui::px(1024.0), gpui::px(600.0)));
        let ask = |lines: usize, cx: &mut VisualTestContext| {
            ws.update_in(cx, |ws, window, cx| {
                ws.ask_import(pending(&["a.example"]), window, cx);
                let c = ws.tree.confirm.as_mut().expect("asked");
                c.lines = (0..lines).map(|i| format!("line {i}")).collect();
                cx.notify();
            });
            cx.run_until_parked();
        };
        let at = |cx: &mut VisualTestContext| {
            ws.read_with(cx, |ws, _| {
                let h = &ws.tree.confirm_scroll.handle;
                (h.offset().y, h.max_offset().y, h.bounds().bottom())
            })
        };
        let zero = gpui::px(0.0);
        ask(3, cx);
        assert_eq!(at(cx).1, zero, "a short one shows all");
        ask(80, cx);
        let (top, max, bottom) = at(cx);
        assert!(top == zero && max > zero, "{top:?} {max:?}");
        // Below the lines: the hint and the buttons.
        assert!(bottom < gpui::px(600.0 - 60.0), "{bottom:?}");
        cx.simulate_keystrokes("pagedown down");
        assert!(at(cx).0 < zero);
        for _ in 0..20 {
            cx.simulate_keystrokes("pagedown");
        }
        assert_eq!(at(cx).0, -max, "the end");
        // The next question starts at its top.
        ask(80, cx);
        assert_eq!(at(cx).0, zero);
    }

    #[test]
    fn a_second_import_does_not_replace_the_one_at_its_key_step() {
        in_profile("workspace::import_view::tests::second_import");
    }

    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by a_second_import_does_not_replace_the_one_at_its_key_step"]
    fn second_import(cx: &mut TestAppContext) {
        let (ws, cx) = open(cx, 0);
        to_key_step(&ws, &["a.example"], cx);
        let sheet = ws.read_with(cx, |ws, _| ws.keys_sheet.as_ref().unwrap().0.clone());
        ws.update_in(cx, |ws, window, cx| {
            // The palette had the keyboard.
            window.focus(&ws.tree.focus, cx);
            ws.ask_import(pending(&["b.example"]), window, cx);
            assert!(ws.tree.confirm.is_none(), "no second question");
        });
        cx.run_until_parked();
        let same = ws.read_with(cx, |ws, _| ws.keys_sheet.as_ref().unwrap().0 == sheet);
        assert!(same);
        assert!(
            sheet.update_in(cx, |s, window, cx| s.has_focus(window, cx)),
            "what is typed next stays in the sheet"
        );
        answer(&ws, with_keys(), cx);
        assert_eq!(on_disk().len(), 1);
    }

    /// The file is only parsed when chosen; the write happens in `finish_import`, run only by the confirmation's
    /// Import button (fails while choosing the file saved the sessions straight away).
    #[test]
    fn choosing_a_file_saves_nothing_until_import_is_pressed() {
        let src = include_str!("import_view.rs");
        let body = |name: &str| {
            let at = src.find(&format!("fn {name}(")).expect(name);
            &src[at..at + src[at..].find("\n    }\n").unwrap()]
        };
        for f in ["import_sessions", "ask_import", "import_confirmed"] {
            let b = body(f);
            assert!(
                !b.contains(".import(") && !b.contains("import_counting"),
                "{f}"
            );
        }
        assert!(body("ask_import").contains("ConfirmAction::Import(Box::new(p))"));
        assert!(body("finish_import").contains("s.import(entries)"));
        let tree = include_str!("sidebar_tree.rs");
        assert!(
            tree.contains("ConfirmAction::Import(p) => self.import_confirmed(*p, window, cx),")
        );
    }
}
