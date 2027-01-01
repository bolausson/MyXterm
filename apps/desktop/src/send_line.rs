//! "Send text" (AUTO-109): a line above the status bar whose text goes, with Enter, to the sessions that the button beside
//! it names. View > Send text shows and hides it, in every window. Off until then: it takes a line from the terminals.
//!
//! Wherever it goes ([`To`]), it goes to connected sessions only: one that ended or is not signed in yet is neither counted
//! nor named. A connected one that can't take input now (one that just came back by itself, a paste that waits for its answer, watch only) or
//! shows a password prompt gets nothing and is named, and PROD and administrator sessions get it only after a question. It
//! goes to the sessions meant and not to the others of their multi-input group.

use super::sidebar_tree::{Confirm, ConfirmAction, Stop};
use super::strips::WinId;
use super::*;
use crate::app_settings::SendTo as To;
use crate::text_input::InputEvent;
use myxterm_l10n::{tr, trn};
use std::collections::HashMap;

const HEIGHT: f32 = 30.0;
/// Lines remembered while MyXterm runs. They are written nowhere.
const MAX_LINES: usize = 100;
/// Session names in a message before "and N more".
const NAMED: usize = 5;

/// The line of one window: a field can only be in one.
struct Line {
    input: Entity<TextInput>,
    /// The sessions that the button meant when it was drawn last: Enter reaches no other.
    drawn: Vec<gpui::EntityId>,
    /// Which earlier line is shown; `None` while a new one is typed.
    earlier: Option<usize>,
    /// What was typed when Up was pressed: Down gives it back at the end.
    draft: String,
    _sub: Subscription,
}

/// The list of destinations, open.
struct ToMenu {
    win: WinId,
    at: gpui::Point<gpui::Pixels>,
    rows: Vec<(To, String)>,
    cursor: Option<usize>,
    focus: FocusHandle,
    ret: Option<FocusHandle>,
}

pub(super) struct SendBar {
    pub open: bool,
    pub to: To,
    lines: HashMap<WinId, Line>,
    earlier: Vec<String>,
    menu: Option<ToMenu>,
}

/// A question that waits for its answer: the text and who gets it.
#[derive(Clone)]
pub(super) struct Waiting {
    text: String,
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

/// A target and how it was when Enter was pressed.
struct Looked {
    of: Target,
    /// It could take a line.
    ready: bool,
    /// It asked for a password.
    at_secret: bool,
}

impl SendBar {
    pub fn new(settings: &crate::app_settings::Settings) -> SendBar {
        SendBar {
            open: settings.send_text,
            to: settings.send_to,
            lines: HashMap::new(),
            earlier: Vec::new(),
            menu: None,
        }
    }

    /// How high the row is: notifications sit above it.
    pub fn height(&self) -> f32 {
        if self.open { HEIGHT } else { 0.0 }
    }

