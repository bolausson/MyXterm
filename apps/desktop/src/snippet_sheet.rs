//! The two sheets of the snippets (AUTO-001): writing one, and filling in its variables before it is used.
//!
//! Filled in, the text goes into the terminal the sheet was opened for, through the paste path and without Enter, unless
//! the user ticked Enter for the button it came from; then the sheet says so. Or it goes into the command field of "Run command on hosts", which has its own preview.

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent,
    ScrollHandle, UniformListScrollHandle, WeakEntity, Window, div, prelude::*, px,
};
use myxterm_l10n::tr;
use myxterm_snippets::file::FROM_FILE;
use myxterm_snippets::{MAX_LINES, MAX_NAME, MAX_TEXT, Refused, Snippet, Var, clean, fill};

use crate::terminal_view::TerminalView;
use crate::text_input::{Backspace, InputEvent, Paste, TextInput};
use crate::theme::{self, c, color, size};
use crate::workspace::{
    ButtonKind, Enter, Workspace, enter_lock, focusable_flat, only_at_prompt, plate,
};

pub enum SheetEvent {
    Close,
    /// Put into this terminal, which gets the keyboard. `Some`: why the button didn't press Enter.
    Inserted(WeakEntity<TerminalView>, Option<&'static str>),
    /// Save this; `id`: instead of that one. The sheet stays until [`SnippetSheet::failed`] or the workspace drops it.
    Save {
        id: Option<String>,
        name: String,
        text: String,
        /// It has a button in the snippet bar.
        button: bool,
        /// The button presses Enter. `None`: not asked, because the administrator doesn't allow it.
        enter: Option<bool>,
        /// Its text is in this file, and `text` is [`FROM_FILE`].
        file: Option<Chosen>,
    },
    /// "Open with text editor".
    OpenFile(std::path::PathBuf),
    Remove(String),
    /// Keep this as the runbook of that session or folder (AUTO-106); empty: there is none any more.
    SaveRunbook(Owner, String),
    /// Filled in, for "Run command on hosts".
    RunOn(String),
}

/// A file chosen for a snippet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chosen {
    pub path: String,
    /// SHA-256 of what it held then.
    pub sum: String,
}

/// Whose runbook it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    Session(String),
    Folder(Vec<String>),
}

/// The terminal a snippet goes into.
#[derive(Clone)]
pub struct Target {
    pub view: WeakEntity<TerminalView>,
    pub label: String,
    pub prod: bool,
    /// Not into the other panes of its multi-input group.
    pub alone: bool,
    /// From a button that presses Enter.
    pub enter: Enter,
}

impl Target {
    /// Puts `text` there, by the way of a paste and without Enter: also without the line breaks at its end, whatever the
    /// file or a value of a variable brought. A button can press Enter then; `Some`: why it didn't.
    pub fn insert(&self, text: &str, cx: &mut App) -> Result<Option<&'static str>, &'static str> {
        let text = myxterm_snippets::without_end(text);
        if text.is_empty() {
            return Err(tr!("The snippet is empty: nothing was inserted."));
        }
        let put = |v: &mut TerminalView, cx: &mut Context<TerminalView>| {
            match self.enter {
                Enter::Yes if self.prod => v.insert_here(text, cx).map(|()| Some(guarded())),
                Enter::Yes => v.insert_and_run(text, cx),
                Enter::Changed => v.insert_here(text, cx).map(|()| {
                    Some(tr!(
                        "Inserted without Enter: the snippet changed since you ticked Enter for its button. A right-click on the button shows it."
                    ))
                }),
                Enter::No if self.alone => v.insert_here(text, cx).map(|()| None),
                Enter::No => v.insert_command(text, cx).map(|()| None),
            }
        };
        (self.view.update(cx, put))
            .unwrap_or(Err(tr!("The terminal it was opened from is closed.")))
    }
}

/// Why Enter wasn't pressed in a session where a mistake costs most.
pub fn guarded() -> &'static str {
    tr!(
        safety,
        "Inserted without Enter: this is a PROD or administrator session."
    )
}

/// What the filled-in text is for.
#[derive(Clone)]
pub enum Use {
    Insert(Target),
    RunOn,
}

enum Mode {
    Edit {
        /// `None`: a new one.
        id: Option<String>,
        name: Entity<TextInput>,
        /// A runbook instead of a snippet, and what it is called. It has no name of its own.
        runbook: Option<(Owner, String)>,
        lines: Vec<Entity<TextInput>>,
        /// The text that was already warned about: a second press saves it.
        warned: Option<String>,
        /// "Remove" was pressed once.
        removing: bool,
        /// What the fields held when the sheet opened.
        opened: (String, String),
        /// Esc was pressed over changes once.
        leaving: bool,
        /// "Button in the snippet bar".
        button: bool,
        /// "The button presses Enter".
        enter: bool,
        /// "From a file" instead of the lines, and the file.
        from_file: bool,
        file: Option<Chosen>,
        /// Those two when the sheet opened.
        had: (bool, Option<Chosen>),
        /// The file chosen last is still being read, and Save waits for that (`true`). Each choice has a number.
        reading: Option<(u64, bool)>,
        choices: u64,
    },
    Fill {
        snippet: Snippet,
        vars: Vec<(Var, Entity<TextInput>)>,
        to: Use,
    },
}

