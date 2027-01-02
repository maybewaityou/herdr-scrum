//! What the stand-in for the Hub takes of the messages about changes: what the protocol shows, and
//! nothing else. Otherwise no test would notice a mistake that both computers make.

use jiff::Timestamp;
use serde_json::{Value, json};

use super::change_tests::Pair;
use crate::domain::{CHANGE, CHANGED, ChangeAnswer, ChangePayload, NOT_CHANGED};
use crate::test_hub::Message;
use crate::test_hub::changes::{Sender, check};

// The examples of the protocol, in its order and word for word.

const ACCEPT: &str = r#"{
  "format": 1,
  "key": "S-12",
  "machine": "macbook-pro",
  "expires_at": "2026-12-28T23:10:30Z",
  "action": "accept",
  "args": {},
  "seen": {
    "status": "review",
    "since": "2026-12-28T22:47:03Z",
    "reported_at": "2026-12-28T22:47:03Z"
  }
}"#;

const EDIT: &str = r#"{
  "format": 1,
  "key": "S-12",
  "machine": "macbook-pro",
  "expires_at": "2026-12-28T23:10:30Z",
  "action": "edit",
  "args": {
    "fields": {
      "title": "登录支持短信和邮件验证码",
      "points": null,
      "acceptance": "- 收到验证码后能登录\n- 60 秒内不能重复发送\n- 邮件验证码 10 分钟内有效"
    }
  },
  "seen": {
    "title": "登录支持短信验证码",
    "points": 3,
    "acceptance": "- 收到验证码后能登录\n- 60 秒内不能重复发送"
  }
}"#;

const CREATE: &str = r#"{
  "format": 1,
  "machine": "macbook-pro",
  "expires_at": "2026-12-28T23:10:30Z",
  "action": "create",
  "args": {
    "sprint": "m3-login",
    "fields": {
      "title": "验证码错误时说明还能试几次",
      "kind": "story",
      "priority": 2,
      "labels": ["web"]
    }
  },
  "seen": {}
}"#;

const CHANGED_ONE: &str = r#"{
  "format": 1,
  "key": "S-12",
  "message": "6f1f7c1e-0000-4000-8000-000000000008",
  "status": "review",
  "last_entry": 4182,
  "next": "checking",
  "notes": []
}"#;

const WITH_NOTE: &str = r#"{
  "format": 1,
  "key": "S-31",
  "message": "6f1f7c1e-0000-4000-8000-000000000009",
  "status": "in_progress",
  "last_entry": 4190,
  "next": null,
  "notes": ["In Progress has 4 items, and its limit is 3"]
}"#;

const REFUSED: &str = r#"{
  "format": 1,
  "key": "S-12",
  "message": "6f1f7c1e-0000-4000-8000-000000000008",
  "code": "refused",
  "reason": "S-12 is blocked by S-11"
}"#;

const STALE: &str = r#"{
  "format": 1,
  "key": "S-12",
  "message": "6f1f7c1e-0000-4000-8000-000000000008",
  "code": "stale",
  "reason": "S-12 was reported again at 2026-12-28T23:09:41Z",
  "now": { "reported_at": "2026-12-28T23:09:41Z" },
  "last_entry": 4183
}"#;

const LEFT_OUT: &str = r#"{
  "format": 1,
  "key": "S-12",
  "message": "6f1f7c1e-0000-4000-8000-00000000000a",
  "code": "stale",
  "reason": "changed on the board in the meantime: title, description",
  "now": { "title": "登录支持短信和邮件验证码" },
  "left_out": ["description"],
  "last_entry": 4207
}"#;

/// Half a minute before the requests expire.
const NOW: &str = "2026-12-28T23:10:00Z";

const MAIN: &str = "m_mac";
const ASKS: &str = "m_macbook";

/// The requests that the answers are about.
const ACCEPTS: &str = "6f1f7c1e-0000-4000-8000-000000000008";
const MOVES: &str = "6f1f7c1e-0000-4000-8000-000000000009";
const EDITS: &str = "6f1f7c1e-0000-4000-8000-00000000000a";
const CREATES: &str = "6f1f7c1e-0000-4000-8000-00000000000b";
const ARCHIVES: &str = "6f1f7c1e-0000-4000-8000-00000000000c";
const PLANS: &str = "6f1f7c1e-0000-4000-8000-00000000000d";

fn example(text: &str) -> Value {
    serde_json::from_str(text).expect("json")
}

/// A request for another action than that of the example.
fn request(action: &str, args: Value, seen: Value) -> Value {
    let mut request = example(ACCEPT);
    request["action"] = json!(action);
    (request["args"], request["seen"]) = (args, seen);
    request
}

