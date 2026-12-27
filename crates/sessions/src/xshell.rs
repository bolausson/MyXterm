//! Read-only Xshell session import (SESS-133): the `Sessions` folder of Xshell's user data folder, one `<name>.xsh`
//! file per session, sub-folders as folders ([`parse_dir`]), or one such file ([`parse_file`]). An exported `.xts` is a
//! ZIP of the same files; it has to be unpacked first.
//!
//! Format, worked out from session files written by Xshell 7.1, 8.0 and 8.1 (there is no public description): UTF-16LE
//! text with a BOM, `[SECTION]` lines and `Key=value` lines. A file of Xshell 5.2 has the same names, in the computer's
//! own code page ([`crate::code_page`]). Other files in the tree are not sessions: `*.xshf` (defaults for new sessions)
//! and `folder*.ini` / `folder.cnf` (whether the folder is expanded). Xshell 5 keeps the defaults in `default.xsh`
//! beside the folders, without a host.
//!
//! What is read ([`WANTED`]; every other key is dropped while reading):
//! - `[CONNECTION]` `Protocol` (`SSH`, `TELNET`, `RDP`; others are skipped and reported: the serial settings are
//!   positions in Xshell's own lists), `Host`, `Port`, `Description` (notes; its line breaks are the four characters
//!   `\r\n`);
//! - `[CONNECTION:AUTHENTICATION]` `UserName`; `UserKey` names a key in Xshell's own key store, not a file, and counts
//!   only while public-key sign-in is on: `AuthMethodList` holds method and switch as two digits, `11` = public key, on;
//! - `[CONNECTION:KEEPALIVE]` `KeepAlive`, `KeepAliveInterval` (seconds);
//! - `[CONNECTION:SSH]` `Compression`, `AgentForwarding`, and `FwdReqCount` rules `FwdReq_<n>_…`: `Incoming` 0 = local,
//!   2 = SOCKS. No sample had another value, so any other is reported, not guessed.
//!
//! Security (REG-025, untrusted input): never panics; size, line, field, depth and session-count limits as in
//! [`crate::putty`]. `Password` is encrypted by Xshell and handed on as it is ([`Import::sealed`]): opening it takes the
//! master password ([`crate::xshell_passwords`]). Of `Passphrase` only whether it is empty is looked at. Login scripts
//! (`ExpectSend_…`) can hold passwords in plain text: their text is never kept. Port forwards arrive on loopback only,
//! whatever the file says. X11 forwarding is on in Xshell unless it is turned off, so it says nothing about what the user
//! wants: it is reported, not applied. Agent forwarding and port forwards are applied and listed in
//! [`Import::carried`], so the import summary names them before anything is saved.

use crate::mobaxterm::path_hash;
use crate::putty::{
    Builder, Fields, Found, MAX_LINE_BYTES, MAX_SESSION_FILE_BYTES, checked, decode_text,
    read_bounded, shown_name,
};
pub use crate::putty::{Import, ImportError, Skipped};
use crate::quick::{self, Colour, Command, Set, To, What};
use crate::securecrt::{Files, walk};
use crate::xshell_passwords::Sealed;
use crate::{
    Engine, Entry, ForwardKind, Kind, MAX_SESSION_FORWARDS, SessionForward, validate_forwards,
};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// The keys kept from a session file, as `section/key` in lower case. Forward rules are matched by [`wanted`].
const WANTED: [&str; 17] = [
    "connection/protocol",
    "connection/host",
    "connection/port",
    "connection/description",
    "connection/usecustomicon",
    "connection/customicon",
    "connection:authentication/username",
    "connection:authentication/userkey",
    "connection:authentication/authmethodlist",
    "connection:authentication/useexpectsend",
    "connection:keepalive/keepalive",
    "connection:keepalive/keepaliveinterval",
    "connection:proxy/proxy",
    "connection:ssh/agentforwarding",
    "connection:ssh/compression",
    "connection:ssh/forwardx11",
    "connection:ssh/remotecommand",
];
const FORWARD: &str = "connection:ssh/fwdreq";
/// Encrypted by Xshell: counted when not empty.
const SECRETS: [&str; 2] = [
    "connection:authentication/password",
    "connection:authentication/passphrase",
];
/// Longer than any key Xshell writes.
const MAX_KEY_BYTES: usize = 64;
/// The longest keepalive interval a session can connect with.
const MAX_KEEPALIVE_SECS: u32 = 3600;
/// Protocols Xshell offers besides those imported; anything else in a file is called "unknown".
const OTHER_PROTOCOLS: [&str; 6] = ["SSH1", "RLOGIN", "SERIAL", "SFTP", "FTP", "LOCAL"];
/// The way out for a file or folder of Xshell's export.
const EXPORTED: &str = "this is an Xshell export (.xts), which is a ZIP file: rename it to .zip, unpack it and choose the folder";
/// Folders looked at for "the folder above the data folder".
const MAX_VERSIONS_SEEN: usize = 256;

/// Reads an Xshell `Sessions` folder, a folder in it, or a folder that holds one: `Xshell`, the data folder, or the
/// folder above that. Sub-folders become MyXterm folders; links and other files are ignored; files are read in name
/// order. Blocking: call it off the UI thread.
pub fn parse_dir(dir: &Path) -> Result<Import, ImportError> {
    let root = sessions_root(dir)?;
    let mut folder = place_in_tree(&root);
    let mut b = Builder::default();
    let files = Files {
        ext: ".xsh",
        ignore: |_, _| false,
        read: session,
    };
    walk(&mut b, &root, &mut folder, &files)?;
    if b.seen == 0 {
        if holds_export(&root) {
            return Err(ImportError::Malformed(format!(
                "no .xsh files here; {EXPORTED}"
            )));
        }
        // Short: it is shown in one line, after the folder that was chosen.
        let place = match root.strip_prefix(dir) {
            Ok(sub) if sub != Path::new("") => format!("its folder {}", sub.display()),
            _ => "this folder".into(),
        };
        return Err(ImportError::Malformed(format!(
            "no .xsh files in {place}; choose Xshell's Sessions folder"
        )));
    }
    let icons = icons_beside(&root);
    b.find_icons(|file| find_icon(file, icons.as_deref()));
    Ok(b.finish())
}

/// Xshell's folder for pictures, of the data folder that `session` is in.
fn icons_beside(session: &Path) -> Option<PathBuf> {
    Some(enclosing_sessions(session)?.parent()?.join("Icons"))
}

/// The picture of an own icon: Xshell notes its full path. Only a path on a drive is followed, never one to another
/// computer; else (sessions copied from there) a file of that name in Xshell's `Icons` folder counts.
fn find_icon(noted: &Path, icons: Option<&Path>) -> Option<PathBuf> {
    let text = noted.to_str()?;
    let on_drive =
        matches!(text.as_bytes(), [d, b':', b'\\' | b'/', ..] if d.is_ascii_alphabetic());
    if cfg!(windows) && on_drive && noted.is_file() {
        return Some(noted.to_path_buf());
    }
    let name = text.rsplit(['\\', '/', ':']).next().unwrap_or_default();
    let beside = icons?.join(name);
    (!matches!(name, "" | "." | "..") && beside.is_file()).then_some(beside)
}

