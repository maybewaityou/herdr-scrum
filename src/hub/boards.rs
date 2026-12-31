//! Shared Boards: what their Main Machine tells the Hub about them, and what the other
//! Machines get from it.

use jiff::Timestamp;
use serde::Deserialize;
use serde_json::json;

use super::client::{Hub, Request, not_understood};
use super::error::HubError;

/// The version of what a Machine says about a copy of a board.
pub const COPY_FORMAT: u32 = 1;

/// The longest name of a board that the Hub takes. It counts in UTF-16.
const LONGEST_NAME: usize = 255;

/// A Shared Board that the Hub has.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedBoard {
    #[serde(rename = "boardId")]
    pub id: String,
    pub slug: String,
    pub name: String,
    /// The first commit of its repository.
    pub root_commit: String,
    pub main_machine_id: String,
    /// The Machines that have joined it, by their ids.
    pub machine_ids: Vec<String>,
    /// Whether another Machine has the board open, or had until a moment ago.
    pub copy_wanted: bool,
    /// When the Hub got the question for this list, by its own clock and in its own words. What
    /// the Main Machine reads after the answer is as of then. An older Hub does not say it.
    pub server_time: Option<String>,
}

/// The copy of a board that the Hub has now. Nothing in it is certain before its signature
/// has been checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferedCopy {
    /// The SHA-256 of the file.
    pub file: String,
    pub payload: String,
    pub signature: String,
    /// All that was on the board before this is in the copy: the Main Machine has only looked
    /// after it. `None` if the Main Machine or the Hub is from before they said so.
    pub as_of: Option<Timestamp>,
    /// When the Hub got this question. Both times are by its clock, and can only be compared with
    /// each other. An older Hub does not say it.
    pub asked_at: Option<Timestamp>,
}

impl ListedBoard {
    /// Whether the Machine with this id takes part in it.
    pub fn has(&self, machine_id: &str) -> bool {
        self.main_machine_id == machine_id || self.machine_ids.iter().any(|id| id == machine_id)
    }
}

impl Hub {
    /// Share a board, of which this computer then is the Main Machine. Returns its id, which
    /// stays the same until the board is unshared. Another time only changes the rest.
    pub fn share_board(
        &self,
        slug: &str,
        name: &str,
        root_commit: &str,
    ) -> Result<String, HubError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Data {
            board_id: String,
        }

