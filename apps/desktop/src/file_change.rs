//! The question before the text of a changed file goes into a terminal (AUTO-001): the paste card with two buttons. A snippet
//! from a file is used for what the file held the last time; what another program put there since is shown first.
//!
//! It takes the place of the paste card and says what that would say, so there is one question and not two.
//!
//! A file can take its time, and the user types on. So no card of it takes a key that was meant for the terminal, and a text
//! that would go in without a card is asked about when something was typed since the click.

use super::zmodem_card::button;
use super::*;
use myxterm_l10n::{tr, trn};

/// What is asked about, beside the text.
pub(crate) struct FileChange {
    pub name: String,
    pub path: String,
    /// When the file was changed, if the disk says it.
    pub when: Option<String>,
    /// "Send the new version" was pressed: the text is the known one from now on.
    pub sent: Box<dyn FnOnce(&mut App)>,
    /// "Open with text editor", for what the card doesn't show.
    pub open: Box<dyn FnOnce(&mut App)>,
}

/// A pane at the click, before its file is read.
#[derive(Clone, Copy)]
pub(crate) struct Before {
    inputs: u64,
    /// It asked for a password.
    secret: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    Open,
    Cancel,
    Send,
}

pub(super) struct Asked {
    change: FileChange,
    /// Where the keyboard is; at first on "Cancel".
    at: Stop,
    /// How many lines the card leaves out, if it doesn't show all of the text.
    left: Option<usize>,
}

impl Asked {
    fn stops(&self) -> Vec<Stop> {
        let all = [Stop::Open, Stop::Cancel, Stop::Send];
        (all.into_iter()
            .filter(|s| *s != Stop::Open || self.left.is_some()))
        .collect()
    }

    /// The card's title and its text before the words of the paste card.
    pub(super) fn words(&self) -> (String, String) {
        let c = &self.change;
        let title = tr!(
            safety,
            "{name} has changed since you last used it",
            name = c.name
        );
        let body = match &c.when {
            Some(when) => tr!(
                safety,
                "{path}, changed {when}.",
                path = c.path,
                when = when
            ),
            None => format!("{}.", c.path), // l10n: not-ui the user's own path
        };
        let body = match self.left {
            None => body,
            Some(0) => crate::lang::sentences(
                &body,
                tr!(
                    safety,
                    "Long lines are cut here: open the file to see all of it."
                ),
            ),
            Some(n) => crate::lang::sentences(
                &body,
                &trn!(
                    safety,
                    n = n,
                    one = "{n} line is not shown here: open the file to see all of it.",
                    other = "{n} lines are not shown here: open the file to see all of it."
                ),
            ),
        };
        (title, body)
    }
}

fn came_up(cx: &App) -> Option<crate::held_key::CameUp> {
    let mut c = crate::held_key::CameUp::default();
    c.shown(true, cx.background_executor().now());
    Some(c)
}

impl TerminalView {
    /// The cursor is at a question for a password.
    fn asks_for_secret(&self) -> bool {
        let line = self
            .session
            .line_before_cursor(crate::cmd_history::MAX_LINE);
        line.is_some_and(|l| myxterm_suggest::secret::prompt_is_secret(&l.text))
    }

    pub(crate) fn before_file(&self) -> Before {
        Before {
            inputs: self.inputs,
            secret: self.asks_for_secret(),
        }
    }

    /// [`Self::insert_command`] (`alone`: [`Self::insert_here`]) of a text that was read since `before`.
    pub(crate) fn insert_read(
        &mut self,
        text: &str,
        alone: bool,
        before: Before,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        let typed = self.inputs != before.inputs;
        if typed || (self.asks_for_secret() && !before.secret) {
            self.may_insert(cx)?;
            self.ask_first(text.to_owned(), alone, None, cx);
            return Ok(());
        }
        self.insert(text, alone, cx)?;
        if let Some(p) = self.pending_paste.as_mut() {
            p.came_up = came_up(cx);
            cx.emit(TerminalEvent::Attention);
        }
        Ok(())
    }

    /// A card of a file waits here.
    pub(super) fn file_card(&self) -> bool {
        (self.pending_paste.as_ref()).is_some_and(|p| p.came_up.is_some())
    }

    /// The pane got the keyboard: the pause before keys count begins now, also for a card that came up before.
    pub(super) fn file_card_seen(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.pending_paste.as_mut().filter(|p| p.came_up.is_some()) {
            p.came_up = came_up(cx);
        }
    }

