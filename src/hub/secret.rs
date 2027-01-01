//! The token and the key of a Machine, in a type that keeps them out of what is printed for
//! debugging.

use std::fmt;
use std::fs::File;
use std::io::{self, Read};

use serde::{Deserialize, Serialize};

/// The token or the key of a Machine. It is only written to the file of the credentials,
/// into a connection code and into the header of a request; `Debug` leaves it out.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    #[cfg(test)]
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    /// A key that Machines sign their messages with: 32 random bytes in hexadecimal.
    pub fn new_key() -> io::Result<Self> {
        let mut bytes = [0u8; 32];
        File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        Ok(Self(to_hex(&bytes)))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub(super) fn is_key(&self) -> bool {
        self.key().is_some()
    }

    /// The bytes of a signing key. `None` if this is not one.
    pub(super) fn key(&self) -> Option<[u8; 32]> {
        from_hex(&self.0)?.try_into().ok()
    }

    /// 32 bytes in base64url. Such a text also fits into a header.
    pub(super) fn is_token(&self) -> bool {
        let rest = self.0.strip_prefix("hub_").unwrap_or_default();
        let is_allowed = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_';
        rest.len() == 43 && rest.bytes().all(is_allowed)
    }
}

/// In lowercase, as the protocol has every key, signature and SHA-256.
pub(super) fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(super) fn from_hex(text: &str) -> Option<Vec<u8>> {
    let digit = |byte: u8| char::from(byte).to_digit(16);
    let pairs = text.as_bytes().chunks(2);
    let bytes = pairs.map(|pair| {
        let [high, low] = *pair else { return None };
        u8::try_from(digit(high)? * 16 + digit(low)?).ok()
    });
    bytes.collect()
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(…)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_key_is_a_key_and_no_two_are_the_same() {
        let [one, two] = [(); 2].map(|()| Secret::new_key().expect("random bytes"));
        assert!(one.is_key() && two.is_key());
        assert_ne!(one, two);
        assert_eq!(format!("{one:?}"), "Secret(…)");
        assert_eq!(to_hex(&one.key().expect("32 bytes")), one.expose());
    }

    #[test]
    fn hexadecimal_has_two_digits_for_each_byte() {
        assert_eq!(from_hex("00ff1A"), Some(vec![0, 255, 26]));
        for text in ["0", "0g", "+1", "é"] {
            assert_eq!(from_hex(text), None, "{text}");
        }
        for text in ["ab".repeat(31), "ab".repeat(33), "+1".repeat(32)] {
            assert_eq!(Secret::new(text).key(), None);
        }
    }

    #[test]
    fn a_token_has_the_form_of_the_protocol() {
        for (start, length, expected) in [
            ("hub_3q2-7wAAAA_A", 47, true),
            ("hub_3q2-7wAAAA_A", 46, false),
            ("hub_3q2-7wAAAA_A", 48, false),
            ("3q27w", 47, false),
            ("hub_a b", 47, false),
            ("hub_a\r\nx: y", 47, false),
        ] {
            let text = format!("{start:A<length$}");
            assert_eq!(Secret::new(&text).is_token(), expected, "{text}");
        }
    }
}
