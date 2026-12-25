//! Quick commands (AUTO-001, first part): named commands in sets, kept in `quick_commands.toml` next to
//! `sessions.toml`, one button each in the row at the bottom of the window.
//!
//! What a text command sends is written with escapes, on one line: `\n` or `\r` presses Enter, `\t` is Tab, `\a` the
//! bell, `\b` Backspace, `\\` a backslash and `\$` a dollar sign. `$HOSTNAME` and `$USERNAME` are the session's.
//! Anything else is sent as it is, so a text without `\n` waits at the prompt.
//!
//! The file is plain text and never holds a secret of its own. It is refused whole when it breaks a rule, never loaded
//! in part, and written atomically with the previous one kept as `.bak`.

use myxterm_paths::store::{Fingerprint, OnDisk};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const VERSION: u32 = 1;
const MAX_FILE: usize = 4 * 1024 * 1024;
pub const MAX_SETS: usize = 50;
pub const MAX_COMMANDS: usize = 200;
/// Characters.
pub const MAX_NAME: usize = 64;
pub const MAX_DESCRIPTION: usize = 512;
/// Bytes of a text, a path or a program's parameters.
pub const MAX_TEXT: usize = 16 * 1024;

/// The colour of a button's glyph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Colour {
    #[default]
    Default,
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
    Brown,
    SkyBlue,
    Gray,
}

impl Colour {
    pub const ALL: [Colour; 10] = [
        Colour::Default,
        Colour::Red,
        Colour::Orange,
        Colour::Yellow,
        Colour::Green,
        Colour::Blue,
        Colour::Purple,
        Colour::Brown,
        Colour::SkyBlue,
        Colour::Gray,
    ];
}

/// Which sessions get a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum To {
    /// The session that has the keyboard, or had it last.
    #[default]
    Current,
    /// Every session in the tab group that has the keyboard, or had it last.
    Group,
    /// Every session in this window.
    Window,
    /// Every session in all windows.
    AllWindows,
    /// Those that are on screen: the open tab of each window and each tab group, all its panes.
    Visible,
    /// Every session with a connection to another computer.
    Connected,
}

