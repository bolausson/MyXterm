//! The details of the highlighted session (SESS-128), a page of the panel under the session list (`sidebar_history`):
//! name, host, user, protocol, port and description. A click on a value edits it in place; the field is the one of a
//! rename in the list (Enter saves, Escape cancels, leaving it saves a valid value). View > Session details shows it.
//!
//! The checks are the session window's. What it would ask about (where a PROD session goes) is not saved here: the
//! session window opens with the new value filled in, and saves when the user presses Save there. So the rules exist
//! only once, and nothing is saved that wasn't seen.

use super::sidebar_tree::EditTarget;
use super::*;
use crate::session_editor::{Detail, SessionEditor};
use crate::session_tree::Key;
use myxterm_l10n::{tr, trn};
use myxterm_sessions::ftp::FtpMode;
use myxterm_sessions::s3::S3Service;
use myxterm_sessions::{Op, Origin};

const ROW: f32 = 24.0;
const LABEL_W: f32 = 88.0;

/// One line: what it is, its value, a value that applies because none is set, and what can be edited.
struct Line {
    label: &'static str,
    value: String,
    usual: Option<String>,
    edits: Option<Detail>,
}

/// What the pane shows.
enum Shown {
    Nothing,
    Many(usize),
    Folder(Vec<String>, u32),
    /// The local shell every list starts with.
    Shell,
    Session(Box<Entry>),
}

fn usual_port(e: &Entry) -> Option<u16> {
    match e.kind {
        Kind::Ssh | Kind::Mosh => Some(22),
        Kind::Telnet => Some(myxterm_sessions::TELNET_PORT),
        Kind::Rdp => Some(myxterm_sessions::RDP_PORT),
        Kind::Vnc => Some(myxterm_sessions::VNC_PORT),
        Kind::Ftp => Some(myxterm_sessions::ftp::DEFAULT_PORT),
        Kind::S3 => match e.s3.service {
            S3Service::Custom => Some(e.s3.security.default_port()),
            // Amazon's is no setting.
            S3Service::Aws => None,
        },
        Kind::Serial | Kind::Local | Kind::Web => None,
    }
}

/// The lines of a session, always the same six, so the pane keeps its height. `edits`: it is a saved one.
fn lines(e: &Entry, edits: bool) -> [Line; 6] {
    let line = |label, value: &str, detail: Option<Detail>| Line {
        label,
        value: value.to_string(),
        usual: None,
        edits: detail.filter(|_| edits),
    };
    let host = tr!(ctx = "session details", "Host");
    let (place, at, place_edits) = match e.kind {
        Kind::Ssh | Kind::Mosh | Kind::Telnet | Kind::Rdp | Kind::Vnc | Kind::Ftp => {
            (host, e.host.clone(), Some(Detail::Host))
        }
        Kind::S3 if e.s3.service == S3Service::Custom => (host, e.host.clone(), Some(Detail::Host)),
        // Amazon's address is the region: a choice of the session window.
        Kind::S3 => (tr!(ctx = "session details", "Address"), e.label(), None),
        Kind::Web => (
            tr!(ctx = "session details", "Address"),
            e.web.url.clone(),
            Some(Detail::Host),
        ),
        Kind::Serial => (
            tr!(ctx = "session details", "Serial port"),
            e.serial.port.clone(),
            None,
        ),
        Kind::Local => (tr!(ctx = "session details", "Shell"), e.label(), None),
    };
    let has_user = match e.kind {
        // With S3 it is the access key ID.
        Kind::Ssh | Kind::Mosh | Kind::Rdp | Kind::Web | Kind::S3 => true,
        // The public login has a name of its own.
        Kind::Ftp => !e.ftp.anonymous,
        Kind::Telnet | Kind::Vnc | Kind::Serial | Kind::Local => false,
    };
    let protocol = match (e.kind, e.ftp.mode) {
        (Kind::Ftp, FtpMode::ExplicitTls) => "FTPS", // l10n: not-ui protocol name
        _ => e.kind.name(),
    };
    let usual = usual_port(e);
    let port = e.port.filter(|_| usual.is_some());
    let port_text = port.map(|p| p.to_string()).unwrap_or_default();
    [
        line(
            tr!(ctx = "session details", "Name"),
            &e.name,
            Some(Detail::Name),
        ),
        line(place, &at, place_edits),
        line(
            tr!(ctx = "session details", "User name"),
            e.user.as_deref().filter(|_| has_user).unwrap_or_default(),
            has_user.then_some(Detail::User),
        ),
        line(tr!(ctx = "session details", "Protocol"), protocol, None),
        Line {
            usual: usual.filter(|_| port.is_none()).map(|p| p.to_string()),
            ..line(
                tr!(ctx = "session details", "Port"),
                &port_text,
                usual.map(|_| Detail::Port),
            )
        },
        line(
            tr!(ctx = "session details", "Description"),
            e.notes.as_deref().unwrap_or_default(),
            Some(Detail::Notes),
        ),
    ]
}

