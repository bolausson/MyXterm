//! The two rows above the status bar (AUTO-001 and AUTO-109): quick commands, one button each, and a line
//! that sends what is typed in it. View > Quick commands and View > Send text show and hide them, in every window.
//! Both are off until then: a row changes the terminals' height, so it only comes and goes when the user says so.
//!
//! Every text goes to a destination ([`To`]). Whatever it is, a session that can't take input now (signing in, ended,
//! a paste that waits for its answer) or shows a password prompt gets nothing and is named, and PROD and administrator
//! sessions get it only after a question.

use super::sidebar_tree::{Confirm, ConfirmAction, Stop};
use super::strips::{MAIN_STRIP, WinId};
use super::*;
use crate::quick_editor::{QuickEditor, QuickEvent};
use crate::text_input::InputEvent;
use myxterm_l10n::{tr, trn};
use myxterm_sessions::quick::{
    self, Colour, Command as Quick1, Problem, Quick, Set, To, Vars, What,
};
use std::collections::HashMap;

const COMMANDS_H: f32 = 30.0;
const SEND_H: f32 = 30.0;
/// Lines remembered while MyXterm runs. They are written nowhere.
const MAX_LINES: usize = 100;
/// The largest text file sent.
const MAX_SENT_FILE: u64 = 1024 * 1024;
/// Session names in a message before "and N more".
const NAMED: usize = 5;

/// The line of one window: a field can only be in one.
struct SendLine {
    input: Entity<TextInput>,
    /// Which earlier line is shown; `None` while a new one is typed.
    earlier: Option<usize>,
    /// What was typed when Up was pressed: Down gives it back at the end.
    draft: String,
    _sub: Subscription,
}

/// What a row of a small menu here does.
#[derive(Clone)]
enum Act {
    PickSet(usize),
    NewSet,
    RenameSet,
    DeleteSet,
    SendTo(To),
    Edit(usize),
    Duplicate(usize),
    Delete(usize),
}

struct BarMenu {
    win: WinId,
    at: gpui::Point<gpui::Pixels>,
    rows: Vec<(Act, String, &'static str)>,
    cursor: Option<usize>,
    scroll: gpui::ScrollHandle,
    focus: FocusHandle,
    ret: Option<FocusHandle>,
}

/// The name of a new set, or a new name for set `rename`.
struct NameBox {
    rename: Option<String>,
    input: Entity<TextInput>,
    error: Option<String>,
    ret: Option<FocusHandle>,
}

pub(super) struct QuickBars {
    pub commands_open: bool,
    pub send_open: bool,
    /// The destination of the line.
    pub to: To,
    data: Quick,
    /// Why the file can't be used: nothing is written over it then.
    broken: Option<String>,
    pub set: String,
    lines: HashMap<WinId, SendLine>,
    earlier: Vec<String>,
    menu: Option<BarMenu>,
    editor: Option<(Entity<QuickEditor>, Option<FocusHandle>, Subscription)>,
    name: Option<NameBox>,
}

/// What is sent, before each session's own variables are put in.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Payload {
    /// A quick command's text, with escapes.
    Escaped(String),
    /// The line, typed as it is, and Enter.
    Line(String),
    /// A file's text. Programs that tell a paste from typing (shells, editors) get it as a paste.
    File(String),
}

/// A question that waits for its answer: the text and who gets it.
#[derive(Clone)]
pub(super) struct Waiting {
    payload: Payload,
    /// Those the question counted: PROD and administrator ones, and the others.
    guarded: Vec<Entity<TerminalView>>,
    unguarded: Vec<Entity<TerminalView>>,
    /// Those that couldn't take it when it was asked.
    missed: Vec<String>,
    win: WinId,
    /// That window's line had the keyboard.
    line: bool,
}

struct Target {
    view: Entity<TerminalView>,
    name: String,
    guard: Guard,
}

impl QuickBars {
    pub fn new(settings: &crate::app_settings::Settings) -> QuickBars {
        let (data, broken) = load();
        QuickBars {
            commands_open: settings.quick_commands,
            send_open: settings.send_text,
            to: settings.send_to,
            set: settings.quick_set.clone(),
            data,
            broken,
            lines: HashMap::new(),
            earlier: Vec::new(),
            menu: None,
            editor: None,
            name: None,
        }
    }

    /// The set that is shown: the remembered one, or the first.
    fn shown(&self) -> usize {
        self.data.set(&self.set).unwrap_or(0)
    }

    /// How high the rows that are on are together: notifications sit above them.
    pub fn height(&self) -> f32 {
        let row = |on: bool, h: f32| if on { h } else { 0.0 };
        row(self.commands_open, COMMANDS_H) + row(self.send_open, SEND_H)
    }

    /// Another tab is shown in window `win`: a menu of the rows there goes, as the tab menu does.
    pub fn drop_menu(&mut self, win: WinId) {
        self.menu.take_if(|m| m.win == win);
    }

    pub fn sheet_open(&self) -> bool {
        self.editor.is_some() || self.name.is_some()
    }

    /// What has the keyboard in the open one of them.
    pub fn sheet_focus(&self, cx: &App) -> Option<FocusHandle> {
        let editor = self.editor.as_ref().map(|e| e.0.focus_handle(cx));
        editor.or_else(|| self.name.as_ref().map(|b| b.input.focus_handle(cx)))
    }
}

/// The file; the demo never shows or changes the user's own.
fn file() -> Option<std::path::PathBuf> {
    if std::env::var_os("MYXTERM_DEMO").is_some() {
        return None;
    }
    quick::path()
}

fn load() -> (Quick, Option<String>) {
    match file().map(|p| Quick::load(&p)) {
        None => (Quick::default(), None),
        Some(Ok(q)) => (q, None),
        Some(Err(why)) => (Quick::default(), Some(why)),
    }
}

pub(crate) fn to_name(to: To) -> &'static str {
    match to {
        To::Current => tr!(ctx = "send text to", "Current session"),
        To::Group => tr!(ctx = "send text to", "Current tab group"),
        To::Window => tr!(ctx = "send text to", "All sessions in this window"),
        To::AllWindows => tr!(ctx = "send text to", "All sessions in all windows"),
        To::Visible => tr!(ctx = "send text to", "Visible sessions"),
        To::Connected => tr!(ctx = "send text to", "Connected sessions"),
    }
}

pub(crate) fn problem_text(p: &Problem) -> String {
    match p {
        Problem::Name => tr!("Type a name, at most 64 characters."),
        Problem::Description => tr!("The description is too long."),
        Problem::Content => tr!("There is nothing to do yet, or it is too long."),
        Problem::SetExists => tr!("There is a set with this name already."),
        Problem::TooMany => tr!("That's as many as fit."),
        Problem::Gone => tr!("This set was renamed or deleted in another MyXterm."),
    }
    .into()
}

/// The glyph of a command's type.
fn what_icon(what: &What) -> &'static str {
    match what {
        What::Text(_) => "terminal",
        What::File(_) => "file",
        What::Menu(_) => "list",
        What::Program { .. } => "maximize",
    }
}

/// The colour on a dark and on a light theme: clear enough to tell ten thin glyphs apart, which the theme's own roles
/// aren't in every theme.
fn colour_value(colour: Colour, dark: bool) -> Option<u32> {
    let (on_dark, on_light) = match colour {
        Colour::Default => return None,
        Colour::Red => (0xFF6369, 0xCE2C31),
        Colour::Orange => (0xFF8B3E, 0xC24A00),
        Colour::Yellow => (0xF5D90A, 0x8A6100),
        Colour::Green => (0x3DD68C, 0x18794E),
        Colour::Blue => (0x6CA8FF, 0x0D5BD7),
        Colour::Purple => (0xC58AF5, 0x8145B5),
        Colour::Brown => (0xC79A73, 0x815E46),
        Colour::SkyBlue => (0x7CE2FE, 0x00749E),
        Colour::Gray => (0x9BA1A6, 0x60646C),
    };
    Some(if dark { on_dark } else { on_light })
}

/// The glyph of a command, in its colour.
pub(crate) fn command_glyph(what: &What, side: f32, colour: Colour) -> gpui::Svg {
    let glyph = icon(what_icon(what), side, color::TEXT_SECONDARY);
    match colour_value(colour, theme::theme().is_dark()) {
        Some(value) => glyph.text_color(theme::lit(value)),
        None => glyph,
    }
}

/// Whether a quick command looks as if a password or a token is written in it. They are kept in a plain text file.
pub(crate) fn looks_secret(what: &What) -> bool {
    let secret =
        |text: &str| (text.split(['\r', '\n'])).any(myxterm_suggest::secret::line_is_secret);
    match what {
        What::Text(t) => secret(&quick::typed(t, &Vars::default())),
        What::Program { args, .. } => secret(args),
        What::File(_) | What::Menu(_) => false,
    }
}

/// "a, b, c, d, e and 3 more".
fn named(names: &[String]) -> String {
    let shown = names[..names.len().min(NAMED)].join(", ");
    match names.len().saturating_sub(NAMED) {
        0 => shown,
        more => tr!("{shown} and {more} more", shown = shown, more = more),
    }
}

/// What the question shows of a text: its start, with Enter visible.
fn preview(payload: &Payload) -> String {
    let text = match payload {
        Payload::Escaped(t) => quick::typed(t, &Vars::default()),
        Payload::Line(t) => format!("{t}\r"),
        Payload::File(t) => t.replace('\n', "\r"),
    };
    let mut shown: String = text.chars().take(160).collect();
    if shown.len() < text.len() {
        shown.push('\u{2026}');
    }
    let shown = shown.replace('\r', " \u{21a9} ");
    shown
        .replace(|c: char| c.is_control(), "\u{b7}")
        .trim_end()
        .to_string()
}