impl To {
    pub const ALL: [To; 6] = [
        To::Current,
        To::Group,
        To::Window,
        To::AllWindows,
        To::Visible,
        To::Connected,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    /// Escaped, see the module's comment and [`typed`].
    Text(String),
    /// A text file, read when the button is pressed.
    File(String),
    /// One of MyXterm's own commands, by its id.
    Menu(String),
    Program {
        path: String,
        args: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub name: String,
    pub description: String,
    pub colour: Colour,
    pub what: What,
    /// Only for texts and files.
    pub to: To,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Set {
    pub name: String,
    pub commands: Vec<Command>,
}

/// Why something is refused; the app has the words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// Empty, too long, or with control characters.
    Name,
    Description,
    /// The text, path or menu command is missing or too long.
    Content,
    SetExists,
    TooMany,
    /// The set isn't there any more: another MyXterm changed it.
    Gone,
}

fn name_ok(name: &str) -> bool {
    !name.trim().is_empty()
        && name.chars().count() <= MAX_NAME
        && !name.chars().any(char::is_control)
}

impl Command {
    pub fn check(&self) -> Result<(), Problem> {
        if !name_ok(&self.name) {
            return Err(Problem::Name);
        }
        if self.description.chars().count() > MAX_DESCRIPTION {
            return Err(Problem::Description);
        }
        let (needed, more) = match &self.what {
            What::Text(t) => (t.as_str(), ""),
            What::File(p) | What::Menu(p) => (p.trim(), ""),
            What::Program { path, args } => (path.trim(), args.as_str()),
        };
        if needed.is_empty() || needed.len() > MAX_TEXT || more.len() > MAX_TEXT {
            return Err(Problem::Content);
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: u32,
    #[serde(default, rename = "set", skip_serializing_if = "Vec::is_empty")]
    sets: Vec<FileSet>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileSet {
    name: String,
    #[serde(default, rename = "command", skip_serializing_if = "Vec::is_empty")]
    commands: Vec<FileCommand>,
}

/// Exactly one of `text`, `file`, `menu` and `program` is there.
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileCommand {
    name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    description: String,
    #[serde(default, skip_serializing_if = "is_default")]
    colour: Colour,
    #[serde(default, skip_serializing_if = "is_default")]
    to: To,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    menu: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    program: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    args: String,
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

impl From<&Command> for FileCommand {
    fn from(c: &Command) -> Self {
        let mut f = FileCommand {
            name: c.name.clone(),
            description: c.description.clone(),
            colour: c.colour,
            to: c.to,
            ..FileCommand::default()
        };
        match &c.what {
            What::Text(t) => f.text = Some(t.clone()),
            What::File(p) => f.file = Some(p.clone()),
            What::Menu(id) => f.menu = Some(id.clone()),
            What::Program { path, args } => {
                f.program = Some(path.clone());
                f.args = args.clone();
            }
        }
        f
    }
}

impl TryFrom<FileCommand> for Command {
    type Error = String;

    fn try_from(f: FileCommand) -> Result<Self, String> {
        let bad = |why: &str| Err(format!("command \u{201c}{}\u{201d}: {why}", f.name));
        let what = match (f.text, f.file, f.menu, f.program) {
            (Some(t), None, None, None) => What::Text(t),
            (None, Some(p), None, None) => What::File(p),
            (None, None, Some(id), None) => What::Menu(id),
            (None, None, None, Some(path)) => What::Program { path, args: f.args },
            _ => return bad("exactly one of text, file, menu and program is needed"),
        };
        let c = Command {
            name: f.name.clone(),
            description: f.description,
            colour: f.colour,
            what,
            to: f.to,
        };
        match c.check() {
            Ok(()) => Ok(c),
            Err(why) => bad(&format!("{why:?}")),
        }
    }
}

/// All sets, in the user's order. There is always at least one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quick {
    pub sets: Vec<Set>,
    on_disk: Fingerprint,
}

/// The name of the first set, in the file.
pub const FIRST_SET: &str = "Default";

pub fn path() -> Option<PathBuf> {
    crate::data_dir().map(|d| d.join("quick_commands.toml"))
}

impl Default for Quick {
    fn default() -> Self {
        Quick {
            sets: vec![Set {
                name: FIRST_SET.into(),
                commands: Vec::new(),
            }],
            on_disk: Fingerprint::of(None),
        }
    }
}

impl Quick {
    pub fn to_toml(&self) -> String {
        let set = |s: &Set| FileSet {
            name: s.name.clone(),
            commands: s.commands.iter().map(FileCommand::from).collect(),
        };
        let file = File {
            version: VERSION,
            sets: self.sets.iter().map(set).collect(),
        };
        let body = toml::to_string_pretty(&file).unwrap_or_default();
        format!("# MyXterm quick commands. Plain text: no passwords in here.\n{body}")
    }

    pub fn from_toml(text: &str) -> Result<Quick, String> {
        let text = text.trim_start_matches('\u{feff}');
        let file: File = toml::from_str(text).map_err(|e| {
            let why = e.message().lines().next().unwrap_or("unreadable");
            format!("not a MyXterm quick commands file: {why}")
        })?;
        if file.version != VERSION {
            let v = file.version;
            return Err(format!(
                "quick commands file version {v} (this MyXterm reads version {VERSION})"
            ));
        }
        let mut quick = Quick {
            sets: Vec::new(),
            ..Quick::default()
        };
        for s in file.sets {
            let commands = s.commands.into_iter().map(Command::try_from);
            let commands = commands.collect::<Result<Vec<_>, _>>()?;
            if commands.len() > MAX_COMMANDS {
                return Err(format!(
                    "set \u{201c}{}\u{201d} has too many commands",
                    s.name
                ));
            }
            quick
                .add_set(Set {
                    name: s.name.clone(),
                    commands,
                })
                .map_err(|why| format!("set \u{201c}{}\u{201d}: {why:?}", s.name))?;
        }
        if quick.sets.is_empty() {
            quick.sets = Quick::default().sets;
        }
        Ok(quick)
    }

    /// A missing file is the first start: one empty set.
    pub fn load(path: &Path) -> Result<Quick, String> {
        // Missing, with its backup there, is an interrupted save and no first start: that is an error.
        let read = myxterm_paths::store::read_for_load(path).map_err(|e| e.to_string())?;
        let Some(bytes) = read else {
            return Ok(Quick::default());
        };
        if bytes.len() > MAX_FILE {
            return Err("the quick commands file is larger than 4 MB".into());
        }
        let text = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
        Ok(Quick {
            on_disk: Fingerprint::of(Some(&bytes)),
            ..Quick::from_toml(text)?
        })
    }

    /// Writes the file, unless another MyXterm changed it since it was read: then nothing is written, and the caller
    /// reads it again.
    pub fn save(&mut self, path: &Path) -> Result<(), SaveError> {
        let text = self.to_toml();
        // It could not be read again.
        if text.len() > MAX_FILE {
            return Err(SaveError::TooLarge);
        }
        let saved =
            myxterm_paths::store::save_checked(path, self.on_disk, true, |disk| match disk {
                OnDisk::Unchanged => Ok(text.into_bytes()),
                OnDisk::Changed(_) => Err(SaveError::Changed),
            });
        self.on_disk = saved?;
        Ok(())
    }

    pub fn set(&self, name: &str) -> Option<usize> {
        let same = |s: &Set| s.name.trim().to_lowercase() == name.trim().to_lowercase();
        self.sets.iter().position(same)
    }

    pub fn add_set(&mut self, set: Set) -> Result<usize, Problem> {
        if !name_ok(&set.name) {
            return Err(Problem::Name);
        }
        if self.set(&set.name).is_some() {
            return Err(Problem::SetExists);
        }
        if self.sets.len() >= MAX_SETS || set.commands.len() > MAX_COMMANDS {
            return Err(Problem::TooMany);
        }
        self.sets.push(set);
        Ok(self.sets.len() - 1)
    }

    pub fn rename_set(&mut self, i: usize, name: &str) -> Result<(), Problem> {
        if !name_ok(name) {
            return Err(Problem::Name);
        }
        if self.set(name).is_some_and(|other| other != i) {
            return Err(Problem::SetExists);
        }
        if let Some(s) = self.sets.get_mut(i) {
            s.name = name.trim().to_string();
        }
        Ok(())
    }

    /// The last set is only emptied.
    pub fn remove_set(&mut self, i: usize) {
        if self.sets.len() > 1 && i < self.sets.len() {
            self.sets.remove(i);
        } else if let Some(s) = self.sets.get_mut(i) {
            s.commands.clear();
        }
    }

    /// Puts `command` at the end of set `set`, or in the place of command `at`.
    pub fn put(&mut self, set: usize, at: Option<usize>, command: Command) -> Result<(), Problem> {
        command.check()?;
        let Some(s) = self.sets.get_mut(set) else {
            return Ok(());
        };
        let full = s.commands.len() >= MAX_COMMANDS;
        match at.and_then(|i| s.commands.get_mut(i)) {
            Some(old) => *old = command,
            None if full => return Err(Problem::TooMany),
            None => s.commands.push(command),
        }
        Ok(())
    }

    /// Moves command `from` so that it stands where `to` is now.
    pub fn move_command(&mut self, set: usize, from: usize, to: usize) {
        if let Some(s) = self.sets.get_mut(set)
            && from < s.commands.len()
            && to < s.commands.len()
        {
            let c = s.commands.remove(from);
            s.commands.insert(to, c);
        }
    }
}

#[derive(Debug)]
pub enum SaveError {
    /// Another MyXterm wrote the file meanwhile.
    Changed,
    /// More than [`Quick::load`] reads.
    TooLarge,
    Io(std::io::Error),
}

impl From<std::io::Error> for SaveError {
    fn from(e: std::io::Error) -> Self {
        SaveError::Io(e)
    }
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveError::Changed => {
                f.write_str("another MyXterm changed the quick commands meanwhile")
            }
            SaveError::TooLarge => f.write_str("they would be larger than 4 MB"),
            SaveError::Io(e) => e.fmt(f),
        }
    }
}

/// What a session puts in for `$HOSTNAME` and `$USERNAME`; without one the word stays as it is.
#[derive(Debug, Clone, Default)]
pub struct Vars {
    pub host: Option<String>,
    pub user: Option<String>,
}

/// What a text command types: escapes and variables replaced, Enter as a carriage return.
pub fn typed(text: &str, vars: &Vars) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let vars = [("$HOSTNAME", &vars.host), ("$USERNAME", &vars.user)];
        let var = vars.into_iter().find_map(|(word, value)| {
            let after = rest.strip_prefix(word)?;
            let goes_on = after.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
            Some((after, value.as_deref().filter(|_| !goes_on)?))
        });
        // A line end is one Enter, however it is written.
        let enter = ["\\r\\n", "\r\n", "\\r", "\\n", "\r", "\n"];
        let enter = enter.into_iter().find_map(|e| rest.strip_prefix(e));
        let escapes = [
            ("\\t", '\t'),
            ("\\a", '\u{7}'),
            ("\\b", '\u{8}'),
            ("\\\\", '\\'),
            ("\\$", '$'),
        ];
        let escape = escapes
            .into_iter()
            .find_map(|(e, c)| Some((rest.strip_prefix(e)?, c)));
        rest = if let Some((after, value)) = var {
            out.push_str(value);
            after
        } else if let Some(after) = enter {
            out.push('\r');
            after
        } else if let Some((after, c)) = escape {
            out.push(c);
            after
        } else {
            out.push(c);
            &rest[c.len_utf8()..]
        };
    }
    out
}

/// The same command without real line ends: they are written as `\\n`, and a backslash that ends a line (the command
/// goes on in the next one) stays a backslash.
pub fn on_one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if matches!(chars.peek(), Some('\r' | '\n')) => out.push_str("\\\\"),
            '\\' => {
                out.push(c);
                out.extend(chars.next());
            }
            '\r' | '\n' => {
                if c == '\r' {
                    chars.next_if_eq(&'\n');
                }
                out.push_str("\\n");
            }
            c => out.push(c),
        }
    }
    out
}

