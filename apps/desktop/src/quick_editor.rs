//! The window for one quick command (`quick_bar`): name, description, type, what it does, colour and destination. It
//! only checks; the workspace writes the file.

use crate::assets::icon;
use crate::list_picker::{ListPicker, PickItem, PickerEvent};
use crate::text_input::{InputEvent, TextInput};
use crate::theme::{self, c, color, size};
use crate::workspace::{Workspace, focusable, quick_bar};
use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels, Render, SharedString,
    Stateful, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use myxterm_l10n::tr;
use myxterm_sessions::quick::{self, Colour, Command, To, Vars, What};

pub enum QuickEvent {
    Save(Box<Command>),
    Cancel,
}

/// The type of the command, in the order shown.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Type {
    Text,
    File,
    Menu,
    Program,
}

impl Type {
    const ALL: [Type; 4] = [Type::Text, Type::File, Type::Menu, Type::Program];

    fn name(self) -> &'static str {
        match self {
            Type::Text => tr!(ctx = "quick command type", "Send text"),
            Type::File => tr!(ctx = "quick command type", "Send text file"),
            Type::Menu => tr!(ctx = "quick command type", "MyXterm command"),
            Type::Program => tr!(ctx = "quick command type", "Start program"),
        }
    }

    fn sends(self) -> bool {
        matches!(self, Type::Text | Type::File)
    }
}

/// Where the keyboard can be, besides the fields.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stop {
    Type,
    Choose,
    Menu,
    Colour,
    To,
    Cancel,
    Save,
}

const STOPS: [Stop; 7] = [
    Stop::Type,
    Stop::Choose,
    Stop::Menu,
    Stop::Colour,
    Stop::To,
    Stop::Cancel,
    Stop::Save,
];

pub struct QuickEditor {
    is_new: bool,
    name: Entity<TextInput>,
    description: Entity<TextInput>,
    text: Entity<TextInput>,
    /// The text file, or the program.
    path: Entity<TextInput>,
    args: Entity<TextInput>,
    kind: Type,
    menu: Option<String>,
    menu_list: Option<(Entity<ListPicker>, Subscription)>,
    colour: Colour,
    to: To,
    error: Option<String>,
    /// What the user was told about: it looks like a password. Saved again, it is kept.
    warned: Option<What>,
    focus: FocusHandle,
    stops: [FocusHandle; STOPS.len()],
    _subs: Vec<Subscription>,
}

impl EventEmitter<QuickEvent> for QuickEditor {}

impl Focusable for QuickEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl QuickEditor {
    pub fn new(old: Option<Command>, window: &mut Window, cx: &mut Context<Self>) -> QuickEditor {
        let mut subs = Vec::new();
        let mut field = |hint: &str, value: &str, max: usize, cx: &mut Context<Self>| {
            let input = cx.new(|cx| TextInput::new(hint, value, cx).max_len(max));
            subs.push(cx.subscribe(&input, |this, _, _: &InputEvent, cx| {
                this.error = None;
                cx.notify();
            }));
            input
        };
        let is_new = old.is_none();
        let old = old.unwrap_or_else(|| Command {
            name: String::new(),
            description: String::new(),
            colour: Colour::Default,
            what: What::Text(String::new()),
            to: To::Current,
        });
        let lines;
        let (mut text, mut path, mut args, mut menu) = ("", "", "", None);
        let kind = match &old.what {
            What::Text(t) => {
                // One line here; real line ends can only come from the file.
                lines = quick::on_one_line(t);
                text = &lines;
                Type::Text
            }
            What::File(p) => {
                path = p;
                Type::File
            }
            What::Menu(id) => {
                menu = Some(id.clone());
                Type::Menu
            }
            What::Program { path: p, args: a } => {
                (path, args) = (p, a);
                Type::Program
            }
        };
        let optional = tr!(ctx = "quick command field", "optional");
        let name = field("", &old.name, quick::MAX_NAME * 4, cx);
        let description = field(optional, &old.description, quick::MAX_DESCRIPTION * 4, cx);
        let text = field(
            tr!("e.g. sudo apt update\\n"),
            text,
            4 * quick::MAX_TEXT,
            cx,
        );
        // Too much is said at Save, not cut without a word.
        text.update(cx, |t, _| t.set_escaped_paste());
        let path = field(tr!("full path"), path, quick::MAX_TEXT, cx);
        let args = field(optional, args, quick::MAX_TEXT, cx);
        window.focus(&name.focus_handle(cx), cx);
        QuickEditor {
            is_new,
            name,
            description,
            text,
            path,
            args,
            kind,
            menu,
            menu_list: None,
            colour: old.colour,
            to: old.to,
            error: None,
            warned: None,
            focus: cx.focus_handle(),
            stops: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            _subs: subs,
        }
    }