/// Reads one `.xsh` file. It gets the place and the id that an import of the whole folder gives it. Blocking.
pub fn parse_file(file: &Path) -> Result<Import, ImportError> {
    let malformed = |why: &str| ImportError::Malformed(why.into());
    if is_export(file) {
        return Err(malformed(EXPORTED));
    }
    let bytes = read_bounded(file, MAX_SESSION_FILE_BYTES)
        .map_err(|e| ImportError::Io(file.to_path_buf(), e))?
        .ok_or(ImportError::TooLarge(MAX_SESSION_FILE_BYTES))?;
    if bytes.starts_with(b"PK\x03\x04") {
        return Err(malformed(EXPORTED));
    }
    let text = decode_text(&bytes);
    if !(text.lines()).any(|l| l.trim().eq_ignore_ascii_case("[CONNECTION]")) {
        return Err(malformed("not an Xshell session file (.xsh)"));
    }
    let name = file.file_stem().unwrap_or_default().to_string_lossy();
    let folder = file.parent().map(place_in_tree).unwrap_or_default();
    let mut b = Builder::default();
    if b.admit() {
        session(&mut b, &folder, &name, &text);
    }
    b.find_icons(|icon| find_icon(icon, icons_beside(file).as_deref()));
    Ok(b.finish())
}

fn is_export(file: &Path) -> bool {
    file.extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("xts"))
}

fn holds_export(dir: &Path) -> bool {
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten();
    files.take(MAX_VERSIONS_SEEN).any(|f| is_export(&f.path()))
}

/// The quick commands beside the sessions in `root` (what [`sessions_root`] gives): each folder in `QuickButton Files`
/// is a set, with its commands in `commands.qbl`, and how many of it can't come along. Blocking.
///
/// Format, worked out from files of Xshell 8.2: UTF-16LE, a section `[QuickButton]` with `Button_<n>_Name`, `_Desc`,
/// `_Type`, `_Action`, `_Param` and `_Icon`. Types: 1 a text with the escapes that [`crate::quick::typed`] knows, 4 a
/// text file, 3 a program with parameters; 0 and 2 are menu commands and scripts of Xshell's own. The icon is one of
/// ten colours.
pub fn quick_commands(root: &Path) -> Vec<(Set, usize)> {
    let mut sets = Vec::new();
    let beside = enclosing_sessions(root).and_then(Path::parent);
    let Some(dir) = beside.map(|d| d.join("QuickButton Files")) else {
        return sets;
    };
    let mut folders = vec![(dir.clone(), "Xshell".to_string())];
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            folders.push((e.path(), e.file_name().to_string_lossy().into_owned()));
        }
    }
    folders[1..].sort();
    for (folder, name) in folders.into_iter().take(quick::MAX_SETS) {
        let file = folder.join("commands.qbl");
        let small = std::fs::metadata(&file).is_ok_and(|m| m.is_file() && m.len() <= MAX_QUICK);
        let Some(bytes) = small.then(|| std::fs::read(&file).ok()).flatten() else {
            continue;
        };
        let (commands, left) = quick_set(&decode_text(&bytes));
        if !commands.is_empty() || left > 0 {
            let name = name.trim().chars().take(quick::MAX_NAME).collect();
            sets.push((Set { name, commands }, left));
        }
    }
    sets
}

const MAX_QUICK: u64 = 4 * 1024 * 1024;

fn quick_set(text: &str) -> (Vec<Command>, usize) {
    let mut buttons: BTreeMap<u32, HashMap<&str, &str>> = BTreeMap::new();
    let mut inside = false;
    for line in text.trim_start_matches('\u{feff}').lines() {
        if line.starts_with('[') {
            inside = line.trim() == "[QuickButton]";
        } else if inside
            && let Some((key, value)) = line.split_once('=')
            && let Some((n, field)) = key.strip_prefix("Button_").and_then(|k| k.split_once('_'))
            && let Ok(n) = n.parse()
        {
            buttons.entry(n).or_default().insert(field, value);
        }
    }
    let seen = buttons.len();
    let command = |b: HashMap<&str, &str>| {
        let get = |field: &str| b.get(field).copied().unwrap_or_default();
        // A space at the start of a text keeps it out of many shells' history.
        let action = get("Action");
        let what = match get("Type") {
            "1" => What::Text(action.to_string()),
            "3" => What::Program {
                path: action.trim().to_string(),
                args: get("Param").trim().to_string(),
            },
            "4" => What::File(action.trim().to_string()),
            _ => return None,
        };
        let colour = get("Icon")
            .parse()
            .ok()
            .and_then(|i: usize| Colour::ALL.get(i));
        let short = |s: &str, most| s.trim().chars().take(most).collect();
        let command = Command {
            name: short(get("Name"), quick::MAX_NAME),
            description: short(get("Desc"), quick::MAX_DESCRIPTION),
            colour: colour.copied().unwrap_or_default(),
            what,
            // The file says nothing about it that is known.
            to: To::Current,
        };
        command.check().is_ok().then_some(command)
    };
    let commands: Vec<Command> = buttons.into_values().filter_map(command).collect();
    let left = seen - commands.len();
    (commands, left)
}

fn is_sessions(dir: &Path) -> bool {
    is_named(dir, "Sessions")
}

fn is_named(dir: &Path, name: &str) -> bool {
    dir.file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case(name))
}

/// Xshell's own `Sessions` folder that `dir` is or is in: the one in a folder called `Xshell`. The outermost one counts:
/// the user may keep an old data folder inside the tree.
fn xshells_own(dir: &Path) -> Option<&Path> {
    let own = |a: &&Path| is_sessions(a) && a.parent().is_some_and(|p| is_named(p, "Xshell"));
    dir.ancestors().filter(own).last()
}

/// [`xshells_own`], else (a copied folder) the nearest one called `Sessions`.
fn enclosing_sessions(dir: &Path) -> Option<&Path> {
    xshells_own(dir).or_else(|| dir.ancestors().find(|a| is_sessions(a)))
}

/// The folder path the sessions directly in `root` get: a folder inside `Sessions` keeps its place in the tree, so it
/// lands where the whole import would put it, and is found again by it.
fn place_in_tree(root: &Path) -> Vec<String> {
    let below = enclosing_sessions(root).and_then(|s| root.strip_prefix(s).ok());
    let names = below.into_iter().flat_map(Path::components);
    names
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect()
}

/// The folder [`parse_dir`] reads when `dir` was chosen. Tell the user when it is another one. Blocking.
pub fn sessions_root(dir: &Path) -> Result<PathBuf, ImportError> {
    let io = |e| ImportError::Io(dir.to_path_buf(), e);
    let mut folders = Vec::new();
    for e in std::fs::read_dir(dir).map_err(io)? {
        let path = e.map_err(io)?.path();
        // A folder that holds sessions is meant itself: one inside it called "Sessions" is the user's own.
        if path
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("xsh"))
        {
            return Ok(dir.to_path_buf());
        }
        if folders.len() < MAX_VERSIONS_SEEN && path.is_dir() {
            folders.push(path);
        }
    }
    // The folder that was asked for, or one in it: read as it is, whatever is copied into it.
    if is_sessions(dir) || xshells_own(dir).is_some() {
        return Ok(dir.to_path_buf());
    }
    if is_named(dir, "Xshell") && dir.join("Sessions").is_dir() {
        return Ok(dir.join("Sessions"));
    }
    let inside = |d: &Path| Some(d.join("Xshell").join("Sessions")).filter(|d| d.is_dir());
    if let Some(found) = inside(dir) {
        return Ok(found);
    }
    // The folder above the data folders of each version, or the user's documents, where Xshell puts that one.
    if let Ok(more) = std::fs::read_dir(dir.join("NetSarang Computer")) {
        folders.extend(more.flatten().take(MAX_VERSIONS_SEEN).map(|e| e.path()));
    }
    let mut versions = folders.iter().filter_map(|f| inside(f));
    match (versions.next(), versions.next()) {
        (Some(only), None) => return Ok(only),
        (Some(_), Some(_)) => {
            return Err(ImportError::Malformed(
                "this folder holds the sessions of several Xshell versions; choose one Sessions folder"
                    .into(),
            ));
        }
        (None, _) => {}
    }
    let sub = dir.join("Sessions");
    if enclosing_sessions(dir).is_none() && sub.is_dir() {
        return Ok(sub);
    }
    Ok(dir.to_path_buf())
}

