//! Session > Import from MobaXterm / PuTTY / SecureCRT / Xshell / WindTerm (REG-025, MOBA-129): read and parse the chosen
//! file or folder, show what would be saved (counts, folders, what is skipped and why), and write only after Import (RC1
//! S12.01: the import used to be saved as soon as the file was chosen, with the counts only in a toast afterwards).
//! Passwords are never taken here; those of MobaXterm and Xshell are handed on, still encrypted, to a step of their own
//! that asks for the master password ([`crate::moba_passwords`], [`crate::import_passwords`]). Imported log settings can't
//! point outside the app's log folder.

use super::*;
use crate::credentials_view::LoginIds;
use crate::import_keys::KeysEvent;
use crate::import_passwords::{Login, PasswordSheet, PasswordsEvent, Stored, takes_password};
use crate::moba_passwords::Offer;
use myxterm_l10n::{tr, trn};
use myxterm_sessions::Op;
use myxterm_sessions::code_page::{self, CodePage};
use myxterm_sessions::moba_saved;
use myxterm_sessions::mobaxterm::{self, Skipped};
use myxterm_sessions::xshell::Beside;
use myxterm_sessions::xshell_passwords::Sealed;
use myxterm_ssh::keys::display_safe;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// A parsed import waiting for Import / Cancel. Nothing of it is saved until then.
#[derive(Clone)]
pub(super) struct PendingImport {
    pub source: ImportSource,
    pub entries: Vec<Entry>,
    pub skipped: Vec<Skipped>,
    pub unsupported: Vec<String>,
    pub passwords: usize,
    /// Left out already: sessions of a table that are saved under another ID.
    pub known: usize,
    /// Passwords that "Passwords from MobaXterm" can offer after the sessions are saved (VAULT-103).
    pub offer: Option<Arc<Offer>>,
    /// The file wasn't Unicode (issue #431): it can be read again with another code page.
    pub legacy: Option<Legacy>,
    /// Settings that come along and act on connect (agent forwarding, port forwards): named before anything is saved.
    pub carried: Vec<String>,
    /// (entry id, key name): sessions whose SSH key is still in the other program's key store (Xshell).
    pub stored_keys: Vec<(String, String)>,
    /// How many of them belong to sessions that are saved already, without a key.
    pub late_keys: usize,
    /// The names of those of them that are PROD by now.
    pub prod_keys: Vec<String>,
    /// (entry id, password): what the source saved, still encrypted, for sessions that will have no credential
    /// (Xshell).
    pub sealed: Vec<(String, Sealed)>,
    /// The names of sessions whose saved password stays behind, because no user name is saved with it (Xshell).
    pub no_user: Vec<String>,
    /// (entry id, picture file): sessions that had an icon of the user's own (Xshell).
    pub icons: Vec<(String, std::path::PathBuf)>,
    /// Those of them that are saved already, without an icon.
    pub late_icons: HashSet<String>,
    /// Sets of quick commands (Xshell), each with the number of its commands that can't come along.
    pub quick: Vec<(myxterm_sessions::quick::Set, usize)>,
    /// New sessions with the folder and name of a saved one, but another server (Xshell).
    pub beside: Vec<Beside>,
    /// Sessions that are saved with another user name than in the import (Xshell).
    pub other_user: usize,
    /// The folder the sessions were read from, if it isn't the one that was chosen.
    pub read_from: Option<std::path::PathBuf>,
    /// The file or folder the sessions came from.
    pub chosen: std::path::PathBuf,
}

/// A MobaXterm file in a Windows code page, as read from disk, and the one its names are read with now.
#[derive(Clone)]
pub(super) struct Legacy {
    bytes: Arc<[u8]>,
    page: CodePage,
    /// Where the file is: MobaXterm's key paths can be relative to its drive.
    from: Arc<std::path::Path>,
}

/// The key file behind a path as MobaXterm writes it, if this computer has it. Only on Windows, where such a path means
/// something, and only on a drive letter: asking for a file on `\\server\share` would sign in to a server that the
/// imported file names. The key itself isn't read.
fn moba_key(
    raw: &str,
    windows: bool,
    file: &std::path::Path,
    home: Option<&std::path::Path>,
    exists: &dyn Fn(&str) -> bool,
) -> Option<String> {
    if !windows {
        return None;
    }
    let home = || home.and_then(|h| h.to_str());
    let path = if let Some(rest) = raw.strip_prefix("_CurrentDrive_") {
        let drive = file.to_str()?.get(..1)?;
        format!("{drive}{rest}")
    } else if let Some(rest) = raw.strip_prefix("_ProfileDir_") {
        format!("{}{rest}", home()?)
    } else if let Some(rest) = raw.strip_prefix("_MyDocuments_") {
        format!("{}\\Documents{rest}", home()?)
    } else {
        raw.to_string()
    };
    let b = path.as_bytes();
    let on_a_drive = b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    (on_a_drive && exists(&path)).then_some(path)
}

/// The settings file of an installed MobaXterm (Home and Professional installer editions keep it in the roaming
/// profile; seen with 26.7). A portable one keeps it next to its program, which can be anywhere.
fn installed_moba_ini(
    appdata: Option<std::path::PathBuf>,
    is_file: &dyn Fn(&std::path::Path) -> bool,
) -> Option<std::path::PathBuf> {
    let p = appdata?.join("MobaXterm").join("MobaXterm.ini");
    is_file(&p).then_some(p)
}

/// Where a program keeps what MyXterm can import, in a sentence or two.
fn where_to_find(source: ImportSource) -> Vec<String> {
    let lines: &[&str] = match source {
        ImportSource::MobaXterm => &[
            tr!(
                "Choose MobaXterm.ini. The portable edition keeps it next to MobaXterm.exe, an installed one in %APPDATA%\\MobaXterm."
            ),
            tr!(
                "Or, in MobaXterm, right-click User sessions, export the sessions and choose that .mxtsessions file."
            ),
        ],
        ImportSource::Putty => &[
            tr!(
                "On Windows PuTTY keeps its sessions in the registry. This command saves them to a file you can choose here:"
            ),
            // l10n: not-ui a command
            r"reg export HKCU\Software\SimonTatham\PuTTY\Sessions putty.reg",
            tr!("On Linux and macOS choose the folder ~/.putty/sessions."),
        ],
        ImportSource::SecureCrt => &[tr!(
            "In SecureCRT, Tools > Export Settings… saves an XML file. Or choose SecureCRT's Config folder."
        )],
        ImportSource::Xshell => &[tr!(
            "Choose a .xsh file or Xshell's Sessions folder, in your Documents under NetSarang Computer."
        )],
        ImportSource::WindTerm => &[tr!(
            "Choose the file user.sessions in WindTerm's folder, under .wind/profiles."
        )],
        ImportSource::Other => &[
            tr!("Choose a file or folder of one of these programs; MyXterm sees which it is."),
            tr!("mRemoteNG: confCons.xml, in %APPDATA%\\mRemoteNG (Windows)."),
            tr!("Remmina: the folder ~/.local/share/remmina (Linux)."),
            tr!(
                "Tabby: config.yaml, in %APPDATA%\\tabby, ~/.config/tabby or ~/Library/Application Support/tabby."
            ),
            tr!("electerm: the file made by exporting the bookmarks."),
            tr!("Remote Desktop: one .rdp file, or a folder of them."),
            tr!("Remote Desktop Connection Manager: its .rdg file."),
            tr!("KiTTY: its Sessions folder, or a registry export. SuperPuTTY: Sessions.XML."),
            tr!("Termius and other lists: save them as a CSV table."),
        ],
        // Recognised in "Other programs…", which has the card.
        ImportSource::Kitty
        | ImportSource::SuperPutty
        | ImportSource::MRemoteNg
        | ImportSource::Remmina
        | ImportSource::Tabby
        | ImportSource::Electerm
        | ImportSource::Rdp
        | ImportSource::RdcMan => &[],
        ImportSource::Csv => &[
            tr!(
                "Any table saved as CSV, one session a line. The first line names the columns; only host is needed."
            ),
            // l10n: not-ui column names of the file
            "name, folder, type, host, port, user, jump, key, environment, notes",
        ],
    };
    lines.iter().map(|l| l.to_string()).collect()
}

/// Skipped entries the program could have imported, had they been usable: what is wrong is said, not "not yet".
fn unusable(s: &Skipped) -> bool {
    matches!(
        s.kind.as_str(),
        "SSH" | "Telnet" | "RDP" | "VNC" | "malformed" | "limit"
    )
}

/// So many sessions that come in beside a saved one are named in the question.
const BESIDE_SHOWN: usize = 3;

/// Sessions named in a line of the question before "and N more".
const NAMES_SHOWN: usize = 5;

/// The first names of a list, and how many more there are.
fn some_of(names: &[String]) -> String {
    let shown = names[..names.len().min(NAMES_SHOWN)].join("; ");
    match names.len().saturating_sub(NAMES_SHOWN) {
        0 => shown,
        more => tr!("{shown}; and {more} more", shown = shown, more = more),
    }
}