fn message(kind: &str, id: &str, payload: &Value) -> Message {
    let (from, to) = match kind {
        CHANGE => (ASKS, MAIN),
        _ => (MAIN, ASKS),
    };
    Message {
        seq: 0,
        id: id.to_string(),
        board: "b_7Hq2".to_string(),
        from: from.to_string(),
        to: to.to_string(),
        kind: kind.to_string(),
        sent_at: NOW.to_string(),
        file: None,
        payload: payload.to_string(),
        signature: String::new(),
        is_taken: false,
        is_done: false,
        is_withdrawn: false,
    }
}

/// What the Hub has got before the answers.
fn asked() -> Vec<Message> {
    let mut moves = request(
        "move",
        json!({ "to": "in_progress" }),
        json!({ "status": "ready" }),
    );
    moves["key"] = json!("S-31");
    let edits = request(
        "edit",
        json!({ "fields": { "title": "验证码", "description": "新的", "priority": 1 } }),
        json!({ "title": "登录", "description": "原来的", "priority": 3 }),
    );
    let archives = request("archive", json!({}), json!({ "status": "done" }));
    let plans = request(
        "add_to_sprint",
        json!({ "sprint": "m3-login" }),
        json!({ "status": "backlog" }),
    );
    [
        (ACCEPTS, example(ACCEPT)),
        (MOVES, moves),
        (EDITS, edits),
        (CREATES, example(CREATE)),
        (ARCHIVES, archives),
        (PLANS, plans),
    ]
    .map(|(id, payload)| message(CHANGE, id, &payload))
    .to_vec()
}

fn check_after(earlier: &[Message], message: &Message) -> Result<(), String> {
    let is_main = message.from == MAIN;
    let name = if is_main { "mac" } else { "macbook-pro" };
    let now: Timestamp = NOW.parse().expect("a time");
    check(message, &Sender { name, is_main }, earlier, now)
}

fn checked(kind: &str, payload: &Value) -> Result<(), String> {
    check_after(&asked(), &message(kind, "another", payload))
}

/// Everything that the protocol shows, with the kind.
fn examples() -> Vec<(&'static str, Value)> {
    let mut all = vec![
        (CHANGE, example(ACCEPT)),
        (CHANGE, example(EDIT)),
        (CHANGE, example(CREATE)),
        (CHANGED, example(CHANGED_ONE)),
        (CHANGED, example(WITH_NOTE)),
        (NOT_CHANGED, example(REFUSED)),
        (NOT_CHANGED, example(STALE)),
        (NOT_CHANGED, example(LEFT_OUT)),
    ];
    // The table of the actions.
    let review = example(ACCEPT)["seen"].clone();
    let sprint = json!({ "sprint": "m3-login" });
    let on = json!({ "on": "S-11" });
    let is = |status: &str| json!({ "status": status });
    for (action, args, seen) in [
        ("rework", json!({ "reason": "60 秒内仍能重复发送" }), review),
        ("move", json!({ "to": "ready" }), is("backlog")),
        (
            "block",
            json!({ "reason": "缺少测试账号" }),
            is("in_progress"),
        ),
        (
            "unblock",
            json!({ "reason": "账号已经建好" }),
            is("blocked"),
        ),
        ("add_to_sprint", sprint.clone(), is("backlog")),
        ("remove_from_sprint", sprint, is("ready")),
        ("rank", json!({ "before": "S-9" }), is("backlog")),
        ("archive", json!({}), is("done")),
        ("unarchive", json!({}), is("done")),
        (
            "edit",
            json!({ "fields": { "priority": 1 } }),
            json!({ "priority": 3 }),
        ),
        ("add_dependency", on.clone(), is("ready")),
        ("remove_dependency", on, is("ready")),
    ] {
        all.push((CHANGE, request(action, args, seen)));
    }
    // The table of the codes, without the two that have an example.
    for (code, reason) in [
        (
            "not_allowed",
            "mac does not let macbook-pro change this board",
        ),
        ("no_item", "item not found: S-99"),
        ("no_board", "this board is not on mac any more"),
        (
            "not_supported",
            "herdr-scrum 0.4.0 on mac does not know the action \"transfer\"",
        ),
        ("failed", "database error: database is locked"),
    ] {
        let mut answer = example(REFUSED);
        (answer["code"], answer["reason"]) = (json!(code), json!(reason));
        all.push((NOT_CHANGED, answer));
    }
    all
}

