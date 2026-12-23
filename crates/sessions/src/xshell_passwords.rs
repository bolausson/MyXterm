//! Passwords saved in Xshell sessions, opened with Xshell's master password (SESS-121). Only on the user's request:
//! [`crate::xshell::parse_dir`] hands them on as they are in the files ([`Sealed`]).
//!
//! Format with a master password, checked with session files of Xshell 7.1 and 8.1: the value is base64 of the password
//! encrypted with RC4, then the SHA-256 of the password (32 bytes, in the clear). The key is the SHA-256 of the master
//! password: no salt, nothing of the computer it was made on. Without a master password Xshell uses a key of its own
//! that depends on the Windows account; those passwords are not opened.
//!
//! RC4 is here to read what another program wrote. Nothing is ever encrypted with it.

use sha2::{Digest, Sha256};
use zeroize::{Zeroize, Zeroizing};

/// The checksum behind the password.
const CHECKSUM: usize = 32;
/// The longest password a credential can hold.
const MAX_PASSWORD: usize = 1023;

/// A saved password as the session file has it: still encrypted, and never shown or logged.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Sealed(Vec<u8>);

impl std::fmt::Debug for Sealed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sealed(..)")
    }
}

impl Sealed {
    /// The value of `Password=`; `None` if it can't be a saved password.
    pub fn parse(value: &str) -> Option<Sealed> {
        use base64::Engine as _;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(value)
            .ok()?;
        let password = bytes.len().checked_sub(CHECKSUM)?;
        (1..=MAX_PASSWORD)
            .contains(&password)
            .then_some(Sealed(bytes))
    }
}

/// Xshell's master password as the keys it may stand for. Wiped when dropped.
pub struct Master(Vec<Zeroizing<[u8; 32]>>);

impl Master {
    pub fn new(password: &str) -> Master {
        let key = |bytes: &[u8]| Zeroizing::new(<[u8; 32]>::from(Sha256::digest(bytes)));
        // Room for both: a list that grows leaves its old copy behind.
        let mut keys = Vec::with_capacity(2);
        keys.push(key(password.as_bytes()));
        // Which bytes letters outside ASCII become is not known: the Western code page is tried, too. The checksum tells.
        if !password.is_ascii() {
            // Room for all of it at once: a buffer that grows leaves its old copy behind.
            let mut western = Zeroizing::new(Vec::with_capacity(password.len()));
            for c in password.chars() {
                match western_byte(c) {
                    Some(b) => western.push(b),
                    None => return Master(keys),
                }
            }
            keys.push(key(&western));
        }
        Master(keys)
    }

    /// The password, if this master password opens it and it is text.
    pub fn open(&self, sealed: &Sealed) -> Option<Zeroizing<String>> {
        let (text, checksum) = sealed.0.split_at_checked(sealed.0.len() - CHECKSUM)?;
        self.0.iter().find_map(|key| {
            let mut plain = Zeroizing::new(text.to_vec());
            rc4(key, &mut plain);
            if Sha256::digest(plain.as_slice()).as_slice() != checksum {
                return None;
            }
            std::str::from_utf8(&plain)
                .ok()
                .map(|s| Zeroizing::new(s.to_string()))
        })
    }
}

/// `c` in the code page Windows-1252.
fn western_byte(c: char) -> Option<u8> {
    const FROM_80: [char; 32] = [
        '\u{20ac}', '\u{81}', '\u{201a}', '\u{192}', '\u{201e}', '\u{2026}', '\u{2020}',
        '\u{2021}', '\u{2c6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '\u{8d}', '\u{17d}',
        '\u{8f}', '\u{90}', '\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}', '\u{2022}', '\u{2013}',
        '\u{2014}', '\u{2dc}', '\u{2122}', '\u{161}', '\u{203a}', '\u{153}', '\u{9d}', '\u{17e}',
        '\u{178}',
    ];
    match u8::try_from(c) {
        Ok(b) if !(0x80..0xa0).contains(&b) => Some(b),
        _ => {
            let at = FROM_80.iter().position(|x| *x == c)?;
            u8::try_from(0x80 + at).ok()
        }
    }
}

/// RC4 in place.
fn rc4(key: &[u8; 32], data: &mut [u8]) {
    let mut s: [u8; 256] = std::array::from_fn(|i| i as u8);
    let mut j = 0u8;
    for i in 0..256 {
        j = j.wrapping_add(s[i]).wrapping_add(key[i % key.len()]);
        s.swap(i, usize::from(j));
    }
    let (mut i, mut j) = (0u8, 0u8);
    for byte in data {
        i = i.wrapping_add(1);
        j = j.wrapping_add(s[usize::from(i)]);
        s.swap(usize::from(i), usize::from(j));
        let k = s[usize::from(i)].wrapping_add(s[usize::from(j)]);
        *byte ^= s[usize::from(k)];
    }
    s.zeroize();
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use base64::Engine as _;

    /// What Xshell writes for `password`.
    pub(crate) fn seal(master: &[u8], password: &str) -> String {
        let mut bytes = password.as_bytes().to_vec();
        rc4(&Sha256::digest(master).into(), &mut bytes);
        bytes.extend(Sha256::digest(password));
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    /// RFC 6229, 256-bit key 0x01 to 0x20: the first 16 bytes of the key stream.
    #[test]
    fn rc4_matches_the_published_vector() {
        let key: [u8; 32] = std::array::from_fn(|i| i as u8 + 1);
        let mut data = [0u8; 16];
        rc4(&key, &mut data);
        let hex: String = data.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "eaa6bd25880bf93d3f5d1e4ca2611d91");
    }

    #[test]
    fn only_the_right_master_password_opens_it() {
        let sealed = Sealed::parse(&seal(b"made-up master", "s\u{e4}mple \\ 1")).unwrap();
        let open = |m: &str| Master::new(m).open(&sealed).map(|p| p.to_string());
        assert_eq!(open("made-up master").as_deref(), Some("s\u{e4}mple \\ 1"));
        for wrong in ["", "made-up maste", "Made-up master", "made-up master "] {
            assert_eq!(open(wrong), None, "{wrong:?}");
        }
        assert_eq!(format!("{sealed:?}"), "Sealed(..)");
    }

    #[test]
    fn a_master_password_with_umlauts_is_tried_in_both_forms() {
        let text = "gr\u{fc}n \u{20ac}\u{178}";
        for bytes in [text.as_bytes(), b"gr\xfcn \x80\x9f"] {
            let sealed = Sealed::parse(&seal(bytes, "sample")).unwrap();
            let got = Master::new(text).open(&sealed);
            assert_eq!(got.map(|p| p.to_string()).as_deref(), Some("sample"));
        }
    }

    #[test]
    fn what_cannot_be_a_password_is_none() {
        let b64 = |n: usize| base64::engine::general_purpose::STANDARD.encode(vec![7u8; n]);
        for bad in ["", "=", "not base64!", &b64(31), &b64(32), &b64(32 + 1024)] {
            assert_eq!(Sealed::parse(bad), None, "{bad}");
        }
        // The right size, but noise: opened by nothing.
        let noise = Sealed::parse(&b64(33)).unwrap();
        assert!(Master::new("x").open(&noise).is_none());
    }
}