/// Entry ids say nothing about the server (they go to settings and AI agents), so a session with the folder and name of
/// a saved one could be another server: from a second PC, or after its address was changed. Such an entry gets an id of
/// its own (`…-2`, `…-3`), here and in `ids` (the entry ids of its key and password), and comes in beside the saved one.
/// Returns those that do; one that came in beside it earlier is recognised.
pub fn tell_apart<'a>(
    saved: &[Entry],
    entries: &mut [Entry],
    ids: impl Iterator<Item = &'a mut String>,
) -> Vec<Beside> {
    let base = |id: &str| id.split_once('-').map_or(id, |(b, _)| b).to_string();
    let mut by_base: HashMap<String, Vec<&Entry>> = HashMap::new();
    for e in saved.iter().filter(|e| e.id.starts_with("xshell:")) {
        by_base.entry(base(&e.id)).or_default().push(e);
    }
    let mut renamed: HashMap<String, String> = HashMap::new();
    let mut beside = Vec::new();
    for e in entries {
        let Some(twins) = by_base.get(&e.id) else {
            continue;
        };
        let id = match twins.iter().find(|t| same_server(t, e)) {
            Some(known) => known.id.clone(),
            None => {
                let place = e.folder.iter().chain([&e.name]);
                beside.push(Beside {
                    name: place.map(String::as_str).collect::<Vec<_>>().join("/"),
                    saved: address(twins[0]),
                    imported: address(e),
                });
                let taken = |id: &String| twins.iter().any(|t| t.id == *id);
                let numbered = (2..).map(|n| format!("{}-{n}", e.id));
                let mut free = std::iter::once(e.id.clone()).chain(numbered);
                // One of `twins.len() + 1` ids is free.
                free.find(|id| !taken(id)).unwrap_or_default()
            }
        };
        if id != e.id {
            renamed.insert(std::mem::replace(&mut e.id, id.clone()), id);
        }
    }
    for id in ids {
        if let Some(new) = renamed.get(id) {
            id.clone_from(new);
        }
    }
    beside
}

/// A session that comes in beside a saved one of the same folder and name ([`tell_apart`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Beside {
    /// With its folders: `DC/Core/sw1`.
    pub name: String,
    /// `host:port` of the saved one and of the one in the import.
    pub saved: String,
    pub imported: String,
}

/// Its port, or the usual one of its kind.
pub fn port(e: &Entry) -> u16 {
    e.port.unwrap_or(match e.kind {
        Kind::Rdp => 3389,
        Kind::Telnet => 23,
        Kind::Vnc => 5900,
        Kind::Ftp => crate::ftp::DEFAULT_PORT,
        Kind::S3 => e.s3.security.default_port(),
        Kind::Ssh | Kind::Mosh | Kind::Local | Kind::Serial | Kind::Web => 22,
    })
}

fn address(e: &Entry) -> String {
    if e.host.contains(':') {
        return format!("[{}]:{}", e.host.trim_matches(['[', ']']), port(e));
    }
    format!("{}:{}", e.host, port(e))
}

/// The same machine and service. The editor saves the usual port as "none", the import has the number.
pub fn same_server(a: &Entry, b: &Entry) -> bool {
    // Mosh signs in over SSH.
    let ssh = |e: &Entry| match e.kind {
        Kind::Ssh | Kind::Mosh => true,
        Kind::Local
        | Kind::Serial
        | Kind::Telnet
        | Kind::Rdp
        | Kind::Vnc
        | Kind::Web
        | Kind::Ftp
        | Kind::S3 => false,
    };
    let service = a.kind == b.kind || (ssh(a) && ssh(b));
    service && a.host.eq_ignore_ascii_case(&b.host) && port(a) == port(b)
}

/// Parses one `.xsh` file. `folder` is its path below `Sessions`, `name` the file name without `.xsh`.
pub fn parse_session(folder: &[String], name: &str, text: &str) -> Import {
    let mut b = Builder::default();
    if b.admit() {
        session(&mut b, folder, name, text);
    }
    b.finish()
}

fn wanted(key: &str) -> bool {
    WANTED.contains(&key) || key.starts_with(FORWARD)
}

/// The wanted values of one session file, keyed `section/key`, whether a password or passphrase was saved, and the
/// password as it is there (none if it is given twice).
fn fields(text: &str) -> (Fields, bool, Option<Sealed>) {
    let mut out = Fields::default();
    let mut secret = false;
    let mut passwords = Vec::new();
    let mut section = String::new();
    for raw in text.trim_start_matches('\u{feff}').lines() {
        let line = raw.trim();
        // Of an overlong line only the key matters: a wanted one is noted as too long, so its loss is reported.
        let key_len = line.find('=').unwrap_or(line.len());
        if raw.len() > MAX_LINE_BYTES && (line.starts_with('[') || key_len > MAX_KEY_BYTES) {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.trim().to_ascii_lowercase();
        } else if let Some((key, value)) = line.split_once('=') {
            let key = format!("{section}/{}", key.trim().to_ascii_lowercase());
            let value = value.trim();
            if SECRETS.contains(&key.as_str()) {
                secret |= !value.is_empty();
                if key == SECRETS[0] && !value.is_empty() {
                    passwords.push(value);
                }
            } else if wanted(&key) {
                out.insert(&key, value);
            }
        }
    }
    let sealed = match passwords[..] {
        [only] => Sealed::parse(only),
        _ => None,
    };
    (out, secret, sealed)
}