impl Workspace {
    fn details_shown(&self) -> Shown {
        if self.tree.sel.len() > 1 {
            return Shown::Many(self.tree.sel.len());
        }
        let keys = self.selected_keys();
        let key = match &keys[..] {
            [] => return Shown::Nothing,
            [one, ..] => one,
        };
        match key {
            Key::Local => Shown::Shell,
            Key::Folder(path) => {
                let n = self.tree.index.folder(path).map_or(0, |f| f.total);
                Shown::Folder(path.clone(), n)
            }
            Key::Session(id) | Key::Favorite(id) | Key::LocalSaved(id) | Key::SshConfig(id) => {
                match self.entry_by_id(id) {
                    Some(e) => Shown::Session(Box::new(e.clone())),
                    None => Shown::Nothing,
                }
            }
        }
    }

    /// The page of the panel.
    pub(super) fn details_body(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let note = |text: String| {
            div()
                .px(px(4.0))
                .py(px(6.0))
                .text_color(c(color::TEXT_TERTIARY))
                .child(text)
                .into_any_element()
        };
        let quiet = |label, value: String| Line {
            label,
            value,
            usual: None,
            edits: None,
        };
        let content = match self.details_shown() {
            Shown::Nothing => vec![note(
                tr!("Select a session to see its details here.").into(),
            )],
            Shown::Many(n) => vec![note(trn!(
                n = n,
                one = "{n} item selected",
                other = "{n} items selected"
            ))],
            Shown::Shell => vec![
                self.detail_line(
                    0,
                    None,
                    quiet(tr!(ctx = "session details", "Name"), shell_name()),
                    cx,
                ),
                self.detail_line(
                    1,
                    None,
                    quiet(
                        tr!(ctx = "session details", "Protocol"),
                        Kind::Local.name().into(),
                    ),
                    cx,
                ),
            ],
            Shown::Folder(path, n) => vec![
                self.detail_line(
                    0,
                    None,
                    quiet(tr!(ctx = "session details", "Folder"), path.join(" / ")),
                    cx,
                ),
                self.detail_line(
                    1,
                    None,
                    quiet(tr!(ctx = "session details", "Sessions"), n.to_string()),
                    cx,
                ),
            ],
            Shown::Session(e) => {
                let saved = e.origin == Origin::Saved;
                let lines = lines(&e, saved).into_iter().enumerate();
                lines
                    .map(|(i, line)| self.detail_line(i, saved.then_some(&*e.id), line, cx))
                    .collect()
            }
        };
        div()
            .id("session-details")
            .debug_selector(|| "session-details".into())
            .on_key_down(cx.listener(Self::detail_key))
            .flex_1()
            .min_h_0()
            .w_full()
            // A low panel: the lines that don't fit are reached with the wheel.
            .overflow_y_scroll()
            .text_size(px(size::UI_SECONDARY))
            .children(content)
            .into_any_element()
    }

