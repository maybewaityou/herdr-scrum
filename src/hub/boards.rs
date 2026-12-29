//! Shared Boards, as their Main Machine tells the Hub about them.

use serde::Deserialize;
use serde_json::json;

use super::client::{Hub, Request};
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
    pub main_machine_id: String,
    /// The Machines that have joined it, by their ids.
    pub machine_ids: Vec<String>,
    /// Whether another Machine has the board open, or had until a moment ago.
    pub copy_wanted: bool,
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

    /// Replace the copy of a board that the Hub has by the uploaded `file`.
    pub fn set_copy(
        &self,
        board_id: &str,
        file: &str,
        payload: &str,
        signature: &str,
    ) -> Result<(), HubError> {
        let input = json!({
            "boardId": board_id,
            "file": file,
            "payload": payload,
            "signature": signature,
        });
        self.send("boards.setCopy", &Request::Mutation(input))
            .map(|_| ())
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
            main_machine_id: me,
            machine_ids: Vec::new(),
            copy_wanted: false,
        };
        for machine in [&main, &other] {
            assert_eq!(machine.boards(), Ok(vec![listed.clone()]));
        }
        hub.watch("demo", true);
        assert!(main.boards().expect("list")[0].copy_wanted);

        for _ in 0..2 {
            main.unshare_board(&id).expect("the second time as well");
        }
        assert_eq!(main.boards(), Ok(Vec::new()));
        assert_ne!(main.share_board("demo", "Demo", &root), Ok(id));
    }
}