impl Workspace {
    pub(super) fn toggle_quick_commands(&mut self, cx: &mut Context<Self>) {
        self.quick.commands_open = !self.quick.commands_open;
        // Another MyXterm may have changed them; and a file that was repaired is read again.
        (self.quick.data, self.quick.broken) = load();
        self.quick.menu = None;
        self.save_settings();
        cx.notify();
    }

    pub(super) fn toggle_send_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.quick.send_open = !self.quick.send_open;
        self.quick.menu = None;
        let win = self.strips[self.strip_in(window)].win;
        if self.quick.send_open {
            let input = self.send_line(win, cx);
            window.focus(&input.focus_handle(cx), cx);
        } else {
            self.refocus_active(window, cx);
            // The line is gone in every window: where it had the keyboard, the terminal gets it.
            for (other, line) in self.quick.lines.iter().filter(|(w, _)| **w != win) {
                let line = line.input.focus_handle(cx);
                self.in_strip(*other, cx, move |ws, window, cx| {
                    if line.is_focused(window) {
                        ws.refocus_active(window, cx);
                    }
                });
            }
        }
        self.save_settings();
        cx.notify();
    }

    fn send_line(&mut self, win: WinId, cx: &mut Context<Self>) -> Entity<TextInput> {
        if let Some(l) = self.quick.lines.get(&win) {
            return l.input.clone();
        }
        // Those of windows that are gone.
        let open: Vec<WinId> = self.strips.iter().map(|s| s.win).collect();
        self.quick.lines.retain(|w, _| open.contains(w));
        let input = cx.new(|cx| {
            let hint = tr!("Send text to the sessions");
            TextInput::new(hint, "", cx)
                .bare()
                .mono()
                // A long paste is sent whole.
                .max_len(1024 * 1024)
        });
        let _sub = cx.subscribe(&input, move |ws, _, _: &InputEvent, cx| {
            if let Some(l) = ws.quick.lines.get_mut(&win) {
                l.earlier = None;
            }
            cx.notify();
        });
        let line = SendLine {
            input: input.clone(),
            earlier: None,
            draft: String::new(),
            _sub,
        };
        self.quick.lines.insert(win, line);
        input
    }

    /// The terminals `to` means, seen from the window of strip `s`.
    fn targets(&self, s: usize, to: To, cx: &App) -> Vec<Target> {
        let mut out = Vec::new();
        for (ti, tab) in self.tabs.iter().enumerate() {
            let Tab::Terminal(t) = tab else {
                continue;
            };
            let here = self.strip_of(ti);
            // The drop-down terminal off the screen: nobody sees that it would get the text, whatever `to` says.
            if self.strip_hidden(here) {
                continue;
            }
            for (pi, p) in t.panes.iter().enumerate() {
                let shown = ti == self.active_of(here);
                let wanted = match to {
                    To::Current => ti == self.active_of(s) && pi == t.focused,
                    To::Group => here == s,
                    To::Window => self.strips[here].win == self.strips[s].win,
                    To::AllWindows => true,
                    To::Visible => shown,
                    To::Connected => {
                        let v = p.view.read(cx);
                        let local = matches!(v.identity(), Identity::Local { .. });
                        !local && v.liveness(cx) != multi_input::Live::Ended
                    }
                };
                if wanted {
                    out.push(Target {
                        view: p.view.clone(),
                        // Not the tab's title, which can be "powershell" or "vim"; with the container, if it is in one.
                        name: self.pane_title(p, cx),
                        guard: self.pane_guard(p, cx),
                    });
                }
            }
        }
        out
    }

    fn pane_of(&self, view: &Entity<TerminalView>) -> Option<&Pane> {
        match self.tabs.get(self.tab_of_view(view)?) {
            Some(Tab::Terminal(t)) => t.panes.iter().find(|p| p.view == *view),
            _ => None,
        }
    }

    fn vars(&self, view: &Entity<TerminalView>, cx: &App) -> Vars {
        // The session's own values. Its saved entry only fills the gaps, and not if it leads elsewhere by now.
        let entry = self.pane_of(view).and_then(|p| {
            let id = p.session.as_deref()?;
            let entry = self.entry_by_id(id);
            entry.filter(|e| shows_session(p, id, Some(e), cx))
        });
        let some = |v: &str| (!v.is_empty()).then(|| v.to_string());
        let (host, user) = match view.read(cx).identity() {
            Identity::Ssh(t) => (some(&t.host), t.user.clone()),
            Identity::Telnet { host, .. } => (some(host), None),
            Identity::Local { .. }
            | Identity::Serial { .. }
            | Identity::Mosh { .. }
            | Identity::Pod { .. } => (None, None),
        };
        Vars {
            host: host.or_else(|| entry.and_then(|e| some(&e.host))),
            user: user.or_else(|| entry.and_then(|e| e.user.clone())),
        }
    }

    /// Sends `payload` to `to`, seen from the window the user acts in; asks first if PROD is among them.
    pub(super) fn send_to(
        &mut self,
        payload: Payload,
        to: To,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.targets(self.strip_in(window), to, cx);
        self.send_to_targets(payload, targets, window, cx);
    }

    fn send_to_targets(
        &mut self,
        payload: Payload,
        targets: Vec<Target>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // One question at a time: a second would take the place of the first, and its text would be lost.
        if self.tree.confirm.is_some() {
            let text = tr!("Not sent: answer the question that is open first.");
            return self.push_warning(text.into(), cx);
        }
        let can = |t: &Target| t.view.read(cx).takes_sent_text(cx);
        let guarded: Vec<String> = targets
            .iter()
            .filter(|t| t.guard.guarded() && can(t))
            .map(|t| t.name.clone())
            .collect();
        let all: Vec<_> = targets.iter().map(|t| t.view.clone()).collect();
        if guarded.is_empty() {
            return self.deliver(&payload, &all, Vec::new(), cx);
        }
        let win = self.strips[self.strip_in(window)].win;
        let line = self.quick.lines.get(&win);
        let line = line.is_some_and(|l| l.input.focus_handle(cx).is_focused(window));
        let others: Vec<_> = targets.iter().filter(|t| !t.guard.guarded()).collect();
        let ready = others.iter().filter(|t| can(t)).count();
        let n = ready + guarded.len();
        let confirm = Confirm {
            title: trn!(
                n = n,
                one = "Send this to {n} session?",
                other = "Send this to {n} sessions?"
            ),
            lines: vec![
                preview(&payload),
                trn!(
                    n = guarded.len(),
                    one = "{n} is PROD or runs as administrator: {names}.",
                    other = "{n} are PROD or run as administrator: {names}.",
                    names = named(&guarded)
                ),
            ],
            prod: guarded.len(),
            button: trn!(n = n, one = "Send to {n}", other = "Send to all {n}"),
            alt: (ready > 0).then(|| {
                trn!(
                    n = ready,
                    one = "Only to the other {n}",
                    other = "Only to the other {n}"
                )
            }),
            action: ConfirmAction::SendText(Box::new(Waiting {
                payload,
                guarded: targets
                    .iter()
                    .filter(|t| t.guard.guarded() && can(t))
                    .map(|t| t.view.clone())
                    .collect(),
                unguarded: others
                    .iter()
                    .filter(|t| can(t))
                    .map(|t| t.view.clone())
                    .collect(),
                missed: targets
                    .iter()
                    .filter(|t| !can(t))
                    .map(|t| t.name.clone())
                    .collect(),
                win,
                line,
            })),
            at: Stop::Cancel,
        };
        self.ask(confirm, window, cx);
    }

    /// The answer to the question of [`Self::send_to`].
    pub(super) fn send_answered(
        &mut self,
        w: Waiting,
        answer: Stop,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if answer != Stop::Cancel {
            // One that became PROD meanwhile was not asked about.
            let prod = |v: &Entity<TerminalView>| {
                let pane = self.pane_of(v);
                pane.is_some_and(|p| self.pane_guard(p, cx).guarded())
            };
            let (changed, mut views): (Vec<_>, Vec<_>) = w.unguarded.into_iter().partition(prod);
            let mut missed = w.missed;
            let changed = changed.iter().filter_map(|v| self.pane_of(v));
            missed.extend(changed.map(|p| self.pane_title(p, cx)));
            if answer == Stop::Confirm {
                views.extend(w.guarded);
            }
            self.deliver(&w.payload, &views, missed, cx);
        }
        // The keyboard goes back where it was, to the line above all: the next line typed is a line again, and not
        // something for the terminal in front.
        if self.strips[self.strip_in(window)].win == w.win {
            return self.back_from_question(w.line, window, cx);
        }
        // Asked from another window: a box that is open in this one goes on where it was.
        let sheet = self.editor.is_some() || self.wsp.sheet.is_some() || self.quick.sheet_open();
        match self.tree.confirm_ret.take() {
            Some(h) if sheet => window.focus(&h, cx),
            _ => self.refocus_active(window, cx),
        }
        if self.strip_ix(w.win).is_some() {
            self.in_strip(w.win, cx, move |ws, window, cx| {
                window.activate_window();
                ws.back_from_question(w.line, window, cx)
            });
        }
    }

    /// To the line, if the question came from it and it is still there; else to the tab in front.
    fn back_from_question(&mut self, line: bool, window: &mut Window, cx: &mut Context<Self>) {
        let win = self.strips[self.strip_in(window)].win;
        match self.quick.lines.get(&win) {
            Some(l) if line && self.quick.send_open => window.focus(&l.input.focus_handle(cx), cx),
            _ => self.refocus_active(window, cx),
        }
    }

    fn deliver(
        &mut self,
        payload: &Payload,
        views: &[Entity<TerminalView>],
        mut missed: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        for view in views {
            // A tab that was closed while the question was open.
            if self.pane_of(view).is_none() {
                continue;
            }
            let vars = self.vars(view, cx);
            let sent = view.update(cx, |v, cx| match payload {
                Payload::Escaped(t) => v.type_text(&quick::typed(t, &vars), cx),
                Payload::Line(t) => v.type_text(&format!("{t}\r"), cx),
                Payload::File(t) => v.put_text(t, cx),
            });
            if !sent && let Some(p) = self.pane_of(view) {
                missed.push(self.pane_title(p, cx));
            }
        }
        if !missed.is_empty() {
            let text = tr!(
                "Not sent to {names}: watch only, signing in, at a password prompt, ended, still pasting, or PROD since the question.",
                names = named(&missed)
            );
            self.push_warning(text, cx);
        } else if views.is_empty() {
            self.push_warning(tr!("There is no session to send this to.").into(), cx);
        }
        cx.notify();
    }

    fn press(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let set = self.quick.shown();
        let Some(cmd) = self.quick.data.sets[set].commands.get(i).cloned() else {
            return;
        };
        match cmd.what {
            What::Text(t) => {
                self.refocus_active(window, cx);
                self.send_to(Payload::Escaped(t), cmd.to, window, cx);
            }
            What::File(path) => {
                self.refocus_active(window, cx);
                self.send_file(path, cmd.to, window, cx);
            }
            What::Menu(id) => {
                self.refocus_active(window, cx);
                match crate::palette::commands().iter().find(|c| c.id == id) {
                    Some(c) => window.dispatch_action((c.action)(), cx),
                    None => {
                        let text = tr!("This MyXterm doesn't have that command.");
                        self.push_warning(text.into(), cx);
                    }
                }
            }
            What::Program { path, args } => {
                if let Err(why) = start_program(&path, &args) {
                    let text = tr!("Couldn't start {path}: {why}", path = path, why = why);
                    self.push_warning(text, cx);
                }
            }
        }
        cx.notify();
    }

    fn send_file(&mut self, path: String, to: To, window: &mut Window, cx: &mut Context<Self>) {
        let shown = path.clone();
        let read = cx.background_spawn(async move { read_text(&expand_home(&path)) });
        // The window it was pressed in, and the sessions that were meant then.
        let here = window.window_handle();
        let targets = self.targets(self.strip_in(window), to, cx);
        let views: Vec<_> = targets.into_iter().map(|t| t.view).collect();
        cx.spawn(async move |ws, cx| {
            let text = read.await;
            let _ = here.update(cx, |_, window, cx| {
                ws.update(cx, |ws, cx| match text {
                    Ok(text) => {
                        let mut targets = ws.targets(MAIN_STRIP, To::AllWindows, cx);
                        targets.retain(|t| views.contains(&t.view));
                        ws.send_to_targets(Payload::File(text), targets, window, cx)
                    }
                    Err(why) => {
                        let why = tr!("Couldn't send {path}: {why}", path = shown, why = why);
                        ws.push_warning(why, cx);
                    }
                })
            });
        })
        .detach();
    }

    fn line_key(
        &mut self,
        win: WinId,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(line) = self.quick.lines.get_mut(&win) else {
            return;
        };
        let input = line.input.clone();
        match ev.keystroke.key.as_str() {
            "enter" if ev.is_held => {}
            "down" if line.earlier.is_none() => {}
            "enter" => {
                let text = input.read(cx).text();
                line.earlier = None;
                input.update(cx, |i, cx| i.set_text("", cx));
                if !text.trim().is_empty() && self.quick.earlier.last() != Some(&text) {
                    self.quick.earlier.push(text.clone());
                    let over = self.quick.earlier.len().saturating_sub(MAX_LINES);
                    self.quick.earlier.drain(..over);
                }
                self.send_to(Payload::Line(text), self.quick.to, window, cx);
            }
            key @ ("up" | "down") => {
                let n = self.quick.earlier.len();
                if line.earlier.is_none() {
                    line.draft = input.read(cx).text();
                }
                let draft = line.draft.clone();
                let at = match (key, line.earlier) {
                    ("up", None) => n.checked_sub(1),
                    ("up", Some(i)) => Some(i.saturating_sub(1)),
                    (_, i) => i.map(|i| i + 1).filter(|i| *i < n),
                };
                let text = at.and_then(|i| self.quick.earlier.get(i)).cloned();
                let text = text.unwrap_or(draft);
                input.update(cx, |i, cx| i.set_text(&text, cx));
                // Told after this, the change of the text would forget the place.
                let ws = cx.entity();
                cx.defer(move |cx| {
                    ws.update(cx, |ws, _| {
                        if let Some(l) = ws.quick.lines.get_mut(&win) {
                            l.earlier = at;
                        }
                    })
                });
            }
            "escape" => self.refocus_active(window, cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Changes the commands and writes the file. Another MyXterm's change comes first: then the sets are read again
    /// and nothing is changed.
    fn change_quick(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Quick) -> Result<(), Problem>,
    ) -> Result<(), String> {
        if let Some(why) = &self.quick.broken {
            return Err(tr!(
                "The quick commands can't be changed: {why}.",
                why = why
            ));
        }
        let mut data = self.quick.data.clone();
        change(&mut data).map_err(|p| problem_text(&p))?;
        if let Some(p) = file() {
            data.save(&p).map_err(|e| {
                if let quick::SaveError::Changed = e {
                    (self.quick.data, self.quick.broken) = load();
                }
                tr!("Couldn't save the quick commands: {why}.", why = e)
            })?;
        }
        self.quick.data = data;
        cx.notify();
        Ok(())
    }

    /// Of the sets that another program had, those that come along: a set whose name is here already stays as it is,
    /// unless it is empty. Two with one name are one. Each with the number of its commands that can't.
    pub(super) fn new_sets(sets: Vec<(Set, usize)>) -> Vec<(Set, usize)> {
        let here = load().0;
        let (mut new, mut left_out) = (Quick::default(), Vec::new());
        new.sets.clear();
        for (s, left) in sets {
            if (here.set(&s.name)).is_some_and(|i| !here.sets[i].commands.is_empty()) {
                continue;
            }
            match new.set(&s.name) {
                Some(i) => {
                    new.sets[i].commands.extend(s.commands);
                    left_out[i] += left;
                }
                None => {
                    new.sets.push(s);
                    left_out.push(left);
                }
            }
        }
        new.sets.into_iter().zip(left_out).collect()
    }

    /// Adds sets that another program had, and returns how many commands that were. A set whose name is here already
    /// stays as it is, unless it is empty.
    pub(super) fn import_quick(
        &mut self,
        sets: Vec<(Set, usize)>,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        // Read again: the file may have been changed since the start.
        (self.quick.data, self.quick.broken) = load();
        let mut sets: Vec<Set> = Self::new_sets(sets).into_iter().map(|(s, _)| s).collect();
        sets.retain(|s| !s.commands.is_empty());
        let (Some(first), n) = (
            sets.first().map(|s| s.name.clone()),
            sets.iter().map(|s| s.commands.len()).sum(),
        ) else {
            return Ok(0);
        };
        self.change_quick(cx, |q| {
            for s in sets {
                match q.set(&s.name) {
                    Some(_) if s.commands.len() > quick::MAX_COMMANDS => {
                        return Err(Problem::TooMany);
                    }
                    Some(i) => q.sets[i].commands = s.commands,
                    None => q.add_set(s).map(|_| ())?,
                }
            }
            Ok(())
        })?;
        // They are what is seen when the row is turned on, if it shows nothing yet.
        if self.quick.data.sets[self.quick.shown()].commands.is_empty() {
            self.quick.set = first;
            self.save_settings();
        }
        Ok(n)
    }

    fn change_or_say(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Quick) -> Result<(), Problem>,
    ) {
        if let Err(why) = self.change_quick(cx, change) {
            self.push_warning(why, cx);
        }
    }

    /// The window for a command: a new one at the end of the shown set, or command `at` of it.
    fn edit_quick(&mut self, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if self.asked_elsewhere(window) {
            self.in_main(cx, move |ws, window, cx| ws.edit_quick(at, window, cx));
            return;
        }
        if let Some(why) = &self.quick.broken {
            self.banner = Some(tr!(
                "The quick commands can't be changed: {why}.",
                why = why
            ));
            cx.notify();
            return;
        }
        // The one that is open stays: it can have something typed that isn't saved.
        if let Some((editor, ..)) = &self.quick.editor {
            let h = editor.focus_handle(cx);
            if !h.contains_focused(window, cx) {
                window.focus(&h, cx);
            }
            window.activate_window();
            return;
        }
        let set = self.quick.data.sets[self.quick.shown()].clone();
        let old = at.and_then(|i| set.commands.get(i)).cloned();
        let ret = window.focused(cx);
        let was = old.clone();
        let editor = cx.new(|cx| QuickEditor::new(was, window, cx));
        let sub = self.hub_subscribe(&editor, cx, move |ws, ed, ev: &QuickEvent, window, cx| {
            if let QuickEvent::Save(command) = ev {
                let saved = ws.change_quick(cx, |q| {
                    // By name and content: it can have moved, or be gone, by now.
                    let i = q.set(&set.name).ok_or(Problem::Gone)?;
                    let same = |c: &Quick1| Some(c) == old.as_ref();
                    let all = &q.sets[i].commands;
                    let here = at.filter(|&i| all.get(i).is_some_and(same));
                    let at = here.or_else(|| all.iter().position(same));
                    q.put(i, at, (**command).clone())
                });
                if let Err(why) = saved {
                    ed.update(cx, |ed, cx| ed.fail(why, cx));
                    return;
                }
            }
            if let Some((_, ret, _)) = ws.quick.editor.take() {
                ws.focus_back(ret, window, cx);
            }
            cx.notify();
        });
        self.quick.menu = None;
        self.quick.editor = Some((editor, ret, sub));
        cx.notify();
    }

    fn name_quick_set(
        &mut self,
        rename: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.asked_elsewhere(window) {
            self.in_main(cx, move |ws, window, cx| {
                ws.name_quick_set(rename, window, cx)
            });
            return;
        }
        if self.quick.sheet_open() {
            window.activate_window();
            return;
        }
        // By its name: another MyXterm can change the order.
        let rename = rename.and_then(|i| self.quick.data.sets.get(i));
        let rename = rename.map(|s| s.name.clone());
        let now = rename.clone().unwrap_or_default();
        let input = cx.new(|cx| {
            TextInput::new(tr!(ctx = "quick command set", "Name"), &now, cx)
                .bare()
                .first_line_paste()
                .max_len(quick::MAX_NAME * 4)
        });
        input.update(cx, |i, cx| i.select_whole(cx));
        let ret = window.focused(cx);
        window.focus(&input.focus_handle(cx), cx);
        self.quick.name = Some(NameBox {
            rename,
            input,
            error: None,
            ret,
        });
        cx.notify();
    }

    fn close_quick_name(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.quick.name.as_ref() else {
            return;
        };
        if save {
            let name = b.input.read(cx).text().trim().to_string();
            let rename = b.rename.clone();
            let named = name.clone();
            let saved = self.change_quick(cx, |q| match rename {
                Some(old) => {
                    let i = q.set(&old).ok_or(Problem::Gone)?;
                    q.rename_set(i, &named)
                }
                None => {
                    let set = Set {
                        name: named,
                        commands: Vec::new(),
                    };
                    q.add_set(set).map(|_| ())
                }
            });
            if let Err(why) = saved {
                if let Some(b) = self.quick.name.as_mut() {
                    b.error = Some(why);
                }
                cx.notify();
                return;
            }
            self.quick.set = name;
            self.save_settings();
        }
        let ret = self.quick.name.take().and_then(|b| b.ret);
        self.focus_back(ret, window, cx);
        cx.notify();
    }

    fn act(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        let set = self.quick.shown();
        match act {
            Act::PickSet(i) => {
                if let Some(s) = self.quick.data.sets.get(i) {
                    self.quick.set = s.name.clone();
                    self.save_settings();
                }
            }
            Act::NewSet => self.name_quick_set(None, window, cx),
            Act::RenameSet => self.name_quick_set(Some(set), window, cx),
            Act::DeleteSet => {
                let s = &self.quick.data.sets[set];
                let (name, n) = (s.name.clone(), s.commands.len());
                let line = trn!(
                    n = n,
                    one = "{n} command is deleted with it.",
                    other = "{n} commands are deleted with it."
                );
                self.ask_delete(name, None, vec![line], window, cx);
            }
            Act::SendTo(to) => {
                self.quick.to = to;
                self.save_settings();
            }
            Act::Edit(i) => self.edit_quick(Some(i), window, cx),
            Act::Duplicate(i) => self.change_or_say(cx, |q| {
                let Some(mut c) = q.sets[set].commands.get(i).cloned() else {
                    return Ok(());
                };
                let name: String = c.name.chars().take(quick::MAX_NAME - 2).collect();
                c.name = format!("{name} 2");
                q.put(set, None, c)?;
                let last = q.sets[set].commands.len() - 1;
                q.move_command(set, last, i + 1);
                Ok(())
            }),
            Act::Delete(i) => {
                if let Some(c) = self.quick.data.sets[set].commands.get(i) {
                    self.ask_delete(c.name.clone(), Some(i), Vec::new(), window, cx);
                }
            }
        }
        cx.notify();
    }

    /// `at`: a command of the shown set; else the set itself.
    fn ask_delete(
        &mut self,
        name: String,
        at: Option<usize>,
        lines: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let set = self.quick.shown();
        let s = &self.quick.data.sets[set];
        let what = at.and_then(|i| s.commands.get(i)).cloned();
        let confirm = Confirm {
            title: tr!("Delete \u{201c}{name}\u{201d}?", name = name),
            lines,
            prod: 0,
            button: tr!(button, ctx = "quick command", "Delete").into(),
            alt: None,
            action: ConfirmAction::DeleteQuick(s.name.clone(), what.map(Box::new)),
            at: Stop::Cancel,
        };
        self.ask(confirm, window, cx);
    }

    pub(super) fn delete_quick(
        &mut self,
        set: &str,
        command: Option<&Quick1>,
        cx: &mut Context<Self>,
    ) {
        self.change_or_say(cx, |q| {
            let Some(i) = q.set(set) else {
                return Ok(());
            };
            match command {
                None => q.remove_set(i),
                Some(c) => {
                    if let Some(at) = q.sets[i].commands.iter().position(|x| x == c) {
                        q.sets[i].commands.remove(at);
                    }
                }
            }
            Ok(())
        });
    }

    fn open_bar_menu(
        &mut self,
        rows: Vec<(Act, String, &'static str)>,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // One that is open in another window goes, and gives the keyboard there back.
        if let Some(m) = self.quick.menu.take() {
            self.in_strip(m.win, cx, move |ws, window, cx| match m.ret {
                Some(h) if m.focus.is_focused(window) => window.focus(&h, cx),
                None if m.focus.is_focused(window) => ws.refocus_active(window, cx),
                _ => {}
            });
        }
        let focus = cx.focus_handle();
        let ret = window.focused(cx);
        window.focus(&focus, cx);
        self.menu = None;
        self.quick.menu = Some(BarMenu {
            win: self.strips[self.strip_in(window)].win,
            at,
            rows,
            cursor: None,
            scroll: gpui::ScrollHandle::new(),
            focus,
            ret,
        });
        cx.notify();
    }

    fn close_bar_menu(&mut self, act: Option<Act>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.quick.menu.take() else {
            return;
        };
        match m.ret {
            Some(h) => window.focus(&h, cx),
            None => self.refocus_active(window, cx),
        }
        if let Some(act) = act {
            self.act(act, window, cx);
        }
        cx.notify();
    }

    fn bar_menu_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.quick.menu.as_mut() else {
            return;
        };
        let n = m.rows.len();
        match ev.keystroke.key.as_str() {
            "down" => m.cursor = Some(m.cursor.map_or(0, |c| (c + 1) % n)),
            "up" => m.cursor = Some(m.cursor.map_or(n - 1, |c| (c + n - 1) % n)),
            "enter" | "space" => {
                let act = m.cursor.map(|c| m.rows[c].0.clone());
                if act.is_some() {
                    self.close_bar_menu(act, window, cx);
                }
            }
            "escape" | "tab" => self.close_bar_menu(None, window, cx),
            // Keys never reach the terminal behind an open menu.
            _ => {}
        }
        if let Some((m, at)) = self.quick.menu.as_ref().and_then(|m| Some((m, m.cursor?))) {
            m.scroll.scroll_to_item(at);
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn set_menu(&self) -> Vec<(Act, String, &'static str)> {
        let shown = self.quick.shown();
        let sets = self.quick.data.sets.iter().enumerate();
        let mut rows: Vec<(Act, String, &'static str)> = sets
            .map(|(i, s)| {
                let mark = if i == shown { "check" } else { "" };
                (Act::PickSet(i), s.name.clone(), mark)
            })
            .collect();
        rows.push((Act::NewSet, tr!("New set\u{2026}").into(), "plus"));
        rows.push((Act::RenameSet, tr!("Rename this set\u{2026}").into(), ""));
        rows.push((
            Act::DeleteSet,
            tr!("Delete this set\u{2026}").into(),
            "trash",
        ));
        rows
    }

    /// The rows that are on, for the window of strip `s`, from top to bottom.
    pub(super) fn quick_rows(
        &mut self,
        s: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let mut rows = Vec::new();
        if self.quick.commands_open {
            rows.push(self.commands_row(cx));
        }
        if self.quick.send_open {
            rows.push(self.send_row(s, window, cx));
        }
        rows
    }

    fn commands_row(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let set = &self.quick.data.sets[self.quick.shown()];
        let bar_button = |id: gpui::ElementId| {
            focusable_flat(div().id(id))
                .flex_none()
                .h(px(24.0))
                .px_2()
                .flex()
                .items_center()
                .gap(px(6.0))
                .rounded(px(size::R_MD))
                .cursor_pointer()
                .hover(|s| s.bg(c(color::HOVER)))
                // The keyboard stays where it is: the text goes there.
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        };
        let chooser = bar_button("quick-set".into())
            .debug_selector(|| "quick-set".into())
            .tooltip(crate::files_panel::tip(tr!("Command set"), &[]))
            .on_click(cx.listener(|ws, ev: &gpui::ClickEvent, window, cx| {
                let rows = ws.set_menu();
                ws.open_bar_menu(rows, ev.position(), window, cx);
            }))
            .text_color(c(color::TEXT_SECONDARY))
            .child(
                div()
                    .max_w(px(160.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(set.name.clone()),
            )
            .child(icon("chevron-up", 12.0, color::TEXT_TERTIARY));
        let buttons = set.commands.iter().enumerate().map(|(i, cmd)| {
            let tip = match (&*cmd.description, &cmd.what) {
                ("", What::Text(t) | What::File(t)) => t.chars().take(200).collect(),
                ("", What::Program { path, args }) => format!("{path} {args}"),
                ("", What::Menu(id)) => {
                    let all = crate::palette::commands();
                    let known = all.iter().find(|c| c.id == *id);
                    known.map_or_else(|| id.clone(), |c| c.label.to_string())
                }
                (d, _) => d.to_string(),
            };
            let name = cmd.name.clone();
            bar_button(("quick", i).into())
                .debug_selector(move || format!("quick-{i}"))
                .max_w(px(220.0))
                .tooltip(crate::files_panel::tip(tip, &[]))
                .on_click(cx.listener(move |ws, ev: &gpui::ClickEvent, window, cx| {
                    // A double click is one press.
                    if ev.click_count() < 2 {
                        ws.press(i, window, cx);
                    }
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |ws, ev: &MouseDownEvent, window, cx| {
                        let rows = vec![
                            (
                                Act::Edit(i),
                                tr!(ctx = "quick command", "Edit\u{2026}").into(),
                                "",
                            ),
                            (
                                Act::Duplicate(i),
                                tr!(ctx = "quick command", "Duplicate").into(),
                                "copy",
                            ),
                            (
                                Act::Delete(i),
                                tr!(ctx = "quick command", "Delete\u{2026}").into(),
                                "trash",
                            ),
                        ];
                        ws.open_bar_menu(rows, ev.position, window, cx);
                        cx.stop_propagation();
                    }),
                )
                .on_drag(DraggedCommand(i, name.clone().into()), |d, _, _, cx| {
                    cx.new(|_| d.clone())
                })
                .on_drop(cx.listener(move |ws, d: &DraggedCommand, _, cx| {
                    let (set, from) = (ws.quick.shown(), d.0);
                    if from != i {
                        ws.change_or_say(cx, |q| {
                            q.move_command(set, from, i);
                            Ok(())
                        });
                    }
                }))
                .child(command_glyph(&cmd.what, 14.0, cmd.colour))
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(name),
                )
        });
        let empty = set.commands.is_empty();
        let add = bar_button("quick-add".into())
            .debug_selector(|| "quick-add".into())
            .tooltip(crate::files_panel::tip(tr!("New quick command"), &[]))
            .on_click(cx.listener(|ws, _, window, cx| ws.edit_quick(None, window, cx)))
            .child(icon("plus", 14.0, color::TEXT_SECONDARY))
            .when(empty, |d| d.child(tr!("New quick command")));
        div()
            .id("quick-row")
            .debug_selector(|| "quick-row".into())
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .h(px(COMMANDS_H))
            .flex_none()
            .px_1()
            .flex()
            .items_center()
            .gap_1()
            .bg(c(color::APP))
            .border_t_1()
            .border_color(c(color::SEPARATOR))
            .text_size(px(size::UI_SECONDARY))
            .child(chooser)
            .child(
                div()
                    .w(px(1.0))
                    .h(px(16.0))
                    .flex_none()
                    .bg(c(color::BORDER)),
            )
            .child(
                div()
                    .id("quick-buttons")
                    .debug_selector(|| "quick-buttons".into())
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap_1()
                    .overflow_x_scroll()
                    .on_click(cx.listener(|ws, ev: &gpui::ClickEvent, window, cx| {
                        if ev.click_count() == 2 {
                            ws.edit_quick(None, window, cx);
                        }
                    }))
                    .children(buttons.enumerate().map(|(i, b)| {
                        // A press on a button isn't one on the free space.
                        div()
                            .id(("quick-stop", i))
                            .flex_none()
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(b)
                    }))
                    .child(add)
                    .when_some(self.quick.broken.clone(), |d, why| {
                        let text = tr!("The quick commands can't be read: {why}", why = why);
                        d.child(div().text_color(c(color::ERROR)).child(text))
                    }),
            )
            .into_any_element()
    }

    fn send_row(
        &mut self,
        s: usize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let win = self.strips[s].win;
        let input = self.send_line(win, cx);
        let line_focus = input.focus_handle(cx);
        let to = self.quick.to;
        let targets = self.targets(s, to, cx);
        let any = |g: Guard| targets.iter().any(|t| t.guard == g);
        // The words of the panes' own plates.
        let mark = match () {
            _ if any(Guard::Prod) => Some("PROD"), // l10n: not-ui environment word
            _ if any(Guard::Admin) => Some("ADMIN"), // l10n: not-ui environment word
            _ => None,
        };
        let label = match to {
            To::Current => to_name(to).to_string(),
            _ => format!("{} ({})", to_name(to), targets.len()),
        };
        let names: Vec<String> = targets.into_iter().map(|t| t.name).collect();
        let tip = match names.is_empty() {
            true => tr!("No session").to_string(),
            false => named(&names),
        };
        let chooser = focusable_flat(div().id("send-to"))
            .debug_selector(|| "send-to".into())
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .flex_none()
            .h(px(24.0))
            .px_2()
            .flex()
            .items_center()
            .gap(px(6.0))
            .rounded(px(size::R_MD))
            .cursor_pointer()
            .hover(|s| s.bg(c(color::HOVER)))
            .tooltip(crate::files_panel::tip(tip, &[]))
            .on_click(cx.listener(move |ws, ev: &gpui::ClickEvent, window, cx| {
                let now = ws.quick.to;
                let row = |to: To| {
                    let mark = if to == now { "check" } else { "" };
                    let n = ws.targets(ws.strip_in(window), to, cx).len();
                    (Act::SendTo(to), format!("{} ({n})", to_name(to)), mark)
                };
                let rows = To::ALL.into_iter().map(row).collect();
                ws.open_bar_menu(rows, ev.position(), window, cx);
            }))
            .text_color(c(color::TEXT_SECONDARY))
            .child(label)
            .when_some(mark, |d, mark| {
                d.child(plate(mark.into(), color::PROD, false))
            })
            .child(icon("chevron-up", 12.0, color::TEXT_TERTIARY));
        div()
            .id("send-row")
            .debug_selector(|| "send-row".into())
            .h(px(SEND_H))
            .flex_none()
            .px_1()
            .flex()
            .items_center()
            .gap_1()
            .bg(c(color::APP))
            .border_t_1()
            .border_color(c(color::SEPARATOR))
            .text_size(px(size::UI_SECONDARY))
            .child(chooser)
            .child(
                div()
                    .debug_selector(|| "send-line".into())
                    .flex_1()
                    .min_w_0()
                    .h(px(24.0))
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded(px(size::R_SM))
                    .bg(c(color::TERMINAL))
                    .on_key_down(cx.listener(move |ws, ev: &KeyDownEvent, window, cx| {
                        ws.line_key(win, ev, window, cx)
                    }))
                    // The whole line takes the click, not only its text.
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        window.focus(&line_focus, cx);
                        // Else the window behind takes it.
                        window.prevent_default();
                    })
                    .child(div().flex_1().min_w_0().child(input)),
            )
            .into_any_element()
    }

    /// The small menu of these rows, in the window it was opened in.
    pub(super) fn bar_menu_box(
        &self,
        win: WinId,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let m = self.quick.menu.as_ref().filter(|m| m.win == win)?;
        let rows = m.rows.iter().enumerate().map(|(i, (act, label, mark))| {
            let act = act.clone();
            div()
                .id(("bar-menu", i))
                .debug_selector(move || format!("bar-menu-{i}"))
                .h(px(28.0))
                .mx_1()
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded(px(size::R_MD))
                .cursor_pointer()
                .when(m.cursor == Some(i), |d| d.bg(c(color::SELECTED)))
                .hover(|s| s.bg(c(color::HOVER)))
                .on_click(cx.listener(move |ws, _, window, cx| {
                    ws.close_bar_menu(Some(act.clone()), window, cx)
                }))
                .child(div().w(px(16.0)).flex_none().when(!mark.is_empty(), |d| {
                    d.child(icon(mark, 14.0, color::TEXT_SECONDARY))
                }))
                .child(label.clone())
        });
        let card = div()
            .id("bar-menu")
            .track_focus(&m.focus)
            .on_key_down(cx.listener(Self::bar_menu_key))
            .on_action(cx.listener(|ws, _: &FocusNextControl, window, cx| {
                ws.close_bar_menu(None, window, cx)
            }))
            .on_action(cx.listener(|ws, _: &FocusPrevControl, window, cx| {
                ws.close_bar_menu(None, window, cx)
            }))
            .on_mouse_down_out(cx.listener(|ws, _, window, cx| ws.close_bar_menu(None, window, cx)))
            .occlude()
            .min_w(px(200.0))
            // Many sets scroll.
            .max_h(window.viewport_size().height * 0.8)
            .overflow_y_scroll()
            .track_scroll(&m.scroll)
            .py_1()
            .rounded(px(size::R_LG))
            .bg(c(color::RAISED))
            .border_1()
            .border_color(c(color::BORDER))
            .shadow(theme::elevation(2))
            .text_size(px(size::UI_TEXT))
            .text_color(c(color::TEXT))
            .children(rows);
        let above = gpui::anchored()
            .position(m.at)
            .anchor(gpui::Anchor::BottomLeft)
            .snap_to_window_with_margin(px(8.0))
            .child(card);
        Some(gpui::deferred(above).with_priority(2).into_any_element())
    }

    /// The windows of these rows; only the main window shows them.
    pub(super) fn quick_sheet(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if let Some((editor, ..)) = &self.quick.editor {
            return Some(editor.clone().into_any_element());
        }
        let b = self.quick.name.as_ref()?;
        let title = match b.rename {
            Some(_) => tr!("Rename the command set"),
            None => tr!("New command set"),
        };
        let field = div()
            .h(px(30.0))
            .px_2()
            .flex()
            .items_center()
            .rounded(px(size::R_MD))
            .border_1()
            .border_color(c(color::ACCENT))
            .bg(c(crate::text_input::field_fill(theme::theme())))
            .child(b.input.clone());
        let buttons = div()
            .flex()
            .justify_end()
            .gap_2()
            .child(
                Self::button(
                    "quick-name-cancel",
                    "",
                    tr!(ctx = "quick command", "Cancel"),
                    false,
                )
                .on_click(cx.listener(|ws, _, window, cx| ws.close_quick_name(false, window, cx))),
            )
            .child(
                Self::button(
                    "quick-name-save",
                    "",
                    tr!(ctx = "quick command", "Save"),
                    true,
                )
                .on_click(cx.listener(|ws, _, window, cx| ws.close_quick_name(true, window, cx))),
            );
        let input = b.input.focus_handle(cx);
        let card = crate::quick_editor::card(title, px(420.0))
            .on_key_down(cx.listener(move |ws, ev: &KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    // On a button it presses that one.
                    "enter" if !input.is_focused(window) => return,
                    "enter" if ev.is_held => {}
                    "enter" => ws.close_quick_name(true, window, cx),
                    "escape" => ws.close_quick_name(false, window, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(field)
            .when_some(b.error.clone(), |d, why| {
                d.child(div().text_color(c(color::ERROR)).child(why))
            })
            .child(buttons);
        Some(crate::quick_editor::behind(card).into_any_element())
    }
}

/// A button on its way to another place.
#[derive(Clone)]
struct DraggedCommand(usize, gpui::SharedString);

impl Render for DraggedCommand {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded(px(size::R_MD))
            .bg(c(color::RAISED))
            .border_1()
            .border_color(c(color::ACCENT))
            .text_size(px(size::UI_SECONDARY))
            .text_color(c(color::TEXT))
            .child(self.1.clone())
    }
}

/// `~/x` in the user's home folder.
fn expand_home(path: &str) -> std::path::PathBuf {
    let path = path.trim();
    let rest = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\"));
    match (rest, crate::platform::home_dir()) {
        (Some(rest), Some(home)) => std::path::Path::new(&home).join(rest),
        _ => path.into(),
    }
}

fn read_text(path: &std::path::Path) -> Result<String, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_SENT_FILE + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_SENT_FILE {
        return Err(tr!("it is larger than 1 MB").into());
    }
    let text = String::from_utf8(bytes).map_err(|_| tr!("it isn't a UTF-8 text file"))?;
    if text.contains('\0') {
        return Err(tr!("it isn't a UTF-8 text file").into());
    }
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    if text.is_empty() {
        return Err(tr!("it is empty").into());
    }
    Ok(text)
}

/// The parameters of a program: quotes keep spaces together.
pub(crate) fn parameters(line: &str) -> Result<Vec<String>, String> {
    // Its own words speak of the proxy command.
    crate::connect::split_args(line)
        .map_err(|_| tr!("A quote in the parameters isn't closed.").into())
}

/// Starts a program that lives on without MyXterm. No shell in between: the parameters are only split.
fn start_program(path: &str, args: &str) -> Result<(), String> {
    #[cfg(not(windows))]
    use std::process::Stdio;
    let args = parameters(args)?;
    let mut program = std::process::Command::new(expand_home(path));
    // ADR-0003: no child gets the password manager's session.
    program.args(args).env_remove("BW_SESSION");
    #[cfg(not(windows))]
    program
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NEW_CONSOLE: a console program gets a window of its own; for others it changes nothing.
        program.creation_flags(0x10);
    }
    let mut child = program.spawn().map_err(|e| e.to_string())?;
    // On Unix an ended child stays in the process list until somebody asks for it.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::hosts_ui_tests::{in_profile, open};
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use myxterm_terminal::{NoControl, Stream, StreamSpec};
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::sync::{Arc, Mutex};

    type Ws<'a> = &'a Entity<Workspace>;

    struct Remote(Receiver<Vec<u8>>, Vec<u8>);

    impl std::io::Read for Remote {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.1.is_empty() {
                match self.0.recv() {
                    Ok(b) => self.1 = b,
                    Err(_) => return Ok(0),
                }
            }
            let n = buf.len().min(self.1.len());
            buf[..n].copy_from_slice(&self.1[..n]);
            self.1.drain(..n);
            Ok(n)
        }
    }

    #[derive(Clone, Default)]
    struct Got(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Got {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("got").extend_from_slice(b);
            Ok(b.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// A session that keeps what it is sent.
    struct Term {
        view: Entity<TerminalView>,
        says: Sender<Vec<u8>>,
        got: Got,
    }

    impl Term {
        /// What arrived since the last time.
        fn got(&self, cx: &mut VisualTestContext) -> String {
            // Written by a thread of its own.
            let mut last = usize::MAX;
            for _ in 0..100 {
                cx.run_until_parked();
                std::thread::sleep(std::time::Duration::from_millis(5));
                let n = self.got.0.lock().expect("got").len();
                if n == last {
                    break;
                }
                last = n;
            }
            let bytes = std::mem::take(&mut *self.got.0.lock().expect("got"));
            String::from_utf8(bytes).expect("text")
        }
    }

    /// Opens saved session `name` in a tab of the main window, over a stream of the test.
    fn term(ws: Ws, name: &str, env: Option<&str>, cx: &mut VisualTestContext) -> Term {
        let (says, rx) = channel();
        let got = Got::default();
        let writer = got.clone();
        let spec = StreamSpec {
            connecting: None,
            connect: Box::new(move || {
                Ok(Stream {
                    reader: Box::new(Remote(rx, Vec::new())),
                    writer: Box::new(writer),
                    control: Arc::new(NoControl),
                    banner: None,
                })
            }),
        };
        let view = cx.update(|window, app| {
            ws.update(app, |ws, cx| {
                let store = ws.store.as_mut().expect("store");
                let e = store.entries().iter().find(|e| e.name == name);
                let mut e = e.expect("session").clone();
                e.environment = env.map(str::to_string);
                e.kind = myxterm_sessions::Kind::Telnet;
                (e.host, e.user) = (format!("{name}.example"), Some("ops".into()));
                let id = e.id.clone();
                store.update(e).expect("saved");
                let identity = Identity::Telnet {
                    host: format!("{name}.example"),
                    port: 23,
                    via: None,
                };
                let view = TerminalView::open_stream(spec, identity, cx).expect("view");
                let pane = ws.wire_pane(view.clone(), Some(id), window, cx);
                let uid = next_tab_uid(cx);
                let tab = TermTab::new(uid, vec![pane], 0, Layout::Columns);
                let ti = ws.push_tab(MAIN_STRIP, Tab::Terminal(tab));
                ws.activate(ti, window, cx);
                view
            })
        });
        let t = Term { view, says, got };
        say(&t, "\r\nready$ ", cx);
        t.got(cx);
        t
    }

    fn say(t: &Term, text: &str, cx: &mut VisualTestContext) {
        t.says.send(text.as_bytes().to_vec()).expect("open");
        let want = text.trim();
        for _ in 0..300 {
            cx.run_until_parked();
            if t.view
                .read_with(cx, |v, _| v.text_for_test())
                .contains(want)
            {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("never shown: {want}");
    }

    fn click(what: &'static str, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(what).unwrap_or_else(|| panic!("{what}"));
        cx.simulate_click(at.center(), Modifiers::none());
        cx.run_until_parked();
    }

    fn right_click(what: &'static str, cx: &mut VisualTestContext) {
        let position = cx.debug_bounds(what).expect(what).center();
        for down in [true, false] {
            let button = MouseButton::Right;
            if down {
                cx.simulate_mouse_down(position, button, Modifiers::none());
            } else {
                cx.simulate_mouse_up(position, button, Modifiers::none());
            }
        }
        cx.run_until_parked();
    }

    fn command(name: &str, what: What, to: To) -> Quick1 {
        Quick1 {
            name: name.into(),
            description: String::new(),
            colour: Colour::Default,
            what,
            to,
        }
    }

    fn on_disk() -> Quick {
        Quick::load(&quick::path().expect("folder")).expect("readable")
    }

    /// The last message, wherever it is shown.
    fn banner(ws: Ws, cx: &mut VisualTestContext) -> Option<String> {
        ws.update(cx, |ws, _| {
            let toast = ws.toasts.pop_if(|t| !t.disclosure).map(|t| t.text);
            ws.banner.take().or(toast)
        })
    }

    fn answer(ws: Ws, stop: Stop, cx: &mut VisualTestContext) {
        cx.update(|window, app| ws.update(app, |ws, cx| ws.close_confirm(stop, window, cx)));
        cx.run_until_parked();
    }

    /// The commands of the test, put into the file before the row is turned on.
    fn with_commands(commands: Vec<Quick1>, ws: Ws, cx: &mut VisualTestContext) {
        let mut q = on_disk();
        q.sets[0].commands = commands;
        q.save(&quick::path().expect("folder")).expect("saved");
        cx.dispatch_action(ToggleQuickCommands);
        cx.run_until_parked();
        assert!(ws.read_with(cx, |ws, _| ws.quick.commands_open));
    }

    #[test]
    fn a_button_sends_its_text_and_nothing_else() {
        in_profile("workspace::quick_bar::tests::buttons_child");
    }

    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by a_button_sends_its_text_and_nothing_else"]
    fn buttons_child(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (ws, cx) = open(cx, 3);
        assert!(cx.debug_bounds("quick-row").is_none(), "off at first");
        let a = term(&ws, "imported-000", None, cx);
        let b = term(&ws, "imported-001", None, cx);
        let dir = myxterm_sessions::data_dir().expect("folder");
        let file = dir.join("rc.txt");
        std::fs::write(&file, "\u{feff}one\r\ntwo\n").expect("write");
        let text = |t: &str| What::Text(t.into());
        with_commands(
            vec![
                command("ls", text(" ls -l"), To::Current),
                command("who", text("ssh $USERNAME@$HOSTNAME\\n"), To::Window),
                command("rc", What::File(file.display().to_string()), To::Current),
                command("gone", What::File("/nothing/here".into()), To::Current),
                command("bar", What::Menu("a-sidebar".into()), To::Current),
                command("odd", What::Menu("a-nothing".into()), To::Current),
            ],
            &ws,
            cx,
        );
        assert!(crate::app_settings::load().0.quick_commands, "saved");
        // Exactly the text, at the prompt: no Enter. The terminal keeps the keyboard.
        click("quick-0", cx);
        assert_eq!((a.got(cx), b.got(cx)), ("".into(), " ls -l".into()));
        let h = b.view.read_with(cx, |v, cx| v.focus_handle(cx));
        assert!(cx.update(|window, _| h.is_focused(window)));
        // Each session's own names, and Enter where it is written.
        click("quick-1", cx);
        assert_eq!(a.got(cx), "ssh ops@imported-000.example\r");
        assert_eq!(b.got(cx), "ssh ops@imported-001.example\r");
        // A double click is one press.
        let at = cx.debug_bounds("quick-1").expect("button").center();
        for count in [1, 2] {
            cx.simulate_event(MouseDownEvent {
                position: at,
                button: MouseButton::Left,
                click_count: count,
                ..Default::default()
            });
            cx.simulate_event(gpui::MouseUpEvent {
                position: at,
                button: MouseButton::Left,
                click_count: count,
                ..Default::default()
            });
        }
        assert_eq!(b.got(cx), "ssh ops@imported-001.example\r");
        assert_eq!(a.got(cx), "ssh ops@imported-000.example\r");
        assert!(
            ws.read_with(cx, |ws, _| ws.quick.editor.is_none()),
            "no new command"
        );
        // A file, as the terminal pastes it. One that isn't there says so.
        click("quick-2", cx);
        assert_eq!(b.got(cx), "one\rtwo\r");
        click("quick-3", cx);
        assert_eq!((a.got(cx), b.got(cx)), ("".into(), "".into()));
        assert!(banner(&ws, cx).expect("said").contains("/nothing/here"));
        // MyXterm's own commands.
        let open = ws.read_with(cx, |ws, _| ws.sidebar_open);
        click("quick-4", cx);
        assert_eq!(ws.read_with(cx, |ws, _| ws.sidebar_open), !open);
        click("quick-5", cx);
        assert!(banner(&ws, cx).is_some());
        // No terminal in front: nothing to send to.
        cx.update(|window, app| ws.update(app, |ws, cx| ws.activate(0, window, cx)));
        cx.run_until_parked();
        click("quick-0", cx);
        assert_eq!((a.got(cx), b.got(cx)), ("".into(), "".into()));
        let said = ws.read_with(cx, |ws, _| {
            ws.toasts.iter().any(|t| t.text.contains("no session"))
        });
        assert!(said);
    }

    #[test]
    fn the_line_goes_where_it_says() {
        in_profile("workspace::quick_bar::tests::line_child");
    }

    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by the_line_goes_where_it_says"]
    fn line_child(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (ws, cx) = open(cx, 4);
        cx.update(|_, cx| crate::text_input::bind_keys(cx));
        let a = term(&ws, "imported-000", None, cx);
        let b = term(&ws, "imported-001", None, cx);
        let p = term(&ws, "imported-002", Some("prod"), cx);
        cx.dispatch_action(ToggleSendText);
        cx.run_until_parked();
        assert!(crate::app_settings::load().0.send_text, "saved");
        let all = |cx: &mut VisualTestContext| (a.got(cx), b.got(cx), p.got(cx));
        let s = |a: &str, b: &str, p: &str| (a.to_string(), b.to_string(), p.to_string());
        let choose = |to: To, cx: &mut VisualTestContext| {
            click("send-to", cx);
            let i = To::ALL.iter().position(|t| *t == to).expect("a row");
            click(
                [
                    "bar-menu-0",
                    "bar-menu-1",
                    "bar-menu-2",
                    "bar-menu-3",
                    "bar-menu-4",
                    "bar-menu-5",
                ][i],
                cx,
            );
            assert_eq!(ws.read_with(cx, |ws, _| ws.quick.to), to);
        };
        let counts = |cx: &mut VisualTestContext| {
            ws.read_with(cx, |ws, cx| {
                To::ALL.map(|to| ws.targets(MAIN_STRIP, to, cx).len())
            })
        };
        assert_eq!(counts(cx), [1, 3, 3, 3, 1, 3]);
        // In two tab groups: what one group has, what the window has, and what both show.
        cx.update(|window, app| {
            ws.update(app, |ws, cx| {
                let ti = ws.tab_of_view(&p.view).expect("tab");
                ws.tab_to_new_group(ti, crate::tab_groups::Side::Right, window, cx)
            })
        });
        cx.run_until_parked();
        let front = ws.read_with(cx, |ws, cx| {
            To::ALL.map(|to| ws.targets(ws.front_strip(), to, cx).len())
        });
        assert_eq!(front, [1, 1, 3, 3, 2, 3]);
        assert_eq!(counts(cx), [1, 2, 3, 3, 2, 3]);
        cx.update(|window, app| {
            ws.update(app, |ws, cx| {
                let ti = ws.tab_of_view(&p.view).expect("tab");
                ws.tab_to_group(ti, crate::tab_groups::FIRST, None, window, cx)
            })
        });
        cx.run_until_parked();
        assert_eq!(counts(cx), [1, 3, 3, 3, 1, 3]);
        cx.update(|window, app| {
            let line = ws.read(app).quick.lines[&WinId::MAIN]
                .input
                .focus_handle(app);
            window.focus(&line, app)
        });

        // PROD in front: a question, and nothing before the answer. The line has the keyboard from the start.
        cx.simulate_input("uptime \\n");
        cx.simulate_keystrokes("enter");
        crate::held_key::HeldKeys::hands_off(cx);
        cx.run_until_parked();
        assert_eq!(all(cx), s("", "", ""));
        let asked = ws.read_with(cx, |ws, _| {
            let c = ws.tree.confirm.as_ref().expect("asks");
            (c.lines.join("\n"), c.alt.is_some(), c.at)
        });
        assert!(
            asked.0.contains("uptime") && asked.0.contains("imported-002"),
            "{asked:?}"
        );
        assert_eq!((asked.1, asked.2), (false, Stop::Cancel));
        answer(&ws, Stop::Cancel, cx);
        assert_eq!(all(cx), s("", "", ""));
        // The line has the keyboard again: what is typed next is asked about, too, and no terminal gets it.
        cx.simulate_input("reboot");
        cx.simulate_keystrokes("enter");
        crate::held_key::HeldKeys::hands_off(cx);
        cx.run_until_parked();
        assert_eq!(all(cx), s("", "", ""));
        // Nor does a second line take the place of the one that is asked about.
        cx.update(|window, app| {
            let other = Payload::Line("other".into());
            ws.update(app, |ws, cx| ws.send_to(other, To::Window, window, cx))
        });
        let lines = ws.read_with(cx, |ws, _| {
            ws.tree.confirm.as_ref().expect("asks").lines.join(" ")
        });
        assert!(lines.contains("reboot"), "{lines}");
        answer(&ws, Stop::Cancel, cx);
        assert_eq!(all(cx), s("", "", ""));

        // All of them: only the others, or everyone. What is typed is sent as it is.
        choose(To::Window, cx);
        assert_eq!(crate::app_settings::load().0.send_to, To::Window, "saved");
        for (stop, want) in [
            (Stop::Alt, s("w \\n\r", "w \\n\r", "")),
            (Stop::Confirm, s("w \\n\r", "w \\n\r", "w \\n\r")),
        ] {
            click("send-line", cx);
            cx.simulate_input("w \\n");
            cx.simulate_keystrokes("enter");
            crate::held_key::HeldKeys::hands_off(cx);
            cx.run_until_parked();
            assert_eq!(all(cx), s("", "", ""));
            answer(&ws, stop, cx);
            assert_eq!(all(cx), want);
        }

        // One that becomes PROD while the question is open wasn't asked about.
        let set_env = |name: &str, env: Option<&str>, cx: &mut VisualTestContext| {
            ws.update(cx, |ws, cx| {
                let e = ws.saved_entries().iter().find(|e| e.name == name);
                let mut e = e.expect("session").clone();
                e.environment = env.map(str::to_string);
                ws.store.as_mut().expect("store").update(e).expect("saved");
                cx.notify();
            });
            cx.run_until_parked();
        };
        click("send-line", cx);
        cx.simulate_input("ls");
        cx.simulate_keystrokes("enter");
        crate::held_key::HeldKeys::hands_off(cx);
        cx.run_until_parked();
        set_env("imported-001", Some("prod"), cx);
        answer(&ws, Stop::Confirm, cx);
        assert_eq!(all(cx), s("ls\r", "", "ls\r"));
        assert!(banner(&ws, cx).expect("said").contains("imported-001"));
        set_env("imported-001", None, cx);

        // Without PROD nothing is asked; the line keeps the keyboard, and Up and Down bring lines back.
        cx.update(|window, app| {
            ws.update(app, |ws, cx| {
                let ti = ws.tab_of_view(&b.view).expect("tab");
                ws.activate(ti, window, cx)
            })
        });
        choose(To::Current, cx);
        click("send-line", cx);
        for line in ["one", "two"] {
            cx.simulate_input(line);
            cx.simulate_keystrokes("enter");
            crate::held_key::HeldKeys::hands_off(cx);
            assert_eq!(all(cx), s("", &format!("{line}\r"), ""));
        }
        cx.simulate_input("draft");
        for (keys, want) in [
            ("up", "two"),
            ("up", "one"),
            ("up", "ls"),
            ("down", "one"),
            ("down", "two"),
            ("down", "draft"),
            ("down", "draft"),
            ("up", "two"),
        ] {
            cx.simulate_keystrokes(keys);
            cx.run_until_parked();
            let line = ws.update(cx, |ws, cx| ws.send_line(WinId::MAIN, cx).read(cx).text());
            assert_eq!(line, want);
        }
        cx.simulate_keystrokes("enter");
        crate::held_key::HeldKeys::hands_off(cx);
        assert_eq!(all(cx), s("", "two\r", ""));
        // An empty line is Enter.
        cx.simulate_keystrokes("enter");
        crate::held_key::HeldKeys::hands_off(cx);
        assert_eq!(all(cx), s("", "\r", ""));

        // A session at a password prompt gets nothing, and is named; the others do.
        set_env("imported-002", None, cx);
        say(&a, "\r\n[sudo] password for ops: ", cx);
        choose(To::Window, cx);
        click("send-line", cx);
        cx.simulate_input("ls");
        cx.simulate_keystrokes("enter");
        crate::held_key::HeldKeys::hands_off(cx);
        assert_eq!(all(cx), s("", "ls\r", "ls\r"));
        assert!(banner(&ws, cx).expect("said").contains("imported-000"));
        // Escape gives the keyboard back to the terminal; turned off, the row is gone.
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        let h = b.view.read_with(cx, |v, cx| v.focus_handle(cx));
        assert!(cx.update(|window, _| h.is_focused(window)));
        cx.dispatch_action(ToggleSendText);
        cx.run_until_parked();
        assert!(cx.debug_bounds("send-row").is_none());
    }

    #[test]
    fn commands_and_sets_are_made_changed_and_deleted() {
        in_profile("workspace::quick_bar::tests::edited_child");
    }

    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by commands_and_sets_are_made_changed_and_deleted"]
    fn edited_child(cx: &mut TestAppContext) {
        let (ws, cx) = open(cx, 2);
        cx.update(|_, cx| crate::text_input::bind_keys(cx));
        cx.dispatch_action(ToggleQuickCommands);
        cx.run_until_parked();
        let names = || -> Vec<String> {
            let q = on_disk();
            q.sets[0].commands.iter().map(|c| c.name.clone()).collect()
        };
        // By keyboard alone: name, description, type, text (a paste keeps its lines), colour, destination, Enter.
        click("quick-add", cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(
            ws.read_with(cx, |ws, _| ws.quick.editor.is_some()),
            "no name yet"
        );
        cx.simulate_input("list");
        cx.simulate_keystrokes("tab");
        cx.simulate_input("shows all");
        cx.simulate_keystrokes("tab tab");
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("ls\ncd C:\\new\n".into()));
        cx.simulate_keystrokes(crate::platform::key("cmd-v", "ctrl-v"));
        cx.simulate_keystrokes("tab right tab right right right");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(ws.read_with(cx, |ws, _| ws.quick.editor.is_none()));
        let first = Quick1 {
            description: "shows all".into(),
            colour: Colour::Red,
            ..command(
                "list",
                What::Text("ls\\ncd C:\\\\new\\n".into()),
                To::AllWindows,
            )
        };
        assert_eq!(on_disk().sets[0].commands, std::slice::from_ref(&first));

        // Changed in its place; another type drops the destination.
        right_click("quick-0", cx);
        click("bar-menu-0", cx);
        click("quick-type-2", cx);
        click("quick-menu", cx);
        cx.simulate_input("sessions sidebar");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.simulate_keystrokes("tab enter");
        cx.run_until_parked();
        let now = &on_disk().sets[0].commands[0];
        assert_eq!(now.what, What::Menu("a-sidebar".into()));
        assert_eq!((now.to, now.colour), (To::Current, Colour::Red));
        // Escape changes nothing.
        right_click("quick-0", cx);
        click("bar-menu-0", cx);
        cx.simulate_input("other");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(names(), ["list"]);
        // A copy stands beside it; Delete asks.
        right_click("quick-0", cx);
        click("bar-menu-1", cx);
        assert_eq!(names(), ["list", "list 2"]);
        right_click("quick-0", cx);
        click("bar-menu-2", cx);
        assert_eq!(names(), ["list", "list 2"]);
        answer(&ws, Stop::Confirm, cx);
        assert_eq!(names(), ["list 2"]);

        // A set: new, shown at once, remembered; renamed; deleted after a question.
        click("quick-set", cx);
        click("bar-menu-1", cx);
        cx.simulate_input("Default");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(
            ws.read_with(cx, |ws, _| ws.quick.name.is_some()),
            "a name twice"
        );
        cx.simulate_input(" 2");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(on_disk().sets.len(), 2);
        assert_eq!(crate::app_settings::load().0.quick_set, "Default 2");
        assert!(cx.debug_bounds("quick-0").is_none(), "it is empty");
        click("quick-set", cx);
        click("bar-menu-3", cx);
        cx.simulate_input("Net");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(on_disk().sets[1].name, "Net");
        click("quick-set", cx);
        click("bar-menu-4", cx);
        answer(&ws, Stop::Confirm, cx);
        assert_eq!(on_disk().sets.len(), 1);
        assert!(
            cx.debug_bounds("quick-0").is_some(),
            "the first set is shown"
        );

        // Another MyXterm wrote the file: its change is kept, and shown.
        let mut other = on_disk();
        let theirs = command("theirs", What::Text("x".into()), To::Current);
        other.put(0, None, theirs).expect("fits");
        other.save(&quick::path().expect("folder")).expect("saved");
        right_click("quick-0", cx);
        click("bar-menu-1", cx);
        assert!(banner(&ws, cx).is_some());
        assert_eq!(names(), ["list 2", "theirs"]);
        right_click("quick-0", cx);
        click("bar-menu-1", cx);
        assert_eq!(names(), ["list 2", "list 2 2", "theirs"]);

        // A file that can't be read is never written over.
        let path = quick::path().expect("folder");
        std::fs::write(&path, "not ours").expect("write");
        for _ in 0..2 {
            cx.dispatch_action(ToggleQuickCommands);
            cx.run_until_parked();
        }
        click("quick-add", cx);
        assert!(ws.read_with(cx, |ws, _| ws.quick.editor.is_none()));
        assert!(banner(&ws, cx).is_some());
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "not ours");
    }

    #[test]
    fn a_menu_is_left_with_tab_and_by_another_tab() {
        in_profile("workspace::quick_bar::tests::menu_child");
    }

    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by a_menu_is_left_with_tab_and_by_another_tab"]
    fn menu_child(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let (ws, cx) = open(cx, 2);
        let a = term(&ws, "imported-000", None, cx);
        let b = term(&ws, "imported-001", None, cx);
        cx.dispatch_action(ToggleSendText);
        cx.run_until_parked();
        cx.update(|_, cx| cx.bind_keys([gpui::KeyBinding::new("tab", FocusNextControl, None)]));
        let menu = |cx: &mut VisualTestContext| ws.read_with(cx, |ws, _| ws.quick.menu.is_some());
        let line = ws.update(cx, |ws, cx| ws.send_line(WinId::MAIN, cx).focus_handle(cx));
        click("send-to", cx);
        assert!(menu(cx));
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        assert!(!menu(cx));
        assert!(
            cx.update(|window, _| line.is_focused(window)),
            "back in the line"
        );
        click("send-to", cx);
        cx.update(|window, app| {
            ws.update(app, |ws, cx| {
                let ti = ws.tab_of_view(&a.view).expect("tab");
                ws.activate(ti, window, cx)
            })
        });
        cx.run_until_parked();
        assert!(!menu(cx));
        // Shell prompts with such words in a folder's name, and real questions in some languages.
        let takes = |t: &Term, cx: &mut VisualTestContext| {
            t.view.read_with(cx, |v, cx| v.takes_sent_text(cx))
        };
        for prompt in [
            "~/code \u{276f} ",
            "code git:(main) x ",
            "Press any key to continue . . . ",
        ] {
            say(&b, &format!("\r\n{prompt}"), cx);
            assert!(takes(&b, cx), "{prompt}");
        }
        for prompt in [
            "[sudo] Passwort f\u{fc}r ops: ",
            "Mot de passe\u{a0}: ",
            "Password:",
        ] {
            say(&b, &format!("\r\n{prompt}"), cx);
            assert!(!takes(&b, cx), "{prompt}");
        }
    }

    /// Each colour holds 3:1 on the rows and in the window, in every theme, and none is another's.
    #[test]
    fn the_colours_can_be_seen_and_told_apart() {
        use crate::theme::{Theme, resolve};
        for t in [Theme::Dark, Theme::Light, Theme::HighContrast] {
            let mut seen = Vec::new();
            for colour in Colour::ALL {
                let Some(value) = colour_value(colour, t.is_dark()) else {
                    continue;
                };
                for plane in [color::APP, color::SURFACE, color::SELECTED] {
                    let ratio = myxterm_terminal::contrast_ratio(value, resolve(t, plane));
                    assert!(ratio >= 3.0, "{t:?} {colour:?} on {plane:06X}: {ratio:.2}");
                }
                assert!(!seen.contains(&value));
                seen.push(value);
            }
        }
    }

    #[test]
    fn a_question_shows_what_would_be_typed() {
        let p = |t: &str| preview(&Payload::Escaped(t.into()));
        assert_eq!(p("a\\nb"), "a \u{21a9} b");
        assert_eq!(p("x\\n"), "x \u{21a9}");
        assert_eq!(p("\\t\\a"), "\u{b7}\u{b7}");
        assert_eq!(preview(&Payload::Line("a\\n".into())), "a\\n \u{21a9}");
        assert!(p(&"x".repeat(999)).chars().count() < 170);
        let names: Vec<String> = (0..7).map(|i| i.to_string()).collect();
        assert_eq!(named(&names[..2]), "0, 1");
        assert!(named(&names).contains("2 more"));
    }
}