fn session(b: &mut Builder, folder: &[String], name: &str, text: &str) {
    let shown = shown_name(folder, name);
    let (f, secret, sealed) = fields(text);
    if let Some(bad) = f.unusable(&[
        "connection/protocol",
        "connection/host",
        "connection/port",
        "connection:authentication/username",
    ]) {
        return b.skip(&shown, "malformed", bad);
    }
    let get = |key: &str| f.get(key).unwrap_or("");
    let on = |key: &str| get(key) == "1";
    let host = get("connection/host");
    if folder.is_empty() && name.eq_ignore_ascii_case("default") && host.is_empty() {
        return; // Xshell 5's template of new sessions
    }
    let protocol = get("connection/protocol");
    let kind = match protocol.to_ascii_uppercase().as_str() {
        "SSH" => Kind::Ssh,
        "TELNET" => Kind::Telnet,
        "RDP" => Kind::Rdp,
        "" => {
            return b.skip(
                &shown,
                "malformed",
                "not an Xshell session: it names no protocol".into(),
            );
        }
        other => {
            let known = OTHER_PROTOCOLS.iter().find(|p| **p == other);
            let label = known.copied().unwrap_or("unknown");
            let why = format!("{label} sessions are not imported from Xshell; add them by hand");
            return b.skip(&shown, label, why);
        }
    };
    // An IPv6 address may be stored in brackets, as in a URL.
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .filter(|h| h.contains(':'))
        .unwrap_or(host);
    let id = format!("xshell:{:016x}", path_hash(folder, name));
    let found = Found {
        id: id.clone(),
        folder,
        name,
        kind,
        host,
        user: get("connection:authentication/username"),
        port: get("connection/port"),
    };
    let Some(mut e) = checked(b, found) else {
        return;
    };

    if on("connection/usecustomicon") && !get("connection/customicon").is_empty() {
        b.icon(&id, get("connection/customicon"));
    }
    if kind == Kind::Telnet {
        // MyXterm's Telnet sends no password by itself.
        if secret {
            b.unsupported("Telnet password was not imported (type it at the device's prompt)");
        }
    } else {
        if secret {
            b.saved_password();
        }
        if let Some(sealed) = sealed {
            b.sealed(&id, sealed);
        }
    }
    let settings = [
        "connection:authentication/userkey",
        "connection:proxy/proxy",
        "connection:ssh/remotecommand",
    ];
    if f.unusable(&settings).is_some() {
        b.unsupported("key, proxy or remote command: too long or given twice");
    }
    let proxy = get("connection:proxy/proxy").to_ascii_lowercase();
    if !matches!(proxy.as_str(), "" | "none" | "<none>") {
        b.unsupported("proxy: the session file has only its name");
    }
    if on("connection:authentication/useexpectsend") {
        b.unsupported("login script");
    }
    // One line, like every notes field here.
    let lines = get("connection/description").split(r"\r\n");
    let lines = lines.map(|l| l.replace('\t', " ").trim().to_string());
    let notes = lines
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" / ");
    let dropped =
        notes.chars().any(char::is_control) || f.unusable(&["connection/description"]).is_some();
    if dropped {
        b.unsupported("description: too long or with control characters");
    }
    e.notes = (!dropped && !notes.is_empty()).then_some(notes);
    if kind == Kind::Ssh {
        let ssh = &mut e.ssh;
        // Given twice: reported above, and neither is taken.
        let key = "connection:authentication/userkey";
        let key = f.unusable(&[key]).map_or(get(key), |_| "");
        let methods = f.get("connection:authentication/authmethodlist");
        let key_on = methods.is_none_or(|m| m.split(',').any(|m| m.trim() == "11"));
        if !key.is_empty() && key_on {
            b.stored_key(&id, key);
        } else if !key.is_empty() {
            b.unsupported("SSH key: sign-in with a key is turned off in the session");
        }
        if on("connection:ssh/forwardx11") {
            b.unsupported("X11 forwarding: left off, turn it on where you need it");
        }
        if !get("connection:ssh/remotecommand").is_empty() {
            b.unsupported("remote command");
        }
        ssh.compression = on("connection:ssh/compression");
        // The built-in engine refuses to open a session with agent forwarding; it is the default on Windows.
        if on("connection:ssh/agentforwarding") {
            if Engine::platform_default() == Engine::System {
                ssh.agent_forwarding = true;
                b.carried("agent forwarding");
            } else {
                b.unsupported("agent forwarding: not in the built-in SSH engine yet");
            }
        }
        if on("connection:keepalive/keepalive") {
            ssh.keepalive_secs = get("connection:keepalive/keepaliveinterval")
                .parse::<u32>()
                .ok()
                .filter(|s| (1..=MAX_KEEPALIVE_SECS).contains(s));
            if ssh.keepalive_secs.is_none() {
                b.unsupported("keepalive: not between 1 and 3600 seconds");
            }
        }
        ssh.forwards = forwards(b, &f);
        if !ssh.forwards.is_empty() {
            b.carried("port forwards, for this computer only");
        }
    }
    b.push(e);
}

