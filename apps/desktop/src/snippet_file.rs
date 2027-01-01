//! Snippets whose text is in a file of this computer (AUTO-001): read at each use, away from the interface's thread, and then
//! by the way of every snippet into the terminal it was chosen for.
//!
//! Which file it is belongs to this computer. It is kept in the settings, for the snippet as it was when the file was chosen
//! ([`snippet_bar::seal`]): the list of snippets and the sync folder never bring one. Beside it is the SHA-256 of what was chosen
//! or sent last; anything else is asked about in the pane, so a backup can have both.

use super::*;
use crate::app_settings::SnippetFile;
use crate::snippet_sheet::{SnippetSheet, Target};
use crate::terminal_view::{Before, FileChange};
use myxterm_l10n::tr;
use myxterm_snippets::Snippet;
use myxterm_snippets::file::{MAX_BYTES, Unread, read, text_of};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// After this long a note says that the file is still being read.
const SLOW: Duration = Duration::from_millis(700);

/// A file as it was read.
pub(crate) struct Got {
    text: String,
    pub sum: String,
    /// When it was changed, for the question about that.
    when: Option<String>,
}

fn read_all(path: &Path) -> Result<Got, Unread> {
    use sha2::Digest as _;
    #[cfg(test)]
    drop(tests::HOLD.lock());
    let bytes = read(path)?;
    let when = (std::fs::metadata(path).and_then(|m| m.modified()).ok())
        .and_then(|t| jiff::Timestamp::try_from(t).ok())
        .map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()))
        .map(|t| t.strftime("%Y-%m-%d %H:%M").to_string());
    Ok(Got {
        text: text_of(&bytes)?,
        sum: (sha2::Sha256::digest(&bytes).iter())
            .map(|b| format!("{b:02x}"))
            .collect(),
        when,
    })
}

/// Runs `work` on a thread of its own: a cloud folder fetches the file first, and a network drive can hang.
async fn apart<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tell, told) = futures::channel::oneshot::channel();
    let run = move || {
        let _ = tell.send(work());
    };
    let name = "snippet-file"; // l10n: not-ui a thread
    (std::thread::Builder::new().name(name.into()).spawn(run)).ok()?;
    told.await.ok()
}

/// The file at `path`, or why nothing of it is used.
pub(crate) async fn read_file(path: PathBuf) -> Result<Got, String> {
    let name = path.display().to_string();
    let got = apart(move || read_all(&path)).await;
    (got.unwrap_or_else(|| Err(Unread::Io("-".into())))).map_err(|why| unread(&name, why))
}

fn unread(name: &str, why: Unread) -> String {
    match why {
        Unread::Missing => tr!("{file} is not there.", file = name),
        Unread::NotText => tr!("{file} is not a text file in UTF-8.", file = name),
        Unread::Large => tr!(
            "{file} is larger than {mb} MB.",
            file = name,
            mb = MAX_BYTES >> 20
        ),
        Unread::Empty => tr!("{file} is empty.", file = name),
        Unread::Io(e) => tr!("{file} can't be read: {e}", file = name, e = e),
    }
}

/// A file that is being read for a terminal.
pub(super) struct Reading {
    no: u64,
    snippet: String,
    view: gpui::EntityId,
}

/// Where its text goes, as it was at the click.
struct Use {
    no: u64,
    snippet: Snippet,
    /// The files of all snippets.
    files: BTreeMap<String, SnippetFile>,
    target: Target,
    before: Before,
    session: u64,
    unlocked: app_lock::Since,
    /// The window that is told what went wrong.
    win: strips::WinId,
}

/// The files as they are saved, and the one of the snippet with what it holds.
type Done = (
    BTreeMap<String, SnippetFile>,
    Option<(SnippetFile, Result<Got, Unread>)>,
);

fn still_reading(name: &str) -> String {
    tr!(
        "The file of \u{201c}{name}\u{201d} is being read\u{2026}",
        name = name
    )
}

impl Workspace {
    /// What the panel, the command box and a tooltip show of a snippet: its text, or the name of its file.
    pub(super) fn snippet_shown(&self, s: &Snippet) -> String {
        match (s.is_file(), self.snippet_bar.file_of(s)) {
            (false, _) => s.text.clone(),
            (true, Some(f)) => f.path.clone(),
            (true, None) => tr!("From a file, not chosen on this computer").into(),
        }
    }

    /// Reads the file of `s` and puts its text into the terminal it was chosen for.
    pub(super) fn use_snippet_file(
        &mut self,
        s: Snippet,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let win = self.strips[self.strip_in(window)].win;
        let Some(view) = target.view.upgrade() else {
            return;
        };
        window.focus(&view.focus_handle(cx), cx);
        let at = view.entity_id();
        if (self.snip.reading.iter()).any(|r| r.snippet == s.id && r.view == at) {
            return self.snippet_tells(still_reading(&s.name), win, cx);
        }
        self.snip.reads += 1;
        let no = self.snip.reads;
        self.snip.reading.push(Reading {
            no,
            snippet: s.id.clone(),
            view: at,
        });
        let slow = still_reading(&s.name);
        cx.spawn(async move |ws, cx| {
            cx.background_executor().timer(SLOW).await;
            let _ = ws.update(cx, |ws, cx| {
                if ws.snip.reading.iter().any(|r| r.no == no) {
                    ws.snippet_tells(slow, win, cx);
                }
            });
        })
        .detach();
        let (snippet, mut files) = (s.clone(), self.snippet_bar.files.clone());
        let to = Use {
            no,
            snippet: s,
            files: files.clone(),
            target,
            before: view.read(cx).before_file(),
            session: view.read(cx).session_no(),
            unlocked: app_lock::since(),
            win,
        };
        let work = move || {
            if let Some(saved) = crate::app_settings::saved_snippet_files() {
                files = saved;
            }
            let file = snippet_bar::file_in(&files, &snippet).cloned();
            let got = (file.as_ref()).map(|f| read_all(Path::new(&f.path)));
            (files, file.zip(got))
        };
        cx.spawn(async move |ws, cx| {
            let done = apart(work).await;
            let _ = ws.update(cx, |ws, cx| ws.snippet_file_read(to, done, cx));
        })
        .detach();
    }