/// Set the field at this path, or take it away with `None`.
fn set(payload: &mut Value, path: &str, value: Option<Value>) {
    let (object, field) = path.rsplit_once('/').expect("a path");
    let object = payload.pointer_mut(object).and_then(Value::as_object_mut);
    let object = object.expect("an object");
    match value {
        Some(value) => object.insert(field.to_string(), value),
        None => object.remove(field),
    };
}

/// The stand-in takes them, and this version understands them.
#[test]
fn whatever_the_protocol_shows_is_as_agreed() {
    for (kind, payload) in examples() {
        assert_eq!(checked(kind, &payload), Ok(()), "{payload}");
        if kind == CHANGE {
            let payload: ChangePayload = serde_json::from_value(payload).expect("understood");
            payload.action().expect("understood");
        } else {
            assert!(ChangeAnswer::read(kind, &payload).is_some(), "{payload}");
        }
    }
}

/// What the protocol says in words only.
#[test]
fn what_the_protocol_describes_is_as_agreed() {
    let fields = json!({
        "title": "a", "kind": "spike", "priority": 5, "points": 0, "difficulty": "hard",
        "labels": [], "external_ref": "GH-7", "due_on": "2027-01-31", "estimate_minutes": 0,
        "spent_minutes": 90, "machine": "mini", "description": "a\nb", "acceptance": "",
    });
    let nothing = json!({
        "title": " a\n", "kind": "improvement", "priority": 1, "points": null, "difficulty": null,
        "labels": ["web"], "external_ref": null, "due_on": null, "estimate_minutes": null,
        "spent_minutes": null, "machine": null, "description": null, "acceptance": null,
    });
    let ready = json!({ "status": "ready" });
    let backlog = json!({ "sprint": null, "fields": { "title": "a" } });
    for (path, value) in [
        ("/seen/reported_at", Value::Null),
        ("/seen/since", json!("2026-12-28T22:47:03.123456789Z")),
        ("/expires_at", json!("2026-12-28T23:10:30.5Z")),
    ] {
        let mut payload = example(ACCEPT);
        set(&mut payload, path, Some(value));
        assert_eq!(checked(CHANGE, &payload), Ok(()), "{path}");
    }
    for (action, args, seen) in [
        ("edit", json!({ "fields": fields }), nothing),
        ("block", json!({ "reason": null }), ready.clone()),
        ("rank", json!({ "after": "S-9" }), ready),
    ] {
        let payload = request(action, args, seen);
        assert_eq!(checked(CHANGE, &payload), Ok(()), "{action}");
    }
    let mut creates = example(CREATE);
    creates["args"] = backlog;
    assert_eq!(checked(CHANGE, &creates), Ok(()));

    for (about, key, now) in [
        (CREATES, None, json!({ "sprint": null })),
        (
            PLANS,
            Some("S-12"),
            json!({ "sprint": "m4", "status": "ready" }),
        ),
        (ACCEPTS, Some("S-12"), json!({ "archived": true })),
        (
            EDITS,
            Some("S-12"),
            json!({ "archived": true, "priority": 2 }),
        ),
        (ARCHIVES, Some("S-12"), json!({ "status": "cancelled" })),
    ] {
        let mut answer = example(STALE);
        set(&mut answer, "/key", key.map(Value::from));
        (answer["message"], answer["now"]) = (json!(about), now);
        if key.is_none() {
            let problem = checked(NOT_CHANGED, &answer).expect_err("no item");
            assert!(problem.contains("no `last_entry`"), "{problem}");
            set(&mut answer, "/last_entry", None);
        }
        assert_eq!(checked(NOT_CHANGED, &answer), Ok(()), "{answer}");
    }
    // An older version does not number them.
    for (kind, text) in [
        (CHANGED, CHANGED_ONE),
        (NOT_CHANGED, STALE),
        (NOT_CHANGED, LEFT_OUT),
    ] {
        let mut answer = example(text);
        set(&mut answer, "/last_entry", None);
        assert_eq!(checked(kind, &answer), Ok(()), "{answer}");
    }
    // Only the answer says which number the new item has.
    let mut created = example(CHANGED_ONE);
    (created["message"], created["key"]) = (json!(CREATES), json!("S-32"));
    (created["status"], created["next"]) = (json!("backlog"), Value::Null);
    assert_eq!(checked(CHANGED, &created), Ok(()));
}

