//! Files on their way from one Machine to another: a copy of a Shared Board, or commits.
//! The Hub names them by their SHA-256 and keeps them in chunks.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ring::digest;
use serde::Deserialize;
use serde_json::json;

use super::client::{Hub, Request, not_understood};
use super::error::HubError;
use super::secret::to_hex;

/// The largest file that the Hub takes.
pub const LARGEST_FILE: usize = 64 * 1024 * 1024;

pub fn sha256(bytes: &[u8]) -> String {
    to_hex(digest::digest(&digest::SHA256, bytes).as_ref())
}

/// What has arrived of a file. A download that was interrupted goes on after it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Arrived {
    pub chunks: usize,
    pub bytes: Vec<u8>,
}

/// Whether `text` has the form of a SHA-256, so that it can be the name of a file.
pub fn is_sha256(text: &str) -> bool {
    let is_digit = |byte: u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    text.len() == 64 && text.bytes().all(is_digit)
}

/// A part of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    pub data: Vec<u8>,
    /// How many there are of the whole file.
    pub chunks: usize,
    /// How long the whole file is.
    pub size: usize,
}

impl Hub {
    /// Give the Hub a file that belongs to the board. It only takes the chunks that the Hub
    /// lacks, so after an interruption the same call goes on where the last one stopped.
    ///
    /// What is temporary is not tried again here: with a large file, that would take all the
    /// time there is. Only a file that has arrived damaged is sent once more.
    ///
    /// `goes_on` is called before each further chunk, and can do something that must not wait
    /// for the whole file. If it says no, this ends early and returns `false`.
    pub fn upload(
        &self,
        board_id: &str,
        sha256: &str,
        file: &[u8],
        mut goes_on: impl FnMut() -> bool,
    ) -> Result<bool, HubError> {
        match self.upload_once(board_id, sha256, file, &mut goes_on) {
            // Not if it has another name here as well: that would only repeat the same.
            Err(HubError::FileMismatch) if self::sha256(file) == sha256 => {
                self.upload_once(board_id, sha256, file, &mut goes_on)
            }
            result => result,
        }
    }

    fn upload_once(
        &self,
        board_id: &str,
        sha256: &str,
        file: &[u8],
        goes_on: &mut impl FnMut() -> bool,
    ) -> Result<bool, HubError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Begun {
            chunk_size: usize,
            missing: Vec<usize>,
        }
        #[derive(Deserialize)]
        struct Put {
            missing: Vec<usize>,
        }