    /// The command couldn't be saved.
    pub fn fail(&mut self, why: String, cx: &mut Context<Self>) {
        self.error = Some(why);
        cx.notify();
    }

    fn stop(&self, s: Stop) -> &FocusHandle {
        // Every stop is in the list.
        &self.stops[STOPS.iter().position(|x| *x == s).unwrap_or(0)]
    }

    /// The way of the Tab key, top to bottom.
    fn order(&self, cx: &App) -> Vec<FocusHandle> {
        let field = |f: &Entity<TextInput>| f.focus_handle(cx);
        let stop = |s| self.stop(s).clone();
        let mut v = vec![
            field(&self.name),
            field(&self.description),
            stop(Stop::Type),
        ];
        match self.kind {
            Type::Text => v.push(field(&self.text)),
            Type::File => v.extend([field(&self.path), stop(Stop::Choose)]),
            Type::Menu => v.push(stop(Stop::Menu)),
            Type::Program => v.extend([field(&self.path), stop(Stop::Choose), field(&self.args)]),
        }
        v.push(stop(Stop::Colour));
        if self.kind.sends() {
            v.push(stop(Stop::To));
        }
        v.extend([stop(Stop::Cancel), stop(Stop::Save)]);
        v
    }

    fn step(&self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let order = self.order(cx);
        let n = order.len();
        let next = match order.iter().position(|h| h.is_focused(window)) {
            Some(i) if back => (i + n - 1) % n,
            Some(i) => (i + 1) % n,
            None => 0,
        };
        window.focus(&order[next], cx);
    }