#[test]
fn a_field_that_is_missing_or_that_nobody_knows_is_not_as_agreed() {
    for (kind, payload) in examples() {
        for object in ["", "/args", "/seen", "/now"] {
            let Some(fields) = payload.pointer(object).and_then(Value::as_object) else {
                continue;
            };
            for field in fields.keys() {
                // Nobody but the main machine knows that something was too long, and an older version
                // of it does not number its answers.
                if field == "left_out" || field == "last_entry" {
                    continue;
                }
                let mut without = payload.clone();
                set(&mut without, &format!("{object}/{field}"), None);
                let result = checked(kind, &without);
                // What is there instead of it may be enough.
                let is_enough = object == "/now" && payload.get("left_out").is_some();
                assert_eq!(result.is_ok(), is_enough, "without {field}: {without}");
            }
            for field in ["force", "dispatch"] {
                let mut with = payload.clone();
                set(&mut with, &format!("{object}/{field}"), Some(Value::Null));
                assert!(checked(kind, &with).is_err(), "{with}");
            }
        }
    }
    // Not even if the value is right, and the other one of the two is there.
    let args = json!({ "before": "S-9", "after": "S-10" });
    let both = request("rank", args, json!({ "status": "ready" }));
    assert!(checked(CHANGE, &both).is_err());
    for fields in [json!({}), json!({ "parent": "S-1" })] {
        let edit = request("edit", json!({ "fields": fields }), fields.clone());
        assert!(checked(CHANGE, &edit).is_err(), "{fields}");
    }
}