    fn detail_line(
        &self,
        i: usize,
        id: Option<&str>,
        line: Line,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let target = id
            .zip(line.edits)
            .map(|(id, d)| EditTarget::Detail(id.to_string(), d));
        let editing =
            target.is_some() && self.tree.edit.as_ref().map(|e| &e.target) == target.as_ref();
        let (text, col) = match line.usual {
            Some(usual) => (usual, color::TEXT_TERTIARY),
            None => (line.value.clone(), color::TEXT),
        };
        let value = div()
            .id(("detail", i))
            .debug_selector(move || format!("detail-{i}"))
            .flex_1()
            .min_w_0()
            .h(px(ROW - 2.0))
            .px_1()
            .flex()
            .items_center()
            .rounded(px(size::R_SM))
            .when(!text.is_empty(), |d| {
                let mut start: String = text.chars().take(80).collect();
                if start.len() < text.len() {
                    start.push('\u{2026}');
                }
                d.tooltip(crate::files_panel::tip(start, &[]))
            })
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(c(col))
                    .child(text),
            );
        let value =
            match target {
                Some(target) if !editing => focusable_flat(value)
                    .cursor_text()
                    .hover(|s| s.bg(c(color::HOVER)))
                    .on_click(cx.listener(move |ws, _, window, cx| {
                        ws.edit_detail(target.clone(), window, cx)
                    })),
                _ => value,
            };
        // The way to everything else, on the first line.
        let more = id.filter(|_| i == 0).map(|id| {
            let id = id.to_string();
            focusable_flat(div().id("detail-more"))
                .debug_selector(|| "detail-more".into())
                .flex_none()
                .size(px(ROW - 4.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(size::R_SM))
                .cursor_pointer()
                .hover(|s| s.bg(c(color::HOVER)))
                .tooltip(crate::files_panel::tip(
                    tr!(ctx = "session details", "Edit session"),
                    &[],
                ))
                .on_click(cx.listener(move |ws, _, window, cx| {
                    ws.open_editor(Some(id.clone()), Vec::new(), window, cx)
                }))
                .child("\u{2026}")
        });
        // The field is narrow: why a value is wrong stands above it, in full.
        let why = self.tree.edit.as_ref().filter(|_| editing);
        let why = why.and_then(|e| e.error.clone()).map(|why| {
            let card = div()
                .debug_selector(|| "detail-error".into())
                .mb(px(4.0))
                .max_w(px(280.0))
                .px_2()
                .py_1()
                .rounded(px(size::R_SM))
                .bg(c(color::RAISED))
                .border_1()
                .border_color(c(color::ERROR))
                .shadow(theme::elevation(2))
                .text_size(px(size::UI_SECONDARY))
                .text_color(c(color::ERROR))
                .child(why);
            let above = gpui::anchored()
                .anchor(gpui::Anchor::BottomLeft)
                .snap_to_window_with_margin(px(8.0))
                .child(card);
            let place = div().absolute().top_0().left(px(4.0));
            place.child(gpui::deferred(above).with_priority(1))
        });
        div()
            .relative()
            .h(px(ROW))
            .pl(px(4.0))
            .pr(px(4.0))
            .flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .w(px(LABEL_W))
                    .flex_none()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(c(color::TEXT_SECONDARY))
                    .child(line.label),
            )
            .children(if editing { self.edit_field() } else { None })
            .when(!editing, |d| d.child(value))
            .children(more)
            .children(why)
            .into_any_element()
    }

    /// Opens the field on a value. A value that is still being edited is saved first, as if the field was left.
    fn edit_detail(&mut self, target: EditTarget, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(why) = self.tree_lock_reason() {
            self.banner = Some(tr!("Can't change the session: {why}.", why = why));
            cx.notify();
            return;
        }
        self.commit_edit(true, window, cx);
        // What it is now: that can have changed it.
        let EditTarget::Detail(id, detail) = &target else {
            return;
        };
        let lines = self.entry_by_id(id).map(|e| lines(e, true));
        let line = lines.and_then(|l| l.into_iter().find(|l| l.edits == Some(*detail)));
        if let Some(now) = line.map(|l| l.value) {
            self.begin_edit(target, &now, window, cx);
        }
    }

    fn detail_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(EditTarget::Detail(id, detail)) =
            self.tree.edit.as_ref().map(|e| e.target.clone())
        else {
            return;
        };
        match ev.keystroke.key.as_str() {
            "enter" => self.commit_edit(false, window, cx),
            "escape" => self.end_edit(false, window, cx),
            // Saves, and goes on to the next value (Shift: the one before).
            "tab" => {
                let back = ev.keystroke.modifiers.shift;
                self.commit_edit(false, window, cx);
                if let Some(ed) = &self.editor {
                    ed.update(cx, |ed, cx| ed.next_field(back, window, cx));
                } else if self.tree.edit.is_none()
                    && let Some(e) = self.entry_by_id(&id)
                {
                    let mut can: Vec<Detail> =
                        lines(e, true).into_iter().filter_map(|l| l.edits).collect();
                    if back {
                        can.reverse();
                    }
                    if let Some(next) = can.iter().skip_while(|d| **d != detail).nth(1) {
                        self.edit_detail(EditTarget::Detail(id, *next), window, cx);
                    }
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The new value of a detail, checked as in the session window. `Ok`: it is saved, or the session window has it
    /// and the keyboard. `left`: the field was only left; no window comes up for that.
    pub(super) fn commit_detail(
        &mut self,
        id: &str,
        detail: Detail,
        text: &str,
        left: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(old) = self.store.as_ref().and_then(|s| s.get(id)).cloned() else {
            return Ok(());
        };
        let now = lines(&old, true)
            .into_iter()
            .find(|l| l.edits == Some(detail));
        // Unchanged; and a session always has a name.
        if now.is_none_or(|l| l.value == text) || (detail == Detail::Name && text.is_empty()) {
            return Ok(());
        }
        let new = SessionEditor::with_detail(&old, detail, text, window, cx)?;
        // A saved login is for the user it was saved for: the window asks what becomes of it.
        let other_user = old.credential.is_some() && new.user != old.user;
        if other_user || !crate::session_editor::risky_changes(&old, &new, false).is_empty() {
            if let Some(why) = self.tree_lock_reason() {
                return Err(why.into());
            }
            if left {
                return Err(
                    tr!("press Enter in the field, then Save in the session window").into(),
                );
            }
            self.tree.edit = None;
            self.open_editor(Some(id.to_string()), Vec::new(), window, cx);
            if let Some(ed) = &self.editor {
                self.editor_from_details = true;
                ed.update(cx, |ed, cx| ed.fill_in(detail, text, window, cx));
            }
            return Ok(());
        }
        let done = tr!("Changed the details of {name}.", name = new.name);
        self.tree_apply(Op::Edit(Box::new(new)), done, cx)
            // As in the session window: open tabs follow what was typed here.
            .map(|_| self.sync_unbind(id))
    }

    pub(super) fn toggle_session_details(&mut self, cx: &mut Context<Self>) {
        self.toggle_side_panel(sidebar_history::Side::Details, cx);
        let on = self.side_shown(sidebar_history::Side::Details);
        // The list got lower: the highlighted row stays in sight.
        if on && let Some(i) = self.cursor_row() {
            let nearest = gpui::ScrollStrategy::Nearest;
            self.tree.scroll.scroll_to_item(i, nearest);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::super::hosts_ui_tests::{in_profile, open};
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    type Ws<'a> = &'a Entity<Workspace>;

    fn on_disk(name: &str) -> Entry {
        let data = myxterm_sessions::data_dir().expect("data dir");
        let store = Store::load(data.join("sessions.toml")).expect("reload");
        let e = store.entries().iter().find(|e| e.name == name);
        e.unwrap_or_else(|| panic!("no session {name}")).clone()
    }

    /// Changes the saved session `name` as the session window does, and highlights it.
    fn with(ws: Ws, name: &str, cx: &mut VisualTestContext, change: impl FnOnce(&mut Entry)) {
        let mut e = on_disk(name);
        change(&mut e);
        ws.update(cx, |ws, cx| {
            let id = e.id.clone();
            let store = ws.store.as_mut().expect("store");
            assert!(store.update(e).expect("saved"));
            ws.refresh_tree();
            ws.tree.sel.clear();
            ws.set_cursor(Some(Key::Session(id)));
            cx.notify();
        });
        cx.run_until_parked();
    }

    fn click(what: &'static str, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(what).unwrap_or_else(|| panic!("{what}"));
        cx.simulate_click(at.center(), Modifiers::none());
        cx.run_until_parked();
    }

    /// Clicks line `i`, types over its value and presses `keys`.
    fn put(what: &'static str, text: &str, keys: &str, cx: &mut VisualTestContext) {
        click(what, cx);
        cx.simulate_input(text);
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
    }

    fn editing(ws: Ws, cx: &mut VisualTestContext) -> Option<Detail> {
        ws.read_with(cx, |ws, _| match ws.tree.edit.as_ref()?.target {
            EditTarget::Detail(_, d) => Some(d),
            _ => None,
        })
    }

    #[test]
    fn details_are_shown_and_edited_below_the_list() {
        in_profile("workspace::session_details::tests::edited_child");
    }

    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by details_are_shown_and_edited_below_the_list"]
    fn edited_child(cx: &mut TestAppContext) {
        let (ws, cx) = open(cx, 3);
        cx.update(|_, cx| crate::text_input::bind_keys(cx));
        // Off at first; turned on, it is seen and remembered, also when the sidebar was hidden.
        assert!(cx.debug_bounds("session-details").is_none());
        cx.dispatch_action(ToggleSidebar);
        cx.dispatch_action(ToggleSessionDetails);
        cx.run_until_parked();
        assert!(cx.debug_bounds("session-details").is_some());
        let saved = crate::app_settings::load().0;
        assert!(
            saved.history_panel && saved.side_panel == "details",
            "saved"
        );

        let name = "imported-000";
        with(&ws, name, cx, |e| {
            e.kind = Kind::Ssh;
            e.environment = None;
            e.credential = None;
        });
        // Enter saves one value: one change, one undo, nothing else differs.
        let before = on_disk(name);
        put("detail-1", "192.0.2.99", "enter", cx);
        assert_eq!(editing(&ws, cx), None);
        let want = Entry {
            host: "192.0.2.99".into(),
            ..before.clone()
        };
        assert_eq!(on_disk(name), want);
        let tree = ws.read_with(cx, |ws, _| ws.tree.focus.clone());
        assert!(cx.update(|window, _| tree.is_focused(window)));
        ws.update(cx, |ws, cx| ws.tree_undo(None, cx));
        assert_eq!(on_disk(name), before);
        // Escape changes nothing; neither does an empty name.
        put("detail-2", "someone", "escape", cx);
        put("detail-0", "", "backspace enter", cx);
        assert_eq!(editing(&ws, cx), None);
        assert_eq!(on_disk(name), before);
        // A wrong value stays open with the reason. Leaving it drops it.
        put("detail-4", "99999", "enter", cx);
        assert_eq!(editing(&ws, cx), Some(Detail::Port));
        assert!(ws.read_with(cx, |ws, _| ws.tree.edit.as_ref().unwrap().error.is_some()));
        let (why, pane) = ("detail-error", "session-details");
        let (why, pane) = (cx.debug_bounds(why), cx.debug_bounds(pane));
        let (why, pane) = (why.expect("the reason"), pane.expect("pane"));
        assert!(
            why.bottom() > pane.top() && why.right() <= px(320.0),
            "{why:?}"
        );
        click("detail-5", cx);
        assert_eq!(editing(&ws, cx), Some(Detail::Notes));
        assert_eq!(on_disk(name), before);
        // A click on another value saves the first one; Tab saves and goes on, and Shift+Tab goes back.
        cx.simulate_input("rack 4");
        click("detail-2", cx);
        assert_eq!(on_disk(name).notes.as_deref(), Some("rack 4"));
        cx.simulate_input("ops");
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        assert_eq!(on_disk(name).user.as_deref(), Some("ops"));
        assert_eq!(editing(&ws, cx), Some(Detail::Port));
        cx.simulate_input("2222");
        cx.simulate_keystrokes("shift-tab");
        cx.run_until_parked();
        assert_eq!(on_disk(name).port, Some(2222));
        assert_eq!(editing(&ws, cx), Some(Detail::User));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        // An emptied value is cleared.
        put("detail-4", "", "backspace enter", cx);
        assert_eq!(on_disk(name).port, None);
        // Protocol isn't edited here.
        click("detail-3", cx);
        assert_eq!(editing(&ws, cx), None);
        // A locked list says so and changes nothing.
        ws.update(cx, |ws, _| (ws.tree.locked, ws.banner) = (true, None));
        click("detail-1", cx);
        assert_eq!(editing(&ws, cx), None);
        assert!(ws.read_with(cx, |ws, _| ws.banner.is_some()));
        ws.update(cx, |ws, _| ws.tree.locked = false);
        // The button opens the session window.
        click("detail-more", cx);
        assert!(ws.read_with(cx, |ws, _| ws.editor.is_some()));
    }

    #[test]
    fn what_the_session_window_asks_is_asked_there() {
        in_profile("workspace::session_details::tests::asked_child");
    }

    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by what_the_session_window_asks_is_asked_there"]
    fn asked_child(cx: &mut TestAppContext) {
        let (ws, cx) = open(cx, 3);
        cx.update(|_, cx| crate::text_input::bind_keys(cx));
        ws.update(cx, |ws, cx| ws.toggle_session_details(cx));
        let name = "imported-000";
        with(&ws, name, cx, |e| {
            e.kind = Kind::Ssh;
            e.environment = Some("PROD".into());
            e.credential = None;
        });
        let before = on_disk(name);
        // Another server for a PROD session: the window has it, with the keyboard in that field. Save asks there.
        put("detail-1", "192.0.2.99", "enter", cx);
        let ed = ws.read_with(cx, |ws, _| ws.editor.clone()).expect("open");
        let asked =
            |cx: &mut VisualTestContext| ed.read_with(cx, |e, _| e.asks_to_confirm()).join("; ");
        assert_eq!(asked(cx), "", "it presses nothing by itself");
        assert_eq!(on_disk(name), before);
        assert_eq!(editing(&ws, cx), None);
        cx.simulate_input("7");
        cx.simulate_keystrokes(crate::platform::key("cmd-enter", "ctrl-enter"));
        cx.run_until_parked();
        assert!(asked(cx).contains("192.0.2.997"), "{}", asked(cx));
        assert_eq!(on_disk(name), before);
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        // Closed, the keyboard is back in the list, not in a tab.
        let tree = ws.read_with(cx, |ws, _| ws.tree.focus.clone());
        assert!(cx.update(|window, _| tree.is_focused(window)));
        // Tab goes on to the next field there, as it would have here.
        put("detail-1", "192.0.2.97", "tab", cx);
        cx.simulate_input("root");
        cx.simulate_keystrokes("tab");
        cx.simulate_input("2222");
        cx.run_until_parked();
        let ed = ws.read_with(cx, |ws, _| ws.editor.clone()).expect("open");
        let form = cx.update(|_, cx| ed.read(cx).build(cx)).expect("valid");
        assert_eq!((&*form.host, form.port), ("192.0.2.97", Some(2222)));
        // Typing replaces the old name, as it does below the list.
        assert_eq!(form.user.as_deref(), Some("root"));
        assert_eq!(on_disk(name), before);
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        // Only left, no window comes up: it says that nothing was saved.
        ws.update(cx, |ws, _| ws.banner = None);
        put("detail-1", "192.0.2.98", "", cx);
        click("detail-5", cx);
        assert!(ws.read_with(cx, |ws, _| ws.editor.is_none() && ws.banner.is_some()));
        assert_eq!(on_disk(name), before);
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        // Its description is nobody's risk.
        put("detail-5", "rack 4", "enter", cx);
        assert!(ws.read_with(cx, |ws, _| ws.editor.is_none()));
        assert_eq!(on_disk(name).notes.as_deref(), Some("rack 4"));
        // The session window opened with a field open doesn't bring the old value back.
        with(&ws, name, cx, |e| e.environment = None);
        put("detail-1", "192.0.2.98", "", cx);
        cx.dispatch_action(EditSession);
        cx.run_until_parked();
        assert_eq!(on_disk(name).host, "192.0.2.98");
        let ed = ws.read_with(cx, |ws, _| ws.editor.clone()).expect("open");
        let form = cx.update(|_, cx| ed.read(cx).build(cx)).expect("valid");
        assert_eq!(form.host, "192.0.2.98");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        // A saved login changes nothing for another server: the keyboard stays here, and each change can be undone.
        with(&ws, name, cx, |e| {
            e.user = Some("ops".into());
            e.credential = Some("c-1".into());
        });
        let before = on_disk(name);
        put("detail-1", "192.0.2.50", "tab", cx);
        cx.simulate_keystrokes("tab");
        cx.simulate_input("2222");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let now = on_disk(name);
        assert_eq!((&*now.host, now.port), ("192.0.2.50", Some(2222)));
        for _ in 0..2 {
            ws.update(cx, |ws, cx| ws.tree_undo(None, cx));
        }
        assert_eq!(on_disk(name), before);
        // Another program comes to the front: that leaves the field, too. A valid value is saved, and the list has the
        // keyboard when the window is back.
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        put("detail-1", "192.0.2.51", "", cx);
        cx.deactivate_window();
        cx.run_until_parked();
        assert_eq!(editing(&ws, cx), None);
        assert_eq!(on_disk(name).host, "192.0.2.51");
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        let tree = ws.read_with(cx, |ws, _| ws.tree.focus.clone());
        assert!(cx.update(|window, _| tree.is_focused(window)));
        // With a wrong one it says so, and nothing is saved.
        ws.update(cx, |ws, _| ws.banner = None);
        put("detail-4", "99999", "", cx);
        cx.deactivate_window();
        cx.run_until_parked();
        assert_eq!(editing(&ws, cx), None);
        let said = ws.read_with(cx, |ws, _| ws.banner.clone()).expect("said");
        assert!(said.contains("99999") && !said.ends_with(".."), "{said}");
        assert_eq!(on_disk(name).port, None);
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        // What this version can't save as it is stays, and its name and description can be changed all the same.
        with(&ws, name, cx, |e| {
            e.user = Some("no user".into());
        });
        let odd = on_disk(name);
        put("detail-5", "still fine", "enter", cx);
        let want = Entry {
            notes: Some("still fine".into()),
            ..odd
        };
        assert_eq!(on_disk(name), want);
        // F2 and then the name here: one field at a time, and none forgets the other's.
        ws.update_in(cx, |ws, window, cx| ws.start_rename(window, cx));
        cx.run_until_parked();
        cx.simulate_input("renamed");
        click("detail-0", cx);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(on_disk("renamed").notes.as_deref(), Some("still fine"));
    }

    #[test]
    fn another_user_of_a_saved_login_is_asked_about_here_too() {
        super::super::hosts_ui_tests::in_profile_with(
            "workspace::session_details::tests::other_user_child",
            &[("MYXTERM_DEMO", "1")],
        );
    }

    /// The session window asks "Use the same password for bob?" when the user name of a session with ann's login is
    /// changed. Changed below the list, that window has the new name, and asks the same on Save.
    #[gpui::test]
    #[ignore = "started by its parent in a throw-away profile"]
    fn other_user_child(cx: &mut TestAppContext) {
        use myxterm_vault::{Credential, Secret};
        cx.executor().allow_parking();
        let (ws, cx) = cx.add_window_view(Workspace::new);
        cx.simulate_resize(gpui::size(px(1200.0), px(900.0)));
        cx.update(|_, cx| crate::text_input::bind_keys(cx));
        ws.update(cx, |ws, cx| ws.toggle_session_details(cx));
        let mut c = Credential::new("ann@pc", myxterm_vault::Kind::Password);
        c.username = Some("ann".into());
        c.hosts = vec!["192.0.2.10".into()];
        let mut store = crate::credentials_view::open_store().expect("store");
        let login = store.add(c, &Secret::from_slice(b"pw-ann")).expect("added");
        crate::vault_io::read_details_blocking(std::slice::from_ref(&login)).expect("read");
        let e = Entry {
            name: "pc".into(),
            host: "192.0.2.10".into(),
            user: Some("ann".into()),
            kind: Kind::Rdp,
            credential: Some(login.clone()),
            // In a tab, also where no RDP engine is installed.
            desktop: myxterm_sessions::DesktopOptions {
                embed: Some(true),
                ..Default::default()
            },
            ..Entry::default()
        };
        let id = ws.update(cx, |ws, cx| {
            let id = ws.store.as_mut().expect("store").add(e).expect("added");
            ws.refresh_tree();
            ws.set_cursor(Some(Key::Session(id.clone())));
            cx.notify();
            id
        });
        cx.run_until_parked();
        let asks = |cx: &mut VisualTestContext| {
            ws.read_with(cx, |ws, _| {
                ws.tree.confirm.as_ref().map(|c| c.title.clone())
            })
        };
        // The session window, for comparison.
        ws.update_in(cx, |ws, window, cx| {
            ws.open_editor(Some(id.clone()), Vec::new(), window, cx);
            let ed = ws.editor.clone().expect("open");
            ed.update(cx, |ed, cx| {
                ed.fill_in(Detail::User, "bob", window, cx);
                ed.press_save_for_test(cx)
            });
        });
        cx.run_until_parked();
        assert_eq!(asks(cx).as_deref(), Some("Use the same password for bob?"));
        ws.update_in(cx, |ws, window, cx| {
            ws.close_confirm(super::super::sidebar_tree::Stop::Cancel, window, cx);
            ws.close_editor(window, cx);
        });
        cx.run_until_parked();
        // Below the list. Only left, nothing is saved, and it says so.
        ws.update(cx, |ws, _| ws.banner = None);
        put("detail-2", "bob", "", cx);
        click("detail-5", cx);
        let saved = |cx: &mut VisualTestContext| {
            let e = ws.read_with(cx, |ws, _| ws.entry_by_id(&id).cloned().unwrap());
            (e.user.unwrap(), e.credential)
        };
        let before = ("ann".to_string(), Some(login.clone()));
        assert!(ws.read_with(cx, |ws, _| ws.editor.is_none() && ws.banner.is_some()));
        assert_eq!(saved(cx), before);
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        // Enter: the window has the new name.
        put("detail-2", "bob", "enter", cx);
        let ed = ws.read_with(cx, |ws, _| ws.editor.clone()).expect("open");
        assert_eq!((asks(cx), saved(cx)), (None, before));
        ed.update(cx, |ed, cx| ed.press_save_for_test(cx));
        cx.run_until_parked();
        assert_eq!(asks(cx).as_deref(), Some("Use the same password for bob?"));
    }

    #[test]
    fn every_selection_has_its_details() {
        in_profile("workspace::session_details::tests::selections_child");
    }

    #[gpui::test]
    #[ignore = "runs in a throw-away profile, started by every_selection_has_its_details"]
    fn selections_child(cx: &mut TestAppContext) {
        let (ws, cx) = open(cx, 3);
        ws.update(cx, |ws, cx| ws.toggle_session_details(cx));
        cx.run_until_parked();
        let height = cx
            .debug_bounds("session-details")
            .expect("pane")
            .size
            .height;
        let folder = on_disk("imported-000").folder;
        let id = on_disk("imported-000").id;
        for key in [
            None,
            Some(Key::Local),
            Some(Key::Folder(folder.clone())),
            Some(Key::Session("gone".into())),
            Some(Key::Session(id.clone())),
        ] {
            ws.update(cx, |ws, cx| {
                ws.set_cursor(key.clone());
                let right = match (ws.details_shown(), &key) {
                    (Shown::Nothing, None) | (Shown::Shell, Some(Key::Local)) => true,
                    (Shown::Nothing, Some(Key::Session(k))) => k == "gone",
                    (Shown::Session(e), Some(Key::Session(k))) => e.id == *k,
                    (Shown::Folder(p, n), Some(Key::Folder(_))) => p == folder && n > 0,
                    _ => false,
                };
                assert!(right, "{key:?}");
                cx.notify();
            });
            cx.run_until_parked();
            let now = cx.debug_bounds("session-details").expect("pane");
            assert_eq!(now.size.height, height, "the list never jumps: {key:?}");
        }
        ws.update(cx, |ws, _| {
            let other = Key::Folder(folder.clone());
            ws.tree.sel = [Key::Session(id), other].into_iter().collect();
            assert!(matches!(ws.details_shown(), Shown::Many(2)));
        });
    }

    #[test]
    fn each_type_has_its_own_lines() {
        let mut e = myxterm_sessions::entry("a", "192.0.2.1", Some("ops"), None);
        for (kind, can, usual) in [
            (Kind::Ssh, 5, Some("22")),
            (Kind::Mosh, 5, Some("22")),
            (Kind::Rdp, 5, Some("3389")),
            (Kind::Telnet, 4, Some("23")),
            (Kind::Vnc, 4, Some("5900")),
            (Kind::Ftp, 5, Some("21")),
            (Kind::Web, 4, None),
            (Kind::S3, 3, None),
            (Kind::Serial, 2, None),
            (Kind::Local, 2, None),
        ] {
            e.kind = kind;
            let all = lines(&e, true);
            assert_eq!(all.iter().filter(|l| l.edits.is_some()).count(), can);
            assert_eq!(all[4].usual.as_deref(), usual, "{kind:?}");
            assert!(lines(&e, false).iter().all(|l| l.edits.is_none()));
        }
        e.kind = Kind::S3;
        e.s3.service = S3Service::Custom;
        let all = lines(&e, true);
        assert_eq!(all.iter().filter(|l| l.edits.is_some()).count(), 5);
        assert_eq!(all[4].usual.as_deref(), Some("443"));
        // Which FTP it is; the public login has a user name that isn't the session's.
        e.kind = Kind::Ftp;
        assert_eq!(
            (&*lines(&e, true)[2].value, &*lines(&e, true)[3].value),
            ("ops", "FTPS")
        );
        e.ftp.mode = FtpMode::Plain;
        e.ftp.anonymous = true;
        let all = lines(&e, true);
        assert_eq!((&*all[2].value, &*all[3].value), ("", "FTP"));
        assert!(all[2].edits.is_none());
        e.kind = Kind::Ssh;
        e.port = Some(2222);
        assert_eq!(lines(&e, true)[4].value, "2222");
        assert_eq!(lines(&e, true)[4].usual, None);
    }
}
