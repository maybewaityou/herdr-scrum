//! Connection Codes, and the address of the Hub that is in them.

use std::fmt;
use std::net::IpAddr;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use ureq::http::Uri;

use super::secret::Secret;
use crate::domain::machine_name;

/// The number is the version of this format.
const PREFIX: &str = "hsc1.";

/// Where a Hub is. The token of a Machine goes there with every request, so it has to be
/// `https`, except on this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct HubUrl(String);

impl HubUrl {
    pub fn parse(text: &str) -> Result<Self, CodeError> {
        let uri: Uri = text.parse().map_err(|_| CodeError::Url)?;
        let (Some(scheme), Some(authority)) = (uri.scheme_str(), uri.authority()) else {
            return Err(CodeError::Url);
        };
        // A password in it would be shown wherever the address is.
        if authority.as_str().contains('@') || uri.query().is_some() {
            return Err(CodeError::Url);
        }
        match scheme {
            "https" => {}
            "http" if is_loopback(authority.host()) => {}
            "http" => return Err(CodeError::NotEncrypted),
            _ => return Err(CodeError::Url),
        }
        Ok(Self(text.trim_end_matches('/').to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether only this computer can reach it there.
    pub fn is_loopback(&self) -> bool {
        let uri = self.0.parse::<Uri>();
        uri.is_ok_and(|uri| uri.host().is_some_and(is_loopback))
    }
}

fn is_loopback(host: &str) -> bool {
    let address = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || address
            .parse()
            .is_ok_and(|address: IpAddr| address.is_loopback())
}

impl fmt::Display for HubUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for HubUrl {
    type Error = CodeError;

    fn try_from(text: String) -> Result<Self, CodeError> {
        Self::parse(&text)
    }
}

impl From<HubUrl> for String {
    fn from(url: HubUrl) -> Self {
        url.0
    }
}

/// What is wrong with a connection code. It never contains the code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CodeError {
    #[error(
        "this is not a connection code: it starts with `hsc1.` and has only letters, digits, \
         `-` and `_` after that; copy the whole code"
    )]
    Format,

    #[error("the connection code has no valid address of a hub")]
    Url,

    #[error(
        "the connection code has an `http` address, which would send the token of this computer \
         unencrypted; the hub needs an `https` address"
    )]
    NotEncrypted,

    #[error("the connection code has no valid name for this computer")]
    Name,

    #[error("the connection code has no valid token")]
    Token,

    #[error("the connection code has a signing key that is not 64 hexadecimal digits")]
    Key,
}

/// All that a computer needs to connect to a Hub, for one paste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionCode {
    pub url: HubUrl,
    pub name: String,
    pub token: Secret,
    /// What the Machines sign with. The Hub makes the code of the first one and must not
    /// know the key, so there it is missing.
    pub key: Option<Secret>,
}

#[derive(Serialize, Deserialize)]
struct Contents {
    url: String,
    name: String,
    token: Secret,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<Secret>,
}

impl ConnectionCode {
    /// Read a code as somebody pasted it. A terminal or a mail may have wrapped it.
    pub fn parse(text: &str) -> Result<Self, CodeError> {
        let text: String = text.split_whitespace().collect();
        let encoded = text.strip_prefix(PREFIX).ok_or(CodeError::Format)?;
        let json = URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|_| CodeError::Format)?;
        let code: Contents = serde_json::from_slice(&json).map_err(|_| CodeError::Format)?;
        if !code.token.is_token() {
            return Err(CodeError::Token);
        }
        if code.key.as_ref().is_some_and(|key| !key.is_key()) {
            return Err(CodeError::Key);
        }
        Ok(Self {
            url: HubUrl::parse(&code.url)?,
            name: machine_name(&code.name).map_err(|_| CodeError::Name)?,
            token: code.token,
            key: code.key,
        })
    }

    /// The code itself. Whoever has it can connect as this Machine.
    pub fn encode(&self) -> String {
        let contents = Contents {
            url: self.url.as_str().to_string(),
            name: self.name.clone(),
            token: self.token.clone(),
            key: self.key.clone(),
        };
        let json = serde_json::to_vec(&contents).expect("strings are always JSON");
        format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(json))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example of the protocol, as it is there.
    const EXAMPLE: &str = include_str!("../../tests/fixtures/hub/connection_code.json");

    fn encoded(json: &str) -> String {
        format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(json))
    }

    #[test]
    fn the_example_of_the_protocol_is_read_and_written() {
        let code = ConnectionCode::parse(&encoded(EXAMPLE)).expect("the example");
        assert_eq!(code.url.as_str(), "https://hub.example.com");
        assert_eq!(code.name, "mini");
        assert!(code.token.expose().starts_with("hub_3q2-7w"));
        assert!(code.key.as_ref().expect("a key").is_key());

        let again = code.encode();
        assert_eq!(ConnectionCode::parse(&again), Ok(code.clone()));
        assert!(!again.contains('='), "{again}");
        // However it was pasted.
        let (start, end) = again.split_at(40);
        let pasted = format!("  {start}\n  {end}\r\n");
        assert_eq!(ConnectionCode::parse(&pasted), Ok(code.clone()));

        let first = ConnectionCode { key: None, ..code };
        assert_eq!(ConnectionCode::parse(&first.encode()), Ok(first));
    }

    #[test]
    fn what_is_wrong_with_a_code_does_not_repeat_it() {
        let with = |from: &str, to: &str| encoded(&EXAMPLE.replace(from, to));
        for (code, expected) in [
            ("".to_string(), CodeError::Format),
            ("hsc1.".to_string(), CodeError::Format),
            ("hsc1.%%%".to_string(), CodeError::Format),
            (encoded("[]"), CodeError::Format),
            (encoded(EXAMPLE).replace(PREFIX, "hsc2."), CodeError::Format),
            (with("https", "http"), CodeError::NotEncrypted),
            (with("https", "ftp"), CodeError::Url),
            (with("https://hub", "hub"), CodeError::Url),
            (with("mini", "Mac mini"), CodeError::Name),
            (with("hub_3q2-7w", "3q27w"), CodeError::Token),
            (with("hub_3q2-7wA", "hub_3q2-7w"), CodeError::Token),
            (with("9f86d081", "9f86"), CodeError::Key),
        ] {
            let error = ConnectionCode::parse(&code).expect_err("refused");
            assert_eq!(error, expected, "{code}");
            assert!(!error.to_string().contains("9f86"), "{error}");
        }
    }

    #[test]
    fn only_this_computer_may_be_reached_without_encryption() {
        for (url, expected) in [
            ("http://localhost:3400", Ok(true)),
            ("http://127.0.0.1:3400/", Ok(true)),
            ("http://127.8.0.1", Ok(true)),
            ("http://[::1]:3400", Ok(true)),
            ("https://hub.example.com/scrum/", Ok(false)),
            ("https://192.168.1.4:8443", Ok(false)),
            ("http://192.168.1.4:3400", Err(CodeError::NotEncrypted)),
            ("http://localhost.example.com", Err(CodeError::NotEncrypted)),
            ("https://me:secret@hub.example.com", Err(CodeError::Url)),
            ("https://hub.example.com?a=b", Err(CodeError::Url)),
            ("hub.example.com", Err(CodeError::Url)),
            ("/api", Err(CodeError::Url)),
        ] {
            let parsed = HubUrl::parse(url);
            let is_loopback = parsed.as_ref().map(HubUrl::is_loopback);
            assert_eq!(is_loopback, expected.as_ref().copied(), "{url}");
            if let Ok(url) = parsed {
                assert!(!url.as_str().ends_with('/'));
            }
        }
    }
}