/// Each of them is wrong in one place, and that is what the stand-in says.
#[test]
fn a_wrong_value_is_not_as_agreed() {
    for (kind, text, path, value, expected) in [
        (CHANGE, ACCEPT, "/format", json!(2), "`format`"),
        (CHANGE, ACCEPT, "/key", json!(12), "`key`"),
        (CHANGE, ACCEPT, "/machine", json!("mini"), "`machine`"),
        (CHANGE, ACCEPT, "/action", json!("transfer"), "no action"),
        (CHANGE, ACCEPT, "/args", json!([]), "`args`"),
        (CHANGE, ACCEPT, "/seen", Value::Null, "`seen`"),
        (CHANGE, ACCEPT, "/seen/status", json!("Review"), "`status`"),
        (CHANGE, ACCEPT, "/seen/since", Value::Null, "`since`"),
        (CHANGE, ACCEPT, "/seen/since", json!("yesterday"), "`since`"),
        (
            CHANGE,
            ACCEPT,
            "/seen/reported_at",
            json!(""),
            "`reported_at`",
        ),
        // More than half a minute from now, or not in UTC as RFC 3339 has it.
        (
            CHANGE,
            ACCEPT,
            "/expires_at",
            json!("2026-12-28T23:11:00Z"),
            "30 seconds",
        ),
        (
            CHANGE,
            ACCEPT,
            "/expires_at",
            json!("2026-12-28T23:10:30+00:00"),
            "`expires_at`",
        ),
        (
            CHANGE,
            ACCEPT,
            "/expires_at",
            json!("2026-12-28 23:10:30Z"),
            "`expires_at`",
        ),
        (
            CHANGE,
            ACCEPT,
            "/expires_at",
            json!("2026-12-28T23:10Z"),
            "`expires_at`",
        ),
        (
            CHANGE,
            ACCEPT,
            "/expires_at",
            json!("2026-12-28T23:10:30.Z"),
            "`expires_at`",
        ),
        (
            CHANGE,
            ACCEPT,
            "/expires_at",
            json!("2026-13-28T23:10:30Z"),
            "`expires_at`",
        ),
        (
            CHANGE,
            ACCEPT,
            "/expires_at",
            json!(1_798_499_430),
            "`expires_at`",
        ),
        (CHANGE, EDIT, "/seen/title", Value::Null, "`title`"),
        (CHANGE, EDIT, "/args/fields/points", json!(101), "`points`"),
        (CHANGE, CREATE, "/args/sprint", json!(3), "`sprint`"),
        (CHANGE, CREATE, "/args/fields/title", json!(" "), "`title`"),
        (
            CHANGE,
            CREATE,
            "/args/fields/title",
            json!("a\nb"),
            "`title`",
        ),
        (CHANGE, CREATE, "/args/fields/kind", json!("epic"), "`kind`"),
        (
            CHANGE,
            CREATE,
            "/args/fields/priority",
            json!(0),
            "`priority`",
        ),
        (
            CHANGE,
            CREATE,
            "/args/fields/priority",
            json!("2"),
            "`priority`",
        ),
        (
            CHANGE,
            CREATE,
            "/args/fields/points",
            json!(1.5),
            "`points`",
        ),
        (
            CHANGE,
            CREATE,
            "/args/fields/difficulty",
            json!("tricky"),
            "`difficulty`",
        ),
        (
            CHANGE,
            CREATE,
            "/args/fields/labels",
            Value::Null,
            "`labels`",
        ),
        (
            CHANGE,
            CREATE,
            "/args/fields/labels",
            json!([1]),
            "`labels`",
        ),
        (
            CHANGE,
            CREATE,
            "/args/fields/due_on",
            json!("20270131"),
            "`due_on`",
        ),
        (
            CHANGE,
            CREATE,
            "/args/fields/spent_minutes",
            json!(-1),
            "`spent_minutes`",
        ),
        (
            CHANGE,
            CREATE,
            "/args/fields/machine",
            json!(""),
            "`machine`",
        ),
        (
            CHANGE,
            CREATE,
            "/args/fields/description",
            json!(1),
            "`description`",
        ),
        (
            CHANGED,
            CHANGED_ONE,
            "/status",
            json!("in progress"),
            "`status`",
        ),
        (
            CHANGED,
            CHANGED_ONE,
            "/status",
            json!("done"),
            "stays in Review",
        ),
        (CHANGED, CHANGED_ONE, "/next", json!("reviewing"), "`next`"),
        (
            CHANGED,
            CHANGED_ONE,
            "/next",
            json!("returning"),
            "does not come after",
        ),
        (
            CHANGED,
            CHANGED_ONE,
            "/last_entry",
            json!("4182"),
            "`last_entry`",
        ),
        (
            CHANGED,
            CHANGED_ONE,
            "/last_entry",
            Value::Null,
            "`last_entry`",
        ),
        (NOT_CHANGED, STALE, "/last_entry", json!(0), "`last_entry`"),
        (
            NOT_CHANGED,
            LEFT_OUT,
            "/last_entry",
            json!(1.5),
            "`last_entry`",
        ),
        (
            NOT_CHANGED,
            REFUSED,
            "/last_entry",
            json!(4182),
            "no `last_entry`",
        ),
        (CHANGED, CHANGED_ONE, "/notes", Value::Null, "`notes`"),
        (
            CHANGED,
            CHANGED_ONE,
            "/notes",
            json!(["one\ntwo"]),
            "`notes`",
        ),
        (CHANGED, CHANGED_ONE, "/key", json!("S-13"), "`key` is not"),
        (
            CHANGED,
            CHANGED_ONE,
            "/message",
            json!("another"),
            "no request",
        ),
        (
            CHANGED,
            WITH_NOTE,
            "/next",
            json!("merging"),
            "does not come after",
        ),
        (NOT_CHANGED, REFUSED, "/code", json!("busy"), "`code`"),
        (
            NOT_CHANGED,
            REFUSED,
            "/code",
            json!("stale"),
            "`now` is missing",
        ),
        (NOT_CHANGED, REFUSED, "/reason", json!(""), "`reason`"),
        (NOT_CHANGED, REFUSED, "/key", json!("S-13"), "`key` is not"),
        (NOT_CHANGED, REFUSED, "/now", json!({}), "no `now`"),
        (
            NOT_CHANGED,
            STALE,
            "/code",
            json!("refused"),
            "no `last_entry`",
        ),
        (NOT_CHANGED, STALE, "/now", json!({}), "`now` is empty"),
        (
            NOT_CHANGED,
            STALE,
            "/now",
            json!({ "priority": 1 }),
            "`priority`",
        ),
        (
            NOT_CHANGED,
            STALE,
            "/now",
            json!({ "status": "gone" }),
            "`status`",
        ),
        (
            NOT_CHANGED,
            STALE,
            "/now",
            json!({ "status": "review" }),
            "as the human has seen it",
        ),
        (
            NOT_CHANGED,
            STALE,
            "/now",
            json!({ "archived": false }),
            "`archived`",
        ),
        (
            NOT_CHANGED,
            STALE,
            "/now",
            json!({ "sprint": "m4" }),
            "`sprint`",
        ),
        (
            NOT_CHANGED,
            LEFT_OUT,
            "/now/title",
            json!("登录 "),
            "as the human has seen it",
        ),
        (
            NOT_CHANGED,
            LEFT_OUT,
            "/now/description",
            json!("别的"),
            "not left out",
        ),
        (
            NOT_CHANGED,
            LEFT_OUT,
            "/left_out",
            json!([]),
            "`left_out` is empty",
        ),
        (
            NOT_CHANGED,
            LEFT_OUT,
            "/left_out",
            json!(["priority"]),
            "not left out",
        ),
        (
            NOT_CHANGED,
            LEFT_OUT,
            "/left_out",
            json!(["acceptance"]),
            "not left out",
        ),
        (
            NOT_CHANGED,
            LEFT_OUT,
            "/left_out",
            json!("description"),
            "`left_out`",
        ),
    ] {
        let mut payload = example(text);
        set(&mut payload, path, Some(value));
        let problem = checked(kind, &payload).expect_err(path);
        assert!(problem.contains(expected), "{path}: {problem}");
    }

    let is = |status: &str| json!({ "status": status });
    for (action, args, seen, expected) in [
        (
            "rework",
            json!({ "reason": " " }),
            example(ACCEPT)["seen"].clone(),
            "`reason`",
        ),
        ("move", json!({ "to": "done" }), is("review"), "`to`"),
        ("move", json!({ "to": "blocked" }), is("ready"), "`to`"),
        ("block", json!({ "reason": 1 }), is("ready"), "`reason`"),
        ("rank", json!({ "before": null }), is("ready"), "`before`"),
        (
            "add_to_sprint",
            json!({ "sprint": null }),
            is("ready"),
            "`sprint`",
        ),
        (
            "add_dependency",
            json!({ "on": ["S-1"] }),
            is("ready"),
            "`on`",
        ),
    ] {
        let problem = checked(CHANGE, &request(action, args, seen)).expect_err(action);
        assert!(problem.contains(expected), "{action}: {problem}");
    }

    // Neither an item that is to be archived nor a new one is in the way by being archived.
    for (about, key) in [(ARCHIVES, Some("S-12")), (CREATES, None)] {
        let mut answer = example(STALE);
        set(&mut answer, "/key", key.map(Value::from));
        set(&mut answer, "/last_entry", key.map(|_| json!(4183)));
        (answer["message"], answer["now"]) = (json!(about), json!({ "archived": true }));
        let problem = checked(NOT_CHANGED, &answer).expect_err(about);
        assert!(problem.contains("`archived`"), "{problem}");
    }
}

