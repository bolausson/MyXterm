//! A snippet whose text is in a file of this computer, read at each use.
//!
//! `snippets.toml` and the sync folder hold [`FROM_FILE`] in the place of its text and never the file's name: which file it is
//! belongs to one computer and is kept in its settings. A MyXterm that doesn't know this yet sees a variable and asks for it.

use std::io::{ErrorKind, Read as _};
use std::path::Path;

use crate::{Snippet, without_end};

/// The text of such a snippet: one variable, and nothing else.
pub const FROM_FILE: &str = "{{text file on this computer}}";
/// Larger files are not read.
pub const MAX_BYTES: u64 = 1024 * 1024;

/// Why nothing of a file is used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unread {
    Missing,
    /// A folder, a device, or not UTF-8.
    NotText,
    Large,
    /// Nothing but line breaks.
    Empty,
    Io(String),
}

impl Snippet {
    /// Its text is in a file.
    pub fn is_file(&self) -> bool {
        self.text == FROM_FILE
    }
}

/// What the file at `path` holds. Blocking: it can be on a slow or sleeping disk.
pub fn read(path: &Path) -> Result<Vec<u8>, Unread> {
    let io = |e: std::io::Error| match e.kind() {
        ErrorKind::NotFound => Unread::Missing,
        _ => Unread::Io(e.to_string()),
    };
    // Before it is opened: a pipe would wait for its other end.
    if !std::fs::metadata(path).map_err(io)?.is_file() {
        return Err(Unread::NotText);
    }
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).map_err(io)?;
    (file.take(MAX_BYTES + 1).read_to_end(&mut bytes)).map_err(io)?;
    match bytes.len() as u64 > MAX_BYTES {
        true => Err(Unread::Large),
        false => Ok(bytes),
    }
}

/// The text in `bytes` as it is used: line breaks as `\n` and none at the end, without the mark at the start that some Windows
/// programs write. `{{name}}` is no variable there.
pub fn text_of(bytes: &[u8]) -> Result<String, Unread> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let text = std::str::from_utf8(bytes).map_err(|_| Unread::NotText)?;
    if text.contains('\0') {
        return Err(Unread::NotText);
    }
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    match without_end(&text) {
        "" => Err(Unread::Empty),
        text => Ok(text.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_used_as_it_is() {
        for (bytes, want) in [
            (
                &b"\xef\xbb\xbfalias l='ls'\r\n\r\necho {{x}} ${PS1}\rend\r\n\n"[..],
                "alias l='ls'\n\necho {{x}} ${PS1}\nend",
            ),
            ("  \u{e4}\tb ".as_bytes(), "  \u{e4}\tb "),
        ] {
            assert_eq!(text_of(bytes).as_deref(), Ok(want));
        }
        for (bytes, why) in [
            (&b"caf\xe9"[..], Unread::NotText),
            (b"a\0b", Unread::NotText),
            // What Windows calls Unicode: UTF-16.
            (b"\xff\xfea\0", Unread::NotText),
            (b"", Unread::Empty),
            (b"\xef\xbb\xbf\r\n \n", Unread::Empty),
        ] {
            assert_eq!(text_of(bytes), Err(why), "{bytes:?}");
        }
    }

    #[test]
    fn only_a_file_of_a_sensible_size_is_read() {
        let dir = tempfile::tempdir().expect("dir");
        let at = |n: &str| dir.path().join(n);
        let big = vec![b'x'; MAX_BYTES as usize];
        std::fs::write(at("most"), &big).expect("written");
        std::fs::write(at("more"), [&big[..], b"x"].concat()).expect("written");
        assert_eq!(read(&at("most")).map(|b| b.len()), Ok(big.len()));
        assert_eq!(read(&at("more")), Err(Unread::Large));
        assert_eq!(read(&at("gone")), Err(Unread::Missing));
        assert_eq!(read(dir.path()), Err(Unread::NotText));
        #[cfg(unix)]
        {
            assert_eq!(read(Path::new("/dev/zero")), Err(Unread::NotText));
            std::os::unix::fs::symlink(at("most"), at("link")).expect("linked");
            assert!(read(&at("link")).is_ok());
        }
    }

    /// An older MyXterm takes the file, and asks for the text instead of inserting something.
    #[test]
    fn others_see_a_variable() {
        assert_eq!(
            crate::clean("x", FROM_FILE),
            Ok(("x".into(), FROM_FILE.into()))
        );
        let vars = crate::variables(FROM_FILE);
        assert_eq!(vars.len(), 1);
        assert_eq!(crate::fill(FROM_FILE, |_| ""), "");
    }
}