    fn snippet_file_read(&mut self, to: Use, done: Option<Done>, cx: &mut Context<Self>) {
        self.snip.reading.retain(|r| r.no != to.no);
        // What it said while that took long.
        let slow = still_reading(&to.snippet.name);
        self.info.take_if(|t| *t == slow);
        self.snip.note.take_if(|t| *t == slow);
        self.toasts.retain(|t| t.text != slow);
        cx.notify();
        let Some((files, found)) = done else {
            return;
        };
        // Not over one that was chosen here meanwhile.
        if self.snippet_bar.files == to.files {
            crate::app_settings::snippet_files_read(&files);
            self.snippet_bar.files_read(files);
        }
        let Some((file, got)) = found else {
            let why = tr!(
                "Choose the file of \u{201c}{name}\u{201d} on this computer first: edit the snippet.",
                name = to.snippet.name
            );
            return self.snippet_tells(why, to.win, cx);
        };
        let got = match got {
            Ok(got) => got,
            Err(why) => {
                let why = unread(&file.path, why);
                return self.snippet_tells(nothing(why), to.win, cx);
            }
        };
        let view = (to.target.view.upgrade())
            .filter(|v| v.read(cx).session_no() == to.session && !v.read(cx).exited())
            .filter(|_| to.unlocked.unlocked());
        let Some(view) = view else {
            let why = tr!(
                "Nothing was inserted: the terminal was closed, its session ended or MyXterm was locked while the file was read."
            );
            return self.snippet_tells(why.into(), to.win, cx);
        };
        let alone = to.target.alone;
        let put = if got.sum == file.sum {
            view.update(cx, |v, cx| v.insert_read(&got.text, alone, to.before, cx))
        } else {
            let (ws, id) = (cx.weak_entity(), to.snippet.id.clone());
            let (path, sum) = (file.path, got.sum);
            let (opens, shown, win) = (ws.clone(), PathBuf::from(&path), to.win);
            let change = FileChange {
                name: to.snippet.name.clone(),
                path: path.clone(),
                when: got.when,
                sent: Box::new(move |cx| {
                    let _ = ws.update(cx, |ws, _| ws.snippet_file_known(&id, &path, sum));
                }),
                open: Box::new(move |cx| {
                    let _ = opens.update(cx, |ws, cx| ws.open_snippet_file(shown, None, win, cx));
                }),
            };
            view.update(cx, |v, cx| v.insert_changed(got.text, alone, change, cx))
        };
        if let Err(why) = put {
            self.snippet_tells(why.into(), to.win, cx);
        }
    }

    /// This content of the file was sent: it is the known one.
    fn snippet_file_known(&mut self, id: &str, path: &str, sum: String) {
        if let Some(f) = (self.snippet_bar.files.get_mut(id)).filter(|f| f.path == path) {
            f.sum = sum;
            self.save_settings();
        }
    }

    /// "Open with text editor", where Settings > Files say that F4 opens files: in a tab, or in the user's own editor, and never
    /// with the program the system has for that type, which could run a script. `asked`: the sheet it was pressed in, which makes
    /// room for a tab if nothing in it is unsaved.
    pub(super) fn open_snippet_file(
        &mut self,
        path: PathBuf,
        asked: Option<&Entity<SnippetSheet>>,
        win: strips::WinId,
        cx: &mut Context<Self>,
    ) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let own = (crate::edit_copy::own_editor()).then(|| crate::edit_copy::editor_for(&name));
        let asked = asked.map(Entity::downgrade);
        let file = path.clone();
        cx.spawn(async move |ws, cx| {
            let started = apart(move || {
                #[cfg(test)]
                drop(tests::HOLD.lock());
                if !file.is_file() {
                    return Err(unread(&file.display().to_string(), Unread::Missing));
                }
                // One that doesn't start leaves it to the tab.
                Ok(own.is_some_and(|o| crate::platform::open_in_editor(&o, &file).is_ok()))
            });
            let started = started.await.unwrap_or(Ok(false));
            let show = move |ws: &mut Workspace, window: &mut Window, cx: &mut Context<Self>| {
                let open = ws.snip.sheet.as_ref().map(|(s, _)| s.clone());
                let same = (open.clone())
                    .filter(|s| (asked.as_ref()).is_some_and(|a| a.entity_id() == s.entity_id()));
                match (started, same) {
                    (Ok(true), _) => {}
                    (Err(why), Some(s)) => s.update(cx, |s, cx| s.failed(why, cx)),
                    (Err(why), None) => ws.snippet_tells(why, win, cx),
                    (Ok(false), Some(s)) if s.update(cx, |s, cx| s.stays_for_changes(cx)) => {}
                    // Another sheet is open by now: a tab would open behind it.
                    (Ok(false), None) if open.is_some() => {}
                    (Ok(false), _) => {
                        ws.snip.sheet = None;
                        let path = path.to_string_lossy();
                        ws.open_text(crate::editor_view::Place::Local, &path, false, window, cx);
                    }
                }
            };
            let _ = ws.update(cx, |ws, cx| ws.in_strip(win, cx, show));
        })
        .detach();
    }
}

fn nothing(why: String) -> String {
    tr!("Nothing was inserted: {why}", why = why)
}

#[cfg(test)]
#[path = "snippet_file_tests.rs"]
pub(super) mod tests;