/// The main machine answers `changed` if the item is as wanted already. Only `move` and `edit` say
/// in the request how that is, and `now` may have something else that is in the way.
#[test]
fn what_is_as_wanted_already_is_not_stale() {
    let is = |status: &str| json!({ "status": status });
    let moves = request("move", json!({ "to": "ready" }), is("backlog"));
    let one = request(
        "edit",
        json!({ "fields": { "priority": 1 } }),
        json!({ "priority": 3 }),
    );
    let two = request(
        "edit",
        json!({ "fields": { "title": "验证码", "description": null } }),
        json!({ "title": "登录", "description": "原来的" }),
    );
    let blocks = request("block", json!({ "reason": null }), is("ready"));
    let check_stale = |request: &Value, now: &Value, left_out: Option<Value>| {
        let mut answer = example(STALE);
        answer["now"] = now.clone();
        set(&mut answer, "/left_out", left_out);
        let asked = [message(CHANGE, ACCEPTS, request)];
        check_after(&asked, &message(NOT_CHANGED, "another", &answer))
    };

    for (request, now) in [
        (&moves, is("ready")),
        (&one, json!({ "priority": 1 })),
        (&two, json!({ "title": "验证码", "description": null })),
        // The other field is as the human has seen it, so it can be written.
        (&two, json!({ "title": " 验证码\n" })),
        (&two, json!({ "description": null })),
    ] {
        let problem = check_stale(request, &now, None).expect_err("as wanted");
        assert_eq!(problem, "`now`: all of it is as wanted already", "{now}");
    }

    for (request, now) in [
        (&moves, is("in_progress")),
        (&moves, json!({ "archived": true })),
        (&moves, json!({ "archived": true, "status": "ready" })),
        (&one, json!({ "priority": 2 })),
        (&one, json!({ "archived": true, "priority": 1 })),
        (&two, json!({ "title": "验证码", "description": "别的" })),
        // Blocking it once more has another reason.
        (&blocks, is("blocked")),
    ] {
        assert_eq!(check_stale(request, &now, None), Ok(()), "{now}");
    }
    let (now, left_out) = (json!({ "title": "验证码" }), json!(["description"]));
    assert_eq!(check_stale(&two, &now, Some(left_out)), Ok(()));
}