    fn command(&self, cx: &App) -> Result<Command, String> {
        let text = |f: &Entity<TextInput>| f.read(cx).text();
        let trimmed = |f| text(f).trim().to_string();
        let what = match self.kind {
            // As typed: a space at the start keeps a line out of many shells' history.
            Type::Text => What::Text(text(&self.text)),
            Type::File => What::File(trimmed(&self.path)),
            Type::Menu => What::Menu(self.menu.clone().unwrap_or_default()),
            Type::Program => What::Program {
                path: trimmed(&self.path),
                args: trimmed(&self.args),
            },
        };
        let command = Command {
            name: trimmed(&self.name),
            description: trimmed(&self.description),
            colour: self.colour,
            what,
            to: if self.kind.sends() {
                self.to
            } else {
                To::Current
            },
        };
        command.check().map_err(|p| quick_bar::problem_text(&p))?;
        if let What::Program { args, .. } = &command.what {
            quick_bar::parameters(args)?;
        }
        Ok(command)
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        match self.command(cx) {
            Ok(command)
                if quick_bar::looks_secret(&command.what)
                    && self.warned.as_ref() != Some(&command.what) =>
            {
                self.warned = Some(command.what);
                let why = tr!(
                    safety,
                    "This looks like a password or a token. Quick commands are kept in a plain text file, which is in the backups, too. Leave it out and type it when it is asked for, or save again to keep it as it is."
                );
                self.fail(why.into(), cx)
            }
            Ok(command) => cx.emit(QuickEvent::Save(Box::new(command))),
            Err(why) => self.fail(why, cx),
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let on = |s: Stop| self.stop(s).is_focused(window);
        let turn =
            |n: usize, at: usize, back: bool| if back { (at + n - 1) % n } else { (at + 1) % n };
        match ev.keystroke.key.as_str() {
            "escape" => cx.emit(QuickEvent::Cancel),
            "tab" => self.step(ev.keystroke.modifiers.shift, window, cx),
            // Enter on a button is that button's.
            "enter" if on(Stop::Choose) || on(Stop::Menu) || on(Stop::Cancel) => return,
            "enter" if ev.is_held => {}
            "enter" => self.save(cx),
            "down" if on(Stop::Menu) => self.open_menu_list(window, cx),
            key @ ("left" | "right" | "up" | "down") => {
                let back = matches!(key, "left" | "up");
                if on(Stop::Type) {
                    let at = Type::ALL.iter().position(|t| *t == self.kind);
                    self.kind = Type::ALL[turn(Type::ALL.len(), at.unwrap_or(0), back)];
                } else if on(Stop::Colour) {
                    let at = Colour::ALL.iter().position(|c| *c == self.colour);
                    self.colour = Colour::ALL[turn(Colour::ALL.len(), at.unwrap_or(0), back)];
                } else if on(Stop::To) {
                    let at = To::ALL.iter().position(|t| *t == self.to);
                    self.to = To::ALL[turn(To::ALL.len(), at.unwrap_or(0), back)];
                } else {
                    return;
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn choose_file(&mut self, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(files))) = chosen.await else {
                return;
            };
            let Some(file) = files.first().map(|f| f.to_string_lossy().into_owned()) else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.path.update(cx, |p, cx| p.set_text(&file, cx));
            });
        })
        .detach();
    }

    fn open_menu_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = crate::palette::commands().into_iter().map(|c| PickItem {
            id: c.id.into(),
            label: c.label.into(),
            detail: Some(crate::palette::menu_title(c.section).into()),
            swatch: None,
            font: None,
            icon: None,
            words: None,
        });
        let now = self.menu.clone().unwrap_or_default();
        let list = cx.new(|cx| {
            let name = tr!(ctx = "list name", "Command");
            ListPicker::new(name, items.collect(), now.into(), true, cx)
        });
        let sub = cx.subscribe_in(&list, window, |this, _, ev: &PickerEvent, window, cx| {
            if let PickerEvent::Picked(id) = ev {
                this.menu = Some(id.to_string());
                this.error = None;
            }
            this.menu_list = None;
            window.focus(this.stop(Stop::Menu), cx);
            cx.notify();
        });
        window.focus(&list.focus_handle(cx), cx);
        self.menu_list = Some((list, sub));
        cx.notify();
    }

    /// One of a row of choices.
    fn chip(
        &self,
        id: impl Into<gpui::ElementId>,
        label: impl IntoElement,
        on: bool,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .h(px(26.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .rounded(px(size::R_MD))
            .border_1()
            .border_color(c(if on { color::ACCENT } else { color::BORDER }))
            .when(on, |d| d.bg(c(color::SELECTED)))
            .cursor_pointer()
            .hover(|s| s.border_color(c(color::ACCENT)))
            .child(label)
    }

    /// The choices of one row share one Tab stop; the arrow keys go through them.
    fn choices(&self, stop: Stop) -> Div {
        div()
            .track_focus(self.stop(stop))
            .flex()
            .flex_wrap()
            .gap_1()
            .rounded(px(size::R_MD))
            .focus_visible(|s| s.shadow(theme::focus_ring_inside()))
    }

    fn row(label: &'static str, content: impl IntoElement) -> Div {
        div()
            .flex()
            .gap_3()
            .child(
                div()
                    .w(px(96.0))
                    .flex_none()
                    .pt(px(5.0))
                    .text_color(c(color::TEXT_SECONDARY))
                    .child(label),
            )
            .child(div().flex_1().min_w_0().child(content))
    }

    fn note(text: impl Into<SharedString>) -> Div {
        div()
            .text_size(px(size::UI_SECONDARY))
            .text_color(c(color::TEXT_TERTIARY))
            .child(text.into())
    }

    /// What a text command types, one line per Enter.
    fn preview(&self, cx: &App) -> Option<Div> {
        const LINES: usize = 6;
        let text = quick::typed(&self.text.read(cx).text(), &Vars::default());
        if text.is_empty() {
            return None;
        }
        let ends = text.ends_with('\r');
        let all: Vec<&str> = text.trim_end_matches('\r').split('\r').collect();
        let shown = all.iter().take(LINES).enumerate().map(|(i, line)| {
            let line: String = line.chars().take(200).collect();
            let line = line.replace(|c: char| c.is_control(), "\u{b7}");
            let enter = i + 1 < all.len() || ends;
            div()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(format!("{line}{}", if enter { " \u{21a9}" } else { "" }))
        });
        Some(
            div()
                .p_2()
                .rounded(px(size::R_MD))
                .bg(c(color::TERMINAL))
                .font_family(theme::MONO_FONT)
                .text_size(px(size::UI_SECONDARY))
                .children(shown)
                .when(all.len() > LINES, |d| d.child("\u{2026}")),
        )
    }

    fn content(&self, cx: &mut Context<Self>) -> Vec<Div> {
        let choose = |cx: &mut Context<Self>| {
            Workspace::button("quick-choose", "", tr!("Choose\u{2026}"), false)
                .track_focus(self.stop(Stop::Choose))
                .on_click(cx.listener(|this, _, _, cx| this.choose_file(cx)))
        };
        let path = |cx: &mut Context<Self>| {
            div()
                .flex()
                .gap_2()
                .child(div().flex_1().min_w_0().child(self.path.clone()))
                .child(choose(cx))
        };
        match self.kind {
            Type::Text => vec![Self::row(
                tr!(ctx = "quick command field", "Text"),
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(self.text.clone())
                    .children(self.preview(cx))
                    .child(Self::note(tr!(
                        "\\n presses Enter, \\t is Tab, \\\\ a backslash. $HOSTNAME and $USERNAME are the session's; \\$ is a plain $."
                    )))
                    .child(Self::note(tr!(
                        "Quick commands are stored as plain text: no passwords here."
                    ))),
            )],
            Type::File => vec![Self::row(
                tr!(ctx = "quick command field", "File"),
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(path(cx))
                    .child(Self::note(tr!(
                        "Read each time the button is pressed. A shell takes it like a paste: press Enter to run it."
                    ))),
            )],
            Type::Menu => {
                let known = crate::palette::commands();
                let label = match &self.menu {
                    None => tr!("Choose a command").to_string(),
                    Some(id) => known
                        .iter()
                        .find(|c| c.id == *id)
                        .map_or_else(|| id.clone(), |c| c.label.to_string()),
                };
                let button = focusable(div().id("quick-menu"))
                    .debug_selector(|| "quick-menu".into())
                    .track_focus(self.stop(Stop::Menu))
                    .h(px(28.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .rounded(px(size::R_MD))
                    .bg(c(color::RAISED))
                    .border_1()
                    .border_color(c(color::CONTROL_BORDER))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| this.open_menu_list(window, cx)))
                    .child(label)
                    .child(icon("chevron-down", 14.0, color::TEXT_SECONDARY));
                let list = self.menu_list.as_ref().map(|(list, _)| {
                    let list = div().pt(px(4.0)).child(list.clone());
                    let below = gpui::anchored().snap_to_window_with_margin(px(8.0)).child(list);
                    let place = div().absolute().top_full().left_0();
                    place.child(gpui::deferred(below).with_priority(3))
                });
                let content = div().relative().child(button).children(list);
                vec![Self::row(tr!(ctx = "quick command field", "Command"), content)]
            }
            Type::Program => vec![
                Self::row(tr!(ctx = "quick command field", "Program"), path(cx)),
                Self::row(
                    tr!(ctx = "quick command field", "Parameters"),
                    self.args.clone(),
                ),
            ],
        }
    }
}

/// A window in the middle, over a veil.
pub fn behind(card: impl IntoElement) -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme::scrim())
        .occlude()
        .child(card)
}