/// "2 can't be imported: DC/web (host is empty); …"; nothing if there is no such session.
fn unusable_line(skipped: &[Skipped]) -> Option<String> {
    let broken: Vec<String> = (skipped.iter().filter(|s| unusable(s)))
        .map(|s| format!("{} ({})", display_safe(&s.name), display_safe(&s.reason)))
        .collect();
    (!broken.is_empty()).then(|| {
        trn!(
            n = broken.len(),
            one = "{n} can't be imported: {list}.",
            other = "{n} can't be imported: {list}.",
            list = some_of(&broken)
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

/// Passwords that nobody knows the user of.
fn no_user_line(p: &PendingImport) -> Option<String> {
    (!p.no_user.is_empty()).then(|| {
        trn!(
            n = p.no_user.len(),
            one = "{n} saved password isn't imported, because its session has no user name: {list}.",
            other = "{n} saved passwords aren't imported, because their sessions have no user name: {list}.",
            list = some_of(&p.no_user)
        )
    })
}

/// What becomes of the passwords the source saved.
fn passwords_line(p: &PendingImport) -> Option<String> {
    let xshell = matches!(p.source, ImportSource::Xshell);
    if p.offer.is_some() {
        Some(tr!("Saved passwords: MyXterm asks about them in the next step.").to_string())
    } else if !p.sealed.is_empty() {
        Some(trn!(
            n = p.sealed.len(),
            one = "{n} session has a saved password: the last step can bring it along, with {source}'s master password.",
            other = "{n} sessions have a saved password: the last step can bring them along, with {source}'s master password.",
            source = p.source.name()
        ))
    } else if p.passwords > 0 {
        Some(trn!(
            n = p.passwords,
            one = "{n} saved password in the file was not read: add it as a credential.",
            other = "{n} saved passwords in the file were not read: add them as credentials."
        ))
    } else if xshell {
        None
    } else {
        Some(tr!("No saved passwords were read.").to_string())
    }
}

fn late_keys_line(p: &PendingImport) -> String {
    trn!(
        n = p.late_keys,
        one = "{n} saved session has no key yet: the next step can add it. It is tried before a saved password.",
        other = "{n} saved sessions have no key yet: the next step can add them. They are tried before a saved password."
    )
}

/// The PROD sessions among them.
fn prod_keys_line(p: &PendingImport) -> Option<String> {
    (!p.prod_keys.is_empty()).then(|| {
        trn!(
            n = p.prod_keys.len(),
            one = "{n} of them is a PROD session: {list}.",
            other = "{n} of them are PROD sessions: {list}.",
            list = some_of(&p.prod_keys)
        )
    })
}

/// Saved sessions that get their icon in this import.
fn late_icons_line(p: &PendingImport) -> Option<String> {
    let n = p.late_icons.len();
    (n > 0).then(|| {
        trn!(
            n = n,
            one = "{n} saved session gets its icon from {source}.",
            other = "{n} saved sessions get their icons from {source}.",
            source = p.source.name()
        )
    })
}

/// The quick commands that come along, and those that can't.
fn quick_lines(p: &PendingImport) -> Vec<String> {
    let n: usize = p.quick.iter().map(|(s, _)| s.commands.len()).sum();
    let left: usize = p.quick.iter().map(|(_, left)| left).sum();
    let mut lines = Vec::new();
    if n > 0 {
        lines.push(trn!(
            n = n,
            one = "{n} quick command comes along.",
            other = "{n} quick commands come along."
        ));
    }
    let secret: Vec<String> = (p.quick.iter().flat_map(|(s, _)| &s.commands))
        .filter(|c| crate::workspace::quick_bar::looks_secret(&c.what))
        .map(|c| display_safe(&c.name))
        .collect();
    if !secret.is_empty() {
        lines.push(trn!(
            n = secret.len(),
            one = "{n} of them looks as if a password is written in it: {list}. Quick commands are kept in a plain text file.",
            other = "{n} of them look as if a password is written in them: {list}. Quick commands are kept in a plain text file.",
            list = some_of(&secret)
        ));
    }
    if left > 0 {
        lines.push(trn!(
            n = left,
            one = "{n} quick command can't: it is a menu command or script of {source}, or empty.",
            other = "{n} quick commands can't: they are menu commands or scripts of {source}, or empty.",
            source = p.source.name()
        ));
    }
    lines
}

/// Everything of a source that could have come in and didn't, with the reasons.
fn left_out_line(source: ImportSource, skipped: &[Skipped]) -> Option<String> {
    if matches!(source, ImportSource::Csv) {
        return skipped_lines(skipped);
    }
    let lines = [unusable_line(skipped), unreadable_line(skipped)].into_iter();
    lines.flatten().reduce(|a, b| format!("{a} {b}"))
}

/// The program keeps its sessions in a folder, and can export them to a file.
fn file_or_folder(source: ImportSource) -> bool {
    matches!(
        source,
        ImportSource::Putty | ImportSource::SecureCrt | ImportSource::Xshell | ImportSource::Other
    )
}

/// What the file dialog offers: (files, folders). Windows and Linux have no dialog for both (`mixed`): asked for both,
/// it shows folders only, so there the card has a button for each (BUG-235).
fn pick_kinds(source: ImportSource, second: bool, mixed: bool) -> (bool, bool) {
    match (file_or_folder(source), mixed) {
        (true, true) => (true, true),
        (true, false) => (!second, second),
        (false, _) => (true, false),
    }
}

/// The first card of an import: where the file is, and a button to choose it.
fn pick_card(
    source: ImportSource,
    found: Option<std::path::PathBuf>,
    mixed: bool,
) -> sidebar_tree::Confirm {
    let lines = match &found {
        Some(p) => vec![
            tr!("MobaXterm on this computer keeps its sessions here:").to_string(),
            p.display().to_string(),
        ],
        None => where_to_find(source),
    };
    let alt = if matches!(source, ImportSource::Csv) {
        Some(tr!("Save a template…"))
    } else if file_or_folder(source) && !mixed {
        Some(tr!("Choose folder…"))
    } else {
        found.is_some().then(|| tr!("Another file…"))
    };
    sidebar_tree::Confirm {
        title: match source {
            ImportSource::Other => tr!("Import from another program").into(),
            _ => tr!("Import from {source}", source = source.name()),
        },
        lines,
        prod: 0,
        button: if found.is_some() {
            tr!("Read this file").into()
        } else {
            tr!("Choose file…").into()
        },
        alt: alt.map(Into::into),
        action: sidebar_tree::ConfirmAction::PickImport(source, found),
        // Reading saves nothing: the summary asks before anything is written.
        at: sidebar_tree::Stop::Confirm,
    }
}

impl PendingImport {
    /// Nothing yet, from this file or folder.
    fn empty(source: ImportSource, chosen: &std::path::Path) -> PendingImport {
        PendingImport {
            source,
            entries: Vec::new(),
            skipped: Vec::new(),
            known: 0,
            unsupported: Vec::new(),
            passwords: 0,
            offer: None,
            legacy: None,
            carried: Vec::new(),
            stored_keys: Vec::new(),
            late_keys: 0,
            prod_keys: Vec::new(),
            sealed: Vec::new(),
            no_user: Vec::new(),
            icons: Vec::new(),
            late_icons: HashSet::new(),
            quick: Default::default(),
            beside: Vec::new(),
            other_user: 0,
            read_from: None,
            chosen: chosen.to_path_buf(),
        }
    }

    /// The sessions of a MobaXterm file. `chosen`: the code page the user picked; otherwise the likeliest one.
    fn mobaxterm(
        bytes: Arc<[u8]>,
        chosen: Option<CodePage>,
        from: Arc<std::path::Path>,
    ) -> PendingImport {
        let (text, page) = code_page::read(&bytes, chosen, code_page::system());
        // Many sessions share one key: each path is looked up once.
        let seen = std::cell::RefCell::new(std::collections::HashMap::new());
        let home = crate::platform::home_dir();
        let p = mobaxterm::parse_with_keys(&text, &|raw| {
            seen.borrow_mut()
                .entry(raw.to_string())
                .or_insert_with(|| {
                    moba_key(raw, cfg!(windows), &from, home.as_deref(), &|p| {
                        std::fs::metadata(p).is_ok_and(|m| m.is_file())
                    })
                })
                .clone()
        });
        let saved = moba_saved::from_ini(&text);
        let count = saved.credentials.len() + saved.passwords;
        let offer = Offer::new(saved, p.refs, &p.entries).map(Arc::new);
        PendingImport {
            entries: p.entries,
            skipped: p.skipped,
            unsupported: p.unsupported_fields,
            passwords: count,
            known: 0,
            offer,
            legacy: page.map(|page| Legacy {
                bytes,
                page,
                from: from.clone(),
            }),
            ..Self::empty(ImportSource::MobaXterm, &from)
        }
    }

    /// The line that says how the names were read, with a few of them to judge by. Nothing when the file is Unicode or
    /// every name is plain ASCII, which all code pages read alike.
    fn encoding_line(&self) -> Option<String> {
        let page = self.legacy.as_ref()?.page;
        let mut names: Vec<&str> = Vec::new();
        for n in self
            .entries
            .iter()
            .flat_map(|e| std::iter::once(&e.name).chain(&e.folder))
        {
            if !n.is_ascii() && !names.contains(&n.as_str()) {
                names.push(n);
                if names.len() == 3 {
                    break;
                }
            }
        }
        (!names.is_empty()).then(|| {
            tr!(
                "Names are read as {encoding}: {names}. If they look wrong, try another encoding.",
                encoding = page_name(page),
                names = names.join(", ")
            )
        })
    }
}

/// A code page as people know it: the languages, then Windows' number.
fn page_name(page: CodePage) -> String {
    let what = match page.number() {
        1250 => tr!(ctx = "text encoding", "Central European"),
        1251 => tr!(ctx = "text encoding", "Cyrillic"),
        1253 => tr!(ctx = "text encoding", "Greek"),
        1254 => tr!(ctx = "text encoding", "Turkish"),
        1255 => tr!(ctx = "text encoding", "Hebrew"),
        1256 => tr!(ctx = "text encoding", "Arabic"),
        1257 => tr!(ctx = "text encoding", "Baltic"),
        1258 => tr!(ctx = "text encoding", "Vietnamese"),
        874 => tr!(ctx = "text encoding", "Thai"),
        932 => tr!(ctx = "text encoding", "Japanese"),
        936 => tr!(ctx = "text encoding", "Simplified Chinese"),
        949 => tr!(ctx = "text encoding", "Korean"),
        950 => tr!(ctx = "text encoding", "Traditional Chinese"),
        _ => tr!(ctx = "text encoding", "Western European"),
    };
    format!("{what} ({})", page.number())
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
        lines.extend(prod_keys_line(p));
        lines.extend(quick_lines(p));
        lines.extend(late_icons_line(p));
        lines.extend(read_from_line(p));
        if p.other_user > 0 {
            lines.push(other_user_line(p));
        }
        lines.extend(unusable_line(&p.skipped));
        lines.extend(no_user_line(p));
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
    lines.extend(p.encoding_line());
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
    // Those that can get a key or an icon have a line of their own.
    lines.extend(late_icons_line(p));
    let has_key = |id: &&String| p.stored_keys.iter().any(|(k, _)| k == *id);
    let icons_only = p.late_icons.iter().filter(|id| !has_key(id)).count();
    let dup = preview
        .counts
        .duplicates
        .saturating_sub(p.late_keys + icons_only)
        + p.known;
    if dup > 0 {
        lines.push(trn!(
            n = dup,
            one = "{n} already saved: left as it is.",
            other = "{n} already saved: left as they are."
        ));
    }
    lines.extend(left_out_line(p.source, &p.skipped));
    let csv = matches!(p.source, ImportSource::Csv);
    let of_a_type = |s: &&Skipped| !(csv || unusable(s) || unreadable(s));
    let other: Vec<&Skipped> = p.skipped.iter().filter(of_a_type).collect();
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
        lines.extend(prod_keys_line(p));
    }
    if p.stored_keys.len() > p.late_keys {
        lines.push(trn!(
            n = p.stored_keys.len() - p.late_keys,
            one = "{n} session uses an SSH key from {source}: the next step can copy it.",
            other = "{n} sessions use SSH keys from {source}: the next step can copy them.",
            source = p.source.name()
        ));
    }
    lines.extend(quick_lines(p));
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
    lines.extend(no_user_line(p));
    lines
}

/// What was written, how much isn't in it, and that it holds no passwords.
fn exported_text(n: usize, left_out: usize, path: &std::path::Path) -> String {
    let done = trn!(
        n = n,
        one = "{n} session exported to {path}. No passwords are in it.",
        other = "{n} sessions exported to {path}. No passwords are in it.",
        path = path.display()
    );
    if left_out == 0 {
        return done;
    }
    let left = trn!(
        n = left_out,
        one = "{n} left out: a table can't hold local shells, serial ports, web pages, FTP or S3.",
        other =
            "{n} left out: a table can't hold local shells, serial ports, web pages, FTP or S3."
    );
    format!("{done} {left}")
}

/// The first three with the reason, and how many more.
fn named<'a>(skipped: impl ExactSizeIterator<Item = &'a Skipped>) -> String {
    let more = skipped.len().saturating_sub(3);
    let shown: Vec<String> = skipped
        .take(3)
        .map(|s| format!("{} ({})", s.name, s.reason))
        .collect();
    let shown = shown.join("; ");
    if more > 0 {
        tr!("{shown}; and {more} more", shown = shown, more = more)
    } else {
        shown
    }
}

fn unreadable(s: &Skipped) -> bool {
    s.kind == myxterm_sessions::putty::UNREADABLE
}

/// Files and folders this computer wouldn't let us read (BUG-236): the rest of the folder came in.
fn unreadable_line(skipped: &[Skipped]) -> Option<String> {
    let bad: Vec<&Skipped> = skipped.iter().filter(|s| unreadable(s)).collect();
    (!bad.is_empty()).then(|| {
        trn!(
            n = bad.len(),
            one = "{n} couldn't be read: {list}.",
            other = "{n} couldn't be read: {list}.",
            list = named(bad.iter().copied())
        )
    })
}

/// The lines of a table that were left out, with the reason: the user can put them right and import again.
fn skipped_lines(skipped: &[Skipped]) -> Option<String> {
    let list = named(skipped.iter());
    (!skipped.is_empty()).then(|| {
        trn!(
            n = skipped.len(),
            one = "{n} line left out: {list}.",
            other = "{n} lines left out: {list}.",
            list = list
        )
    })
}

/// The chosen file or folder, read and parsed. Nothing is saved.
fn parse_import(source: ImportSource, path: &std::path::Path) -> Result<PendingImport, String> {
    use myxterm_sessions::detect::{self, Program, Read};
    use myxterm_sessions::{csv, putty, securecrt, windterm, xshell};
    let unread = |e: std::io::Error| tr!("Couldn't read {path}: {e}", path = path.display(), e = e);
    let failed =
        |e: putty::ImportError| tr!("Couldn't import {path}: {e}", path = path.display(), e = e);
    let bytes = || std::fs::read(path).map_err(unread);
    let moba = |bytes: Vec<u8>| PendingImport::mobaxterm(bytes.into(), None, path.into());
    let folder = path.is_dir();
    let mut source = source;
    // The keys of the sessions are looked for from where those really are.
    let mut chosen = path.to_path_buf();
    let result = match source {
        ImportSource::MobaXterm => return bytes().map(moba),
        ImportSource::Other => match detect::read(path).map_err(failed)? {
            Read::MobaXterm(bytes) => return Ok(moba(bytes)),
            Read::Sessions(program, import) => {
                source = match program {
                    Program::MobaXterm => ImportSource::MobaXterm,
                    Program::Putty => ImportSource::Putty,
                    Program::Kitty => ImportSource::Kitty,
                    Program::SuperPutty => ImportSource::SuperPutty,
                    Program::SecureCrt => ImportSource::SecureCrt,
                    // With its keys, passwords, icons and quick commands.
                    Program::Xshell => return parse_import(ImportSource::Xshell, path),
                    Program::WindTerm => ImportSource::WindTerm,
                    Program::MRemoteNg => ImportSource::MRemoteNg,
                    Program::Remmina => ImportSource::Remmina,
                    Program::Tabby => ImportSource::Tabby,
                    Program::Electerm => ImportSource::Electerm,
                    Program::Rdp => ImportSource::Rdp,
                    Program::RdcMan => ImportSource::RdcMan,
                    Program::Csv => ImportSource::Csv,
                };
                Ok(import)
            }
        },
        ImportSource::Xshell if folder => xshell::sessions_root(path).and_then(|root| {
            chosen = root;
            xshell::parse_dir(path)
        }),
        ImportSource::Xshell => {
            chosen = path.parent().unwrap_or(path).to_path_buf();
            xshell::parse_file(path)
        }
        ImportSource::Putty if folder => putty::parse_unix_dir(path),
        ImportSource::Putty => putty::parse_reg(&bytes()?),
        ImportSource::WindTerm => windterm::parse(&bytes()?),
        ImportSource::Csv => csv::parse(&bytes()?),
        _ if folder => securecrt::parse_ini_dir(path),
        _ => securecrt::parse_xml(&bytes()?),
    };
    let p = result.map_err(failed)?;
    let from_xshell = matches!(source, ImportSource::Xshell);
    Ok(PendingImport {
        entries: p.entries,
        skipped: p.skipped,
        unsupported: p
            .unsupported_fields
            .into_iter()
            // Xshell's passwords have a step, or a line, of their own.
            .filter(|l| !(from_xshell && l.starts_with("saved passwords"))) // l10n: not-ui crate text
            .collect(),
        carried: p.carried,
        // Those with a step of their own aren't counted.
        passwords: p.saved_passwords.saturating_sub(p.sealed.len()),
        stored_keys: p.stored_keys,
        sealed: p.sealed,
        icons: p.icons,
        // They belong to the whole folder: one session alone brings none.
        quick: if from_xshell && folder {
            xshell::quick_commands(&chosen)
        } else {
            Default::default()
        },
        read_from: (folder && chosen != path).then(|| chosen.clone()),
        ..PendingImport::empty(source, &chosen)
    })
}

/// Writes a file the user picked a place for: a new one beside it first, then its name.
async fn save_file(path: std::path::PathBuf, bytes: Vec<u8>) -> Result<(), String> {
    use std::io::Write as _;
    myxterm_sessionlog::save_atomic(&path, |w| w.write_all(&bytes))
        .map_err(|e| tr!("Couldn't write {path}: {e}", path = path.display(), e = e))
}

impl Workspace {
    /// Asks for a place and writes `bytes` there; then says `done`.
    pub(super) fn save_as(
        &mut self,
        name: &str,
        bytes: Vec<u8>,
        done: impl FnOnce(&std::path::Path) -> String + 'static,
        cx: &mut Context<Self>,
    ) {
        let dir = crate::platform::home_dir().unwrap_or_else(std::env::temp_dir);
        let rx = cx.prompt_for_new_path(&dir, Some(name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let written = cx.background_spawn(save_file(path.clone(), bytes)).await;
            let _ = this.update(cx, |ws, cx| {
                match written {
                    Ok(()) => ws.info = Some(done(&path)),
                    Err(e) => ws.banner = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// "Save a template…": the header and one example line.
    pub(super) fn save_csv_template(&mut self, cx: &mut Context<Self>) {
        self.save_as(
            "myxterm-sessions-template.csv", // l10n: not-ui file name
            myxterm_sessions::csv::template().into_bytes(),
            |p| {
                tr!(
                    "Template saved to {path}. Fill it in, then import it here.",
                    path = p.display()
                )
            },
            cx,
        );
    }

    /// The saved sessions as a table. Never a password: sessions don't hold any.
    pub(super) fn export_csv(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        let entries = self.store.as_ref().map_or(&[][..], |s| s.entries());
        let (text, left_out) = myxterm_sessions::csv::export(entries);
        let n = entries.len() - left_out;
        if n == 0 {
            self.info = Some(tr!("There are no saved sessions to export as a table.").into());
            cx.notify();
            return;
        }
        self.save_as(
            "myxterm-sessions.csv", // l10n: not-ui file name
            text.into_bytes(),
            move |p| exported_text(n, left_out, p),
            cx,
        );
    }

    pub(super) fn import_mobaxterm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.import_sessions(ImportSource::MobaXterm, window, cx)
    }

    /// File > Import: MobaXterm (.mxtsessions / MobaXterm.ini), PuTTY (registry export .reg, or the ~/.putty
    /// sessions folder), SecureCRT (XML export, or its Config folder), Xshell (its Sessions folder or a .xsh), WindTerm
    /// (user.sessions), a CSV table. First a card that says where the file is; an installed MobaXterm's own file is offered.
    pub(super) fn import_sessions(
        &mut self,
        source: ImportSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        if self.import_step_waits(cx) {
            return;
        }
        if let Some(page) = myxterm_package_identity::ansi_code_page().and_then(CodePage::new) {
            code_page::set_system(page);
        }
        let found = match source {
            ImportSource::MobaXterm if cfg!(windows) => {
                installed_moba_ini(std::env::var_os("APPDATA").map(Into::into), &|p| {
                    p.is_file()
                })
            }
            _ => None,
        };
        let card = pick_card(source, found, cx.can_select_mixed_files_and_dirs());
        self.ask(card, window, cx);
    }

    /// The system's file dialog for an import. `second`: the card's other button asked for it.
    pub(super) fn pick_import(
        &mut self,
        source: ImportSource,
        second: bool,
        cx: &mut Context<Self>,
    ) {
        let prompt = match source {
            ImportSource::MobaXterm => tr!("Import MobaXterm sessions"),
            ImportSource::Putty => tr!("Import PuTTY sessions (.reg or sessions folder)"),
            ImportSource::SecureCrt => tr!("Import SecureCRT sessions (XML or Config folder)"),
            ImportSource::Xshell => tr!("Import Xshell sessions (.xsh or Sessions folder)"),
            ImportSource::WindTerm => tr!("Import WindTerm sessions (user.sessions)"),
            ImportSource::Csv => tr!("Import a CSV table"),
            _ => tr!("Import from another program"),
        };
        let (files, directories) = pick_kinds(source, second, cx.can_select_mixed_files_and_dirs());
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files,
            directories,
            multiple: false,
            prompt: Some(gpui::SharedString::new_static(prompt)),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            if let Some(path) = paths.into_iter().next() {
                let _ = this.update(cx, |ws, cx| ws.read_import(source, path, cx));
            }
        })
        .detach();
    }

    /// Reads and parses the file or folder off the UI thread, then shows the summary.
    pub(super) fn read_import(
        &mut self,
        source: ImportSource,
        path: std::path::PathBuf,
        cx: &mut Context<Self>,
    ) {
        // The import's question is the main window's (issue #342, Fable M-5: not tied to the window that asked).
        cx.spawn(async move |this, cx| {
            let parsed = cx
                .background_spawn(async move { parse_import(source, &path) })
                .await;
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
        if self.import_step_waits(cx) {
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
                    .chain(p.sealed.iter_mut().map(|(id, _)| id))
                    .chain(p.icons.iter_mut().map(|(id, _)| id)),
            );
        }
        p.quick = Self::new_sets(std::mem::take(&mut p.quick));
        // A table has no IDs: the same session is known by its name, folder, host, user and port.
        if matches!(p.source, ImportSource::Csv) {
            p.known += myxterm_sessions::csv::drop_known(&mut p.entries, store.entries());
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
        let logins_now = LoginIds::read();
        let takes_key = |old: &Entry| {
            old.identity_file.is_none()
                && !old.ssh.ask_sign_in
                && (logins_now.lacks(old) || with_password.contains(&old.id))
        };
        let (mut not_theirs, mut nameless) = (HashSet::new(), HashSet::new());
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
            let nobody = users.get(id.as_str()).is_none_or(|u| u.is_none());
            if nobody
                && saved
                    .get(id.as_str())
                    .is_none_or(|e| takes_password(e, &logins_now))
            {
                nameless.insert(id.clone());
            }
            !nobody
        });
        let no_user = p.entries.iter().filter(|e| nameless.contains(&e.id));
        p.no_user = no_user.map(|e| display_safe(&e.name)).collect();
        p.sealed.retain(|(id, _)| {
            let Some(old) = saved.get(id.as_str()) else {
                return true;
            };
            let same_user = users.get(id.as_str()).is_some_and(|u| **u == old.user);
            if takes_password(old, &logins_now) && !same_user {
                not_theirs.insert(id.clone());
            }
            takes_password(old, &logins_now) && same_user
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
        let late = p
            .stored_keys
            .iter()
            .filter_map(|(id, _)| saved.get(id.as_str()));
        p.prod_keys = late
            .filter(|e| myxterm_sessions::is_prod_tag(e.environment.as_deref()))
            .map(|e| display_safe(&e.name))
            .collect();
        // An icon that was chosen here is never replaced.
        p.icons.retain(|(id, _)| {
            let old = saved.get(id.as_str());
            old.is_none_or(|e| e.look.icon.is_none())
        });
        let icons = p.icons.iter().map(|(id, _)| id);
        p.late_icons = icons
            .filter(|id| saved.contains_key(id.as_str()))
            .cloned()
            .collect();
        // A store that can't be written would leave them in the keychain for nothing.
        if n == 0 && p.late_keys == 0 && !p.sealed.is_empty() && self.can_save() {
            // Only passwords to add: their step says so itself, and what else there is to say.
            let mut notes: Vec<String> = read_from_line(&p).into_iter().collect();
            if p.other_user > 0 {
                notes.push(other_user_line(&p));
            }
            notes.extend(left_out_line(p.source, &p.skipped));
            notes.extend(no_user_line(&p));
            self.add_icons(p.source, std::mem::take(&mut p.icons), cx);
            self.add_quick_sets(p.source, std::mem::take(&mut p.quick), cx);
            let logins = logins(&p);
            return self.ask_passwords(logins, notes, true, window, cx);
        }
        if n == 0 && p.late_keys == 0 {
            self.add_icons(p.source, std::mem::take(&mut p.icons), cx);
            self.add_quick_sets(p.source, std::mem::take(&mut p.quick), cx);
            let m = tr!(
                "{source} import: nothing new to save ({dup} already saved, {skipped} skipped).",
                source = p.source.name(),
                dup = preview.counts.duplicates + p.known,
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
            let m = match no_user_line(&p) {
                Some(line) => format!("{m} {line}"),
                None => m,
            };
            let offered = self.offer_moba_passwords(p.offer.as_ref(), cx);
            let not_taken = p.passwords > 0 && !matches!(p.source, ImportSource::Xshell);
            let m = if !offered && not_taken {
                tr!(
                    ctx = "import summary",
                    "{summary} Its saved passwords were not imported.",
                    summary = m
                )
            } else {
                m
            };
            self.info = Some(m);
            // What couldn't be imported stays on screen until it is dismissed.
            self.banner = left_out_line(p.source, &p.skipped).or(self.banner.take());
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
                prod: p.prod_keys.len(),
                button: if n == 0 {
                    tr!("Choose keys\u{2026}").into()
                } else {
                    tr!("Import {n}", n = n)
                },
                alt: p
                    .encoding_line()
                    .map(|_| tr!("Another encoding").to_string()),
                action: sidebar_tree::ConfirmAction::Import(Box::new(p)),
                at: sidebar_tree::Stop::Cancel,
            },
            window,
            cx,
        );
    }

    /// "Another encoding": the same file read with the next code page, on the same card. The keyboard stays on the
    /// button, so pressing it again goes on through the list and round. A code page that gives only sessions already
    /// saved (an earlier import) is passed over: there would be nothing to ask.
    pub(super) fn import_next_encoding(
        &mut self,
        p: PendingImport,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(Legacy { bytes, page, from }), Some(store)) = (p.legacy, self.store.as_ref())
        else {
            return;
        };
        let mut next = page;
        let p = loop {
            next = next.next();
            let p = PendingImport::mobaxterm(bytes.clone(), Some(next), from.clone());
            if next == page || store.import_preview(&p.entries).counts.added > 0 {
                break p;
            }
        };
        self.ask_import(p, window, cx);
        if let Some(c) = self.tree.confirm.as_mut().filter(|c| c.alt.is_some()) {
            c.at = sidebar_tree::Stop::Alt;
        }
    }

    /// Whether an import is at one of its steps: Xshell's keys or passwords, or the passwords from MobaXterm. It gets the
    /// keyboard back: a second import would replace it, or leave it open while what is typed for it goes elsewhere.
    fn import_step_waits(&mut self, cx: &mut Context<Self>) -> bool {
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
        if let Some((sheet, _)) = &self.moba_sheet {
            let to = sheet.focus_handle(cx);
            self.in_main(cx, move |_, window, cx| window.focus(&to, cx));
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
            return self.import_backed_up(p, true, cx);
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
                        ws.import_backed_up(p, focused, cx);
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

    /// Keeps the present state (Settings > Backups), then writes the sessions.
    fn import_backed_up(&mut self, p: PendingImport, focused: bool, cx: &mut Context<Self>) {
        self.backup_before_import(cx, move |ws, cx| {
            ws.in_main(cx, move |ws, window, cx| {
                ws.finish_import(p, focused, window, cx)
            })
        });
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
        let PendingImport {
            source,
            entries,
            skipped,
            unsupported,
            stored_keys,
            passwords,
            known,
            offer,
            icons,
            quick,
            ..
        } = p;
        // Saved sessions without a key get theirs too; new ones have it in their entry.
        let uses_key: HashSet<&str> = stored_keys.iter().map(|(id, _)| id.as_str()).collect();
        let late: Vec<(String, String)> = entries
            .iter()
            .filter(|e| uses_key.contains(e.id.as_str()))
            .filter_map(|e| Some((e.id.clone(), e.identity_file.clone()?)))
            .collect();
        let saved_ids: HashSet<String> = match &self.store {
            Some(s) if !late.is_empty() => s.entries().iter().map(|e| e.id.clone()).collect(),
            _ => HashSet::new(),
        };
        let new_with_key = late
            .iter()
            .filter(|(id, _)| !saved_ids.contains(id))
            .count();
        let broken = left_out_line(source, &skipped);
        let named = |s: &&Skipped| unusable(s) || unreadable(s);
        let skipped = skipped.iter().filter(|s| !named(s)).count();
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
                let counts = if matches!(source, ImportSource::Csv) {
                    tr!(
                        "{source} import: {sessions}, {dup} already present, {skipped} left out, {unsupported}.",
                        source = source.name(),
                        sessions = added_text,
                        dup = dup + known,
                        skipped = skipped,
                        unsupported = unsupported_text
                    )
                } else {
                    tr!(
                        "{source} import: {sessions}, {dup} already present, {skipped} skipped (session types not imported yet), {unsupported}.",
                        source = source.name(),
                        sessions = added_text,
                        dup = dup,
                        skipped = skipped,
                        unsupported = unsupported_text
                    )
                };
                let logins: Vec<Login> = self.still_same(&logins).cloned().collect();
                let asked = !logins.is_empty() || self.offer_moba_passwords(offer.as_ref(), cx);
                // The password step, if there is one, says what becomes of them.
                let tail = if asked {
                    String::new()
                } else if passwords > 0 {
                    trn!(
                        n = passwords,
                        one = "{n} saved password was not imported: add it as a credential.",
                        other = "{n} saved passwords were not imported: add them as credentials."
                    )
                } else if matches!(source, ImportSource::Xshell) {
                    String::new()
                } else {
                    tr!("No saved passwords were read.").to_string()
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
                self.add_icons(source, icons, cx);
                self.add_quick_sets(source, quick, cx);
                if !logins.is_empty() {
                    self.ask_passwords(logins, Vec::new(), focused, window, cx);
                } else if !asked && focused {
                    self.offer_mouse_habits(source, window, cx);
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

    /// Opens "Passwords from MobaXterm" when a saved session can take one of the file's passwords. Whether it does.
    fn offer_moba_passwords(&mut self, offer: Option<&Arc<Offer>>, cx: &mut Context<Self>) -> bool {
        let (Some(offer), Some(store)) = (offer.cloned(), self.store.as_ref()) else {
            return false;
        };
        let targets = offer.targets(store, &LoginIds::read());
        // One at a time: a second sheet would end with the first one's answer.
        if targets.is_empty() || self.moba_sheet.is_some() {
            return false;
        }
        self.in_main(cx, move |ws, window, cx| {
            let ret = window.focused(cx).filter(|h| *h != ws.menu_focus);
            let sheet =
                cx.new(|cx| crate::moba_passwords::MobaSheet::new(&offer, targets, window, cx));
            let sub = ws.hub_subscribe(&sheet, cx, |ws, sheet, ev, window, cx| {
                if let crate::moba_passwords::SheetEvent::Stored(s) = ev {
                    let from_reg = sheet.read(cx).used_reg_file();
                    ws.moba_stored(s, from_reg, cx);
                }
                if let Some((_, ret)) = ws.moba_sheet.take() {
                    ws.focus_back(ret, window, cx);
                }
                ws.offer_mouse_habits(ImportSource::MobaXterm, window, cx);
                cx.notify();
            });
            ws._subs.push(sub);
            ws.moba_sheet = Some((sheet, ret));
            cx.notify();
        });
        true
    }

    /// Sets of quick commands; one that is here by its name already stays as it is.
    fn add_quick_sets(
        &mut self,
        source: ImportSource,
        sets: Vec<(myxterm_sessions::quick::Set, usize)>,
        cx: &mut Context<Self>,
    ) {
        let n = match self.import_quick(sets, cx) {
            Ok(0) => return,
            Ok(n) => n,
            Err(why) => {
                self.banner = Some(why);
                return;
            }
        };
        // Beside the import's own message, which is still to come.
        let text = trn!(
            n = n,
            one = "{n} quick command came from {source}: see View > Quick commands.",
            other = "{n} quick commands came from {source}: see View > Quick commands.",
            source = source.name()
        );
        self.push_toast(text, cx);
    }

    /// The icons of the user's own, for sessions that are saved by now and have none: also for those of an earlier
    /// import. One change that can be undone; a session's icon is never replaced.
    fn add_icons(
        &mut self,
        source: ImportSource,
        icons: Vec<(String, std::path::PathBuf)>,
        cx: &mut Context<Self>,
    ) {
        let without = |ws: &Self, id: &str| {
            let e = ws.store.as_ref().and_then(|s| s.get(id));
            e.is_some_and(|e| e.look.icon.is_none())
        };
        let mut files: BTreeMap<std::path::PathBuf, Vec<String>> = BTreeMap::new();
        for (id, file) in icons {
            if without(self, &id) {
                files.entry(file).or_default().push(id);
            }
        }
        if files.is_empty() || !self.can_save() {
            return;
        }
        let svg = cx.svg_renderer();
        let work = cx.background_spawn(async move {
            let add = |(file, ids): (std::path::PathBuf, Vec<String>)| {
                (crate::own_icons::add_file(&file, &svg), ids)
            };
            files.into_iter().map(add).collect::<Vec<_>>()
        });
        cx.spawn(async move |ws, cx| {
            let added = work.await;
            let _ = ws.update(cx, |ws, cx| {
                let (mut ops, mut n) = (Vec::new(), 0);
                for (icon, mut ids) in added {
                    match icon {
                        Ok(icon) => {
                            ids.retain(|id| without(ws, id));
                            n += ids.len();
                            ops.push(Op::SetIcon {
                                ids,
                                icon: Some(icon.id()),
                            });
                        }
                        // What the import had to say stays on screen, too.
                        Err(why) => {
                            ws.banner = Some(match ws.banner.take() {
                                Some(said) => format!("{said} {why}"),
                                None => why,
                            });
                        }
                    }
                }
                if n > 0 {
                    let done = trn!(
                        n = n,
                        one = "{n} session has its icon from {source} now",
                        other = "{n} sessions have their icons from {source} now",
                        source = source.name()
                    );
                    // The tree's lock is against dragging, renaming and deleting; an import goes on, as for keys.
                    let locked = std::mem::replace(&mut ws.tree.locked, false);
                    ws.tree_apply_or_say(Op::Batch(ops), done, cx);
                    ws.tree.locked = locked;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Those of `logins` whose session is saved as the import has it, and has no credential.
    fn still_same<'a>(&self, logins: &'a [Login]) -> impl Iterator<Item = &'a Login> {
        let entries = self.store.as_ref().map(|s| s.entries()).unwrap_or_default();
        let saved: HashMap<&str, &Entry> = entries.iter().map(|e| (e.id.as_str(), e)).collect();
        let now = LoginIds::read();
        logins
            .iter()
            .filter(move |l| saved.get(l.id()).is_some_and(|e| l.fits(e, &now)))
    }

    /// The last step: the passwords of sessions that are saved by now.
    pub(super) fn ask_passwords(
        &mut self,
        logins: Vec<Login>,
        notes: Vec<String>,
        focused: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let logins = logins.into_iter().map(|l| {
            let prod = self.is_prod_session(l.id());
            l.marked(prod)
        });
        let logins = logins.collect();
        let sheet = cx.new(|cx| PasswordSheet::new(logins, notes, focused, window, cx));
        let sub = self.hub_subscribe(
            &sheet,
            cx,
            |ws, sheet, ev: &PasswordsEvent, window, cx| {
                if let PasswordsEvent::Stored(done) = ev {
                    let logins = sheet.read(cx).logins();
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
                let hides = matches!(ev, PasswordsEvent::Hidden);
                let had = sheet.read(cx).has_focus(window, cx);
                if !hides {
                    ws.passwords_sheet = None;
                }
                // After that: an open box keeps the keyboard.
                if had {
                    ws.refocus_active(window, cx);
                }
                // The end of the hidden job is nobody's key press: only what the user does here leads to a question.
                if hides || !sheet.read(cx).hidden() {
                    ws.offer_mouse_habits(ImportSource::Xshell, window, cx);
                }
                match ev {
                    PasswordsEvent::Hidden => return cx.notify(),
                    PasswordsEvent::Failed(why) => ws.banner = Some(why.clone()),
                    PasswordsEvent::Skipped { n } => {
                        ws.info = Some(trn!(
                            n = *n,
                            one = "{n} password was not imported. Import the sessions again to add it.",
                            other = "{n} passwords were not imported. Import the sessions again to add them."
                        ));
                    }
                    PasswordsEvent::Stored(_) | PasswordsEvent::Closed => {}
                }
                cx.notify();
            },
        );
        self._subs.push(sub);
        self.passwords_sheet = Some(sheet);
        cx.notify();
    }

    fn is_prod_session(&self, id: &str) -> bool {
        let e = self.store.as_ref().and_then(|s| s.get(id));
        e.is_some_and(|e| myxterm_sessions::is_prod_tag(e.environment.as_deref()))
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
            // One that became PROD wasn't in what the user agreed to.
            let theirs: HashSet<&str> = (ws.still_same(logins))
                .filter(|l| l.prod() || !ws.is_prod_session(l.id()))
                .map(Login::id)
                .collect();
            let links = done.links.iter();
            let links: Vec<(String, String)> = links
                .filter(|(id, _)| theirs.contains(id.as_str()))
                .cloned()
                .collect();
            let saved = match ws.store.as_mut() {
                Some(s) => {
                    let with = |(id, login): &(String, String)| {
                        let mut e = s.get(id)?.clone();
                        e.credential = Some(login.clone());
                        Some(e)
                    };
                    let entries = links.iter().filter_map(with).collect();
                    s.update_many(entries).map_err(|e| e.to_string())
                }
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

    /// Usability review 2026-12-25, finding 4: people who come from MobaXterm, PuTTY or Xshell copy by selecting and
    /// paste with a right click. Asked once, after their sessions are in, and only while both are as MyXterm ships them.
    fn offer_mouse_habits(
        &mut self,
        source: ImportSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let policy = super::settings_page::Policy::current();
        let untouched = !self.copy_on_select
            && self.mouse_paste == crate::app_settings::MousePaste::Off
            && ["copy_on_select", "mouse_paste"]
                .iter()
                .all(|id| policy.lock_of(id).is_none());
        if !untouched
            || match source {
                ImportSource::MobaXterm
                | ImportSource::Putty
                | ImportSource::Kitty
                | ImportSource::SuperPutty
                | ImportSource::Xshell => false,
                ImportSource::SecureCrt
                | ImportSource::WindTerm
                | ImportSource::Csv
                | ImportSource::Other
                | ImportSource::MRemoteNg
                | ImportSource::Remmina
                | ImportSource::Tabby
                | ImportSource::Electerm
                | ImportSource::Rdp
                | ImportSource::RdcMan => true,
            }
            || self.tree.confirm.is_some()
        {
            return;
        }
        self.ask(
            sidebar_tree::Confirm {
                title: tr!(
                    "Copy and paste with the mouse as in {source}?",
                    source = source.name()
                ),
                lines: vec![
                    tr!("Selecting text in a terminal copies it, and a right click pastes. Text of several lines is still shown first.").into(),
                    if crate::platform::IS_MAC {
                        tr!("PROD tabs don't paste with a right click. ⌘ with a right click still opens the menu. Settings > Terminal changes this at any time.")
                    } else {
                        tr!("PROD tabs don't paste with a right click. Ctrl with a right click still opens the menu. Settings > Terminal changes this at any time.")
                    }
                    .into(),
                ],
                prod: 0,
                button: tr!("Turn on").into(),
                alt: None,
                action: sidebar_tree::ConfirmAction::MouseHabits,
                at: sidebar_tree::Stop::Cancel,
            },
            window,
            cx,
        );
    }

    pub(super) fn use_mouse_habits(&mut self, cx: &mut Context<Self>) {
        self.copy_on_select = true;
        self.mouse_paste = crate::app_settings::MousePaste::RightClick;
        crate::terminal_view::set_copy_on_select(true);
        crate::terminal_view::set_mouse_paste(self.mouse_paste);
        self.save_settings();
        cx.notify();
    }

    /// The passwords are in the keychain: the sessions get them, with one write.
    fn moba_stored(
        &mut self,
        s: &crate::moba_passwords::Stored,
        from_reg: bool,
        cx: &mut Context<Self>,
    ) {
        let (linked, unused) = match self.store.as_mut() {
            Some(store) => crate::moba_passwords::link(store, &s.links),
            None => (
                Err(tr!("saved sessions are unavailable").to_owned()),
                s.credentials(),
            ),
        };
        if !unused.is_empty() {
            // Without a session they would only lie in the keychain.
            drop(crate::vault_io::spawn(move || {
                let _one_at_a_time = crate::vault_io::write_lock();
                let mut store = crate::credentials_view::open_store()?;
                for id in &unused {
                    let _ = store.delete(id);
                    crate::vault_io::forget_details(id);
                }
                Ok::<_, String>(())
            }));
        }
        match linked {
            Ok(n) => {
                let mut text = tr!(
                    "Sessions that have a password from MobaXterm now: {n}.",
                    n = n
                );
                if from_reg {
                    text.push(' ');
                    text.push_str(tr!("Delete the .reg file: your passwords are in it."));
                }
                self.info = Some(text);
            }
            Err(e) => {
                self.banner = Some(tr!(
                    "The passwords weren't imported, because the sessions couldn't be saved: {e}",
                    e = e
                ));
                self.credentials_changed(cx);
                return;
            }
        }
        if let Some((stored, of, e)) = &s.failed {
            self.banner = Some(tr!(
                "The {store} took {stored} of {of} passwords: {e}. Import the file again for the rest.",
                store = crate::credentials_view::store_name(),
                stored = stored,
                of = of,
                e = e
            ));
        }
        self.credentials_changed(cx);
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
                "No password was imported, because the sessions can't be saved: {e}. Import them again later.",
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
            "Then the {store} took no more: {why}. Import the sessions again for the rest.",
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
            skipped: vec![skipped("Serial"), skipped("Rlogin"), skipped("Serial")],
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
            ..PendingImport::empty(ImportSource::MobaXterm, std::path::Path::new("/x"))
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
                "3 skipped (2 Serial, 1 Rlogin): these session types aren't imported yet.",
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
                "No saved passwords were read.",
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
            skipped: vec![bad("DC/web\u{202e}"), skipped("SERIAL")],
            unsupported: ["a", "b", "c", "d", "e"].map(String::from).into(),
            ..PendingImport::empty(ImportSource::Xshell, std::path::Path::new("/x"))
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

    #[test]
    fn a_mobaxterm_key_path_is_found_only_where_it_means_something() {
        use std::path::Path;
        let asked = std::cell::RefCell::new(Vec::new());
        let key = |raw: &str, windows: bool| {
            moba_key(
                raw,
                windows,
                Path::new("D:\\Tools\\MobaXterm.ini"),
                Some(Path::new("C:\\Users\\u")),
                &|p| {
                    asked.borrow_mut().push(p.to_string());
                    !p.contains("missing")
                },
            )
        };
        for (raw, file) in [
            ("_CurrentDrive_:\\keys\\id", "D:\\keys\\id"),
            ("_ProfileDir_\\.ssh\\id", "C:\\Users\\u\\.ssh\\id"),
            ("_MyDocuments_\\k.ppk", "C:\\Users\\u\\Documents\\k.ppk"),
            ("E:\\k.ppk", "E:\\k.ppk"),
        ] {
            assert_eq!(key(raw, true).as_deref(), Some(file), "{raw}");
            assert_eq!(key(raw, false), None, "{raw} on macOS and Linux");
        }
        assert_eq!(key("C:\\missing", true), None);
        // Never a question to another computer, or to a folder nobody meant.
        asked.borrow_mut().clear();
        for raw in [
            "\\\\evil.example\\share\\id",
            "//evil.example/share/id",
            "\\\\?\\UNC\\evil.example\\s\\id",
            "_CurrentDrive_\\\\evil.example\\id",
            "id_rsa",
            "C:id",
            "",
        ] {
            assert_eq!(key(raw, true), None, "{raw}");
        }
        assert!(asked.borrow().is_empty(), "{asked:?}");
    }

    #[test]
    fn the_import_card_reads_cyrillic_and_offers_other_encodings() {
        super::hosts_ui_tests::in_profile("workspace::import_view::tests::encoding_child");
    }

    /// Issue #431: names from a Russian Windows are Cyrillic on the card and in the saved sessions; "Another encoding"
    /// reads the same file again and comes round; a Unicode or plain ASCII file has neither the line nor the button.
    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by the_import_card_reads_cyrillic_and_offers_other_encodings"]
    fn encoding_child(cx: &mut gpui::TestAppContext) {
        let file = |folder: &[u8], name: &[u8]| -> Arc<[u8]> {
            let mut b = b"[Bookmarks]\r\nSubRep=".to_vec();
            b.extend_from_slice(folder);
            b.extend_from_slice(b"\r\n");
            b.extend_from_slice(name);
            b.extend_from_slice(
                b"= #109#0%192.0.2.1%22%admin%%-1%-1%%%22%%0%0%0%%%-1%0%0%0%%1080%%0%0%1#Font\r\n",
            );
            b.into()
        };
        // "Серверы" and "Шлюз" in Windows-1251.
        let bytes = file(b"\xD1\xE5\xF0\xE2\xE5\xF0\xFB", b"\xD8\xEB\xFE\xE7");
        let from: Arc<std::path::Path> = std::path::Path::new("MobaXterm.ini").into();
        let (ws, cx) = super::hosts_ui_tests::open(cx, 0);
        ws.update_in(cx, |ws, window, cx| {
            for ascii in [
                file(b"Servers", b"gw"),
                file("Серверы".as_bytes(), "Шлюз".as_bytes()),
            ] {
                ws.ask_import(
                    PendingImport::mobaxterm(ascii, None, from.clone()),
                    window,
                    cx,
                );
                let c = ws.tree.confirm.take().expect("card");
                assert_eq!(c.alt, None);
                assert!(!c.lines.iter().any(|l| l.contains("Names are read as")));
            }
            ws.ask_import(
                PendingImport::mobaxterm(bytes, None, from.clone()),
                window,
                cx,
            );
            let line = |ws: &Workspace| {
                let c = ws.tree.confirm.as_ref().expect("card");
                assert_eq!(c.alt.as_deref(), Some("Another encoding"));
                c.lines
                    .iter()
                    .find(|l| l.contains("Names are read as"))
                    .cloned()
                    .expect("line")
            };
            let first = line(ws);
            assert!(first.contains("Cyrillic (1251): Шлюз, Серверы."), "{first}");
            for i in 1..=code_page::ALL.len() {
                ws.close_confirm(sidebar_tree::Stop::Alt, window, cx);
                assert_eq!(line(ws) == first, i == code_page::ALL.len(), "{i}");
                assert!(
                    ws.tree
                        .confirm
                        .as_ref()
                        .is_some_and(|c| c.at == sidebar_tree::Stop::Alt)
                );
            }
            assert!(
                ws.store.as_ref().expect("store").entries().is_empty(),
                "nothing saved yet"
            );
            ws.close_confirm(sidebar_tree::Stop::Confirm, window, cx);
        });
        cx.run_until_parked();
        ws.read_with(cx, |ws, _| {
            let store = ws.store.as_ref().expect("store");
            assert_eq!(store.entries()[0].name, "Шлюз");
            assert_eq!(store.entries()[0].folder, ["Серверы"]);
        });
    }

    /// One Xshell session is read as in its folder; what was read, and where the keys are looked for, is known.
    #[test]
    fn an_xshell_folder_and_a_file_of_it_are_read_alike() {
        let d = std::env::temp_dir().join(format!("myxterm-read-xshell-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let sessions = d.join("Xshell").join("Sessions");
        let lab = sessions.join("Lab");
        std::fs::create_dir_all(&lab).expect("folder");
        let text = "[CONNECTION]\r\nProtocol=SSH\r\nHost=192.0.2.1\r\nPort=22\r\n[CONNECTION:AUTHENTICATION]\r\n\
                    UserName=ops\r\nUserKey=lab\r\nPassword=made-up\r\n[CONNECTION:SSH]\r\nForwardX11=1\r\n";
        let file = lab.join("web.xsh");
        std::fs::write(&file, text).expect("file");
        let quick = d.join("Xshell").join("QuickButton Files");
        std::fs::create_dir_all(&quick).expect("folder");
        let set =
            "[QuickButton]\r\nButton_0_Name=list\r\nButton_0_Type=1\r\nButton_0_Action=ls\r\n";
        std::fs::write(quick.join("commands.qbl"), set).expect("file");
        let read = |p: &std::path::Path| parse_import(ImportSource::Xshell, p).expect("read");
        let (all, one) = (read(&d), read(&file));
        // Quick commands belong to the folder, not to one session.
        assert_eq!((all.quick.len(), one.quick.len()), (1, 0));
        assert_eq!(all.entries, one.entries);
        assert_eq!(all.stored_keys, one.stored_keys);
        assert_eq!(all.stored_keys, [(all.entries[0].id.clone(), "lab".into())]);
        assert_eq!(
            (&all.chosen, &all.read_from),
            (&sessions, &Some(sessions.clone()))
        );
        assert_eq!((&one.chosen, &one.read_from), (&lab, &None));
        // The passwords have a line of their own; X11 is left off, and that is said.
        assert_eq!((one.passwords, one.sealed.len()), (1, 0));
        assert!(!one.entries[0].ssh.x11);
        assert_eq!(one.unsupported.len(), 1, "{:?}", one.unsupported);
        std::fs::remove_dir_all(&d).expect("clean up");
        assert!(parse_import(ImportSource::Xshell, &file).is_err());
    }

    use crate::workspace::hosts_ui_tests::{in_profile, in_profile_with, open};
    use gpui::{TestAppContext, VisualTestContext};

    fn pending(hosts: &[&str]) -> PendingImport {
        let entries: Vec<Entry> = hosts
            .iter()
            .map(|h| Entry {
                id: format!("xshell:{h}"),
                name: h.to_string(),
                host: h.to_string(),
                user: Some("ops".into()),
                ..Entry::default()
            })
            .collect();
        PendingImport {
            stored_keys: entries
                .iter()
                .map(|e| (e.id.clone(), "lab".into()))
                .collect(),
            entries,
            ..PendingImport::empty(ImportSource::Xshell, std::path::Path::new("/nowhere"))
        }
    }

    type Ws<'a> = &'a Entity<Workspace>;

    #[test]
    fn quick_commands_come_along_once() {
        in_profile("workspace::import_view::tests::quick_child");
    }

    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by quick_commands_come_along_once"]
    fn quick_child(cx: &mut TestAppContext) {
        use myxterm_sessions::quick::{Colour, Command, Quick, Set, To, What, path};
        let (ws, cx) = open(cx, 1);
        let import = || {
            let mut p = pending(&["a"]);
            p.stored_keys.clear();
            let command = |name: &str| Command {
                name: name.into(),
                description: String::new(),
                colour: Colour::Default,
                what: What::Text("x".into()),
                to: To::Current,
            };
            let set = |name: &str| Set {
                name: name.into(),
                commands: vec![command("one"), command("two")],
            };
            p.quick = vec![(set("Main"), 1), (set("Default"), 0)];
            p
        };
        let sets = || {
            let q = Quick::load(&path().expect("folder")).expect("readable");
            let set = |s: &Set| (s.name.clone(), s.commands.len());
            q.sets.iter().map(set).collect::<Vec<_>>()
        };
        for (stop, want) in [
            (sidebar_tree::Stop::Cancel, vec![("Default".to_string(), 0)]),
            // An empty set takes the commands of one with its name.
            (
                sidebar_tree::Stop::Confirm,
                vec![("Default".to_string(), 2), ("Main".to_string(), 2)],
            ),
        ] {
            ws.update_in(cx, |ws, window, cx| {
                ws.ask_import(import(), window, cx);
                let lines = ws.tree.confirm.as_ref().expect("asks").lines.join("\n");
                assert!(lines.contains("4 quick commands come along"), "{lines}");
                assert!(lines.contains("1 quick command can't"), "{lines}");
                ws.close_confirm(stop, window, cx);
            });
            cx.run_until_parked();
            assert_eq!(sets(), want);
        }
        // Again: what the user changed since stays, and nothing comes twice.
        let mut q = Quick::load(&path().expect("folder")).expect("readable");
        q.sets[1].commands.pop();
        q.save(&path().expect("folder")).expect("saved");
        ws.update_in(cx, |ws, window, cx| ws.ask_import(import(), window, cx));
        cx.run_until_parked();
        assert_eq!(sets()[1], ("Main".to_string(), 1));
        assert_eq!(sets().len(), 2);
    }

    #[test]
    fn own_icons_come_along_and_never_replace_one() {
        in_profile("workspace::import_view::tests::own_icons_child");
    }

    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by own_icons_come_along_and_never_replace_one"]
    fn own_icons_child(cx: &mut TestAppContext) {
        use crate::own_icons::tests::file;
        let (ws, cx) = open(cx, 1);
        let red = file("red.png", 40, 40, [200, 30, 40, 255]);
        let import = |hosts: &[&str], icons: &[&str]| {
            let mut p = pending(hosts);
            p.stored_keys.clear();
            p.icons = icons
                .iter()
                .map(|h| (format!("xshell:{h}"), red.clone()))
                .collect();
            p
        };
        let icons = |cx: &mut VisualTestContext| {
            ws.read_with(cx, |ws, _| {
                let entries = ws.saved_entries().iter();
                let ours = entries.filter(|e| e.id.starts_with("xshell:"));
                let mut v: Vec<(String, Option<String>)> = ours
                    .map(|e| (e.name.clone(), e.look.icon.clone()))
                    .collect();
                v.sort();
                v
            })
        };
        // Cancel saves nothing, no copy of the picture either.
        ws.update_in(cx, |ws, window, cx| {
            ws.ask_import(import(&["a", "b"], &["a"]), window, cx);
            ws.close_confirm(sidebar_tree::Stop::Cancel, window, cx);
        });
        cx.run_until_parked();
        assert_eq!(icons(cx), []);
        assert_eq!(crate::own_icons::with_own(Vec::new()).len(), 1);
        // Import: the new session has its icon.
        ws.update_in(cx, |ws, window, cx| {
            ws.ask_import(import(&["a", "b"], &["a"]), window, cx);
            ws.close_confirm(sidebar_tree::Stop::Confirm, window, cx);
        });
        cx.run_until_parked();
        let [(_, Some(own)), (_, None)] = &icons(cx)[..] else {
            panic!("{:?}", icons(cx))
        };
        // The same folder again, with one more icon: a saved session without one gets it, the other keeps the one it
        // has by now.
        let a = "xshell:a".to_string();
        ws.update_in(cx, |ws, window, cx| {
            let op = Op::SetIcon {
                ids: vec![a.clone()],
                icon: Some("router".into()),
            };
            ws.tree_apply_or_say(op, "changed".into(), cx);
            ws.ask_import(import(&["a", "b"], &["a", "b"]), window, cx);
        });
        cx.run_until_parked();
        let want = [
            ("a".into(), Some("router".into())),
            ("b".into(), Some(own.clone())),
        ];
        assert_eq!(icons(cx), want);
        // The question says which saved sessions change: not "left as they are" for one that gets its icon.
        let lines = |new: &[&str], icons: &[&str], cx: &mut VisualTestContext| {
            ws.update_in(cx, |ws, window, cx| {
                ws.ask_import(import(new, icons), window, cx);
                let lines = ws.tree.confirm.as_ref().expect("asks").lines.join("\n");
                ws.close_confirm(sidebar_tree::Stop::Cancel, window, cx);
                lines
            })
        };
        ws.update(cx, |ws, cx| {
            let op = Op::SetIcon {
                ids: vec!["xshell:b".into()],
                icon: None,
            };
            ws.tree_apply_or_say(op, "none".into(), cx);
        });
        let said = lines(&["a", "b", "c"], &["a", "b", "c"], cx);
        assert!(said.contains("1 saved session gets its icon"), "{said}");
        assert!(said.contains("1 already saved: left as it is."), "{said}");
        // A locked tree is about moving and renaming: the import isn't refused half way.
        ws.update_in(cx, |ws, window, cx| {
            ws.tree.locked = true;
            ws.ask_import(import(&["b"], &["b"]), window, cx);
        });
        cx.run_until_parked();
        assert_eq!(icons(cx)[1], ("b".into(), Some(own.clone())));
        ws.update(cx, |ws, _| assert!(std::mem::take(&mut ws.tree.locked)));
        // Undo takes the icon back, not the session.
        ws.update(cx, |ws, cx| ws.tree_undo(None, cx));
        assert_eq!(icons(cx)[1], ("b".into(), None));
    }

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
        in_profile_with(
            "workspace::import_view::tests::import_with_passwords",
            &[("MYXTERM_DEMO", "1")],
        );
    }

    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by passwords_are_offered_after_the_import_and_again_later"]
    fn import_with_passwords(cx: &mut TestAppContext) {
        use crate::import_passwords::Stored;
        const SEALED: usize = 48;
        let (ws, cx) = open(cx, 0);
        // The logins of this test are saved ones: only their rows are looked at.
        let (dir, _) = crate::credentials_view::store_place().expect("a place");
        std::fs::create_dir_all(&dir).unwrap();
        let row = |id| format!("[[credentials]]\nid = \"{id}\"\nlabel = \"{id}\"\n");
        let rows = ["c-a", "c-b", "c-2", "c-3"].map(row).concat();
        std::fs::write(dir.join("credentials.toml"), format!("version = 1\n{rows}")).unwrap();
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
        // Whether the last question is there; it is answered with Cancel.
        let asked_about_the_mouse = |cx: &mut VisualTestContext| {
            ws.update_in(cx, |ws, window, cx| {
                let action = ws.tree.confirm.as_ref().map(|c| &c.action);
                let asked = matches!(action, Some(sidebar_tree::ConfirmAction::MouseHabits));
                if asked {
                    ws.close_confirm(sidebar_tree::Stop::Cancel, window, cx);
                }
                asked
            })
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
            asked_about_the_mouse(cx)
        };
        let credentials = |cx: &mut VisualTestContext| -> Vec<Option<String>> {
            // The demo profile has sessions of its own.
            ws.read_with(cx, |ws, _| {
                let entries = ws.store.as_ref().unwrap().entries().iter();
                (entries.filter(|e| e.id.starts_with("xshell:")))
                    .map(|e| e.credential.clone())
                    .collect()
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
            credentials(cx).len(),
            2,
            "saved before the passwords are asked for"
        );
        assert!(!asked_about_the_mouse(cx), "not before the last step ends");
        assert!(end(PasswordsEvent::Skipped { n: 2 }, cx));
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
            let logins = ws.passwords_sheet.as_ref().unwrap().read(cx).logins();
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
        let _ = end(PasswordsEvent::Closed, cx);
        // The rest, and then nothing is left to ask.
        again(cx);
        let rest = Stored {
            links: vec![("xshell:b.example".into(), "c-2".into())],
            sealed: 1,
            ..Stored::default()
        };
        let _ = end(PasswordsEvent::Stored(rest), cx);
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
        assert!(asked_about_the_mouse(cx), "the user is done with it");
        let done = Stored {
            links: vec![("xshell:a.example-2".into(), "c-3".into())],
            ..Stored::default()
        };
        let asked = end(PasswordsEvent::Stored(done.clone()), cx);
        assert!(!asked, "nothing comes up while the user is elsewhere");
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
        let _ = end(PasswordsEvent::Stored(done), cx);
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

    /// The Xshell sessions `hosts` with a password each.
    fn with_passwords(hosts: &[&str]) -> PendingImport {
        let mut p = pending(hosts);
        p.stored_keys.clear();
        let sealed = |e: &Entry| (e.id.clone(), Sealed::parse(&"A".repeat(48)).unwrap());
        p.sealed = p.entries.iter().map(sealed).collect();
        p
    }

    #[test]
    fn a_password_without_a_user_name_is_named_and_stays_behind() {
        in_profile("workspace::import_view::tests::no_user_child");
    }

    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by a_password_without_a_user_name_is_named_and_stays_behind"]
    fn no_user_child(cx: &mut TestAppContext) {
        let (ws, cx) = open(cx, 0);
        let import = || {
            let mut p = with_passwords(&["a.example", "b.example"]);
            p.entries[1].user = None;
            p
        };
        const SAID: &str = "1 saved password isn't imported, because its session has no user name";
        ws.update_in(cx, |ws, window, cx| {
            ws.ask_import(import(), window, cx);
            let lines = ws.tree.confirm.as_ref().expect("asks").lines.join("\n");
            assert!(lines.contains("1 session has a saved password"), "{lines}");
            assert!(lines.contains(&format!("{SAID}: b.example.")), "{lines}");
            ws.close_confirm(sidebar_tree::Stop::Confirm, window, cx);
        });
        cx.run_until_parked();
        let sheet = ws.read_with(cx, |ws, _| ws.passwords_sheet.clone().expect("asks"));
        let ids = sheet.read_with(cx, |s, _| {
            let logins = s.logins();
            logins
                .iter()
                .map(|l| l.id().to_string())
                .collect::<Vec<_>>()
        });
        assert_eq!(ids, ["xshell:a.example"]);
        sheet.update(cx, |_, cx| cx.emit(PasswordsEvent::Skipped { n: 1 }));
        cx.run_until_parked();
        // Again, with nothing else to import: it is said all the same.
        ws.update_in(cx, |ws, window, cx| {
            ws.close_confirm(sidebar_tree::Stop::Cancel, window, cx);
            let mut p = import();
            p.sealed.remove(0);
            ws.ask_import(p, window, cx);
        });
        cx.run_until_parked();
        assert!(ws.read_with(cx, |ws, _| ws.passwords_sheet.is_none()));
        assert!(info(&ws, cx).contains(SAID), "{}", info(&ws, cx));
    }

    #[test]
    fn a_form_left_open_does_not_take_the_imported_password_away() {
        in_profile("workspace::import_view::tests::stale_form_child");
    }

    /// The last step was hidden while it stores the passwords, and a session is opened for editing meanwhile. Then the
    /// sessions get their logins ("1 session signs in with its password from Xshell now"). Save in that form writes the
    /// session without it.
    #[gpui::test]
    #[ignore = "started by its parent in a throw-away profile"]
    fn stale_form_child(cx: &mut TestAppContext) {
        let (ws, cx) = open(cx, 0);
        ws.update_in(cx, |ws, window, cx| {
            ws.ask_import(with_passwords(&["a.example"]), window, cx);
            ws.close_confirm(sidebar_tree::Stop::Confirm, window, cx);
        });
        cx.run_until_parked();
        let sheet = ws.read_with(cx, |ws, _| ws.passwords_sheet.clone().expect("asked"));
        sheet.update(cx, |s, cx| s.hide_for_test(cx));
        cx.run_until_parked();
        let id = "xshell:a.example".to_string();
        ws.update_in(cx, |ws, window, cx| {
            ws.tree.confirm = None;
            ws.open_editor(Some(id.clone()), Vec::new(), window, cx);
        });
        cx.run_until_parked();
        let done = Stored {
            links: vec![(id.clone(), "c-1".into())],
            ..Stored::default()
        };
        sheet.update(cx, |_, cx| cx.emit(PasswordsEvent::Stored(done)));
        cx.run_until_parked();
        let its = |cx: &mut VisualTestContext| {
            ws.read_with(cx, |ws, _| ws.entry_by_id(&id).cloned().unwrap().credential)
        };
        assert_eq!(its(cx).as_deref(), Some("c-1"));
        let ed = ws.read_with(cx, |ws, _| ws.editor.clone().expect("open"));
        ed.update(cx, |ed, cx| ed.press_save_for_test(cx));
        cx.run_until_parked();
        let (open, said) = ws.read_with(cx, |ws, _| (ws.editor.is_some(), ws.banner.is_some()));
        assert!(
            its(cx).is_some() || open || said,
            "the session has no login any more, and nothing is said"
        );
    }

    #[test]
    fn prod_sessions_get_a_password_or_key_only_when_that_is_said() {
        in_profile("workspace::import_view::tests::prod_child");
    }

    /// A session of an earlier import is PROD by now and has no login. The same folder is imported again: the question
    /// names the session that would get a key, and the password step leaves it out until a box is ticked.
    #[gpui::test]
    #[ignore = "started by its parent in a throw-away profile"]
    fn prod_child(cx: &mut TestAppContext) {
        let (ws, cx) = open(cx, 0);
        ws.update(cx, |ws, _| {
            let mut e = pending(&["db.example"]).entries.remove(0);
            e.environment = Some("prod".into());
            let store = ws.store.as_mut().unwrap();
            store.import(vec![e]).unwrap();
        });
        // The key: the question before.
        ws.update_in(cx, |ws, window, cx| {
            ws.ask_import(pending(&["db.example"]), window, cx);
        });
        ws.update_in(cx, |ws, window, cx| {
            let c = ws.tree.confirm.as_ref().expect("asks");
            let lines = c.lines.join(" ");
            assert_eq!(c.prod, 1);
            assert!(lines.contains("a PROD session: db.example"), "{lines}");
            ws.close_confirm(sidebar_tree::Stop::Cancel, window, cx);
        });
        // The password.
        ws.update_in(cx, |ws, window, cx| {
            ws.ask_import(with_passwords(&["db.example"]), window, cx);
        });
        let sheet = ws.read_with(cx, |ws, _| ws.passwords_sheet.clone().expect("asks"));
        let done = Stored {
            links: vec![("xshell:db.example".into(), "c-1".into())],
            ..Stored::default()
        };
        for ticked in [false, true] {
            let logins = sheet.read_with(cx, |s, _| s.logins());
            assert_eq!(logins.len(), usize::from(ticked));
            ws.update(cx, |ws, cx| ws.link_passwords(&done, &logins, cx));
            let e = ws.read_with(cx, |ws, _| ws.entry_by_id("xshell:db.example").cloned());
            assert_eq!(e.unwrap().credential.is_some(), ticked);
            sheet.update(cx, |s, _| s.tick_prod_for_test());
        }
        // One that became PROD while the step was open wasn't agreed to.
        let l = Login::new(
            &pending(&["b"]).entries[0],
            Sealed::parse(&"A".repeat(48)).unwrap(),
        );
        ws.update(cx, |ws, cx| {
            let mut e = pending(&["b"]).entries.remove(0);
            e.environment = Some("prod".into());
            ws.store.as_mut().unwrap().import(vec![e]).unwrap();
            let done = Stored {
                links: vec![("xshell:b".into(), "c-1".into())],
                ..Stored::default()
            };
            ws.link_passwords(&done, &[l], cx);
            assert_eq!(ws.entry_by_id("xshell:b").unwrap().credential, None);
        });
    }

    #[test]
    fn a_session_whose_login_was_deleted_gets_its_password_again() {
        in_profile_with(
            "workspace::import_view::tests::deleted_login_child",
            &[("MYXTERM_DEMO", "1")],
        );
    }

    /// The login of an imported session was deleted (Credentials > Delete, Forget password in another session, or "Remove
    /// unconfirmed"). The session asks for its password now. Importing again "offers them the password they
    /// still lack" (CHANGELOG, and what Skip says).
    #[gpui::test]
    #[ignore = "started by its parent in a throw-away profile"]
    fn deleted_login_child(cx: &mut TestAppContext) {
        let (ws, cx) = cx.add_window_view(Workspace::new);
        cx.simulate_resize(gpui::size(px(1200.0), px(800.0)));
        cx.run_until_parked();
        let store = crate::credentials_view::open_store().expect("store");
        assert!(store.get("c-0123456789abcdef").is_none(), "deleted");
        ws.update(cx, |ws, _| {
            let mut e = pending(&["a.example"]).entries.remove(0);
            e.credential = Some("c-0123456789abcdef".into());
            ws.store.as_mut().unwrap().import(vec![e]).unwrap();
        });
        ws.update_in(cx, |ws, window, cx| {
            ws.ask_import(with_passwords(&["a.example"]), window, cx);
        });
        cx.run_until_parked();
        let sheet = ws.read_with(cx, |ws, _| ws.passwords_sheet.clone());
        let sheet = sheet.unwrap_or_else(|| panic!("it says: {}", info(&ws, cx)));
        // Stored, the new login takes the place of the one that is gone.
        let logins = sheet.read_with(cx, |s, _| s.logins());
        let done = Stored {
            links: vec![("xshell:a.example".into(), "c-1".into())],
            ..Stored::default()
        };
        let (_, complete) = ws.update(cx, |ws, cx| ws.link_passwords(&done, &logins, cx));
        let e = ws.read_with(cx, |ws, _| ws.entry_by_id("xshell:a.example").cloned());
        assert_eq!(
            (complete, e.unwrap().credential.as_deref()),
            (true, Some("c-1"))
        );
    }

    #[test]
    fn the_question_counts_only_quick_commands_that_come_along() {
        in_profile("workspace::import_view::tests::quick_again_child");
    }

    /// Second import of the same folder with one new session: the sets are here, so no quick command comes along.
    #[gpui::test]
    #[ignore = "started by its parent in a throw-away profile"]
    fn quick_again_child(cx: &mut TestAppContext) {
        use myxterm_sessions::quick::{Colour, Command, Set, To, What};
        let (ws, cx) = open(cx, 1);
        let import = |hosts: &[&str]| {
            let mut p = pending(hosts);
            p.stored_keys.clear();
            let command = Command {
                name: "one".into(),
                description: String::new(),
                colour: Colour::Default,
                what: What::Text("x".into()),
                to: To::Current,
            };
            let set = Set {
                name: "Main".into(),
                commands: vec![command],
            };
            p.quick = vec![(set, 0)];
            p
        };
        ws.update_in(cx, |ws, window, cx| {
            ws.ask_import(import(&["a"]), window, cx);
            ws.close_confirm(sidebar_tree::Stop::Confirm, window, cx);
        });
        cx.run_until_parked();
        let lines = ws.update_in(cx, |ws, window, cx| {
            ws.tree.confirm = None;
            ws.ask_import(import(&["a", "b"]), window, cx);
            let lines = ws.tree.confirm.as_ref().expect("asks").lines.join("\n");
            ws.close_confirm(sidebar_tree::Stop::Cancel, window, cx);
            lines
        });
        let more = ws.update(cx, |ws, cx| ws.import_quick(import(&[]).quick, cx));
        assert_eq!(more, Ok(0), "nothing more comes along");
        assert!(!lines.contains("quick command comes along"), "{lines}");
    }

    /// Quick commands with a password in them are named, and what is in them is not said.
    #[test]
    fn quick_commands_with_a_password_are_named() {
        use myxterm_sessions::quick::{Colour, Command, Set, To, What};
        let command = |name: &str, what: What| Command {
            name: name.into(),
            description: String::new(),
            colour: Colour::Default,
            what,
            to: To::Current,
        };
        let program = What::Program {
            path: "/usr/bin/mysql".into(),
            args: "-u root -phunter2".into(),
        };
        let commands = vec![
            command("list", What::Text("ls -la\\n".into())),
            command(
                "api",
                What::Text("cd /srv\\nexport API_TOKEN=hunter2\\n".into()),
            ),
            command("db", program),
        ];
        let mut p = pending(&[]);
        p.quick = vec![(
            Set {
                name: "Main".into(),
                commands,
            },
            0,
        )];
        let lines = quick_lines(&p).join("\n");
        assert!(
            lines.contains("2 of them look") && lines.contains("api; db"),
            "{lines}"
        );
        assert!(
            !lines.contains("hunter2") && !lines.contains("list"),
            "{lines}"
        );
    }

    #[test]
    fn two_sets_of_one_name_both_come_along() {
        in_profile("workspace::import_view::tests::quick_twice_child");
    }

    /// Commands directly in "QuickButton Files" become the set "Xshell"; a folder there can have that name, too, and on
    /// Linux two folders can differ in capitals only. They are one set here.
    #[gpui::test]
    #[ignore = "started by its parent in a throw-away profile"]
    fn quick_twice_child(cx: &mut TestAppContext) {
        use myxterm_sessions::quick::{Quick, path};
        let d = std::env::temp_dir().join(format!("myxterm-quick-twice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let sessions = d.join("Xshell").join("Sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        for (folder, name) in [("", "first"), ("Xshell", "second")] {
            let dir = d.join("Xshell").join("QuickButton Files").join(folder);
            std::fs::create_dir_all(&dir).unwrap();
            let text = format!(
                "[QuickButton]\r\nButton_0_Name={name}\r\nButton_0_Type=1\r\nButton_0_Action=ls\r\n"
            );
            std::fs::write(dir.join("commands.qbl"), text).unwrap();
        }
        let sets = myxterm_sessions::xshell::quick_commands(&sessions);
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(sets.len(), 2);
        let (ws, cx) = open(cx, 1);
        let said = ws.update(cx, |ws, cx| ws.import_quick(sets, cx)).unwrap();
        let q = Quick::load(&path().expect("folder")).expect("readable");
        let kept: Vec<&str> = (q.sets.iter())
            .flat_map(|s| s.commands.iter().map(|c| &*c.name))
            .collect();
        assert_eq!((kept.as_slice(), said), (&["first", "second"][..], 2));
    }

    #[test]
    fn a_session_whose_login_was_deleted_gets_its_key_too() {
        in_profile_with(
            "workspace::import_view::tests::deleted_login_key_child",
            &[("MYXTERM_DEMO", "1")],
        );
    }

    /// The session has no key here, and its login was deleted: it has nothing to sign in with. Xshell has a key for it.
    /// Importing the same folder again offers it.
    #[gpui::test]
    #[ignore = "started by its parent in a throw-away profile"]
    fn deleted_login_key_child(cx: &mut TestAppContext) {
        let (ws, cx) = cx.add_window_view(Workspace::new);
        cx.simulate_resize(gpui::size(px(1200.0), px(800.0)));
        cx.run_until_parked();
        ws.update(cx, |ws, _| {
            let mut e = pending(&["a.example"]).entries.remove(0);
            e.credential = Some("c-0123456789abcdef".into());
            ws.store.as_mut().unwrap().import(vec![e]).unwrap();
        });
        ws.update_in(cx, |ws, window, cx| {
            ws.ask_import(pending(&["a.example"]), window, cx);
        });
        cx.run_until_parked();
        let asked = ws.read_with(cx, |ws, _| {
            ws.tree.confirm.as_ref().map(|c| c.title.clone())
        });
        assert_eq!(
            asked.as_deref(),
            Some("Add the SSH key of 1 saved session?"),
            "it says: {}",
            info(&ws, cx)
        );
    }

    #[test]
    fn enter_goes_through_the_encodings() {
        in_profile("workspace::import_view::tests::encodings_by_key_child");
    }

    /// "Another encoding": the keyboard stays on the button, so pressing it again goes on through the list. Three presses
    /// a second are three steps.
    #[gpui::test]
    #[ignore = "started by its parent in a throw-away profile"]
    fn encodings_by_key_child(cx: &mut TestAppContext) {
        use crate::held_key::HeldKeys;
        let mut b = b"[Bookmarks]\r\nSubRep=\xD1\xE5\xF0\r\n\xD8\xEB\xFE\xE7".to_vec();
        b.extend_from_slice(
            b"= #109#0%192.0.2.1%22%admin%%-1%-1%%%22%%0%0%0%%%-1%0%0%0%%1080%%0%0%1#Font\r\n",
        );
        let bytes: Arc<[u8]> = b.into();
        let from: Arc<std::path::Path> = std::path::Path::new("MobaXterm.ini").into();
        let (ws, cx) = open(cx, 0);
        cx.update(|window, cx| {
            crate::bindings(cx);
            window.activate_window();
        });
        ws.update_in(cx, |ws, window, cx| {
            ws.ask_import(PendingImport::mobaxterm(bytes, None, from), window, cx)
        });
        cx.run_until_parked();
        let line = |cx: &mut VisualTestContext| {
            ws.read_with(cx, |ws, _| {
                let c = ws.tree.confirm.as_ref().expect("card");
                let l = c.lines.iter().find(|l| l.contains("Names are read as"));
                l.cloned().expect("line")
            })
        };
        crate::workspace::hosts_ui_tests::read_question(cx);
        cx.simulate_keystrokes("tab");
        let mut seen = vec![line(cx)];
        for _ in 0..3 {
            cx.simulate_keystrokes("enter");
            HeldKeys::hands_off(cx);
            cx.run_until_parked();
            seen.push(line(cx));
            let third = std::time::Duration::from_millis(333);
            cx.executor().advance_clock(third);
        }
        let steps = seen.windows(2).filter(|w| w[0] != w[1]).count();
        assert_eq!(steps, 3, "{seen:#?}");
        // Import saves something: it waits until the names, read in another way now, can have been looked at.
        cx.simulate_keystrokes("tab enter");
        HeldKeys::hands_off(cx);
        cx.run_until_parked();
        assert!(ws.read_with(cx, |ws, _| ws.tree.confirm.is_some()));
    }

    #[test]
    fn commands_of_a_set_that_is_here_are_not_said_to_be_left_out() {
        in_profile("workspace::import_view::tests::quick_left_child");
    }

    /// Second import of the same folder with one new session: its set is here already, so nothing is said about it. Neither
    /// about the menu command in it, which couldn't come along the first time.
    #[gpui::test]
    #[ignore = "started by its parent in a throw-away profile"]
    fn quick_left_child(cx: &mut TestAppContext) {
        use myxterm_sessions::quick::{Colour, Command, Set, To, What};
        let (ws, cx) = open(cx, 1);
        let import = |hosts: &[&str]| {
            let mut p = pending(hosts);
            p.stored_keys.clear();
            let command = Command {
                name: "one".into(),
                description: String::new(),
                colour: Colour::Default,
                what: What::Text("x".into()),
                to: To::Current,
            };
            let set = Set {
                name: "Main".into(),
                commands: vec![command],
            };
            p.quick = vec![(set, 1)];
            p
        };
        let said = |p: PendingImport, stop, cx: &mut VisualTestContext| {
            let lines = ws.update_in(cx, |ws, window, cx| {
                ws.tree.confirm = None;
                ws.ask_import(p, window, cx);
                let lines = ws.tree.confirm.as_ref().expect("asks").lines.join("\n");
                ws.close_confirm(stop, window, cx);
                lines
            });
            cx.run_until_parked();
            lines
        };
        use sidebar_tree::Stop;
        let first = said(import(&["a"]), Stop::Confirm, cx);
        assert!(first.contains("1 quick command can't"), "{first}");
        let second = said(import(&["a", "b"]), Stop::Cancel, cx);
        assert!(!second.contains("quick command"), "{second}");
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
        let parse = &src[src.find("\nfn parse_import(").expect("parse_import")..];
        assert!(!parse[..parse.find("\n}\n").unwrap()].contains(".import("));
        for f in [
            "import_sessions",
            "pick_import",
            "read_import",
            "ask_import",
            "import_confirmed",
        ] {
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
        assert!(body("import_backed_up").contains("ws.finish_import(p, focused, window, cx)"));
    }
}

#[cfg(test)]
mod start_tests {
    use super::*;
    use crate::app_settings::MousePaste;
    use gpui::TestAppContext;
    use std::path::{Path, PathBuf};

    #[test]
    fn an_installed_mobaxterm_is_found_only_where_it_is() {
        let base = PathBuf::from("roaming");
        let ini = base.join("MobaXterm").join("MobaXterm.ini");
        let there = |p: &Path| p == ini;
        assert_eq!(
            installed_moba_ini(Some(base.clone()), &there),
            Some(ini.clone())
        );
        assert_eq!(installed_moba_ini(Some(base), &|_| false), None);
        assert_eq!(installed_moba_ini(None, &|_| true), None);
        for s in [
            ImportSource::MobaXterm,
            ImportSource::Putty,
            ImportSource::SecureCrt,
            ImportSource::Xshell,
            ImportSource::WindTerm,
            ImportSource::Csv,
            ImportSource::Other,
        ] {
            assert!(!where_to_find(s).is_empty(), "{}", s.name());
        }
    }

    /// BUG-235: where the system's dialog shows either files or folders, the card has a button for each.
    #[test]
    fn a_file_and_a_folder_can_both_be_chosen_everywhere() {
        for s in [
            ImportSource::Putty,
            ImportSource::SecureCrt,
            ImportSource::Xshell,
        ] {
            let card = pick_card(s, None, false);
            let mut both = [Some(card.button), card.alt];
            both.sort();
            let want = ["Choose file\u{2026}", "Choose folder\u{2026}"];
            assert_eq!(both, want.map(|b| Some(b.to_string())), "{}", s.name());
            assert_eq!(pick_card(s, None, true).alt, None, "one dialog for both");
        }
        for mixed in [true, false] {
            assert_eq!(pick_card(ImportSource::WindTerm, None, mixed).alt, None);
            let csv = pick_card(ImportSource::Csv, None, mixed);
            assert_eq!(csv.alt.as_deref(), Some("Save a template\u{2026}"));
        }
    }

    /// BUG-236: what couldn't be read is named with its reason, apart from the session types nobody imports yet.
    #[test]
    fn unreadable_files_are_named() {
        let skip = |name: &str, kind: &str| Skipped {
            name: name.into(),
            kind: kind.into(),
            reason: "Permission denied".into(),
        };
        let bad = myxterm_sessions::putty::UNREADABLE;
        let all = [skip("DC/a.ini", bad), skip("con", "Serial")];
        assert_eq!(
            unreadable_line(&all).as_deref(),
            Some("1 couldn't be read: DC/a.ini (Permission denied).")
        );
        assert_eq!(unreadable_line(&all[1..]), None);
    }

    /// "Other programs…": the content of the chosen file says whose it is, and the card names that program.
    #[test]
    fn another_programs_file_is_told_by_its_content() {
        let dir = std::env::temp_dir().join(format!("myxterm-other-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("anything.dat");
        std::fs::write(&path, "full address:s:192.0.2.80\r\n").expect("write");
        let p = parse_import(ImportSource::Other, &path);
        // Xshell's has the steps of its own entry: the key is asked for.
        let xsh = "[SessionInfo]\r\nVersion=8.1\r\n[CONNECTION]\r\nProtocol=SSH\r\nPort=22\r\nHost=192.0.2.81\r\n[CONNECTION:AUTHENTICATION]\r\nUserName=ops\r\nUserKey=lab\r\n";
        std::fs::write(&path, xsh).expect("write");
        let x = parse_import(ImportSource::Other, &path);
        std::fs::write(&path, "nothing known").expect("write");
        let none = parse_import(ImportSource::Other, &path);
        std::fs::remove_dir_all(&dir).ok();
        let Ok(p) = p else {
            panic!("an .rdp file under another name");
        };
        assert_eq!(
            (p.source.name(), p.entries.len()),
            ("Remote Desktop files", 1)
        );
        let x = x.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((x.source.name(), x.stored_keys.len()), ("Xshell", 1));
        assert!(none.is_err_and(|e| e.contains("doesn't recognise")));
    }

    #[test]
    fn import_says_where_the_file_is_and_asks_about_the_mouse() {
        super::hosts_ui_tests::in_profile("workspace::import_view::start_tests::start_child");
    }

    /// BUG-269: no question of an import destroys anything, so none has the red button; and its two or three buttons
    /// are always in one language.
    #[test]
    fn import_questions_look_harmless_and_speak_one_language() {
        use super::ButtonKind;
        use myxterm_l10n::{Lang, with_lang};
        for (source, found, mixed) in [
            (ImportSource::Other, None, false),
            (ImportSource::Other, None, true),
            (ImportSource::Csv, None, false),
            (ImportSource::MobaXterm, Some("MobaXterm.ini".into()), false),
        ] {
            let card = || {
                let c = pick_card(source, found.clone(), mixed);
                let kind = c.action.ok_kind();
                assert!(kind == ButtonKind::Primary, "{}", c.button);
                (c.button, c.alt, c.action.cancel_label())
            };
            let (ok, alt, cancel) = card();
            for lang in Lang::SHIPPED.into_iter().filter(|l| *l != Lang::En) {
                let there = with_lang(lang, card);
                assert_ne!(there.0, ok, "{lang:?}");
                assert!(alt.is_none() || there.1 != alt, "{lang:?}");
                assert_ne!(there.2, cancel, "{lang:?}");
            }
        }
    }

    /// The first card saves nothing; after the import the mouse question comes, changes nothing on Cancel, sets both
    /// habits on Turn on, and isn't asked again once they are set.
    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by import_says_where_the_file_is_and_asks_about_the_mouse"]
    fn start_child(cx: &mut TestAppContext) {
        use sidebar_tree::{ConfirmAction, Stop};
        let (ws, cx) = super::hosts_ui_tests::open(cx, 0);
        let file = |n: usize| {
            format!(
                "[Bookmarks]\r\nSubRep=\r\nImgNum=42\r\nsw{n}= #109#0%192.0.2.{n}%22%admin%%-1%-1%%%22%%0%0%0%%%-1%0%0%0%%1080%%0%0%1#F\r\n"
            )
        };
        ws.update_in(cx, |ws, window, cx| {
            ws.import_sessions(ImportSource::Putty, window, cx);
            let card = ws.tree.confirm.as_ref().expect("the first card");
            assert!(matches!(card.action, ConfirmAction::PickImport(..)));
            assert!(card.lines.iter().any(|l| l.contains("reg export")));
            ws.close_confirm(Stop::Cancel, window, cx);
            assert!(ws.tree.confirm.is_none());
            // BUG-234: Tab walks the question's buttons.
            crate::bindings(cx);
            ws.import_sessions(ImportSource::Csv, window, cx);
        });
        cx.run_until_parked();
        let at = |cx: &mut gpui::VisualTestContext| {
            ws.read_with(cx, |ws, _| ws.tree.confirm.as_ref().map(|c| c.at))
        };
        assert_eq!(at(cx), Some(Stop::Confirm));
        cx.simulate_keystrokes("tab");
        assert_eq!(at(cx), Some(Stop::Cancel));
        cx.simulate_keystrokes("shift-tab");
        assert_eq!(at(cx), Some(Stop::Confirm));
        cx.simulate_keystrokes("shift-tab");
        assert_eq!(at(cx), Some(Stop::Alt));
        cx.simulate_keystrokes("escape");
        crate::held_key::HeldKeys::hands_off(cx);
        assert_eq!(at(cx), None);
        // The longest question in the smallest window: its text scrolls, the sheet and its buttons stay inside.
        cx.simulate_resize(gpui::size(px(600.0), px(300.0)));
        ws.update_in(cx, |ws, window, cx| {
            ws.import_sessions(ImportSource::Other, window, cx)
        });
        cx.run_until_parked();
        let sheet = cx.debug_bounds("tree-confirm-sheet").expect("the sheet");
        let lines = cx.debug_bounds("tree-confirm-lines").expect("its text");
        let ok = cx.debug_bounds("tree-confirm-ok").expect("its button");
        assert!(
            sheet.top() >= px(0.0) && sheet.bottom() <= px(300.0),
            "{sheet:?}"
        );
        assert!(lines.size.height > px(40.0), "{lines:?}");
        assert!(ok.top() >= lines.bottom() && ok.bottom() <= sheet.bottom());
        cx.simulate_resize(gpui::size(px(1100.0), px(720.0)));
        cx.simulate_keystrokes("escape");
        let import = |n: usize, cx: &mut gpui::VisualTestContext| {
            let p = PendingImport::mobaxterm(
                file(n).into_bytes().into(),
                None,
                Path::new("MobaXterm.ini").into(),
            );
            ws.update_in(cx, |ws, window, cx| ws.finish_import(p, true, window, cx));
            cx.run_until_parked();
        };
        let asked = |cx: &mut gpui::VisualTestContext| {
            ws.read_with(cx, |ws, _| {
                matches!(
                    ws.tree.confirm.as_ref().map(|c| &c.action),
                    Some(ConfirmAction::MouseHabits)
                )
            })
        };
        let answer = |stop: Stop, cx: &mut gpui::VisualTestContext| {
            ws.update_in(cx, |ws, window, cx| ws.close_confirm(stop, window, cx));
            ws.read_with(cx, |ws, _| (ws.copy_on_select, ws.mouse_paste))
        };
        import(1, cx);
        assert!(asked(cx));
        assert_eq!(answer(Stop::Cancel, cx), (false, MousePaste::Off));
        ws.update_in(cx, |ws, window, cx| {
            let p = PendingImport::empty(ImportSource::Xshell, Path::new("Sessions"));
            ws.finish_import(p, true, window, cx);
        });
        cx.run_until_parked();
        assert!(asked(cx), "Xshell's users have these habits, too");
        assert_eq!(answer(Stop::Cancel, cx), (false, MousePaste::Off));
        import(2, cx);
        assert!(asked(cx));
        assert_eq!(answer(Stop::Confirm, cx), (true, MousePaste::RightClick));
        import(3, cx);
        assert!(!asked(cx), "already on");
        let store = ws.read_with(cx, |ws, _| ws.store.as_ref().map(|s| s.entries().len()));
        assert_eq!(store, Some(3), "the question never holds an import back");
    }
}

#[cfg(test)]
mod password_ui_tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};
    use std::time::Duration;

    // Made up, written by MobaXterm Home 26.7 (see crates/moba-secrets/tests).
    const MASTER: &str = "QA317f75939e97d94fd9ad06ac";
    const PLAIN: &str = "QA21262b9ee4a029de";
    const FILE: &str = "[Bookmarks]\r\nSubRep=\r\nImgNum=42\r\n\
        sw1= #109#0%192.0.2.1%22%[switches]%%-1%-1%%%22%%0%0%0%%%-1%0%0%0%%1080%%0%0%1#F\r\n\
        sw2= #109#0%192.0.2.2%22%[switches]%%-1%-1%%%22%%0%0%0%%%-1%0%0%0%%1080%%0%0%1#F\r\n\
        own= #109#0%192.0.2.3%22%root%%-1%-1%%%22%%0%0%0%%%-1%0%0%0%%1080%%0%0%1#F\r\n\
        [Passwords]\r\nmobauser@mobaserver=_@wcU0YKY+IiMtxEFWBMSQOCgU5eNlnZRzud3ERl4Q2q/XaGZcXdu6M=\r\n\
        [Credentials]\r\nswitches=admin:_@J2wN0TuZSV+zcGVRxY4M99ineXDc4tr4dtR5GsFPsS\r\n";

    #[test]
    fn mobaxterm_passwords_follow_their_sessions() {
        super::hosts_ui_tests::in_profile_with(
            "workspace::import_view::password_ui_tests::passwords_child",
            &[("MYXTERM_DEMO", "1")],
        );
    }

    fn until(
        cx: &mut VisualTestContext,
        what: &str,
        mut ok: impl FnMut(&mut VisualTestContext) -> bool,
    ) {
        let start = std::time::Instant::now();
        loop {
            cx.run_until_parked();
            if ok(cx) {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "{what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// VAULT-103: the sheet opens after the sessions are saved, a wrong master password changes nothing, a right one
    /// gives each session its own credential, marked as imported. Doing it all again offers nothing.
    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by mobaxterm_passwords_follow_their_sessions"]
    fn passwords_child(cx: &mut TestAppContext) {
        let (ws, cx) = super::hosts_ui_tests::open(cx, 0);
        cx.executor().allow_parking();
        cx.update(|window, cx| {
            crate::bindings(cx);
            window.activate_window();
        });
        let import = |cx: &mut VisualTestContext| {
            let p = PendingImport::mobaxterm(
                FILE.as_bytes().to_vec().into(),
                None,
                std::path::Path::new("MobaXterm.ini").into(),
            );
            ws.update_in(cx, |ws, window, cx| ws.finish_import(p, true, window, cx));
            cx.run_until_parked();
        };
        let named = |ws: &Workspace, name: &str| {
            let s = ws.store.as_ref().expect("store");
            let mut all = s
                .entries()
                .iter()
                .filter(|e| e.host.starts_with("192.0.2."));
            all.find(|e| e.name == name).expect("session").clone()
        };
        let creds = || crate::credentials_view::open_store().expect("store");

        // Esc: the sessions stay, nothing else happened.
        import(cx);
        assert!(cx.debug_bounds("moba-main").is_some(), "the sheet is drawn");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        ws.read_with(cx, |ws, _| {
            assert!(ws.moba_sheet.is_none());
            assert!(named(ws, "sw1").credential.is_none());
        });

        // Again: the same sessions are there already, and still without a password.
        import(cx);
        assert!(ws.read_with(cx, |ws, _| ws.moba_sheet.is_some()));
        cx.simulate_input("wrong");
        cx.simulate_keystrokes("enter");
        crate::held_key::HeldKeys::hands_off(cx);
        let sheet = ws.read_with(cx, |ws, _| ws.moba_sheet.as_ref().expect("sheet").0.clone());
        until(cx, "refused", |cx| {
            sheet.read_with(cx, |s, _| s.problem().is_some())
        });
        assert!(creds().list().is_empty());

        cx.simulate_input(MASTER);
        cx.simulate_keystrokes("enter");
        crate::held_key::HeldKeys::hands_off(cx);
        until(cx, "the report", |cx| {
            sheet.read_with(cx, |s, _| s.at_report())
        });
        assert!(creds().list().is_empty(), "not before Import");
        // A second Enter meant for the step before: the report stays.
        cx.simulate_keystrokes("enter");
        crate::held_key::HeldKeys::hands_off(cx);
        cx.run_until_parked();
        assert!(sheet.read_with(cx, |s, _| s.at_report() && !s.is_busy()));
        cx.executor()
            .advance_clock(crate::auth_card::TYPE_AHEAD_GRACE * 2);
        cx.simulate_keystrokes("enter");
        crate::held_key::HeldKeys::hands_off(cx);
        until(cx, "imported", |cx| {
            ws.read_with(cx, |ws, _| ws.moba_sheet.is_none())
        });

        let s = creds();
        let [row] = s.list() else {
            panic!("{:?}", s.list())
        };
        assert!(row.asks_first(), "{row:?}");
        let c = s.details(&row.id).expect("read");
        assert_eq!(c.hosts, ["192.0.2.1", "192.0.2.2"]);
        assert_eq!(c.username.as_deref(), Some("admin"));
        ws.read_with(cx, |ws, _| {
            for name in ["sw1", "sw2"] {
                let e = named(ws, name);
                assert_eq!(e.credential.as_ref(), Some(&row.id), "{name}");
                assert_eq!(e.user.as_deref(), Some("admin"));
            }
            assert!(named(ws, "own").credential.is_none());
        });
        import(cx);
        assert!(
            ws.read_with(cx, |ws, _| ws.moba_sheet.is_none()),
            "nothing left to offer"
        );

        // Neither secret in any file of the profile.
        let mut dirs =
            vec![std::env::temp_dir().join(format!("myxterm-demo-{}", std::process::id()))];
        dirs.extend(myxterm_sessions::data_dir());
        let mut files = 0;
        while let Some(d) = dirs.pop() {
            for f in std::fs::read_dir(d).into_iter().flatten().flatten() {
                if f.path().is_dir() {
                    dirs.push(f.path());
                } else if let Ok(b) = std::fs::read(f.path()) {
                    files += 1;
                    let text = String::from_utf8_lossy(&b);
                    assert!(
                        !text.contains(PLAIN) && !text.contains(MASTER),
                        "{:?}",
                        f.path()
                    );
                }
            }
        }
        assert!(files > 0);
    }
}