/// No sprint is in the way of an item that is to be in none. Another one is if the request names it.
#[test]
fn a_new_item_for_the_backlog_does_not_depend_on_the_active_sprint() {
    let check_create = |wanted: Value, now: Value| {
        let mut create = example(CREATE);
        create["args"] = json!({ "sprint": wanted, "fields": { "title": "later" } });
        let asked = [message(CHANGE, CREATES, &create)];
        assert_eq!(check_after(&[], &asked[0]), Ok(()), "{create}");
        let answer = json!({
            "format": 1, "message": CREATES, "code": "stale", "reason": "another sprint",
            "now": { "sprint": now },
        });
        check_after(&asked, &message(NOT_CHANGED, "another", &answer))
    };
    for now in [json!("m3"), Value::Null] {
        let problem = check_create(Value::Null, now).expect_err("for the backlog");
        assert!(problem.contains("`sprint`"), "{problem}");
    }
    for now in [json!("m3"), Value::Null] {
        assert_eq!(check_create(json!("m2"), now), Ok(()));
    }
}

/// Every object that has some of these fields, with one of their values each, or all of them.
fn objects(fields: &[(&str, Vec<Value>)], has_all: bool) -> Vec<Value> {
    fields
        .iter()
        .fold(vec![json!({})], |objects, (name, values)| {
            let mut with = Vec::new();
            for object in &objects {
                for value in values {
                    let mut object = object.clone();
                    object[*name] = value.clone();
                    with.push(object);
                }
            }
            if !has_all {
                with.extend(objects);
            }
            with
        })
}

/// What `now` can say by the protocol if the request finds this `item` and this active `sprint`.
/// Nothing if the answer is another one than `stale`.
fn stale(request: &Value, item: &Value, is_archived: bool, sprint: &Value) -> Vec<Value> {
    let (args, seen) = (&request["args"], &request["seen"]);
    let action = request["action"].as_str().expect("an action");
    let mut now = json!({});
    if args["sprint"].is_string() && args["sprint"] != *sprint {
        now["sprint"] = sprint.clone();
    }
    if is_archived && !["archive", "unarchive", "create"].contains(&action) {
        now["archived"] = json!(true);
    }
    let wanted = match action {
        "move" => json!({ "status": args["to"] }),
        "edit" => args["fields"].clone(),
        _ => json!({}),
    };
    let fields = seen.as_object().expect("an object").iter();
    let differ = fields.filter(|(name, value)| item[*name] != **value);
    let (as_wanted, others): (Vec<_>, Vec<_>) = (differ.map(|(name, _)| name))
        .partition(|name| wanted.get(name.as_str()) == Some(&item[*name]));
    if now == json!({}) && others.is_empty() {
        return Vec::new();
    }
    for name in others {
        now[name] = item[name].clone();
    }
    // The protocol leaves open whether what is as wanted is named next to what is not.
    let mut with_all = now.clone();
    for name in as_wanted {
        with_all[name] = item[name].clone();
    }
    vec![now, with_all]
}