        // It is only shown, so a part of it will do.
        let mut length = 0;
        let fits = |symbol: &char| {
            length += symbol.len_utf16();
            length <= LONGEST_NAME
        };
        let name: String = name.chars().take_while(fits).collect();
        let input = json!({ "slug": slug, "name": name, "rootCommit": root_commit });
        let data: Data = self.ask("boards.share", &Request::Mutation(input))?;
        Ok(data.board_id)
    }

    /// End that. The Hub deletes all that it has of the board, if it still has anything.
    pub fn unshare_board(&self, board_id: &str) -> Result<(), HubError> {
        let input = json!({ "boardId": board_id });
        self.repeat("boards.unshare", &Request::Mutation(input))
            .map(|_| ())
    }

    /// All Shared Boards, those of other Machines included.
    pub fn boards(&self) -> Result<Vec<ListedBoard>, HubError> {
        self.ask("boards.list", &Request::Query(json!({})))
    }

    /// Replace the copy of a board that the Hub has by the uploaded `file`. `as_of` is the
    /// [`ListedBoard::server_time`] after which the board was read.
    pub fn set_copy(
        &self,
        board_id: &str,
        file: &str,
        payload: &str,
        signature: &str,
        as_of: Option<&str>,
    ) -> Result<(), HubError> {
        let mut input = json!({
            "boardId": board_id,
            "file": file,
            "payload": payload,
            "signature": signature,
        });
        if let Some(as_of) = as_of {
            input["asOf"] = json!(as_of);
        }
        self.send("boards.setCopy", &Request::Mutation(input))
            .map(|_| ())
    }

    /// Say that the board was still as in `file`, the copy that the Hub has, when it was read after
    /// `as_of`. There is only one attempt, because whoever does this soon does it again. A Hub
    /// that does not say its time does not know this procedure either.
    pub fn confirm_copy(&self, board_id: &str, file: &str, as_of: &str) -> Result<(), HubError> {
        let input = json!({ "boardId": board_id, "file": file, "asOf": as_of });
        self.send("boards.confirmCopy", &Request::Mutation(input))
            .map(|_| ())
    }

    /// Take part in a board of another Machine.
    pub fn join_board(&self, board_id: &str) -> Result<(), HubError> {
        let input = json!({ "boardId": board_id });
        self.repeat("boards.join", &Request::Mutation(input))
            .map(|_| ())
    }

    /// End that. It is no error if the Hub does not know of it any more.
    pub fn leave_board(&self, board_id: &str) -> Result<(), HubError> {
        let input = json!({ "boardId": board_id });
        self.repeat("boards.leave", &Request::Mutation(input))
            .map(|_| ())
    }

    /// The newest copy of a board that this Machine has joined, if there is one yet. For a
    /// while, this also has the Main Machine send a new one whenever the board changes.
    pub fn copy(&self, board_id: &str) -> Result<Option<OfferedCopy>, HubError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Data {
            file: String,
            payload: String,
            signature: String,
            as_of: Option<String>,
            asked_at: Option<String>,
        }

        let input = json!({ "boardId": board_id });
        let data: Option<Data> = self.ask("boards.getCopy", &Request::Query(input))?;
        let time = |text: Option<String>| text.map(|text| text.parse()).transpose();
        data.map(|data| {
            Ok(OfferedCopy {
                file: data.file,
                payload: data.payload,
                signature: data.signature,
                as_of: time(data.as_of).map_err(not_understood)?,
                asked_at: time(data.asked_at).map_err(not_understood)?,
            })
        })
        .transpose()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::client::tests::client;
    use super::*;
    use crate::test_hub::TestHub;

    #[test]
    fn a_board_keeps_its_id_until_it_is_unshared() {
        let hub = TestHub::start();
        let limit = Duration::from_secs(20);
        let main = client(&hub, &hub.first_token("mac"), limit);
        let me = main.check_in().expect("check in").machine_id;
        let root = "ab".repeat(20);
        let long = "看板😀".repeat(100);
        let id = main.share_board("demo", &long, &root).expect("share");
        let [_, name, commit] = hub.board("demo");
        assert_eq!((name.encode_utf16().count(), commit), (254, root.clone()));
        assert!(long.starts_with(&name));

        assert_eq!(main.share_board("demo", "New", &root), Ok(id.clone()));
        assert_eq!(hub.board("demo")[1], "New");
        let token = main.invite("mini").expect("invite").token;
        let other = client(&hub, token.expose(), limit);
        let taken = other.share_board("demo", "Demo", &root);
        assert_eq!(taken, Err(HubError::AlreadyShared));
        assert_eq!(other.unshare_board(&id), Err(HubError::NotMainMachine));

        let listed = ListedBoard {
            id: id.clone(),
            slug: "demo".to_string(),
            name: "New".to_string(),
            root_commit: root.clone(),
            main_machine_id: me,
            machine_ids: Vec::new(),
            copy_wanted: false,
            server_time: None,
        };
        for machine in [&main, &other] {
            let mut boards = machine.boards().expect("list");
            assert!(boards[0].server_time.take().is_some());
            assert_eq!(boards, std::slice::from_ref(&listed));
        }
        hub.watch("demo", true);
        assert!(main.boards().expect("list")[0].copy_wanted);

        for _ in 0..2 {
            main.unshare_board(&id).expect("the second time as well");
        }
        assert_eq!(main.boards(), Ok(Vec::new()));
        assert_ne!(main.share_board("demo", "Demo", &root), Ok(id));
    }

    #[test]
    fn only_who_has_joined_gets_the_copy_and_is_seen_to_watch() {
        let hub = TestHub::start();
        let limit = Duration::from_secs(20);
        let main = client(&hub, &hub.first_token("mac"), limit);
        let id = main
            .share_board("demo", "Demo", &"ab".repeat(20))
            .expect("share");
        let token = main.invite("mini").expect("invite").token;
        let other = client(&hub, token.expose(), limit);
        for machine in [&main, &other] {
            assert_eq!(machine.copy(&id), Err(HubError::NotJoined));
        }

        other.join_board(&id).expect("join");
        other.join_board(&id).expect("the second time as well");
        assert!(!main.boards().expect("list")[0].copy_wanted);
        assert_eq!(other.copy(&id), Ok(None), "there is none yet");
        assert!(main.boards().expect("list")[0].copy_wanted);

        let file = super::super::sha256(b"copy");
        main.upload(&id, &file, b"copy", || true).expect("upload");
        main.set_copy(&id, &file, "{}", "ab", None).expect("set");
        let offered = OfferedCopy {
            file,
            payload: "{}".to_string(),
            signature: "ab".to_string(),
            as_of: None,
            asked_at: None,
        };
        let copy = || {
            let mut copy = other.copy(&id).expect("ask").expect("a copy");
            assert!(copy.asked_at.take().is_some());
            copy
        };
        assert_eq!(copy(), offered);
        let [longest, signature] = [256 * 1024, 256].map(|size| "x".repeat(size));
        for (payload, signature) in [
            (&*format!("{longest}x"), &*signature),
            (&longest, &format!("{signature}x")),
            ("", "ab"),
            ("{}", ""),
            ("{}\0", "ab"),
        ] {
            let error = main.set_copy(&id, &offered.file, payload, signature, None);
            assert!(matches!(error, Err(HubError::Refused { .. })), "{error:?}");
        }
        assert_eq!(copy(), offered, "as before");
        main.set_copy(&id, &offered.file, &longest, &signature, None)
            .expect("not too long");

        for _ in 0..2 {
            other.leave_board(&id).expect("the second time as well");
        }
        assert_eq!(other.copy(&id), Err(HubError::NotJoined));
        let error = other.join_board("b_none").expect_err("no such board");
        assert!(matches!(error, HubError::Refused { .. }), "{error}");
    }

    #[test]
    fn a_copy_is_as_of_the_time_that_the_main_machine_has_last_brought_back() {
        let hub = TestHub::start();
        let limit = Duration::from_secs(20);
        let main = client(&hub, &hub.first_token("mac"), limit);
        let id = main
            .share_board("demo", "Demo", &"ab".repeat(20))
            .expect("share");
        let token = main.invite("mini").expect("invite").token;
        let other = client(&hub, token.expose(), limit);
        other.join_board(&id).expect("join");
        let time = || {
            let listed = main.boards().expect("list").remove(0);
            listed.server_time.expect("a time")
        };
        let [old, new] = [&b"old"[..], b"new"].map(|contents| {
            let file = super::super::sha256(contents);
            main.upload(&id, &file, contents, || true).expect("upload");
            file
        });
        let as_of = || {
            let copy = other.copy(&id).expect("ask").expect("a copy");
            assert!(copy.as_of <= copy.asked_at, "{copy:?}");
            (copy.file, copy.as_of.map(|at| at.to_string()))
        };
        let set = |file: &str, at: Option<&str>| main.set_copy(&id, file, "{}", "ab", at);

        let [first, second, third] = [(); 3].map(|()| time());
        let none = main.confirm_copy(&id, &old, &first);
        assert_eq!(none, Err(HubError::NotCurrentCopy), "there is none yet");
        set(&old, Some(&first)).expect("set");
        assert_eq!(as_of(), (old.clone(), Some(first.clone())));
        main.confirm_copy(&id, &old, &second).expect("confirm");
        assert_eq!(as_of(), (old.clone(), Some(second.clone())));
        // What comes late does no harm.
        main.confirm_copy(&id, &old, &first).expect("no effect");
        set(&old, Some(&first)).expect("no effect");
        let late = [
            main.confirm_copy(&id, &new, &first),
            set(&new, Some(&first)),
        ];
        assert_eq!(late, [(); 2].map(|()| Err(HubError::NotCurrentCopy)));
        assert_eq!(as_of(), (old.clone(), Some(second)));

        set(&new, Some(&third)).expect("set");
        let not_yet = "2999-12-31T00:00:00Z";
        let error = main.confirm_copy(&id, &new, not_yet).expect_err("refused");
        assert!(error.is_bad_request(), "{error}");
        assert_eq!(
            other.confirm_copy(&id, &new, &third),
            Err(HubError::NotMainMachine)
        );
        assert_eq!(as_of(), (new, Some(third)));
        // As an older version does it.
        set(&old, None).expect("set");
        assert_eq!(as_of(), (old, None));
    }
}