pub struct SnippetSheet {
    mode: Mode,
    note: Option<String>,
    focus: FocusHandle,
    button_focus: FocusHandle,
    enter_focus: FocusHandle,
    /// What the last frame said: Enter is pressed.
    promised: bool,
    scroll: ScrollHandle,
    /// Of a runbook's lines.
    rows: UniformListScrollHandle,
    subs: Vec<gpui::Subscription>,
}

impl EventEmitter<SheetEvent> for SnippetSheet {}

impl Focusable for SnippetSheet {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SnippetSheet {
    fn with(mode: Mode, cx: &mut Context<Self>) -> SnippetSheet {
        SnippetSheet {
            mode,
            note: None,
            focus: cx.focus_handle(),
            button_focus: cx.focus_handle(),
            enter_focus: cx.focus_handle(),
            promised: false,
            scroll: ScrollHandle::new(),
            rows: UniformListScrollHandle::new(),
            subs: Vec::new(),
        }
    }

    /// Writing a snippet: `id` with what it holds, or a new one with `name` and `text` as a start. `button`: whether it has
    /// one, and whether that presses Enter.
    pub fn edit(
        id: Option<String>,
        name: &str,
        text: &str,
        (button, enter): (bool, Enter),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SnippetSheet {
        let field = cx.new(|cx| {
            TextInput::new(tr!("Name, e.g. Disk use"), name, cx)
                .first_line_paste()
                .max_len(MAX_NAME * 4)
                .accessible(tr!("Name of the snippet"), "")
        });
        window.focus(&field.focus_handle(cx), cx);
        let mut s = Self::with(
            Mode::Edit {
                id,
                name: field.clone(),
                runbook: None,
                lines: Vec::new(),
                warned: None,
                removing: false,
                opened: (name.to_owned(), text.to_owned()),
                leaving: false,
                button,
                enter: enter == Enter::Yes,
                from_file: false,
                file: None,
                had: (false, None),
                reading: None,
                choices: 0,
            },
            cx,
        );
        s.watch(&field, cx);
        for l in text.split('\n') {
            s.add_line(usize::MAX, l, cx);
        }
        if enter == Enter::Changed {
            s.note = Some(
                tr!("This snippet changed since you ticked Enter for its button. Look at it and tick it again if it is right.").into(),
            );
        }
        s
    }

    /// The snippet takes its text from `file`; `None`: none was chosen on this computer.
    pub fn of_file(mut self, chosen: Option<Chosen>) -> SnippetSheet {
        if let Mode::Edit {
            from_file,
            file,
            had,
            ..
        } = &mut self.mode
        {
            (*from_file, *file) = (true, chosen.clone());
            *had = (true, chosen);
        }
        self
    }

    /// The system's dialog, and then the file is read: what can't be used is said now and not at the first use.
    fn choose_file(&mut self, cx: &mut Context<Self>) {
        let options = gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        };
        let rx = crate::grants::pick(options, cx);
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let Ok(Some(no)) = this.update(cx, |this, cx| this.reads_file(cx)) else {
                return;
            };
            let got = crate::workspace::read_snippet_file(path.clone()).await;
            let _ = this.update(cx, |this, cx| this.chosen(no, path, got.map(|g| g.sum), cx));
        })
        .detach();
    }

    /// Another file was chosen: only this one counts from now on. Its number.
    fn reads_file(&mut self, cx: &mut Context<Self>) -> Option<u64> {
        self.failed(tr!("Reading the file\u{2026}").into(), cx);
        let Mode::Edit {
            reading, choices, ..
        } = &mut self.mode
        else {
            return None;
        };
        *choices += 1;
        *reading = Some((*choices, false));
        Some(*choices)
    }

    fn chosen(
        &mut self,
        no: u64,
        path: std::path::PathBuf,
        sum: Result<String, String>,
        cx: &mut Context<Self>,
    ) {
        let Mode::Edit { reading, .. } = &mut self.mode else {
            return;
        };
        let Some((_, save)) = reading.take_if(|(n, _)| *n == no) else {
            return;
        };
        cx.notify();
        let sum = match sum {
            Ok(sum) => sum,
            Err(why) => return self.note = Some(why),
        };
        let Some(path) = path.to_str().map(str::to_owned) else {
            return self.note =
                Some(tr!("The name of this file can't be kept: rename it first.").into());
        };
        self.note = None;
        if let Mode::Edit {
            file,
            from_file,
            leaving,
            ..
        } = &mut self.mode
        {
            (*file, *from_file, *leaving) = (Some(Chosen { path, sum }), true, false);
        }
        if save {
            self.save(cx);
        }
    }

    fn set_from_file(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Mode::Edit {
            from_file,
            leaving,
            reading,
            ..
        } = &mut self.mode
        {
            (*from_file, *leaving, *reading) = (on, false, None);
        }
        self.note = None;
        cx.notify();
    }

    /// Something in it isn't saved.
    fn changed(&self, cx: &App) -> bool {
        let Mode::Edit {
            opened,
            from_file,
            file,
            had,
            reading,
            ..
        } = &self.mode
        else {
            return false;
        };
        let typed = self.typed(cx);
        // With a file the lines aren't there.
        let text = match from_file {
            true => typed.is_some_and(|(name, _)| name != opened.0),
            false => typed.as_ref() != Some(opened),
        };
        text || reading.is_some() || (from_file, file) != (&had.0, &had.1)
    }

    fn open_file(&mut self, cx: &mut Context<Self>) {
        if let Mode::Edit { file: Some(f), .. } = &self.mode {
            cx.emit(SheetEvent::OpenFile(f.path.clone().into()));
        }
    }

    /// The file would open in a tab. `true`: something here isn't saved, and that wasn't said yet, so the sheet stays.
    pub fn stays_for_changes(&mut self, cx: &mut Context<Self>) -> bool {
        let changed = self.changed(cx);
        if let Mode::Edit { leaving, .. } = &mut self.mode
            && (!changed || std::mem::replace(leaving, true))
        {
            return false;
        }
        self.note = Some(
            tr!("The file opens in a tab. Press again to leave the snippet without saving.").into(),
        );
        cx.notify();
        true
    }

    /// Writing the runbook of a session or folder, which is called `of`.
    pub fn runbook(
        owner: Owner,
        of: String,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SnippetSheet {
        let mut s = Self::edit(None, "", text, (false, Enter::No), window, cx);
        if let Mode::Edit { runbook, lines, .. } = &mut s.mode {
            *runbook = Some((owner, of));
            if let Some(l) = lines.first() {
                window.focus(&l.focus_handle(cx), cx);
            }
        }
        // What didn't fit into the room of a snippet.
        for l in text.split('\n').skip(MAX_LINES) {
            s.add_line(usize::MAX, l, cx);
        }
        s.note = None;
        s
    }

    fn most_lines(&self) -> usize {
        match &self.mode {
            Mode::Edit {
                runbook: Some(_), ..
            } => myxterm_runbooks::MAX_LINES,
            _ => MAX_LINES,
        }
    }

    fn show_line(&self, at: usize) {
        self.scroll.scroll_to_item(at);
        self.rows.scroll_to_item(at, gpui::ScrollStrategy::Nearest);
    }

    /// Filling in the variables of `snippet`.
    pub fn fill(
        snippet: Snippet,
        to: Use,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SnippetSheet {
        let vars: Vec<_> = myxterm_snippets::variables(&snippet.text)
            .into_iter()
            .map(|v| {
                let field = cx.new(|cx| {
                    TextInput::new("", &v.default, cx)
                        .mono()
                        .accessible(v.name.clone(), "")
                });
                (v, field)
            })
            .collect();
        let fields: Vec<_> = vars.iter().map(|(_, f)| f.clone()).collect();
        let mut s = Self::with(Mode::Fill { snippet, vars, to }, cx);
        for f in &fields {
            s.watch(f, cx);
        }
        match fields.first() {
            Some(f) => {
                f.update(cx, |f, cx| f.select_whole(cx));
                window.focus(&f.focus_handle(cx), cx);
            }
            None => window.focus(&s.focus, cx),
        }
        s
    }

    fn watch(&mut self, field: &Entity<TextInput>, cx: &mut Context<Self>) {
        self.subs
            .push(cx.subscribe(field, |this, _, _: &InputEvent, cx| {
                this.note = None;
                if let Mode::Edit {
                    removing, leaving, ..
                } = &mut this.mode
                {
                    (*removing, *leaving) = (false, false);
                }
                this.save_waits_no_more();
                cx.notify();
            }));
    }

    /// It asks for the variables of a snippet; else it is open for writing.
    pub fn fills(&self) -> bool {
        matches!(self.mode, Mode::Fill { .. })
    }

    /// What went wrong with saving; the sheet stays with what was typed.
    pub fn failed(&mut self, why: String, cx: &mut Context<Self>) {
        self.note = Some(why);
        cx.notify();
    }

    fn add_line(&mut self, at: usize, text: &str, cx: &mut Context<Self>) -> Option<FocusHandle> {
        let most = self.most_lines();
        let Mode::Edit { lines, runbook, .. } = &mut self.mode else {
            return None;
        };
        if lines.len() >= most {
            self.note = Some(match runbook {
                Some(_) => tr!("A runbook has at most {n} lines.", n = most),
                None => tr!("A snippet has at most {n} lines.", n = most),
            });
            return None;
        }
        let line = cx.new(|cx| {
            TextInput::new("", text, cx)
                .mono()
                .max_len(myxterm_runbooks::MAX_TEXT)
        });
        let handle = line.focus_handle(cx);
        lines.insert(at.min(lines.len()), line.clone());
        self.watch(&line, cx);
        Some(handle)
    }

    /// The line that has the keyboard.
    fn line_at(&self, window: &Window, cx: &App) -> Option<usize> {
        let Mode::Edit { lines, .. } = &self.mode else {
            return None;
        };
        (lines.iter()).position(|l| l.focus_handle(cx).is_focused(window))
    }

    fn typed(&self, cx: &App) -> Option<(String, String)> {
        let Mode::Edit { name, lines, .. } = &self.mode else {
            return None;
        };
        let lines: Vec<String> = lines.iter().map(|l| l.read(cx).text()).collect();
        Some((name.read(cx).text(), lines.join("\n")))
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some((name, text)) = self.typed(cx) else {
            return;
        };
        if let Mode::Edit {
            runbook: Some((owner, _)),
            ..
        } = &self.mode
        {
            let owner = owner.clone();
            return self.save_runbook(owner, &text, cx);
        }
        if let Mode::Edit {
            reading: Some((_, save)),
            ..
        } = &mut self.mode
        {
            // Saved as soon as it is read.
            *save = true;
            self.note = Some(tr!("Reading the file\u{2026}").into());
            return cx.notify();
        }
        let chosen = match &self.mode {
            Mode::Edit {
                from_file: true,
                file,
                ..
            } => Some(file.clone()),
            _ => None,
        };
        let text = if chosen.is_some() { FROM_FILE } else { &text };
        let (name, text) = match clean(&name, text) {
            Ok(both) => both,
            Err(why) => {
                self.note = Some(match why {
                    Refused::NoName => tr!("Give the snippet a name.").into(),
                    Refused::NoText => tr!("Type the command.").into(),
                    Refused::LongName => {
                        tr!("The name is longer than {n} characters.", n = MAX_NAME)
                    }
                    Refused::LongText => tr!(
                        "The text is longer than {kb} KB or {n} lines.",
                        kb = MAX_TEXT / 1024,
                        n = MAX_LINES
                    ),
                    Refused::Control => {
                        tr!("The text has a control character in it: type it again.").into()
                    }
                });
                cx.notify();
                return;
            }
        };
        if chosen == Some(None) {
            self.note = Some(tr!("Choose the file first.").into());
            return cx.notify();
        }
        let file = chosen.flatten();
        let Mode::Edit {
            id,
            warned,
            button,
            enter,
            ..
        } = &mut self.mode
        else {
            return;
        };
        let secret = text
            .split('\n')
            .any(myxterm_suggest::secret::line_is_secret);
        if secret && warned.as_ref() != Some(&text) {
            *warned = Some(text);
            self.note = Some(tr!(
                safety,
                "This looks like a password or a token. Snippets are kept in a plain text file: put a variable such as {example} there, or save again to keep it as it is.",
                example = "{{value}}"
            ));
            cx.notify();
            return;
        }
        let (id, button) = (id.clone(), *button);
        let enter = (enter_lock().is_none()).then_some(*enter && file.is_none());
        cx.emit(SheetEvent::Save {
            id,
            name,
            text,
            button,
            enter,
            file,
        });
    }

    fn save_runbook(&mut self, owner: Owner, text: &str, cx: &mut Context<Self>) {
        use myxterm_runbooks as rb;
        cx.notify();
        let text = match rb::clean(text) {
            Ok(t) => t,
            Err(rb::Refused::Long) => {
                return self.note = Some(tr!(
                    "The text is longer than {kb} KB or {n} lines.",
                    kb = rb::MAX_TEXT / 1024,
                    n = rb::MAX_LINES
                ));
            }
            Err(rb::Refused::Control) => {
                return self.note =
                    Some(tr!("The text has a control character in it: type it again.").into());
            }
        };
        let secret = (text.split('\n')).any(myxterm_suggest::secret::line_is_secret);
        if let Mode::Edit { warned, .. } = &mut self.mode
            && secret
            && warned.as_ref() != Some(&text)
        {
            *warned = Some(text);
            return self.note = Some(tr!(
                safety,
                "This looks like a password or a token. Runbooks are kept in a plain text file: put a variable such as {example} there, or save again to keep it as it is.",
                example = "{{value}}"
            ));
        }
        cx.emit(SheetEvent::SaveRunbook(owner, text));
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let Mode::Edit {
            id: Some(id),
            removing,
            ..
        } = &mut self.mode
        else {
            return;
        };
        if std::mem::replace(removing, true) {
            cx.emit(SheetEvent::Remove(id.clone()));
        }
        cx.notify();
    }

    /// The text as it would be used now.
    fn filled(&self, cx: &App) -> Option<String> {
        let Mode::Fill { snippet, vars, .. } = &self.mode else {
            return None;
        };
        let values: Vec<(&str, String)> = (vars.iter())
            .map(|(v, f)| (v.name.as_str(), f.read(cx).text()))
            .collect();
        Some(fill(&snippet.text, |name| {
            (values.iter())
                .find(|(n, _)| *n == name)
                .map_or("", |(_, v)| v.as_str())
        }))
    }

    /// Whether the button this came from presses Enter behind the text as it is now.
    fn runs(&self, cx: &App) -> bool {
        let Mode::Fill {
            to: Use::Insert(t), ..
        } = &self.mode
        else {
            return false;
        };
        let text = self.filled(cx).unwrap_or_default();
        t.enter == Enter::Yes
            && !t.prod
            && (t.view.upgrade()).is_some_and(|v| {
                let text = myxterm_snippets::without_end(&text);
                v.read(cx).not_run(text).is_none()
            })
    }

    fn use_it(&mut self, cx: &mut Context<Self>) {
        let (Some(text), Mode::Fill { to, .. }) = (self.filled(cx), &self.mode) else {
            return;
        };
        let text = myxterm_snippets::without_end(&text);
        if text.is_empty() {
            self.note = Some(tr!("The values are empty: nothing was inserted.").into());
            return cx.notify();
        }
        match to {
            Use::RunOn => cx.emit(SheetEvent::RunOn(text.to_owned())),
            // It said that nothing runs, and the pane changed since that frame.
            Use::Insert(t) if !self.promised && self.runs(cx) => {
                let quiet = Target {
                    enter: Enter::No,
                    ..t.clone()
                };
                match quiet.insert(text, cx) {
                    Ok(_) => cx.emit(SheetEvent::Inserted(t.view.clone(), None)),
                    Err(why) => {
                        self.note = Some(why.into());
                        cx.notify();
                    }
                }
            }
            Use::Insert(t) => match t.insert(text, cx) {
                Ok(why) => cx.emit(SheetEvent::Inserted(t.view.clone(), why)),
                Err(why) => {
                    self.note = Some(why.into());
                    cx.notify();
                }
            },
        }
    }

    /// What was pressed before the file was read: not what the user does now.
    fn save_waits_no_more(&mut self) {
        if let Mode::Edit {
            reading: Some((_, save)),
            ..
        } = &mut self.mode
        {
            *save = false;
        }
    }

    fn escape(&mut self, cx: &mut Context<Self>) {
        self.save_waits_no_more();
        let changed = self.changed(cx);
        if let Mode::Edit { leaving, .. } = &mut self.mode
            && changed
            && !std::mem::replace(leaving, true)
        {
            self.note = Some(tr!("Esc again closes without saving.").into());
            cx.notify();
            return;
        }
        cx.emit(SheetEvent::Close);
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let plain = !k.modifiers.modified();
        let line = self.line_at(window, cx);
        let fields: Vec<Entity<TextInput>> = match &self.mode {
            Mode::Edit {
                name,
                lines,
                runbook,
                from_file,
                ..
            } => (runbook.is_none().then_some(name).into_iter())
                .chain(lines.iter().filter(|_| !*from_file))
                .cloned()
                .collect(),
            Mode::Fill { vars, .. } => vars.iter().map(|(_, f)| f.clone()).collect(),
        };
        let at = (fields.iter()).position(|f| f.focus_handle(cx).is_focused(window));
        let editing = matches!(self.mode, Mode::Edit { .. });
        let mut to: Option<FocusHandle> = None;
        match k.key.as_str() {
            "escape" if !ev.is_held => self.escape(cx),
            "enter" if k.modifiers.secondary(cx) && !ev.is_held => {
                if editing {
                    self.save(cx)
                } else {
                    self.use_it(cx)
                }
            }
            "enter" if plain => match (line, at) {
                (Some(l), _) => to = self.add_line(l + 1, "", cx),
                // The last value: done. A held key only walks the fields.
                (None, Some(i)) if !editing && i + 1 == fields.len() => {
                    if !ev.is_held {
                        self.use_it(cx);
                    }
                }
                (None, Some(i)) => to = fields.get(i + 1).map(|f| f.focus_handle(cx)),
                // A button has the keyboard, or nothing to fill in.
                (None, None) if fields.is_empty() && !ev.is_held => self.use_it(cx),
                (None, None) => return,
            },
            "down" if plain && at.is_some() => {
                to = at
                    .and_then(|i| fields.get(i + 1))
                    .map(|f| f.focus_handle(cx))
            }
            "up" if plain && at.is_some() => {
                to = at
                    .and_then(|i| fields.get(i.checked_sub(1)?))
                    .map(|f| f.focus_handle(cx))
            }
            _ => return,
        }
        if let Some(h) = to {
            window.focus(&h, cx);
            if let Some(l) = self.line_at(window, cx) {
                self.show_line(l);
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Backspace in an empty line takes the line away. (A field's own key binding runs before any key listener.)
    fn on_backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.line_at(window, cx);
        let (Some(at), Mode::Edit { lines, .. }) = (at, &mut self.mode) else {
            return;
        };
        if lines.len() < 2 || !lines[at].read(cx).text().is_empty() {
            return;
        }
        lines.remove(at);
        let to = at.saturating_sub(1);
        window.focus(&lines[to].focus_handle(cx), cx);
        self.show_line(to);
        cx.stop_propagation();
        cx.notify();
    }

    /// Several lines pasted into a line become lines.
    fn on_paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.line_at(window, cx) else {
            return;
        };
        let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) else {
            return;
        };
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let text = text.strip_suffix('\n').unwrap_or(&text);
        if !text.contains('\n') {
            return;
        }
        cx.stop_propagation();
        let (most, lines) = match self.most_lines() {
            MAX_LINES => (MAX_TEXT, MAX_LINES),
            n => (myxterm_runbooks::MAX_TEXT, n),
        };
        if text.len() > most {
            self.failed(
                tr!(
                    "The text is longer than {kb} KB or {n} lines.",
                    kb = most / 1024,
                    n = lines
                ),
                cx,
            );
            return;
        }
        let mut last = None;
        for (i, l) in text.split('\n').enumerate() {
            if i == 0 {
                let Mode::Edit { lines, .. } = &self.mode else {
                    return;
                };
                let first = format!("{}{l}", lines[at].read(cx).text());
                lines[at].update(cx, |f, cx| f.set_text(&first, cx));
            } else if let Some(h) = self.add_line(at + i, l, cx) {
                last = Some(h);
            } else {
                break;
            }
        }
        if let Some(h) = last {
            window.focus(&h, cx);
        }
        cx.notify();
    }

    /// Line `i` with its number and its cross.
    fn line_row(&self, i: usize, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let Mode::Edit { lines, .. } = &self.mode else {
            return None;
        };
        let (l, many) = (lines.get(i)?, lines.len() > 1);
        let n = i + 1;
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(24.0))
                        .flex_none()
                        .flex()
                        .justify_end()
                        .text_size(px(size::CAPTION))
                        .text_color(c(color::TEXT_TERTIARY))
                        .child(n.to_string()),
                )
                .child(
                    div()
                        .id(("snippet-line", i))
                        .debug_selector(move || format!("snippet-line-{i}"))
                        .flex_1()
                        .min_w_0()
                        .role(gpui::Role::Group)
                        .aria_label(tr!("Line {n}", n = n))
                        .child(l.clone()),
                )
                .when(many, |d| {
                    d.child(
                        focusable_flat(div().id(("snippet-line-remove", i)))
                            .role(gpui::Role::Button)
                            .aria_label(tr!("Remove line {n}", n = n))
                            .flex_none()
                            .p_1()
                            .rounded(px(size::R_SM))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(color::HOVER)))
                            .child(crate::assets::icon("close", 12.0, color::TEXT_TERTIARY))
                            .on_click(cx.listener(move |t, _, window, cx| {
                                if let Mode::Edit { lines, .. } = &mut t.mode
                                    && lines.len() > 1
                                    && i < lines.len()
                                {
                                    lines.remove(i);
                                    let to = lines[i.min(lines.len() - 1)].focus_handle(cx);
                                    window.focus(&to, cx);
                                }
                                cx.notify();
                            })),
                    )
                }),
        )
    }

    fn runbook_body(&self, count: usize, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let list = gpui::uniform_list(
            "runbook-lines",
            count,
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|i| this.line_row(i, cx))
                    .map(|d| d.pb_1())
                    .collect()
            }),
        )
        .track_scroll(&self.rows)
        .h_full()
        .pr(px(crate::page_scroll::ROOM));
        vec![
            crate::page_scroll::tracked_rows(
                "runbook-lines-bar",
                div().w_full().h(px(420.0)).min_h_0().flex().flex_col(),
                &self.rows,
                list,
            )
            .into_any_element(),
            div()
                .text_size(px(size::CAPTION))
                .text_color(c(color::TEXT_TERTIARY))
                .child(tr!("Markdown: # for a heading, - for a list. Each line between two lines of ``` is a command that a press puts into the terminal; it never runs by itself."))
                .into_any_element(),
        ]
    }

    fn edit_body(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let Mode::Edit {
            name,
            lines,
            runbook,
            button,
            enter,
            from_file,
            file,
            ..
        } = &self.mode
        else {
            return Vec::new();
        };
        if runbook.is_some() {
            return self.runbook_body(lines.len(), cx);
        }
        let small = |text: String| {
            div()
                .text_size(px(size::CAPTION))
                .text_color(c(color::TEXT_TERTIARY))
                .child(text)
                .into_any_element()
        };
        let source = div()
            .flex()
            .items_center()
            .gap_2()
            .child(source(
                "snippet-from-text",
                tr!("Text"),
                false,
                *from_file,
                cx,
            ))
            .child(source(
                "snippet-from-file",
                tr!("From a file"),
                true,
                *from_file,
                cx,
            ));
        // Above the name: Tab still leads from that to the text.
        let mut body = vec![source.into_any_element(), name.clone().into_any_element()];
        if *from_file {
            body.extend([self.file_row(file.as_ref(), cx), small(tr!("Read at each use and inserted as it is, without variables. Like the buttons, the file is not synced.").into())]);
        } else {
            let rows: Vec<_> = (0..lines.len())
                .filter_map(|i| self.line_row(i, cx))
                .collect();
            body.extend([
            crate::page_scroll::tracked("snippet-lines-bar", div().w_full().min_h_0().flex().flex_col(), &self.scroll, div()
                .id("snippet-lines")
                .max_h(px(280.0))
                .overflow_y_scroll()
.pr(px(crate::page_scroll::ROOM))
                .track_scroll(&self.scroll)
                .flex()
                .flex_col()
                .gap_1()
                .children(rows)).into_any_element(),
            div()
                .text_size(px(size::CAPTION))
                .text_color(c(color::TEXT_TERTIARY))
                .child(tr!("Enter adds a line. {asked} is asked for each time, {filled} comes with a value filled in.", asked = "{{name}}", filled = "{{name=value}}"))
                .into_any_element(),
            ]);
        }
        body.push(tick(
            "snippet-in-bar",
            &self.button_focus,
            *button,
            tr!("Button in the snippet bar"),
            |m| {
                if let Mode::Edit { button, .. } = m {
                    *button = !*button;
                }
            },
            cx,
        ));
        let enter = match enter_lock() {
            _ if !*button || *from_file => Vec::new(),
            Some((origin, why)) => vec![small(tr!(
                "Whether the button presses Enter is locked by {origin}: {why}",
                origin = origin,
                why = why
            ))],
            None => vec![
                tick(
                    "snippet-enter",
                    &self.enter_focus,
                    *enter,
                    tr!("The button presses Enter"),
                    |m| {
                        if let Mode::Edit { enter, .. } = m {
                            *enter = !*enter;
                        }
                    },
                    cx,
                ),
                small(if only_at_prompt() {
                    tr!("Only for one line at an empty prompt, and never in a PROD or administrator session or in a multi-input group: else it is inserted without Enter.").into()
                } else {
                    tr!("Only one line, and never in a PROD session or in a multi-input group: there it is inserted without Enter.").into()
                }),
            ],
        };
        body.extend(enter);
        body
    }

    /// The file, and what can be done with it.
    fn file_row(&self, file: Option<&Chosen>, cx: &mut Context<Self>) -> gpui::AnyElement {
        let path = match file {
            Some(f) => f.path.clone(),
            None => tr!("No file chosen on this computer").into(),
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                div()
                    .id("snippet-file")
                    .debug_selector(|| "snippet-file".into())
                    .flex_1()
                    .min_w(px(200.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .font(theme::mono_font())
                    .text_size(px(size::UI_SECONDARY))
                    .text_color(c(match file {
                        Some(_) => color::TEXT,
                        None => color::TEXT_TERTIARY,
                    }))
                    .tooltip(crate::files_panel::tip(path.clone(), &[]))
                    .child(path),
            )
            .child(
                Workspace::button_kind(
                    "snippet-file-choose",
                    "",
                    tr!(ctx = "snippet sheet", "Choose\u{2026}"),
                    ButtonKind::Secondary,
                )
                .debug_selector(|| "snippet-file-choose".into())
                .on_click(cx.listener(|this, _, _, cx| this.choose_file(cx))),
            )
            .when(file.is_some(), |d| {
                d.child(
                    Workspace::button_kind(
                        "snippet-file-open",
                        "",
                        tr!("Open with text editor"),
                        ButtonKind::Secondary,
                    )
                    .debug_selector(|| "snippet-file-open".into())
                    .on_click(cx.listener(|this, _, _, cx| this.open_file(cx))),
                )
            })
            .into_any_element()
    }

    fn fill_body(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let Mode::Fill { vars, .. } = &self.mode else {
            return Vec::new();
        };
        let text = self.filled(cx).unwrap_or_default();
        let fields = vars.iter().enumerate().map(|(i, (v, f))| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(150.0))
                        .flex_none()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_color(c(color::TEXT_SECONDARY))
                        .child(v.name.clone()),
                )
                .child(
                    div()
                        .debug_selector(move || format!("snippet-var-{i}"))
                        .flex_1()
                        .min_w_0()
                        .child(f.clone()),
                )
        });
        vec![
            crate::page_scroll::tracked(
                "snippet-vars-bar",
                div().w_full().min_h_0().flex().flex_col(),
                &self.scroll,
                div()
                    .id("snippet-vars")
                    .max_h(px(220.0))
                    .overflow_y_scroll()
                    .pr(px(crate::page_scroll::ROOM))
                    .track_scroll(&self.scroll)
                    .flex()
                    .flex_col()
                    .gap_1()
                    .text_size(px(size::UI_TEXT))
                    .children(fields),
            )
            .into_any_element(),
            crate::page_scroll::block(
                "snippet-preview-bar",
                div().w_full().min_h_0().flex().flex_col(),
                div()
                    .id("snippet-preview")
                    .role(gpui::Role::Group)
                    .aria_label(tr!("The command: {text}", text = text))
                    .max_h(px(180.0))
                    .overflow_y_scroll()
                    .p_2()
                    .rounded(px(size::R_MD))
                    .bg(c(color::HOVER))
                    .font(theme::mono_font())
                    .text_size(px(size::UI_TEXT))
                    .text_color(c(color::TEXT))
                    .children(
                        // A value may hold something that can't be seen; the paste card would stop it later.
                        myxterm_runon::command::visible_command(&text)
                            .split('\n')
                            .map(|l| {
                                div().child(if l.is_empty() {
                                    " ".into()
                                } else {
                                    l.to_owned()
                                })
                            }),
                    ),
            )
            .into_any_element(),
        ]
    }

    /// Save, with the keyboard in the name.
    #[cfg(test)]
    pub fn save_from_name_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Mode::Edit { name, .. } = &self.mode {
            window.focus(&name.focus_handle(cx), cx);
        }
        self.save(cx);
    }

    #[cfg(test)]
    pub fn use_for_test(&mut self, cx: &mut Context<Self>) {
        self.use_it(cx);
    }

    #[cfg(test)]
    pub fn runs_for_test(&self, cx: &App) -> bool {
        self.runs(cx)
    }

    #[cfg(test)]
    pub fn note_for_test(&self) -> Option<&str> {
        self.note.as_deref()
    }

    #[cfg(test)]
    pub fn filled_for_test(&self, cx: &App) -> String {
        self.filled(cx).expect("filling in")
    }
}

