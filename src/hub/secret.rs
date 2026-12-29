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
        Ok(Self(
            bytes.iter().map(|byte| format!("{byte:02x}")).collect(),
        ))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub(super) fn is_key(&self) -> bool {
        self.0.len() == 64 && self.0.bytes().all(|byte| byte.is_ascii_hexdigit())
    }

    /// 32 bytes in base64url. Such a text also fits into a header.
    pub(super) fn is_token(&self) -> bool {
        let rest = self.0.strip_prefix("hub_").unwrap_or_default();
        let is_allowed = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_';
        rest.len() == 43 && rest.bytes().all(is_allowed)
    }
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