pub fn card(title: &'static str, width: Pixels) -> Stateful<Div> {
    div()
        .id("quick-card")
        .role(gpui::Role::Dialog)
        .aria_label(title)
        .w(width)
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
        .text_size(px(size::UI_TEXT))
        .text_color(c(color::TEXT))
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
}

impl Render for QuickEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match self.is_new {
            true => tr!("New quick command"),
            false => tr!("Edit quick command"),
        };
        let types = Type::ALL.into_iter().map(|t| {
            self.chip(("quick-type", t as usize), t.name(), self.kind == t)
                .debug_selector(move || format!("quick-type-{}", t as usize))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.kind = t;
                    this.error = None;
                    cx.notify();
                }))
        });
        let types = self.choices(Stop::Type).children(types);
        let glyph = match self.kind {
            Type::Text => What::Text(String::new()),
            Type::File => What::File(String::new()),
            Type::Menu => What::Menu(String::new()),
            Type::Program => What::Program {
                path: String::new(),
                args: String::new(),
            },
        };
        let colours = Colour::ALL.into_iter().map(|col| {
            let picture = quick_bar::command_glyph(&glyph, 16.0, col);
            self.chip(("quick-colour", col as usize), picture, self.colour == col)
                .debug_selector(move || format!("quick-colour-{}", col as usize))
                .px(px(5.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.colour = col;
                    cx.notify();
                }))
        });
        let colours = self.choices(Stop::Colour).children(colours);
        let to = To::ALL.into_iter().map(|t| {
            self.chip(
                ("quick-to", t as usize),
                quick_bar::to_name(t),
                self.to == t,
            )
            .debug_selector(move || format!("quick-to-{}", t as usize))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.to = t;
                cx.notify();
            }))
        });
        let to = self.choices(Stop::To).children(to);
        let buttons = div()
            .flex()
            .justify_end()
            .gap_2()
            .child(
                Workspace::button(
                    "quick-cancel",
                    "",
                    tr!(ctx = "quick command", "Cancel"),
                    false,
                )
                .track_focus(self.stop(Stop::Cancel))
                .on_click(cx.listener(|_, _, _, cx| cx.emit(QuickEvent::Cancel))),
            )
            .child(
                Workspace::button("quick-save", "", tr!(ctx = "quick command", "Save"), true)
                    .track_focus(self.stop(Stop::Save))
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            );
        let card = card(title, px(620.0))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            // Tab on a button arrives as the window's own action.
            .on_action(
                cx.listener(|this, _: &crate::FocusNextControl, window, cx| {
                    this.step(false, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::FocusPrevControl, window, cx| {
                    this.step(true, window, cx)
                }),
            )
            .child(Self::row(
                tr!(ctx = "quick command field", "Name"),
                self.name.clone(),
            ))
            .child(Self::row(
                tr!(ctx = "quick command field", "Description"),
                self.description.clone(),
            ))
            .child(Self::row(tr!(ctx = "quick command field", "Type"), types))
            .children(self.content(cx))
            .child(Self::row(
                tr!(ctx = "quick command field", "Colour"),
                colours,
            ))
            .when(self.kind.sends(), |d| {
                d.child(Self::row(tr!(ctx = "quick command field", "Send to"), to))
            })
            .when_some(self.error.clone(), |d, why| {
                d.child(div().text_color(c(color::ERROR)).child(why))
            })
            .child(buttons);
        behind(card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// A text with a password in it is saved at the second press, and one that was changed since is told again.
    #[gpui::test]
    fn a_password_in_a_quick_command_is_said_before_it_is_saved(cx: &mut TestAppContext) {
        let (ed, cx) = cx.add_window_view(|window, cx| QuickEditor::new(None, window, cx));
        let saved = Rc::new(RefCell::new(Vec::new()));
        let to = saved.clone();
        let _sub = cx.update(|_, cx| {
            cx.subscribe(&ed, move |_, ev: &QuickEvent, _| {
                if let QuickEvent::Save(c) = ev {
                    to.borrow_mut().push(c.what.clone());
                }
            })
        });
        let press = |text: &str, cx: &mut gpui::VisualTestContext| {
            ed.update(cx, |ed, cx| {
                ed.name.update(cx, |t, cx| t.set_text("one", cx));
                if ed.text.read(cx).text() != text {
                    ed.text.update(cx, |t, cx| t.set_text(text, cx));
                }
            });
            cx.run_until_parked();
            ed.update(cx, |ed, cx| ed.save(cx));
            cx.run_until_parked();
            let told = ed.read_with(cx, |ed, _| ed.error.clone().unwrap_or_default());
            (saved.borrow().len(), told.contains("looks like a password"))
        };
        assert_eq!(press("uptime", cx), (1, false));
        assert_eq!(press("mysql -phunter2", cx), (1, true));
        assert_eq!(press("mysql -phunter3", cx), (1, true), "another one");
        assert_eq!(press("mysql -phunter3", cx).0, 2, "kept as it is");
    }
}