/// "Text" or "From a file" (`file`), one of which is on.
fn source(
    id: &'static str,
    label: &'static str,
    file: bool,
    from_file: bool,
    cx: &mut Context<SnippetSheet>,
) -> impl IntoElement + use<> {
    let on = file == from_file;
    focusable_flat(div().id(id))
        .debug_selector(move || id.into())
        .role(gpui::Role::RadioButton)
        .aria_label(label)
        .aria_toggled(if on {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .h(px(26.0))
        .px(px(10.0))
        .flex()
        .items_center()
        .rounded(px(size::R_MD))
        .cursor_pointer()
        .text_size(px(size::UI_SECONDARY))
        .font_weight(FontWeight::MEDIUM)
        .text_color(c(if on {
            color::TEXT
        } else {
            color::TEXT_SECONDARY
        }))
        .border_1()
        .border_color(c(if on { color::ACCENT } else { color::BORDER }))
        .when(!on, |d| d.hover(|s| s.bg(c(color::HOVER))))
        .on_click(cx.listener(move |this, _, _, cx| this.set_from_file(file, cx)))
        .child(label)
}

/// A box to tick in the editor.
fn tick(
    id: &'static str,
    focus: &FocusHandle,
    on: bool,
    text: &'static str,
    toggle: fn(&mut Mode),
    cx: &mut Context<SnippetSheet>,
) -> gpui::AnyElement {
    let toggle = move |v: &mut SnippetSheet, _: &mut Context<SnippetSheet>| toggle(&mut v.mode);
    let tick = crate::rdp_view::checkbox(id, focus, on, text.into(), toggle, cx);
    div()
        .debug_selector(move || id.into())
        .child(tick)
        .into_any_element()
}

impl gpui::Render for SnippetSheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, target, body) = match &self.mode {
            Mode::Edit {
                runbook: Some((_, of)),
                ..
            } => (
                tr!("Runbook of {name}", name = of),
                None,
                self.edit_body(cx),
            ),
            Mode::Edit { id: None, .. } => (tr!("New snippet").into(), None, self.edit_body(cx)),
            Mode::Edit { .. } => (tr!("Edit snippet").into(), None, self.edit_body(cx)),
            Mode::Fill { snippet, to, .. } => {
                let target = match to {
                    Use::Insert(t) => Some((t.label.clone(), t.prod)),
                    Use::RunOn => None,
                };
                (snippet.name.clone(), target, self.fill_body(cx))
            }
        };
        // Beside "Remove" of a saved snippet every button is English until reviewed: one sheet, one language.
        let saved = matches!(&self.mode, Mode::Edit { id: Some(_), .. });
        let cancel = Workspace::button_kind(
            "snippet-cancel",
            "",
            if saved {
                tr!(button, ctx = "edit snippet", "Cancel")
            } else {
                tr!(ctx = "snippet sheet", "Cancel")
            },
            ButtonKind::Secondary,
        )
        .on_click(cx.listener(|_, _, _, cx| cx.emit(SheetEvent::Close)));
        let runs = self.runs(cx);
        self.promised = runs;
        let mut buttons = div().flex().items_center().gap_2();
        buttons = match &self.mode {
            Mode::Edit { id, removing, .. } => buttons
                .when(id.is_some(), |d| {
                    let label = if *removing {
                        tr!(button, ctx = "snippet sheet", "Really remove")
                    } else {
                        tr!(button, ctx = "snippet sheet", "Remove")
                    };
                    let kind = if *removing {
                        ButtonKind::Danger
                    } else {
                        ButtonKind::Secondary
                    };
                    d.child(
                        Workspace::button_kind("snippet-remove", "trash", label, kind)
                            .debug_selector(|| "snippet-remove".into())
                            .on_click(cx.listener(|this, _, _, cx| this.remove(cx))),
                    )
                })
                .when(
                    matches!(
                        &self.mode,
                        Mode::Edit {
                            runbook: Some(_),
                            ..
                        }
                    ),
                    |d| {
                        d.child(
                            Workspace::button_kind(
                                "runbook-copy",
                                "copy",
                                tr!(ctx = "runbook", "Copy all"),
                                ButtonKind::Secondary,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some((_, text)) = this.typed(cx) {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                                }
                            })),
                        )
                    },
                )
                .child(div().flex_1())
                .child(cancel)
                .child(
                    Workspace::button_kind(
                        "snippet-save",
                        "",
                        if saved {
                            tr!(button, ctx = "edit snippet", "Save")
                        } else {
                            tr!(ctx = "snippet sheet", "Save")
                        },
                        ButtonKind::Primary,
                    )
                    .debug_selector(|| "snippet-save".into())
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                ),
            Mode::Fill { to, .. } => {
                let label = match to {
                    _ if runs => tr!(safety, ctx = "snippet sheet", "Insert and press Enter"),
                    Use::Insert(_) => tr!(ctx = "snippet sheet", "Insert"),
                    Use::RunOn => tr!(ctx = "snippet sheet", "Choose hosts…"),
                };
                buttons.child(div().flex_1()).child(cancel).child(
                    Workspace::button_kind("snippet-use", "", label, ButtonKind::Primary)
                        .debug_selector(|| "snippet-use".into())
                        .on_click(cx.listener(|this, _, _, cx| this.use_it(cx))),
                )
            }
        };
        let says = match &self.mode {
            Mode::Edit { .. } => None,
            Mode::Fill { .. } if runs => Some(tr!(
                safety,
                "The button presses Enter: the command runs at once."
            )),
            Mode::Fill { .. } => Some(tr!(
                "Nothing runs yet: you press Enter in the terminal, or go through the preview of \u{201c}Run command on hosts\u{201d}."
            )),
        };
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
                    .id("snippet-sheet")
                    .debug_selector(|| "snippet-sheet".into())
                    .track_focus(&self.focus)
                    .role(gpui::Role::Dialog)
                    .aria_label(title.clone())
                    .capture_key_down(cx.listener(Self::on_key))
                    .capture_action(cx.listener(Self::on_paste))
                    .capture_action(cx.listener(Self::on_backspace))
                    .w(px(620.0))
                    .max_w(gpui::relative(0.92))
                    .max_h(gpui::relative(0.92))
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
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(color::TEXT))
                                    .child(title),
                            )
                            .when_some(target, |d, (label, prod)| {
                                d.child(
                                    div()
                                        .max_w(px(260.0))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(size::UI_SECONDARY))
                                        .text_color(c(color::TEXT_SECONDARY))
                                        .child(label),
                                )
                                .when(prod, |d| d.child(plate("PROD".into(), color::PROD, true)))
                            }),
                    )
                    .children(body)
                    .when_some(self.note.clone(), |d, note| {
                        d.child(
                            div()
                                .id("snippet-note")
                                .role(gpui::Role::Status)
                                .aria_label(note.clone())
                                .text_size(px(size::UI_SECONDARY))
                                .text_color(c(color::TEXT_SECONDARY))
                                .child(note),
                        )
                    })
                    .child(buttons)
                    .children(says.map(|t| {
                        div()
                            .text_size(px(size::CAPTION))
                            .text_color(c(color::TEXT_TERTIARY))
                            .child(t)
                    })),
            )
    }
}