/// The stand-in takes those answers that some board could have given, and no other.
#[test]
fn a_stale_answer_fits_to_its_request() {
    let (at, later) = ("2026-12-28T22:47:03Z", "2026-12-28T23:09:41Z");
    let values = |name: &str| match name {
        "status" => vec![json!("backlog"), json!("ready"), json!("review")],
        "since" | "reported_at" => vec![json!(at), json!(later), Value::Null],
        "title" => vec![json!("登录"), json!("验证码"), json!("别的")],
        "priority" => vec![json!(3), json!(1), json!(2)],
        _ => panic!("{name}"),
    };
    let sprints = [Value::Null, json!("m3-login"), json!("m4")];
    let (review, backlog) = (
        example(ACCEPT)["seen"].clone(),
        json!({ "status": "backlog" }),
    );
    let (in_sprint, on) = (json!({ "sprint": "m3-login" }), json!({ "on": "S-11" }));
    let new = |sprint: Value| json!({ "sprint": sprint, "fields": { "title": "验证码" } });
    let mut wrong = Vec::new();
    for (action, args, seen) in [
        ("accept", json!({}), review.clone()),
        ("rework", json!({ "reason": "no" }), review),
        ("move", json!({ "to": "ready" }), backlog.clone()),
        ("block", json!({ "reason": null }), backlog.clone()),
        ("unblock", json!({ "reason": null }), backlog.clone()),
        ("add_to_sprint", in_sprint.clone(), backlog.clone()),
        ("remove_from_sprint", in_sprint, backlog.clone()),
        ("rank", json!({ "before": "S-9" }), backlog.clone()),
        ("archive", json!({}), backlog.clone()),
        ("unarchive", json!({}), backlog.clone()),
        ("add_dependency", on.clone(), backlog.clone()),
        ("remove_dependency", on, backlog),
        (
            "edit",
            json!({ "fields": { "title": "验证码" } }),
            json!({ "title": "登录" }),
        ),
        (
            "edit",
            json!({ "fields": { "title": "验证码", "priority": 1 } }),
            json!({ "title": "登录", "priority": 3 }),
        ),
        ("create", new(json!("m3-login")), json!({})),
        ("create", new(Value::Null), json!({})),
    ] {
        let mut request = request(action, args, seen);
        if action == "create" {
            set(&mut request, "/key", None);
        }
        let asked = [message(CHANGE, ACCEPTS, &request)];
        assert_eq!(check_after(&[], &asked[0]), Ok(()), "{request}");

        let seen = request["seen"].as_object().expect("an object");
        let mut fields: Vec<_> = seen.keys().map(|name| (&**name, values(name))).collect();
        let mut possible = Vec::new();
        for item in objects(&fields, true) {
            // The board says since when an item is in Review.
            if item["status"] == "review" && item.get("since") == Some(&Value::Null) {
                continue;
            }
            for is_archived in [false, true] {
                for sprint in &sprints {
                    possible.extend(stale(&request, &item, is_archived, sprint));
                }
            }
        }

        // With what this request has not seen as well.
        for name in ["status", "title"] {
            if !seen.contains_key(name) {
                fields.push((name, values(name)[..1].to_vec()));
            }
        }
        fields.push(("archived", vec![json!(true), json!(false)]));
        fields.push(("sprint", sprints.to_vec()));
        for now in objects(&fields, false) {
            let mut answer = example(STALE);
            set(&mut answer, "/key", request.get("key").cloned());
            let last = request.get("key").map(|_| json!(4183));
            set(&mut answer, "/last_entry", last);
            answer["now"] = now.clone();
            let is_taken = check_after(&asked, &message(NOT_CHANGED, "another", &answer)).is_ok();
            if is_taken != possible.contains(&now) {
                wrong.push(format!(
                    "{action} {}: {now}, taken: {is_taken}",
                    request["args"]
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} are wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// A right text at the wrong time, or from somebody else.
#[test]
fn a_message_that_nobody_expects_is_not_as_agreed() {
    let (request, answer) = (example(ACCEPT), example(CHANGED_ONE));
    let wrong = |kind: &str, payload: &Value, change: fn(&mut Message)| {
        let mut message = message(kind, "another", payload);
        change(&mut message);
        check_after(&asked(), &message).expect_err("wrong")
    };
    for (kind, payload) in [(CHANGE, &request), (CHANGED, &answer)] {
        let problem = wrong(kind, payload, |it| it.file = Some("a".repeat(64)));
        assert_eq!(problem, "it has a file");
        let problem = wrong(kind, payload, |it| {
            (it.from, it.to) = (it.to.clone(), it.from.clone());
        });
        assert_eq!(problem, "the main machine answers, and the others ask");
        let problem = wrong(kind, payload, |it| it.payload = "[]".to_string());
        assert_eq!(problem, "the payload is no object");
    }
    // It has asked nothing, or not about this board.
    for change in [
        (|it| it.to = "m_air".to_string()) as fn(&mut Message),
        |it| it.board = "b_2".to_string(),
    ] {
        let problem = wrong(CHANGED, &answer, change);
        assert!(problem.contains("no request of the machine"), "{problem}");
    }

    // One answer to each request.
    let mut earlier = asked();
    earlier.push(message(CHANGED, "first", &example(WITH_NOTE)));
    let after = |kind: &str, text: &str| {
        let answer = message(kind, "second", &example(text));
        check_after(&earlier, &answer)
    };
    assert_eq!(after(CHANGED, CHANGED_ONE), Ok(()));
    assert_eq!(after(NOT_CHANGED, REFUSED), Ok(()));
    let again = Err("the request was answered before".to_string());
    assert_eq!(after(CHANGED, WITH_NOTE), again);
}

/// As with a Hub that refuses it: nobody gets it, and a test that waits for the answer fails.
#[test]
fn the_stand_in_for_the_hub_refuses_what_is_not_as_agreed() {
    let mut pair = Pair::new();
    let archive = pair.payload("S-7", "archive", json!({}), json!({ "status": "done" }));
    let mut wrong = archive.clone();
    wrong["args"]["force"] = json!(true);
    let is_taken = |pair: &Pair, id: &str| pair.hub.messages().iter().any(|it| it.id == id);

    let refused = pair.send(wrong.clone());
    assert!(!is_taken(&pair, &refused));
    let taken = pair.send(archive);
    assert!(is_taken(&pair, &taken));
    pair.hub.leave_unchecked(CHANGE);
    let taken = pair.send(wrong);
    assert!(is_taken(&pair, &taken));
}