/// `text` written so that [`typed`] gives it back: for text that is pasted into a command.
pub fn escaped(text: &str) -> String {
    let text = text.replace('\\', "\\\\").replace("\r\n", "\n");
    let text = text
        .replace("$HOSTNAME", "\\$HOSTNAME")
        .replace("$USERNAME", "\\$USERNAME");
    text.replace(['\r', '\n'], "\\n").replace('\t', "\\t")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(name: &str, text: &str) -> Command {
        Command {
            name: name.into(),
            description: String::new(),
            colour: Colour::Default,
            what: What::Text(text.into()),
            to: To::Current,
        }
    }

    fn full() -> Quick {
        let mut q = Quick::default();
        q.put(0, None, text("list", "ls -l\\n")).unwrap();
        let mut c = text("rc", "");
        c.what = What::File("/home/ops/rc.sh".into());
        (c.colour, c.to) = (Colour::SkyBlue, To::AllWindows);
        c.description = "sets \"it\" up".into();
        q.put(0, None, c.clone()).unwrap();
        let i = q
            .add_set(Set {
                name: "Net".into(),
                commands: Vec::new(),
            })
            .unwrap();
        c.what = What::Menu("a-split-right".into());
        q.put(i, None, c.clone()).unwrap();
        c.what = What::Program {
            path: "/bin/true".into(),
            args: "-a 'b c'".into(),
        };
        q.put(i, None, c).unwrap();
        q
    }

    #[test]
    fn the_file_gives_back_what_was_saved() {
        let q = full();
        assert_eq!(Quick::from_toml(&q.to_toml()).unwrap().sets, q.sets);
        assert!(q.to_toml().contains("text = 'ls -l\\n'") || q.to_toml().contains("ls -l"));
        // An empty file has the first set.
        assert_eq!(
            Quick::from_toml("version = 1").unwrap().sets,
            Quick::default().sets
        );
    }

    #[test]
    fn a_file_that_breaks_a_rule_is_refused_whole() {
        let set = "version = 1\n[[set]]\nname = \"a\"\n";
        for (bad, why) in [
            ("version = 2".to_string(), "version 2"),
            (format!("{set}extra = 1\n"), "extra"),
            (format!("{set}[[set]]\nname = \" A \"\n"), "SetExists"),
            (
                format!("{set}[[set.command]]\nname = \"x\"\n"),
                "exactly one",
            ),
            (
                format!("{set}[[set.command]]\nname = \"x\"\ntext = \"a\"\nfile = \"b\"\n"),
                "exactly one",
            ),
            (
                format!("{set}[[set.command]]\nname = \"\"\ntext = \"a\"\n"),
                "Name",
            ),
            (
                format!("{set}[[set.command]]\nname = \"x\"\ntext = \"\"\n"),
                "Content",
            ),
            (
                format!("{set}[[set.command]]\nname = \"x\"\ntext = \"a\"\nto = \"everyone\"\n"),
                "everyone",
            ),
        ] {
            let got = Quick::from_toml(&bad).expect_err(&bad);
            assert!(got.contains(why), "{got}");
        }
    }

    #[test]
    fn two_programs_never_overwrite_each_other() {
        let d = std::env::temp_dir().join(format!("myxterm-quick-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("quick_commands.toml");
        let (mut a, mut b) = (Quick::load(&p).unwrap(), Quick::load(&p).unwrap());
        a.put(0, None, text("one", "1")).unwrap();
        a.save(&p).unwrap();
        b.put(0, None, text("two", "2")).unwrap();
        assert!(matches!(b.save(&p), Err(SaveError::Changed)));
        let mut b = Quick::load(&p).unwrap();
        assert_eq!(b.sets, a.sets);
        b.put(0, None, text("two", "2")).unwrap();
        b.save(&p).unwrap();
        b.put(0, Some(0), text("first", "1")).unwrap();
        b.save(&p).unwrap();
        let names: Vec<String> = Quick::load(&p).unwrap().sets[0]
            .commands
            .iter()
            .map(|c| c.name.clone())
            .collect();
        assert_eq!(names, ["first", "two"]);
        // The file is gone and its backup is there: no first start, which would soon replace the backup, too.
        let bak = d.join("quick_commands.toml.bak");
        std::fs::rename(&p, &bak).unwrap();
        assert!(Quick::load(&p).is_err());
        std::fs::remove_file(&bak).unwrap();
        assert!(Quick::load(&p).is_ok());
        // What can't be read again isn't written.
        let mut large = Quick::load(&p).unwrap();
        large
            .add_set(Set {
                name: "b".into(),
                commands: Vec::new(),
            })
            .unwrap();
        for i in 0..2 * MAX_COMMANDS {
            let c = text(&i.to_string(), &"x".repeat(MAX_TEXT));
            large.put(i % 2, None, c).unwrap();
        }
        assert!(matches!(large.save(&p), Err(SaveError::TooLarge)));
        assert!(!p.exists());
        std::fs::write(&p, "\u{feff}version = 1\r\n").unwrap();
        assert!(Quick::load(&p).is_ok(), "as Notepad saves it");
        std::fs::write(&p, "nonsense").unwrap();
        assert!(Quick::load(&p).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn sets_and_commands_are_changed_within_the_rules() {
        let mut q = full();
        let again = Set {
            name: " net ".into(),
            commands: Vec::new(),
        };
        assert_eq!(q.add_set(again), Err(Problem::SetExists));
        assert_eq!(q.rename_set(1, "default"), Err(Problem::SetExists));
        assert_eq!(q.rename_set(1, " "), Err(Problem::Name));
        q.rename_set(1, "NET").unwrap();
        assert_eq!(q.sets[1].name, "NET");
        q.move_command(0, 0, 1);
        assert_eq!(q.sets[0].commands[1].name, "list");
        q.move_command(0, 0, 9);
        q.move_command(9, 0, 0);
        assert_eq!(q.put(0, None, text("", "a")), Err(Problem::Name));
        assert_eq!(q.put(0, None, text("a", "")), Err(Problem::Content));
        q.remove_set(1);
        q.remove_set(0);
        assert_eq!(q.sets.len(), 1);
        assert!(q.sets[0].commands.is_empty(), "the last set stays, empty");
        for i in 0..MAX_COMMANDS {
            q.put(0, None, text(&i.to_string(), "a")).unwrap();
        }
        assert_eq!(q.put(0, None, text("more", "a")), Err(Problem::TooMany));
    }

    #[test]
    fn a_text_is_typed_as_it_is_written() {
        let vars = Vars {
            host: Some("db.example".into()),
            user: Some("ops".into()),
        };
        for (text, want) in [
            ("ls", "ls"),
            ("ls\\n", "ls\r"),
            ("a\\r\\nb\\rc\\n\\n", "a\rb\rc\r\r"),
            ("a\nb\r\nc", "a\rb\rc"),
            ("\\t\\a\\b", "\t\u{7}\u{8}"),
            ("C:\\\\new", "C:\\new"),
            ("\\\\n", "\\n"),
            ("\\x \\", "\\x \\"),
            ("ssh $USERNAME@$HOSTNAME", "ssh ops@db.example"),
            (
                "\\$HOSTNAME $HOSTNAMES $PATH $",
                "$HOSTNAME $HOSTNAMES $PATH $",
            ),
            (" gr\u{fc}n \u{1f427}", " gr\u{fc}n \u{1f427}"),
        ] {
            assert_eq!(typed(text, &vars), want, "{text:?}");
        }
        assert_eq!(typed("$HOSTNAME", &Vars::default()), "$HOSTNAME");
        for text in [
            "docker run \\\n  -it x\r\n",
            "a\rb",
            "\\\\\nx",
            "a\\nb",
            "x\\",
        ] {
            let line = on_one_line(text);
            assert!(!line.contains(['\r', '\n']), "{line:?}");
            assert_eq!(typed(&line, &vars), typed(text, &vars), "{text:?}");
        }
        for text in ["a\\nb\tc\nd", "echo $HOSTNAME \\$USERNAME", "\\\\", "x\\"] {
            assert_eq!(
                typed(&escaped(text), &vars),
                text.replace('\n', "\r"),
                "{text:?}"
            );
        }
    }
}