/// The session's port forwards that MyXterm can run as they are; a session with any other is reported once.
fn forwards(b: &mut Builder, f: &Fields) -> Vec<SessionForward> {
    let count = f
        .get("connection:ssh/fwdreqcount")
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(0);
    let mut out: Vec<SessionForward> = Vec::new();
    if count > MAX_SESSION_FORWARDS {
        b.unsupported("port forwards after the 16th");
    }
    let mut dropped = false;
    for i in 0..count.min(MAX_SESSION_FORWARDS) {
        let get = |key: &str| f.get(&format!("{FORWARD}_{i}_{key}")).unwrap_or("");
        let port = |key: &str| get(key).parse::<u16>().unwrap_or(0);
        let (kind, to_host, to_port) = match get("incoming") {
            "0" => (
                ForwardKind::Local,
                get("host").to_string(),
                port("hostport"),
            ),
            // A SOCKS rule may still carry a destination port; it means nothing there.
            "2" => (ForwardKind::Dynamic, String::new(), 0),
            _ => {
                dropped = true;
                continue;
            }
        };
        out.push(SessionForward {
            kind,
            bind: "127.0.0.1".into(),
            port: port("port"),
            to_host,
            to_port,
            network: false,
        });
        if validate_forwards(&out).is_err() {
            out.pop();
            dropped = true;
        }
    }
    if dropped {
        b.unsupported("port forward of an unknown kind or with an invalid address");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SshOptions;

    /// An invented session in Xshell's layout.
    fn xsh(extra: &str) -> String {
        format!(
            "[SessionInfo]\r\nVersion=8.1\r\nDescription=Xshell session file\r\n[CONNECTION]\r\nProtocol=SSH\r\n\
             Host=192.0.2.10\r\nPort=2222\r\nDescription=\r\n[CONNECTION:AUTHENTICATION]\r\nUserName=ops\r\n\
             Password=\r\nPassphrase=\r\nUserKey=\r\nUseExpectSend=0\r\n[CONNECTION:KEEPALIVE]\r\nKeepAlive=1\r\n\
             KeepAliveInterval=60\r\n{extra}"
        )
    }

    fn one(text: &str) -> Entry {
        let imp = parse_session(&[], "s", text);
        assert_eq!(imp.entries.len(), 1, "{:?}", imp.skipped);
        imp.entries.into_iter().next().unwrap()
    }

    fn skip_of(text: &str) -> Skipped {
        let imp = parse_session(&[], "s", text);
        assert!(imp.entries.is_empty(), "{:?}", imp.entries);
        assert_eq!(imp.skipped.len(), 1);
        imp.skipped.into_iter().next().unwrap()
    }

    /// The saved password is handed on as it is, for the right session, and follows it to a new id.
    #[test]
    fn a_saved_password_stays_sealed_and_follows_its_session() {
        let value = crate::xshell_passwords::tests::seal(b"made-up master", "sample");
        let with = |v: &str| xsh("").replace("Password=\r\nPass", &format!("Password={v}\r\nPass"));
        let imp = parse_session(&[], "s", &with(&value));
        let id = imp.entries[0].id.clone();
        assert_eq!((imp.saved_passwords, imp.sealed.len()), (1, 1));
        assert_eq!(imp.sealed[0].0, id);
        let master = crate::xshell_passwords::Master::new("made-up master");
        let got = master.open(&imp.sealed[0].1).map(|p| p.to_string());
        assert_eq!(got.as_deref(), Some("sample"));
        assert!(!format!("{imp:?}").contains(&value));
        // Another server is saved under this id: the password goes where its session goes.
        let saved = [Entry {
            host: "198.51.100.1".into(),
            ..imp.entries[0].clone()
        }];
        let (mut entries, mut sealed) = (imp.entries, imp.sealed);
        tell_apart(&saved, &mut entries, sealed.iter_mut().map(|(id, _)| id));
        assert_eq!(entries[0].id, format!("{id}-2"));
        assert_eq!(sealed[0].0, entries[0].id);
        // Not a saved password, or two of them: counted, and none is taken.
        let twice = format!("{value}\r\nPassword={value}");
        for odd in ["bm90IG9uZQ==", "???", &twice] {
            let imp = parse_session(&[], "s", &with(odd));
            assert_eq!((imp.saved_passwords, imp.sealed.len()), (1, 0), "{odd}");
        }
    }

    /// Sections and keys as Xshell 5.2 writes them, in the computer's own code page; the values are invented.
    fn xsh5(protocol: &str, more: &str) -> Vec<u8> {
        format!(
            "[CONNECTION:PROXY]\r\nProxy=\r\nStartUp=0\r\n[CONNECTION:SERIAL]\r\nBaudRate=6\r\n[SessionInfo]\r\n\
             Version=5.2\r\nDescription=Xshell session file\r\n[CONNECTION:SSH]\r\nCompression=1\r\nForwardX11=0\r\n\
             FwdReqCount=0\r\n[CONNECTION:FTP]\r\nPassive=1\r\n[CONNECTION]\r\nPort=23\r\nHost=192.0.2.7\r\n\
             Protocol={protocol}\r\nFtpPort=21\r\n[TERMINAL]\r\nHost=203.0.113.9\r\n\
             [CONNECTION:AUTHENTICATION]\r\nUserName=ops\r\n{more}"
        )
        .into_bytes()
    }

    #[test]
    fn telnet_comes_in_without_user_and_password() {
        let secret = crate::xshell_passwords::tests::seal(b"made-up master", "sample");
        let text = decode_text(&xsh5("TELNET", &format!("Password={secret}\r\n")));
        let imp = parse_session(&[], "sw", &text);
        let e = &imp.entries[0];
        assert_eq!((e.kind, e.host.as_str()), (Kind::Telnet, "192.0.2.7"));
        assert_eq!((e.port, e.user.as_deref()), (Some(23), None));
        assert!(!e.ssh.compression, "SSH settings mean nothing here");
        assert!(imp.sealed.is_empty() && imp.saved_passwords == 0);
        assert_eq!(imp.unsupported_fields.len(), 2, "{imp:?}");
        // An SSH session of the same machine and port is another service.
        let ssh = Entry {
            kind: Kind::Ssh,
            ..e.clone()
        };
        assert!(!same_server(&ssh, e) && same_server(e, e));
        let mosh = Entry {
            kind: Kind::Mosh,
            ..ssh.clone()
        };
        assert!(same_server(&ssh, &mosh));
    }

    /// Chosen alone, a session lands where the import of the whole folder puts it, with the same id.
    #[test]
    fn one_file_is_the_same_session_as_in_its_folder() {
        let d = tmpdir("file");
        let root = d.join("Xshell/Sessions");
        std::fs::create_dir_all(root.join("Lab")).unwrap();
        let file = root.join("Lab/web.xsh");
        // "Büro" in the Western code page.
        let mut old = xsh5("SSH", "");
        old.extend_from_slice(b"[CONNECTION]\r\nDescription=B\xFCro\r\n");
        std::fs::write(&file, &old).unwrap();
        std::fs::write(root.join("default.xsh"), {
            let text = String::from_utf8(xsh5("SSH", "")).unwrap();
            text.replace("Host=192.0.2.7", "Host=")
        })
        .unwrap();
        let one = parse_file(&file).unwrap();
        assert_eq!(
            one,
            parse_dir(&d).unwrap(),
            "and no word about the template"
        );
        let e = &one.entries[0];
        assert_eq!(
            (e.name.as_str(), e.folder.as_slice()),
            ("web", &["Lab".to_string()][..])
        );
        assert_eq!(e.notes.as_deref(), Some("B\u{fc}ro"));

        let write = |name: &str, bytes: &[u8]| {
            let p = d.join(name);
            std::fs::write(&p, bytes).unwrap();
            parse_file(&p).unwrap_err().to_string()
        };
        assert!(write("notes.xsh", b"hello").contains("not an Xshell session file"));
        assert!(write("big.xsh", &vec![b'a'; MAX_SESSION_FILE_BYTES + 1]).contains("larger"));
        assert!(write("all.xsh", b"PK\x03\x04rest").contains("unpack"));
        // An export is larger than any session file.
        assert!(write("all.xts", &vec![b'a'; MAX_SESSION_FILE_BYTES + 1]).contains("unpack"));
        assert!(parse_file(&d.join("gone.xsh")).is_err());
        // The folder dialog doesn't show files: the way out is said for the folder, too.
        let only = d.join("exported");
        std::fs::create_dir_all(&only).unwrap();
        std::fs::write(only.join("all.xts"), b"PK").unwrap();
        assert!(parse_dir(&only).unwrap_err().to_string().contains("unpack"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    fn utf16(text: &str) -> Vec<u8> {
        let mut out = b"\xFF\xFE".to_vec();
        out.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        out
    }

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("myxterm-xshell-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_session_keeps_address_user_notes_and_keepalive() {
        let folder = ["DC".to_string(), "Core (old)".to_string()];
        let text = xsh("").replace("Description=\r\n[", "Description=rack 4 = left\r\n[");
        let imp = parse_session(&folder, "sw1 - root", &text);
        let e = &imp.entries[0];
        assert_eq!(
            (e.name.as_str(), e.folder.as_slice()),
            ("sw1 - root", &folder[..])
        );
        assert_eq!((e.host.as_str(), e.port), ("192.0.2.10", Some(2222)));
        assert_eq!(e.user.as_deref(), Some("ops"));
        assert_eq!(e.notes.as_deref(), Some("rack 4 = left"));
        assert_eq!(e.kind, Kind::Ssh);
        assert_eq!(e.ssh.keepalive_secs, Some(60));
        // Never another one for the same folder and name: saved sessions are found again by it.
        assert_eq!(e.id, "xshell:ad0c66580c9d68fd");
        assert_eq!(imp.saved_passwords, 0);
        assert!(imp.unsupported_fields.is_empty() && imp.carried.is_empty());
    }

    #[test]
    fn a_key_only_counts_in_its_own_section() {
        let text = xsh("[CONNECTION:FTP]\r\nHost=203.0.113.9\r\nPort=21\r\nUserName=ftp\r\n");
        let e = one(&text);
        assert_eq!((e.host.as_str(), e.port), ("192.0.2.10", Some(2222)));
        assert_eq!(e.user.as_deref(), Some("ops"));
    }

    #[test]
    fn secrets_and_login_scripts_are_counted_and_never_kept() {
        let text = xsh("")
            .replace("Password=", "Password=made-up-1")
            .replace("Passphrase=", "Passphrase=made-up-2")
            .replace(
                "UseExpectSend=0",
                "UseExpectSend=1\r\nExpectSend_Count=1\r\nExpectSend_Expect_0=word:\r\nExpectSend_Send_0=hunter2",
            );
        let imp = parse_session(&[], "s", &text);
        assert_eq!(imp.saved_passwords, 1);
        assert!(
            imp.unsupported_fields
                .contains(&"login script (1 session)".to_string())
        );
        let all = format!("{imp:?} {:?}", fields(&text));
        for secret in ["made-up-1", "made-up-2", "hunter2"] {
            assert!(!all.contains(secret), "{secret} kept: {all}");
        }
    }

    #[test]
    fn what_acts_on_connect_is_named_and_x11_stays_off() {
        let text = xsh(
            "[CONNECTION:SSH]\r\nAgentForwarding=1\r\nForwardX11=1\r\nCompression=1\r\n\
             RemoteCommand=reboot\r\n[CONNECTION:PROXY]\r\nProxy=corp\r\n",
        )
        .replace("UserKey=", "UserKey=ops_ed25519");
        let imp = parse_session(&[], "s", &text);
        let e = &imp.entries[0];
        assert!(e.ssh.compression);
        let system = Engine::platform_default() == Engine::System;
        assert_eq!(
            e.ssh.agent_forwarding, system,
            "the built-in engine refuses such a session"
        );
        assert!(!e.ssh.x11);
        assert_eq!(e.ssh.remote_command, None);
        assert_eq!(e.identity_file, None);
        assert_eq!(imp.stored_keys, [(e.id.clone(), "ops_ed25519".to_string())]);
        let named: &[&str] = if system {
            &["agent forwarding (1 session)"]
        } else {
            &[]
        };
        assert_eq!(imp.carried, named);
        assert_eq!(
            imp.unsupported_fields.len(),
            if system { 3 } else { 4 },
            "{:?}",
            imp.unsupported_fields
        );
    }

    #[test]
    fn forwards_arrive_on_loopback_and_unknown_kinds_are_reported() {
        let text = xsh("[CONNECTION:SSH]\r\nFwdReqCount=4\r\n\
             FwdReq_0_Incoming=0\r\nFwdReq_0_LocalOnly=0\r\nFwdReq_0_Source=0.0.0.0\r\nFwdReq_0_Port=8443\r\n\
             FwdReq_0_Host=db.example\r\nFwdReq_0_HostPort=443\r\n\
             FwdReq_1_Incoming=2\r\nFwdReq_1_Port=1080\r\nFwdReq_1_Host=\r\nFwdReq_1_HostPort=1080\r\n\
             FwdReq_2_Incoming=1\r\nFwdReq_2_Port=9000\r\nFwdReq_2_Host=localhost\r\nFwdReq_2_HostPort=3000\r\n\
             FwdReq_3_Incoming=0\r\nFwdReq_3_Port=0\r\nFwdReq_3_Host=x\r\nFwdReq_3_HostPort=1\r\n");
        let imp = parse_session(&[], "s", &text);
        let labels: Vec<String> = imp.entries[0]
            .ssh
            .forwards
            .iter()
            .map(|f| f.label())
            .collect();
        assert_eq!(labels, ["L 8443 → db.example:443", "D 1080 (SOCKS)"]);
        assert!(
            imp.entries[0]
                .ssh
                .forwards
                .iter()
                .all(|f| f.loopback() && !f.network)
        );
        assert_eq!(
            imp.carried,
            ["port forwards, for this computer only (1 session)"]
        );
        assert!(imp.unsupported_fields[0].starts_with("port forward of an unknown kind"));
        // A count far above what the file holds costs nothing and adds nothing.
        let e = one(&xsh("[CONNECTION:SSH]\r\nFwdReqCount=4000000000\r\n"));
        assert!(e.ssh.forwards.is_empty());
    }

    #[test]
    fn rdp_comes_in_as_rdp_and_other_protocols_are_named() {
        let rdp = xsh("[CONNECTION:SSH]\r\nAgentForwarding=1\r\nForwardX11=1\r\n")
            .replace("Protocol=SSH", "Protocol=RDP")
            .replace("Port=2222", "Port=3389");
        let e = one(&rdp);
        assert_eq!((e.kind, e.port), (Kind::Rdp, Some(3389)));
        assert!(
            e.ssh == SshOptions::default(),
            "SSH settings mean nothing here"
        );
        let kind =
            |p: &str| skip_of(&xsh("").replace("Protocol=SSH", &format!("Protocol={p}"))).kind;
        assert_eq!(kind("Serial"), "SERIAL");
        assert_eq!(kind("made up \u{202e}"), "unknown");
        let e = one(&xsh("").replace("Host=192.0.2.10", "Host=[2001:db8::1]"));
        assert_eq!(e.host, "2001:db8::1");
        assert_eq!(skip_of("not a session").kind, "malformed");
        assert_eq!(skip_of("").kind, "malformed");
    }

    #[test]
    fn descriptions_keep_their_lines_and_a_lost_one_is_reported() {
        let with = |d: &str| {
            let text = xsh("").replace("Description=\r\n[", &format!("Description={d}\r\n["));
            parse_session(&[], "s", &text)
        };
        let imp = with("rack 4\\r\\nask Ann\\r\\n");
        assert_eq!(imp.entries[0].notes.as_deref(), Some("rack 4 / ask Ann"));
        assert_eq!(with("a\tb").entries[0].notes.as_deref(), Some("a b"));
        assert_eq!(
            with(r"D:\root\new").entries[0].notes.as_deref(),
            Some(r"D:\root\new")
        );
        let slashes = with(r"/var/www on the host\r\n\r\nand /srv/");
        let notes = slashes.entries[0].notes.as_deref();
        assert_eq!(notes, Some("/var/www on the host / and /srv/"));
        for lost in ["bell \u{7}", &"x".repeat(5000), &"x".repeat(9000)] {
            let imp = with(lost);
            assert_eq!(imp.entries[0].notes, None);
            assert!(imp.unsupported_fields[0].starts_with("description"));
        }
    }

    #[test]
    fn a_key_counts_only_while_key_sign_in_is_on() {
        let keys = |list: &str| {
            let text = xsh("").replace("UserKey=", &format!("UserKey=k\r\n{list}"));
            let imp = parse_session(&[], "s", &text);
            (imp.stored_keys.len(), imp.unsupported_fields.len())
        };
        assert_eq!(keys("AuthMethodList=01,11,20,30\r\n"), (1, 0));
        assert_eq!(keys("AuthMethodList=11\r\n"), (1, 0));
        assert_eq!(keys("AuthMethodList=01,10,20,30\r\n"), (0, 1));
        assert_eq!(keys(""), (1, 0), "a file without the list");
    }

    /// Same folder and name, another server: never "already saved", and never the other one's key.
    #[test]
    fn another_server_under_the_same_name_comes_in_beside_it() {
        let entry = |id: &str, host: &str, port: Option<u16>| Entry {
            id: id.into(),
            host: host.into(),
            port,
            ..Entry::default()
        };
        let id = "xshell:00000000000000aa";
        let keys = || vec![(id.to_string(), "customer2".to_string())];
        let run = |saved: &[Entry], host: &str, port: Option<u16>| {
            let (mut entries, mut keys) = ([entry(id, host, port)], keys());
            let beside = tell_apart(saved, &mut entries, keys.iter_mut().map(|(id, _)| id));
            assert_eq!(entries[0].id, keys[0].0, "the key follows its session");
            (entries[0].id.clone(), beside.len())
        };
        let two = format!("{id}-2");
        let saved = [entry(id, "192.0.2.1", None)];
        assert_eq!(run(&[], "192.0.2.1", Some(22)), (id.into(), 0));
        // The editor saves port 22 as none; host names have no case.
        assert_eq!(run(&saved, "192.0.2.1", Some(22)), (id.into(), 0));
        assert_eq!(
            run(&[entry(id, "WEB.example", None)], "web.example", Some(22)),
            (id.into(), 0)
        );
        assert_eq!(run(&saved, "198.51.100.1", Some(22)), (two.clone(), 1));
        assert_eq!(run(&saved, "192.0.2.1", Some(2222)), (two.clone(), 1));
        // Imported once more: recognised, also after the first one was deleted.
        let both = [saved[0].clone(), entry(&two, "198.51.100.1", Some(22))];
        assert_eq!(run(&both, "198.51.100.1", Some(22)), (two.clone(), 0));
        assert_eq!(run(&both[1..], "198.51.100.1", Some(22)), (two, 0));
        assert_eq!(run(&both, "203.0.113.1", None), (format!("{id}-3"), 1));
        // An RDP session is not the SSH session of the same machine.
        let rdp = Entry {
            kind: Kind::Rdp,
            ..entry(id, "192.0.2.1", Some(22))
        };
        assert_eq!(run(&[rdp], "192.0.2.1", Some(22)).1, 1);
        // Named with its folders and both addresses.
        let mut new = [entry(id, "2001:db8::1", None)];
        new[0].name = "fw".into();
        new[0].folder = vec!["DC".into(), "East".into()];
        let named = Beside {
            name: "DC/East/fw".into(),
            saved: "192.0.2.1:22".into(),
            imported: "[2001:db8::1]:22".into(),
        };
        assert_eq!(tell_apart(&saved, &mut new, std::iter::empty()), [named]);
    }

    #[test]
    fn overlong_lines_cost_nothing() {
        let line = format!("[a={}]\r\n", "x".repeat(900_000));
        let start = std::time::Instant::now();
        let e = one(&(line + &xsh("") + &"k=v\r\n".repeat(20_000)));
        assert_eq!(e.host, "192.0.2.10");
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
        let imp = parse_session(
            &[],
            "s",
            &xsh("").replace("UserKey=", &format!("UserKey={}", "k".repeat(5000))),
        );
        assert!(imp.unsupported_fields[0].starts_with("key, proxy"));
    }

    #[test]
    fn hostile_values_are_refused() {
        let bad = |from: &str, to: &str| skip_of(&xsh("").replace(from, to)).reason;
        assert!(bad("Host=192.0.2.10", "Host=-oProxyCommand=x").contains("starts with '-'"));
        assert!(bad("Host=192.0.2.10", "Host=").contains("is empty"));
        assert!(bad("UserName=ops", "UserName=-l").contains("user name"));
        assert!(bad("Port=2222", "Port=70000").contains("not a valid TCP port"));
        assert!(
            bad("Host=192.0.2.10", "Host=192.0.2.10\r\nHost=203.0.113.1").contains("appears twice")
        );
        for n in ["0", "3601", "99999999", "x"] {
            let imp = parse_session(
                &[],
                "s",
                &xsh("").replace("Interval=60", &format!("Interval={n}")),
            );
            assert_eq!(imp.entries[0].ssh.keepalive_secs, None, "{n}");
            assert!(imp.unsupported_fields[0].starts_with("keepalive"), "{n}");
        }
    }

    #[test]
    fn quick_commands_come_along_as_sets() {
        let d = tmpdir("quick");
        let root = d.join("Xshell/Sessions");
        std::fs::create_dir_all(&root).unwrap();
        assert_eq!(quick_commands(&root), Vec::new());
        let put = |set: &str, buttons: &[(&str, &str, &str, &str, &str)]| {
            let mut t = format!(
                "[Info]\r\nVersion=8.2\r\nCount={}\r\nExpanded=1\r\n",
                buttons.len()
            );
            t.push_str("[QuickButton]\r\n");
            for (n, (name, kind, action, param, icon)) in buttons.iter().enumerate() {
                t.push_str(&format!(
                    "Button_{n}_Name={name}\r\nButton_{n}_Desc=what {name} does\r\nButton_{n}_Type={kind}\r\n\
                     Button_{n}_Action={action}\r\nButton_{n}_Param={param}\r\nButton_{n}_Icon={icon}\r\n"
                ));
            }
            let dir = d.join("Xshell/QuickButton Files").join(set);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("commands.qbl"), utf16(&t)).unwrap();
        };
        put("", &[]);
        put(
            "Main",
            &[
                ("list", "1", r" ls -l=\n", "", "0"),
                ("rc", "4", r"C:\Users\ops\rc.sh", "", "4"),
                ("calc", "3", r"C:\calc.exe", "/x 1", "99"),
                ("menu", "0", "ID_X", "", "0"),
                ("script", "2", "x.js", "", "0"),
                ("empty", "1", "", "", "0"),
            ],
        );
        put("Other", &[("a", "1", "b", "", "9")]);
        let (sets, left): (Vec<Set>, Vec<usize>) = quick_commands(&root).into_iter().unzip();
        assert_eq!(left, [3, 0]);
        let names: Vec<&str> = sets.iter().map(|s| &*s.name).collect();
        assert_eq!(names, ["Main", "Other"]);
        let got: Vec<_> = sets[0]
            .commands
            .iter()
            .map(|c| (&*c.name, &c.what, c.colour))
            .collect();
        let program = What::Program {
            path: r"C:\calc.exe".into(),
            args: "/x 1".into(),
        };
        let want = [
            ("list", &What::Text(r" ls -l=\n".into()), Colour::Default),
            (
                "rc",
                &What::File(r"C:\Users\ops\rc.sh".into()),
                Colour::Green,
            ),
            ("calc", &program, Colour::Default),
        ];
        assert_eq!(got, want);
        assert_eq!(sets[0].commands[0].description, "what list does");
        assert_eq!(sets[1].commands[0].colour, Colour::Gray);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_own_icon_comes_along_if_its_picture_is_here() {
        let d = tmpdir("icons");
        let root = d.join("Xshell/Sessions");
        std::fs::create_dir_all(root.join("Lab")).unwrap();
        std::fs::create_dir_all(d.join("Xshell/Icons")).unwrap();
        std::fs::write(d.join("Xshell/Icons/box.png"), "x").unwrap();
        let elsewhere = d.join("other.ico");
        std::fs::write(&elsewhere, "x").unwrap();
        let put = |name: &str, on: u8, icon: &str| {
            let lines = format!("[CONNECTION]\r\nUseCustomIcon={on}\r\nCustomIcon={icon}\r\n");
            std::fs::write(root.join(name), utf16(&xsh(&lines))).unwrap();
        };
        put("off.xsh", 0, r"C:\Icons\box.png");
        put("Lab/box.xsh", 1, r"C:\Users\ops\Icons\box.png");
        put("gone.xsh", 1, r"C:\Icons\gone.png");
        put("odd.xsh", 1, r"C:\Icons\..");
        put("share.xsh", 1, r"\\192.0.2.1\icons\gone.png");
        put("full.xsh", 1, elsewhere.to_str().unwrap());
        for start in [&d, &root.join("Lab")] {
            let imp = parse_dir(start).unwrap();
            let name = |id: &String| {
                imp.entries
                    .iter()
                    .find(|e| e.id == *id)
                    .unwrap()
                    .name
                    .clone()
            };
            let got: Vec<(String, &Path)> =
                imp.icons.iter().map(|(id, f)| (name(id), &**f)).collect();
            let beside = d.join("Xshell/Icons/box.png");
            assert!(got.contains(&("box".into(), &*beside)), "{got:?}");
            // A full path is one of Windows'.
            let there = got.contains(&("full".into(), &*elsewhere));
            assert_eq!(there, cfg!(windows) && start == &d);
            let lost = imp.unsupported_fields.iter().any(|l| l.contains("icon"));
            assert_eq!(lost, start == &d, "{:?}", imp.unsupported_fields);
        }
        // One session alone finds its picture, too.
        let one = parse_file(&root.join("Lab/box.xsh")).unwrap();
        assert_eq!(
            one.icons,
            [(one.entries[0].id.clone(), d.join("Xshell/Icons/box.png"))]
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_folder_tree_becomes_folders_and_other_files_are_ignored() {
        let d = tmpdir("tree");
        let root = d.join("Xshell/Sessions");
        std::fs::create_dir_all(root.join("DC/Core")).unwrap();
        let put = |p: &str, text: &str| std::fs::write(root.join(p), utf16(text)).unwrap();
        put("Default.xsh", &xsh(""));
        put("DC/Core/sw1.XSH", &xsh("").replace("ops", "jürgen"));
        put(
            "DC/com.xsh",
            &xsh("").replace("Protocol=SSH", "Protocol=SERIAL"),
        );
        put(
            "DC/default.xshf",
            &xsh("").replace("Host=192.0.2.10", "Host="),
        );
        std::fs::write(root.join("DC/folder.cnf"), "[State]\r\nExpanded=1\r\n").unwrap();
        // The data folder, Xshell's folder and the Sessions folder itself all work.
        for start in [&d, &d.join("Xshell"), &root] {
            let imp = parse_dir(start).unwrap();
            let got: Vec<(String, &str)> = imp
                .entries
                .iter()
                .map(|e| (e.folder.join("/"), e.name.as_str()))
                .collect();
            assert_eq!(got, [("DC/Core".into(), "sw1"), (String::new(), "Default")]);
            assert_eq!(imp.entries[0].user.as_deref(), Some("jürgen"));
            assert_eq!(imp.skipped.len(), 1);
            assert_eq!(imp.skipped[0].name, "DC/com");
        }
        // Importing twice adds nothing the second time.
        let mut store = crate::Store::load(d.join("sessions.toml")).unwrap();
        let entries = parse_dir(&d).unwrap().entries;
        assert_eq!(store.import(entries.clone()).unwrap(), (2, 0));
        assert_eq!(store.import(entries).unwrap(), (0, 2));
        // A key copied later goes to saved sessions that have none, and never replaces one.
        let (a, b) = (store.entries()[0].id.clone(), store.entries()[1].id.clone());
        let link = |id: &str, p: &str| (id.to_string(), p.to_string());
        let first = [link(&a, "~/.ssh/k"), link("gone", "~/.ssh/k")];
        assert_eq!(store.set_missing_keys(&first).unwrap(), 1);
        let second = [link(&a, "~/.ssh/other"), link(&b, "~/.ssh/other")];
        assert_eq!(store.set_missing_keys(&second).unwrap(), 1);
        let saved = crate::Store::load(d.join("sessions.toml")).unwrap();
        let key = |id: &str| saved.get(id).unwrap().identity_file.clone().unwrap();
        assert_eq!(
            (key(&a), key(&b)),
            ("~/.ssh/k".into(), "~/.ssh/other".into())
        );
        // What was saved can be read again.
        assert_eq!(
            crate::Store::load(d.join("sessions.toml"))
                .unwrap()
                .entries()
                .len(),
            2
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_right_folder_is_read_wherever_the_import_starts() {
        let d = tmpdir("root");
        let put = |p: &str, host: &str| {
            let p = d.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, utf16(&xsh("").replace("192.0.2.10", host))).unwrap();
        };
        let root = d.join("8/Xshell/Sessions");
        put("8/Xshell/Sessions/web.xsh", "192.0.2.1");
        put("8/Xshell/Sessions/A/web.xsh", "192.0.2.2");
        put("8/Xshell/Sessions/B/web.xsh", "192.0.2.3");
        // A folder of the user's own that is called Sessions hides nothing.
        put("8/Xshell/Sessions/Sessions/old.xsh", "192.0.2.4");
        let ids = |from: &Path| -> Vec<String> {
            parse_dir(from)
                .unwrap()
                .entries
                .into_iter()
                .map(|e| e.id)
                .collect()
        };
        let all = ids(&root);
        assert_eq!(all.len(), 4);
        for from in [&d, &d.join("8"), &d.join("8/Xshell")] {
            assert_eq!(ids(from), all, "{}", from.display());
        }
        // From the user's documents, and one folder at a time: the same ids as in the whole import.
        let (a, b) = (ids(&root.join("A")), ids(&root.join("B")));
        assert!(all.contains(&a[0]) && all.contains(&b[0]) && a != b);
        let one = parse_dir(&root.join("A")).unwrap().entries.remove(0);
        assert_eq!(one.folder, ["A"], "it lands where the whole import puts it");
        // No id says anything about an address: they go to settings, workspaces and AI agents.
        put("8/Xshell/Sessions/A/web.xsh", "198.51.100.9");
        assert_eq!(ids(&root.join("A")), a);
        let docs = tmpdir("documents");
        std::fs::rename(&d, docs.join("NetSarang Computer")).unwrap();
        assert_eq!(ids(&docs), all);
        std::fs::rename(docs.join("NetSarang Computer"), &d).unwrap();
        std::fs::remove_dir_all(&docs).unwrap();
        // A data folder kept below some folder called "Sessions", and the user's own one inside the tree.
        let backup = tmpdir("backup").join("Sessions/old PC");
        std::fs::create_dir_all(backup.parent().unwrap()).unwrap();
        std::fs::rename(&d, &backup).unwrap();
        for from in [
            backup.join("8"),
            backup.clone(),
            backup.join("8/Xshell/Sessions"),
        ] {
            assert_eq!(ids(&from), all, "{}", from.display());
        }
        let own = parse_dir(&backup.join("8/Xshell/Sessions/Sessions")).unwrap();
        assert_eq!(own.entries[0].folder, ["Sessions"]);
        // An old data folder kept inside the tree is part of it, not what is meant.
        let old = backup.join("8/Xshell/Sessions/A/old 7/Xshell/Sessions");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("router.xsh"), utf16(&xsh(""))).unwrap();
        for f in ["web.xsh", "Sessions/old.xsh"] {
            std::fs::rename(
                backup.join("8/Xshell/Sessions").join(f),
                backup
                    .join("8/Xshell/Sessions/B")
                    .join(f.replace("web", "moved").replace('/', "-")),
            )
            .unwrap();
        }
        for from in ["8/Xshell/Sessions", "8/Xshell", "8", ""] {
            assert_eq!(ids(&backup.join(from)).len(), all.len() + 1, "{from}");
        }
        let one = parse_dir(&old).unwrap().entries.remove(0);
        assert_eq!(one.folder, ["A", "old 7", "Xshell", "Sessions"]);
        for f in ["web.xsh", "Sessions/old.xsh"] {
            std::fs::rename(
                backup
                    .join("8/Xshell/Sessions/B")
                    .join(f.replace("web", "moved").replace('/', "-")),
                backup.join("8/Xshell/Sessions").join(f),
            )
            .unwrap();
        }
        std::fs::remove_dir_all(backup.join("8/Xshell/Sessions/A/old 7")).unwrap();
        assert!(all.contains(&own.entries[0].id));
        std::fs::rename(&backup, &d).unwrap();
        std::fs::remove_dir_all(backup.ancestors().nth(2).unwrap()).unwrap();
        // Two versions: nothing is guessed.
        put("7/Xshell/Sessions/web.xsh", "192.0.2.1");
        assert!(parse_dir(&d).unwrap_err().to_string().contains("several"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_folder_is_reported_and_the_rest_comes_in() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmpdir("locked").join("Sessions");
        std::fs::create_dir_all(d.join("closed")).unwrap();
        std::fs::write(d.join("web.xsh"), utf16(&xsh(""))).unwrap();
        let mode = |m| std::fs::set_permissions(d.join("closed"), PermissionsExt::from_mode(m));
        mode(0o000).unwrap();
        // Root reads everything: nothing to test then.
        let readable = std::fs::read_dir(d.join("closed")).is_ok();
        let imp = parse_dir(&d);
        mode(0o700).unwrap();
        let imp = imp.unwrap();
        assert_eq!(imp.entries.len(), 1);
        assert_eq!(imp.skipped.len(), usize::from(!readable));
        std::fs::remove_dir_all(d.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_folder_without_sessions_says_so() {
        let d = tmpdir("empty");
        let e = parse_dir(&d).unwrap_err().to_string();
        assert!(e.contains(".xsh"), "{e}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn cut_or_garbled_files_never_panic() {
        let text =
            xsh("[CONNECTION:SSH]\r\nFwdReqCount=1\r\nFwdReq_0_Incoming=0\r\nFwdReq_0_Port=1\r\n");
        for i in (0..text.len()).filter(|&i| text.is_char_boundary(i)) {
            let _ = parse_session(&[], "s", &text[..i]);
        }
        let bytes = utf16(&text);
        for i in 0..bytes.len() {
            let _ = parse_session(&[], "s", &crate::putty::decode_text(&bytes[..i]));
            let mut garbled = bytes.clone();
            garbled[i] ^= 0x15;
            let _ = parse_session(&[], "s", &crate::putty::decode_text(&garbled));
        }
    }
}