    /// Another tab is shown in window `win`: the menu there goes, as the tab menu does.
    pub fn drop_menu(&mut self, win: WinId) {
        self.menu.take_if(|m| m.win == win);
    }
}

/// `group`: the name of the open tab's group of tabs.
fn name_of(to: To, group: &str) -> String {
    let name = match to {
        To::Current => tr!(ctx = "send text to", "Current session"),
        To::TabGroup => {
            return tr!(
                ctx = "send text to",
                "Tab group \u{201c}{name}\u{201d}",
                name = group
            );
        }
        To::Area => tr!(ctx = "send text to", "This tab area"),
        To::Visible => tr!(ctx = "send text to", "Visible sessions"),
        To::All => tr!(ctx = "send text to", "All sessions"),
    };
    name.to_owned()
}

/// "a, b, c, d, e and 3 more".
fn named(names: &[String]) -> String {
    let shown = names[..names.len().min(NAMED)].join(", ");
    match names.len().saturating_sub(NAMED) {
        0 => shown,
        more => tr!("{shown} and {more} more", shown = shown, more = more),
    }
}

/// What the question shows of the line: its start, with Enter visible.
fn preview(text: &str) -> String {
    let mut shown: String = text.chars().take(160).collect();
    if shown.len() < text.len() {
        shown.push('\u{2026}');
    }
    let shown = shown.replace(|c: char| c.is_control(), "\u{b7}");
    format!("{shown} \u{21a9}")
}

impl Workspace {
    pub(super) fn toggle_send_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send.open = !self.send.open;
        self.send.menu = None;
        let win = self.strips[self.strip_in(window)].win;
        if self.send.open {
            let input = self.send_line(win, cx);
            window.focus(&input.focus_handle(cx), cx);
        } else {
            self.refocus_active(window, cx);
            // The line is gone in every window: where it had the keyboard, the terminal gets it.
            for (other, line) in self.send.lines.iter().filter(|(w, _)| **w != win) {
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
        if let Some(l) = self.send.lines.get(&win) {
            return l.input.clone();
        }
        // Those of windows that are gone.
        let open: Vec<WinId> = self.strips.iter().map(|s| s.win).collect();
        self.send.lines.retain(|w, _| open.contains(w));
        let input = cx.new(|cx| {
            let hint = tr!("Send text to the sessions");
            TextInput::new(hint, "", cx)
                .bare()
                .mono()
                // A long paste is sent whole.
                .max_len(1024 * 1024)
        });
        let _sub = cx.subscribe(&input, move |ws, _, _: &InputEvent, cx| {
            if let Some(l) = ws.send.lines.get_mut(&win) {
                l.earlier = None;
            }
            cx.notify();
        });
        let line = Line {
            input: input.clone(),
            drawn: Vec::new(),
            earlier: None,
            draft: String::new(),
            _sub,
        };
        self.send.lines.insert(win, line);
        input
    }

    /// The group of tabs that the open tab of strip `s` is in (APP-126).
    fn open_group(&self, s: usize) -> Option<&myxterm_tab_groups::Group> {
        self.groups
            .group_of(self.tabs.get(self.active_of(s))?.key())
    }

    /// What `to` is in the window of strip `s` now. The choice is remembered, its row isn't always there: a tab can be in no
    /// group, the window have one tab area, and only one session be visible or connected. It is the current session then,
    /// and never more than the button says.
    pub(super) fn destination(&self, s: usize, to: To, cx: &App) -> To {
        let there = match to {
            To::Current => true,
            To::TabGroup => self.open_group(s).is_some(),
            To::Area => !self.is_detached(s) && self.has_areas(),
            To::Visible | To::All => self.sessions(s, to, cx).len() > 1,
        };
        if there { to } else { To::Current }
    }

    /// [`name_of`] in the window of strip `s`, with the number of sessions.
    fn label_of(&self, s: usize, to: To, n: usize) -> String {
        let group = self.open_group(s).map_or("", |g| g.name.as_str());
        format!("{} ({n})", name_of(to, group))
    }

    /// The connected terminals `to` means, seen from the window of strip `s`.
    fn targets(&self, s: usize, to: To, cx: &App) -> Vec<Target> {
        self.sessions(s, self.destination(s, to, cx), cx)
    }

    /// The same, whether `to` has a row now or not.
    fn sessions(&self, s: usize, to: To, cx: &App) -> Vec<Target> {
        let group = self.open_group(s).map(|g| g.id);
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
                let wanted = match to {
                    To::Current => ti == self.active_of(s) && pi == t.focused,
                    // Folded or not, and in this tab bar only: a group is in one.
                    To::TabGroup => {
                        let its = self.groups.group_of(t.uid).map(|g| g.id);
                        here == s && its.is_some() && its == group
                    }
                    To::Area => here == s,
                    To::Visible => ti == self.active_of(here) && t.draws(p, cx),
                    To::All => true,
                };
                if wanted && p.view.read(cx).is_connected(cx) {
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

    /// How many sessions `to` reaches from the main window.
    #[cfg(test)]
    pub(super) fn reached_for_test(&self, to: To, cx: &App) -> usize {
        self.targets(0, to, cx).len()
    }

    fn pane_of(&self, view: &Entity<TerminalView>) -> Option<&Pane> {
        match self.tabs.get(self.tab_of_view(view)?) {
            Some(Tab::Terminal(t)) => t.panes.iter().find(|p| p.view == *view),
            _ => None,
        }
    }

    /// A line for `to` without the row that says where it goes.
    #[cfg(test)]
    pub(super) fn send_to(
        &mut self,
        text: String,
        to: To,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self.looked_at(self.strip_in(window), to, cx);
        self.send_targets(text, targets, window, cx);
    }

    /// [`Self::targets`] as they are now.
    fn looked_at(&self, s: usize, to: To, cx: &App) -> Vec<Looked> {
        let look = |of: Target| {
            let v = of.view.read(cx);
            let (ready, at_secret) = (v.takes_line(cx), v.at_secret());
            Looked {
                of,
                ready,
                at_secret,
            }
        };
        self.targets(s, to, cx).into_iter().map(look).collect()
    }

    /// Sends `text` and Enter to `targets`; asks first if PROD is among them.
    fn send_targets(
        &mut self,
        text: String,
        targets: Vec<Looked>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if app_lock::locked() {
            return;
        }
        // A password typed into the wrong field, maybe: Up doesn't bring that back. One that a session got was a command.
        if targets.iter().any(|t| t.at_secret) && !targets.iter().any(|t| t.ready) {
            self.send.earlier.retain(|l| *l != text);
        }
        // One question at a time: a second would take the place of the first, and its text would be lost.
        if self.tree.confirm.is_some() {
            let text = tr!("Not sent: answer the question that is open first.");
            return self.push_hint(text.into(), cx);
        }
        // What each one was when it was looked at counts: output that arrives now makes no PROD session ready that was not
        // asked about.
        let missed = (targets.iter().filter(|t| !t.ready)).map(|t| t.of.name.clone());
        let missed: Vec<String> = missed.collect();
        let (prod, others): (Vec<&Target>, Vec<&Target>) =
            (targets.iter().filter(|t| t.ready).map(|t| &t.of)).partition(|t| t.guard.guarded());
        let views = |of: &[&Target]| of.iter().map(|t| t.view.clone()).collect::<Vec<_>>();
        let guarded: Vec<String> = prod.iter().map(|t| t.name.clone()).collect();
        if guarded.is_empty() {
            return self.deliver(&text, &views(&others), missed, cx);
        }
        let win = self.strips[self.strip_in(window)].win;
        let line = self.send.lines.get(&win);
        let line = line.is_some_and(|l| l.input.focus_handle(cx).is_focused(window));
        let ready = others.len();
        let n = ready + guarded.len();
        let confirm = Confirm {
            title: trn!(
                n = n,
                one = "Send this to {n} session?",
                other = "Send this to {n} sessions?"
            ),
            lines: vec![
                preview(&text),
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
                text,
                guarded: views(&prod),
                unguarded: views(&others),
                missed,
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
            self.deliver(&w.text, &views, missed, cx);
        }
        // The keyboard goes back where it was, to the line above all: the next line typed is a line again, and not
        // something for the terminal in front.
        if self.strips[self.strip_in(window)].win == w.win {
            return self.back_from_question(w.line, window, cx);
        }
        // Asked from another window: a box that is open in this one goes on.
        self.refocus_active(window, cx);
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
        match self.send.lines.get(&win) {
            Some(l) if line && self.send.open => window.focus(&l.input.focus_handle(cx), cx),
            _ => self.refocus_active(window, cx),
        }
    }

    fn deliver(
        &mut self,
        text: &str,
        views: &[Entity<TerminalView>],
        mut missed: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        // Nobody who could be asked is there (APP-110).
        if app_lock::locked() {
            return;
        }
        let (mut got, mut refused) = (false, false);
        for view in views {
            // A tab that was closed while the question was open.
            if self.pane_of(view).is_none() {
                continue;
            }
            let sent = view.update(cx, |v, cx| v.type_line(text, cx));
            got |= sent;
            refused |= !sent && view.read(cx).at_secret();
            // One that ended while the question was open is left out without a word, like any that ended.
            if !sent
                && view.read(cx).is_connected(cx)
                && let Some(p) = self.pane_of(view)
            {
                missed.push(self.pane_title(p, cx));
            }
        }
        if refused && !got {
            self.send.earlier.retain(|l| l != text);
        }
        if !missed.is_empty() {
            let text = tr!(
                "Not sent to {names}: watch only, just reconnected, at a password prompt, still pasting, or PROD since the question.",
                names = named(&missed)
            );
            self.push_hint(text, cx);
        } else if !got {
            self.push_hint(tr!("Not sent: no session there is connected.").into(), cx);
        }
        cx.notify();
    }

    fn line_key(
        &mut self,
        win: WinId,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(line) = self.send.lines.get_mut(&win) else {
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
                if !text.trim().is_empty() && self.send.earlier.last() != Some(&text) {
                    self.send.earlier.push(text.clone());
                    let over = self.send.earlier.len().saturating_sub(MAX_LINES);
                    self.send.earlier.drain(..over);
                }
                // What the button said, as far as it still holds: a session that came since isn't named there yet.
                let drawn = line.drawn.clone();
                let mut targets = self.looked_at(self.strip_in(window), self.send.to, cx);
                targets.retain(|t| drawn.contains(&t.of.view.entity_id()));
                self.send_targets(text, targets, window, cx);
            }
            key @ ("up" | "down") => {
                let n = self.send.earlier.len();
                if line.earlier.is_none() {
                    line.draft = input.read(cx).text();
                }
                let draft = line.draft.clone();
                let at = match (key, line.earlier) {
                    ("up", None) => n.checked_sub(1),
                    ("up", Some(i)) => Some(i.saturating_sub(1)),
                    (_, i) => i.map(|i| i + 1).filter(|i| *i < n),
                };
                let text = at.and_then(|i| self.send.earlier.get(i)).cloned();
                let text = text.unwrap_or(draft);
                input.update(cx, |i, cx| i.set_text(&text, cx));
                // Told after this, the change of the text would forget the place.
                let ws = cx.entity();
                cx.defer(move |cx| {
                    ws.update(cx, |ws, _| {
                        if let Some(l) = ws.send.lines.get_mut(&win) {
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

    /// The row, for the window of strip `s`.
    pub(super) fn send_row(
        &mut self,
        s: usize,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if !self.send.open {
            return None;
        }
        let win = self.strips[s].win;
        let input = self.send_line(win, cx);
        let line_focus = input.focus_handle(cx);
        let to = self.destination(s, self.send.to, cx);
        let targets = self.targets(s, to, cx);
        if let Some(l) = self.send.lines.get_mut(&win) {
            l.drawn = targets.iter().map(|t| t.view.entity_id()).collect();
        }
        let any = |g: Guard| targets.iter().any(|t| t.guard == g);
        // The words of the panes' own plates.
        let mark = match () {
            _ if any(Guard::Prod) => Some("PROD"), // l10n: not-ui environment word
            _ if any(Guard::Admin) => Some("ADMIN"), // l10n: not-ui environment word
            _ => None,
        };
        let label = match to {
            To::Current => name_of(to, ""),
            _ => self.label_of(s, to, targets.len()),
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
            .on_click(cx.listener(|ws, ev: &gpui::ClickEvent, window, cx| {
                ws.open_to_menu(ev.position(), window, cx)
            }))
            .text_color(c(color::TEXT_SECONDARY))
            .child(
                div()
                    .max_w(px(320.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(label),
            )
            .when_some(mark, |d, mark| {
                d.child(plate(mark.into(), color::PROD, false))
            })
            .child(icon("chevron-up", 12.0, color::TEXT_TERTIARY));
        let row = div()
            .id("send-row")
            .debug_selector(|| "send-row".into())
            .h(px(HEIGHT))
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
            );
        Some(row.into_any_element())
    }

    fn open_to_menu(
        &mut self,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // One that is open in another window goes, and gives the keyboard there back.
        if let Some(m) = self.send.menu.take() {
            self.in_strip(m.win, cx, move |ws, window, cx| match m.ret {
                Some(h) if m.focus.is_focused(window) => window.focus(&h, cx),
                None if m.focus.is_focused(window) => ws.refocus_active(window, cx),
                _ => {}
            });
        }
        let s = self.strip_in(window);
        let row = |to: To| {
            let n = self.targets(s, to, cx).len();
            (to, self.label_of(s, to, n))
        };
        let there = |to: &To| self.destination(s, *to, cx) == *to;
        let rows = To::ALL.into_iter().filter(there).map(row).collect();
        let (focus, ret) = (cx.focus_handle(), window.focused(cx));
        window.focus(&focus, cx);
        self.menu = None;
        self.send.menu = Some(ToMenu {
            win: self.strips[s].win,
            at,
            rows,
            cursor: None,
            focus,
            ret,
        });
        cx.notify();
    }

    fn close_to_menu(&mut self, to: Option<To>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.send.menu.take() else {
            return;
        };
        match m.ret {
            Some(h) => window.focus(&h, cx),
            None => self.refocus_active(window, cx),
        }
        if let Some(to) = to {
            self.send.to = to;
            self.save_settings();
        }
        cx.notify();
    }

    fn menu_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.send.menu.as_mut() else {
            return;
        };
        let n = m.rows.len();
        match ev.keystroke.key.as_str() {
            "down" => m.cursor = Some(m.cursor.map_or(0, |c| (c + 1) % n)),
            "up" => m.cursor = Some(m.cursor.map_or(n - 1, |c| (c + n - 1) % n)),
            "enter" | "space" => {
                if let Some(to) = m.cursor.map(|c| m.rows[c].0) {
                    self.close_to_menu(Some(to), window, cx);
                }
            }
            "escape" | "tab" => self.close_to_menu(None, window, cx),
            // Keys never reach the terminal behind an open menu.
            _ => {}
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The list of destinations, in the window it was opened in.
    pub(super) fn send_menu_box(
        &self,
        win: WinId,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let m = self.send.menu.as_ref().filter(|m| m.win == win)?;
        let now =
            (self.strip_ix(win)).map_or(self.send.to, |s| self.destination(s, self.send.to, cx));
        let rows = m.rows.iter().enumerate().map(|(i, (to, label))| {
            let to = *to;
            div()
                .id(("send-to-row", i))
                .debug_selector(move || format!("send-to-{i}"))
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
                .on_click(
                    cx.listener(move |ws, _, window, cx| ws.close_to_menu(Some(to), window, cx)),
                )
                .child(div().w(px(16.0)).flex_none().when(to == now, |d| {
                    d.child(icon("check", 14.0, color::TEXT_SECONDARY))
                }))
                .child(label.clone())
        });
        let card = div()
            .id("send-to-menu")
            // Tab goes to the key handler, too.
            .key_context(crate::keybinds::CARD_KEYS)
            .track_focus(&m.focus)
            .on_key_down(cx.listener(Self::menu_key))
            .on_mouse_down_out(cx.listener(|ws, _, window, cx| ws.close_to_menu(None, window, cx)))
            .occlude()
            .min_w(px(200.0))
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
}

#[cfg(test)]
#[path = "send_line_tests.rs"]
mod tests;