        let input = json!({ "boardId": board_id, "sha256": sha256, "size": file.len() });
        let begun: Begun = self.ask_once("blobs.begin", &Request::Mutation(input))?;
        let mut missing = begun.missing;
        while let Some(&index) = missing.first() {
            let start = index.checked_mul(begun.chunk_size);
            let rest = start.and_then(|start| file.get(start..));
            let chunk = rest.ok_or_else(|| not_understood(index))?;
            let chunk = &chunk[..chunk.len().min(begun.chunk_size)];
            let input = json!({
                "boardId": board_id,
                "sha256": sha256,
                "index": index,
                "data": STANDARD.encode(chunk),
            });
            // Somebody else may be sending the same file.
            let put: Put = self.ask_once("blobs.put", &Request::Mutation(input))?;
            missing = put.missing;
            if missing.contains(&index) {
                return Err(not_understood(index));
            }
            if !missing.is_empty() && !goes_on() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Get one chunk of a file of the board. As with [`Self::upload`], nothing is tried again
    /// here.
    pub fn chunk(&self, board_id: &str, sha256: &str, index: usize) -> Result<Chunk, HubError> {
        self.get_chunk(board_id, sha256, index, false)
    }

    fn get_chunk(
        &self,
        board_id: &str,
        sha256: &str,
        index: usize,
        tries_again: bool,
    ) -> Result<Chunk, HubError> {
        #[derive(Deserialize)]
        struct Data {
            data: String,
            chunks: usize,
            size: usize,
        }

        let input = json!({ "boardId": board_id, "sha256": sha256, "index": index });
        let request = Request::Query(input);
        let part = match tries_again {
            true => self.ask("blobs.get", &request),
            false => self.ask_once("blobs.get", &request),
        };
        let part: Data = part.map_err(|error| match error {
            HubError::Refused { code, .. } if code == "NOT_FOUND" => HubError::FileGone,
            error => error,
        })?;
        let data = STANDARD.decode(&part.data).map_err(not_understood)?;
        if data.len() > part.size || part.size > LARGEST_FILE || index >= part.chunks.max(1) {
            return Err(HubError::DamagedFile);
        }
        Ok(Chunk {
            data,
            chunks: part.chunks,
            size: part.size,
        })
    }

    /// Get a file of the board. It is the one that was asked for, whatever the Hub sends.
    #[cfg(test)]
    pub fn download(&self, board_id: &str, sha256: &str) -> Result<Vec<u8>, HubError> {
        self.go_on_with_download(board_id, sha256, &mut Arrived::default(), || {})
    }

    /// The same if a part of the file has already arrived. After an error, `arrived` has what
    /// there is of it by then, for another attempt. `meanwhile` is called before each further
    /// chunk, and does what must not wait for the whole file.
    pub fn go_on_with_download(
        &self,
        board_id: &str,
        sha256: &str,
        arrived: &mut Arrived,
        mut meanwhile: impl FnMut(),
    ) -> Result<Vec<u8>, HubError> {
        loop {
            let chunk = self.get_chunk(board_id, sha256, arrived.chunks, true)?;
            arrived.bytes.extend(chunk.data);
            arrived.chunks += 1;
            if arrived.bytes.len() > chunk.size {
                *arrived = Arrived::default();
                return Err(HubError::DamagedFile);
            }
            if arrived.chunks >= chunk.chunks {
                break;
            }
            meanwhile();
        }
        // Whatever is wrong with it, nothing of it is of any use.
        let file = std::mem::take(arrived).bytes;
        if self::sha256(&file) != sha256 {
            return Err(HubError::DamagedFile);
        }
        Ok(file)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::client::tests::client;
    use super::*;
    use crate::test_hub::{Fault, TestHub};

    const LIMIT: Duration = Duration::from_secs(20);
    const ROOT: &str = "1f0c5b0d4b7f0a3f7f3c0e6a9f2f7f0f7c1d2e3a";

    /// A hub with a board, its Main Machine and the id of the board.
    fn shared(hub: &TestHub) -> (Hub, String) {
        let main = client(hub, &hub.first_token("mac"), LIMIT);
        let id = main.share_board("demo", "Demo", ROOT).expect("share");
        (main, id)
    }

    fn puts(hub: &TestHub) -> usize {
        let requests = hub.requests();
        requests.iter().filter(|name| *name == "blobs.put").count()
    }

    #[test]
    fn a_file_arrives_as_it_was_whatever_its_size() {
        let hub = TestHub::start();
        let (main, id) = shared(&hub);
        // The last ones are in the chunks of the protocol, in requests of less than 1 MB.
        for (size, chunk, chunks) in [(1, 7, 1), (7, 7, 1), (20, 7, 3), (1_200_000, 524_288, 3)] {
            hub.set_chunk_size(chunk);
            let file: Vec<u8> = (0..size).map(|index: u32| (index % 251) as u8).collect();
            let name = sha256(&file);
            let before = puts(&hub);
            main.upload(&id, &name, &file, || true).expect("upload");
            assert_eq!(puts(&hub), before + chunks, "{size}");
            assert_eq!(hub.file("demo", &name), file);
            assert_eq!(main.download(&id, &name).expect("download"), file);
            main.upload(&id, &name, &file, || true)
                .expect("nothing is missing");
            assert_eq!(puts(&hub), before + chunks, "{size}");
        }
    }

    #[test]
    fn an_upload_goes_on_with_the_chunks_that_are_missing() {
        let hub = TestHub::start();
        hub.set_chunk_size(10);
        let (main, id) = shared(&hub);
        let file: Vec<u8> = (0..95).collect();
        let name = sha256(&file);
        // Three arrive, and then the connection is gone.
        hub.fail_after(3, "blobs.put", Some(Fault::Disconnect));
        let error = main
            .upload(&id, &name, &file, || true)
            .expect_err("interrupted");
        assert!(error.is_temporary(), "{error}");
        assert_eq!(puts(&hub), 4, "nothing is tried again at once");

        hub.fail_after(0, "blobs.put", None);
        // This one arrives, although nobody learns of it.
        hub.lose_answer("blobs.put");
        main.upload(&id, &name, &file, || true)
            .expect_err("interrupted");
        main.upload(&id, &name, &file, || true).expect("upload");
        assert_eq!(puts(&hub), 4 + 1 + 6);
        assert_eq!(hub.file("demo", &name), file);
    }

    #[test]
    fn a_file_that_is_not_the_right_one_is_refused() {
        let hub = TestHub::start();
        let (main, id) = shared(&hub);
        let wrong = sha256(b"another");
        let error = main
            .upload(&id, &wrong, b"file", || true)
            .expect_err("not its name");
        assert_eq!(error, HubError::FileMismatch);
        assert_eq!(puts(&hub), 1, "it would be the same again");

        let name = sha256(b"file");
        main.upload(&id, &name, b"file", || true).expect("upload");
        for (data, size) in [("ZmlsaA==", 4), ("ZmlsZWZpbGU=", 4), ("", 4)] {
            let chunk = json!({ "data": data, "chunks": 1, "size": size });
            let answer = json!({ "code": "OK", "message": "ok", "data": chunk });
            hub.fail_once(Fault::Text(200, answer.to_string().leak()));
            let error = main.download(&id, &name).expect_err("damaged");
            assert_eq!(error, HubError::DamagedFile, "{data}");
        }
        assert_eq!(main.download(&id, &name).expect("download"), b"file");
    }

    #[test]
    fn a_file_that_arrives_damaged_is_sent_once_more() {
        let hub = TestHub::start();
        hub.set_chunk_size(3);
        let (main, id) = shared(&hub);
        let name = sha256(b"a file");
        hub.damage_uploads(1);
        main.upload(&id, &name, b"a file", || true).expect("upload");
        assert_eq!(hub.file("demo", &name), b"a file");
        assert_eq!(puts(&hub), 2 + 2, "all of it again");

        let name = sha256(b"another");
        hub.damage_uploads(9);
        let error = main
            .upload(&id, &name, b"another", || true)
            .expect_err("damaged");
        assert_eq!(error, HubError::FileMismatch);
        assert_eq!(puts(&hub), 4 + 3 + 3);
    }

    #[test]
    fn a_download_goes_on_after_what_has_arrived() {
        let hub = TestHub::start();
        hub.set_chunk_size(10);
        let (main, id) = shared(&hub);
        let file: Vec<u8> = (0..45).collect();
        let name = sha256(&file);
        main.upload(&id, &name, &file, || true).expect("upload");
        let gets = || {
            let requests = hub.requests();
            requests.iter().filter(|name| *name == "blobs.get").count()
        };

        hub.fail_after(3, "blobs.get", Some(Fault::Silence));
        let hurried = main.within(Duration::from_secs(2));
        let mut arrived = Arrived::default();
        let error = hurried.go_on_with_download(&id, &name, &mut arrived, || {});
        assert_eq!(error, Err(HubError::TimedOut));
        assert_eq!((arrived.chunks, &*arrived.bytes), (3, &file[..30]));
        assert_eq!(gets(), 4);

        hub.fail_after(0, "blobs.get", None);
        let result = main.go_on_with_download(&id, &name, &mut arrived, || {});
        assert_eq!(result.expect("the rest"), file);
        assert_eq!((gets(), arrived), (4 + 2, Arrived::default()));

        // What had arrived was not the beginning of this one.
        let mut wrong = Arrived {
            chunks: 1,
            bytes: vec![9; 10],
        };
        let error = main.go_on_with_download(&id, &name, &mut wrong, || {});
        assert_eq!(error, Err(HubError::DamagedFile));
        assert_eq!(wrong, Arrived::default(), "the next attempt begins anew");

        let gone = main.download(&id, &sha256(b"gone"));
        assert_eq!(gone, Err(HubError::FileGone));
    }

    /// It would take the same chunk again and again.
    #[test]
    fn a_hub_that_never_has_enough_does_not_hold_up_an_upload() {
        let hub = TestHub::start();
        let (main, id) = shared(&hub);
        for (chunk_size, missing) in [(4, "[0]"), (4, "[9]"), (0, "[0]"), (usize::MAX, "[1]")] {
            let answer = |data: String| {
                let text = format!(r#"{{"code":"OK","message":"ok","data":{data}}}"#);
                Fault::Text(200, text.leak())
            };
            hub.fail_after(
                0,
                "blobs.put",
                Some(answer(r#"{"missing":[0]}"#.to_string())),
            );
            hub.fail_once(answer(format!(
                r#"{{"chunkSize":{chunk_size},"missing":{missing}}}"#
            )));
            let error = main
                .upload(&id, "ab", b"file", || true)
                .expect_err("no end");
            assert!(matches!(error, HubError::NotAHub(_)), "{error}");
        }
    }
}
