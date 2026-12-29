use ring::hmac;

use super::secret::{Secret, from_hex, to_hex};

/// What a Machine signs of everything that it sends to another one, so that the Hub can
/// neither make up nor change any of it. What there is not is empty.
#[derive(Debug, Clone, Copy, Default)]
pub struct Signed<'a> {
    pub kind: &'a str,
    pub board_id: &'a str,
    pub from: &'a str,
    pub to: &'a str,
    pub id: &'a str,
    pub sent_at: &'a str,
    /// The SHA-256 of the file that comes with it.
    pub file: Option<&'a str>,
    pub payload: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SignatureError {
    #[error(
        "the signing key in hub.json is damaged; run `herdr-scrum hub disconnect`, then connect \
         this computer with a new code"
    )]
    DamagedKey,

    /// The text that is signed has one part on each line, and could be read in another way.
    #[error("the hub has sent an id with a line break in it")]
    LineBreak,

    #[error("the signature is wrong: this does not come from one of your machines")]
    Wrong,
}

impl Signed<'_> {
    /// The signature with the `key` that all Machines have.
    pub fn sign(&self, key: &Secret) -> Result<String, SignatureError> {
        Ok(to_hex(hmac::sign(&hmac_key(key)?, &self.text()?).as_ref()))
    }

    /// Whether somebody with the `key` has signed exactly this.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "S-110 is the first item that receives something signed"
        )
    )]
    pub fn verify(&self, key: &Secret, signature: &str) -> Result<(), SignatureError> {
        let tag = from_hex(signature).ok_or(SignatureError::Wrong)?;
        // This takes as long for a signature that is nearly right as for any other.
        hmac::verify(&hmac_key(key)?, &self.text()?, &tag).map_err(|_| SignatureError::Wrong)
    }

    fn text(&self) -> Result<Vec<u8>, SignatureError> {
        let file = self.file.unwrap_or_default();
        let head = [
            "1",
            self.kind,
            self.board_id,
            self.from,
            self.to,
            self.id,
            self.sent_at,
            file,
        ];
        if head.iter().any(|part| part.contains('\n')) {
            return Err(SignatureError::LineBreak);
        }
        Ok([&head[..], &[self.payload]]
            .concat()
            .join("\n")
            .into_bytes())
    }
}

fn hmac_key(key: &Secret) -> Result<hmac::Key, SignatureError> {
    let key = key.key().ok_or(SignatureError::DamagedKey)?;
    Ok(hmac::Key::new(hmac::HMAC_SHA256, &key))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The test case of the protocol.
    const PROMPT: Signed<'static> = Signed {
        kind: "prompt",
        board_id: "b_7Hq2",
        from: "m_mac",
        to: "m_mini",
        id: "6f1f7c1e-0000-4000-8000-000000000001",
        sent_at: "2026-12-28T23:10:00Z",
        file: None,
        payload: r#"{"format":1,"key":"S-12","dispatch":"0b0e5c1a-0000-4000-8000-000000000002","text":"先提交再继续"}"#,
    };
    const SIGNATURE: &str = "18ef0f234a9d5bec8198bb50c7f4ca6fb760dbab14f04e2f0614c94bee046a49";

    fn key() -> Secret {
        Secret::new("01".repeat(32))
    }

    #[test]
    fn a_signature_is_that_of_the_protocol() {
        assert_eq!(PROMPT.sign(&key()).as_deref(), Ok(SIGNATURE));
        assert_eq!(PROMPT.verify(&key(), SIGNATURE), Ok(()));
    }

    #[test]
    fn whatever_was_changed_makes_the_signature_wrong() {
        for changed in [
            Signed {
                kind: "stop",
                ..PROMPT
            },
            Signed {
                board_id: "b_other",
                ..PROMPT
            },
            Signed {
                from: "m_mini",
                ..PROMPT
            },
            Signed {
                to: "m_vps",
                ..PROMPT
            },
            Signed {
                id: "another",
                ..PROMPT
            },
            Signed {
                sent_at: "2026-12-28T23:10:01Z",
                ..PROMPT
            },
            Signed {
                file: Some("ab"),
                ..PROMPT
            },
            Signed {
                payload: "{}",
                ..PROMPT
            },
        ] {
            let result = changed.verify(&key(), SIGNATURE);
            assert_eq!(result, Err(SignatureError::Wrong), "{changed:?}");
        }
        let other = Secret::new("02".repeat(32));
        for (key, signature) in [
            (other, SIGNATURE),
            (key(), &SIGNATURE[2..]),
            (key(), "not hexadecimal"),
            (key(), ""),
        ] {
            let result = PROMPT.verify(&key, signature);
            assert_eq!(result, Err(SignatureError::Wrong), "{signature}");
        }
    }

    /// With one, a part could pass for two others.
    #[test]
    fn only_the_payload_can_have_line_breaks() {
        let lines = Signed {
            payload: "{\n}",
            ..PROMPT
        };
        let signature = lines.sign(&key()).expect("sign");
        assert_eq!(lines.verify(&key(), &signature), Ok(()));
        let two = Signed {
            to: "m_mini\nid",
            id: "",
            ..PROMPT
        };
        assert_eq!(two.sign(&key()), Err(SignatureError::LineBreak));
        assert_eq!(
            two.verify(&key(), SIGNATURE),
            Err(SignatureError::LineBreak)
        );
    }

    #[test]
    fn a_damaged_key_is_not_quoted() {
        let error = PROMPT.sign(&Secret::new("secret")).expect_err("damaged");
        assert_eq!(error, SignatureError::DamagedKey);
        assert!(!error.to_string().contains("secret"));
    }
}