    /// [`Self::insert_command`] (`alone`: [`Self::insert_here`]) with a question first, whatever the text is.
    pub(crate) fn insert_changed(
        &mut self,
        text: String,
        alone: bool,
        change: FileChange,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        self.may_insert(cx)?;
        self.ask_first(text, alone, Some(change), cx);
        Ok(())
    }

    fn ask_first(
        &mut self,
        text: String,
        alone: bool,
        change: Option<FileChange>,
        cx: &mut Context<Self>,
    ) {
        let preview = crate::paste_guard::preview(&text);
        let whole = preview.more_lines == 0 && preview.lines.iter().all(|l| l.cut == 0);
        let left = (!whole).then_some(preview.more_lines);
        self.pending_paste = Some(PendingPaste {
            check: crate::paste_guard::check(&text),
            // What was read is sent, or nothing.
            editable: None,
            preview,
            text,
            prod: self.link.prod(),
            admin: self.admin(),
            mirrored: false,
            mouse: false,
            edit: None,
            compose: false,
            alone,
            changed: change.map(|change| Asked {
                change,
                at: Stop::Cancel,
                left,
            }),
            came_up: came_up(cx),
        });
        cx.emit(TerminalEvent::Attention);
        cx.notify();
    }

    /// A key on a card of a file. Whether that is all it does.
    pub(super) fn change_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let now = cx.background_executor().now();
        let held = crate::held_key::held(ev, cx);
        let Some(p) = self.pending_paste.as_mut() else {
            return false;
        };
        // Typed for the terminal under it.
        if p.came_up.as_mut().is_some_and(|c| c.takes_no_key(now)) {
            return true;
        }
        let Some(a) = p.changed.as_mut() else {
            return false;
        };
        let back = ev.keystroke.key == "left" || ev.keystroke.modifiers.shift;
        match ev.keystroke.key.as_str() {
            "tab" | "left" | "right" => {
                let all = a.stops();
                let n = all.len();
                let i = all.iter().position(|s| *s == a.at).unwrap_or(0);
                a.at = all[(i + if back { n - 1 } else { 1 }) % n];
            }
            "enter" | "space" if held => {}
            "enter" | "space" => {
                let at = a.at;
                self.answer_change(at, cx);
            }
            "escape" => self.answer_change(Stop::Cancel, cx),
            _ => {}
        }
        true
    }

    fn answer_change(&mut self, at: Stop, cx: &mut Context<Self>) {
        let Some(p) = self.pending_paste.take_if(|p| p.changed.is_some()) else {
            return;
        };
        cx.notify();
        match at {
            Stop::Send => {}
            Stop::Cancel => return,
            // The file can be changed there: the next click reads it again.
            Stop::Open => {
                if let Some(a) = p.changed {
                    cx.defer(a.change.open);
                }
                return;
            }
        }
        // The session can have ended, or been locked, while it was asked.
        if let Err(why) = self.may_insert(cx) {
            return self.add_note(NoteLevel::Info, why.into(), cx);
        }
        if let Some(a) = p.changed {
            cx.defer(a.change.sent);
        }
        self.pasted(&p.text, false, p.alone, cx);
    }

    /// Its buttons, if that question is open.
    pub(super) fn change_buttons(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let asked = self.pending_paste.as_ref()?.changed.as_ref()?;
        let on = asked.at;
        let buttons = asked.stops().into_iter().map(|at| {
            let (id, label) = match at {
                Stop::Open => (
                    "file-change-open",
                    tr!(safety, ctx = "changed file", "Open with text editor"),
                ),
                Stop::Cancel => (
                    "file-change-cancel",
                    tr!(safety, ctx = "changed file", "Cancel"),
                ),
                Stop::Send => (
                    "file-change-send",
                    tr!(safety, ctx = "changed file", "Send the new version"),
                ),
            };
            button(id, label, at == on)
                .role(gpui::Role::Button)
                .aria_label(label)
                .debug_selector(move || id.into())
                .on_click(cx.listener(move |v, _, _, cx| v.answer_change(at, cx)))
        });
        let buttons: Vec<_> = buttons.collect();
        Some(
            div()
                .pt_1()
                .flex()
                .flex_wrap()
                .justify_end()
                .gap_2()
                .children(buttons)
                .into_any_element(),
        )
    }
}
