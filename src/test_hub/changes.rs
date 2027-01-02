//! What the protocol says about the messages with which a Machine has the Main Machine change its
//! board: `change`, and the answers `changed` and `not_changed`.
//!
//! A real Hub does not look into messages, and whoever gets one may pass over what is wrong with it.
//! Here a test notices if both sides have the same mistake. So this goes by the protocol alone and
//! uses nothing of the product.

use jiff::civil::Date;
use jiff::{SignedDuration, Timestamp};
use serde_json::{Map, Value, json};

use super::Message;

type Fields = Map<String, Value>;

/// The error says what is not as in the protocol.
type Checked = Result<(), String>;

/// A field, and what its value has to be.
type Field = (&'static str, fn(&Value) -> bool);

const ANSWERS: [&str; 2] = ["changed", "not_changed"];

const STATUSES: [&str; 7] = [
    "backlog",
    "ready",
    "in_progress",
    "blocked",
    "review",
    "done",
    "cancelled",
];

/// An item gets to the other two with `accept` and `block`.
const MOVES_TO: [&str; 5] = ["backlog", "ready", "in_progress", "review", "cancelled"];

const KINDS: [&str; 6] = ["story", "task", "bug", "infra", "spike", "improvement"];

const CODES: [&str; 7] = [
    "not_allowed",
    "stale",
    "refused",
    "no_item",
    "no_board",
    "not_supported",
    "failed",
];

/// What `edit` and `create` can set.
const OF_ITEM: [Field; 13] = [
    ("title", is_line),
    ("kind", |it| is_one_of(it, &KINDS)),
    ("priority", |it| is_number(it, 1, 5)),
    ("points", |it| it.is_null() || is_number(it, 0, 100)),
    ("difficulty", |it| {
        it.is_null() || is_one_of(it, &["easy", "medium", "hard"])
    }),
    ("labels", |it| {
        it.as_array()
            .is_some_and(|labels| labels.iter().all(Value::is_string))
    }),
    ("external_ref", is_text_or_null),
    ("due_on", |it| it.is_null() || is_date(it)),
    ("estimate_minutes", |it| {
        it.is_null() || is_number(it, 0, u64::MAX)
    }),
    ("spent_minutes", |it| {
        it.is_null() || is_number(it, 0, u64::MAX)
    }),
    ("machine", |it| it.is_null() || is_filled(it)),
    ("description", is_text_or_null),
    ("acceptance", is_text_or_null),
];

/// What may be too long for an answer.
const LONG: [&str; 2] = ["description", "acceptance"];

/// The clocks are compared to within the time that a request takes.
const VALID_FOR: SignedDuration = SignedDuration::from_secs(32);

/// The Machine that has sent a message, as the Hub knows it.
pub struct Sender<'a> {
    pub name: &'a str,
    pub is_main: bool,
}

/// Whether the protocol has messages of this kind, and they are checked here.
pub fn is_about_change(kind: &str) -> bool {
    kind == "change" || ANSWERS.contains(&kind)
}

/// Check a message for which [`is_about_change`] holds. `earlier` are those that the Hub has got
/// before, and `now` is by its clock.
pub fn check(
    message: &Message,
    sender: &Sender<'_>,
    earlier: &[Message],
    now: Timestamp,
) -> Checked {
    ensure(message.file.is_none(), || "it has a file".to_string())?;
    let payload = message.contents();
    let payload = object("the payload", &payload)?;
    ensure(
        payload.get("format").is_none_or(|it| *it == json!(1)),
        || "`format` is not 1".to_string(),
    )?;
    let is_request = message.kind == "change";
    ensure(sender.is_main != is_request, || {
        "the main machine answers, and the others ask".to_string()
    })?;
    if is_request {
        return check_request(payload, sender.name, now);
    }
    check_answer(message, payload, earlier)
}

fn check_request(payload: &Fields, machine: &str, now: Timestamp) -> Checked {
    let mut fields: Vec<Field> = vec![
        ("format", Value::is_number),
        ("machine", is_filled),
        ("expires_at", is_time),
        ("action", is_filled),
        ("args", Value::is_object),
        ("seen", Value::is_object),
    ];
    // Nobody knows the number of a new item yet.
    if payload.get("action") != Some(&json!("create")) {
        fields.push(("key", is_filled));
    }
    check_fields("the request", payload, &fields)?;
    ensure(payload["machine"] == machine, || {
        format!("`machine` is not {machine}, which has sent it")
    })?;
    let until = payload["expires_at"].as_str().map(str::parse::<Timestamp>);
    ensure(
        until.is_some_and(|until| until.is_ok_and(|until| until <= now + VALID_FOR)),
        || "`expires_at` is more than 30 seconds away".to_string(),
    )?;

    let args = object("`args`", &payload["args"])?;
    let seen = object("`seen`", &payload["seen"])?;
    let action = payload["action"].as_str().unwrap_or_default();
    check_fields("`args`", args, args_of(action, args)?)?;
    if let Some(fields) = args.get("fields") {
        check_item(action, object("`fields`", fields)?, seen)?;
    }
    if action == "edit" {
        return Ok(());
    }
    check_fields("`seen`", seen, seen_of(action))?;
    check_since(|name| seen.get(name))
}

/// Check the `status` and the `since` of an item. The board moves it to Review, and says when.
fn check_since<'a>(field: impl Fn(&str) -> Option<&'a Value>) -> Checked {
    let is_in_review = field("status") == Some(&json!("review"));
    ensure(
        !is_in_review || field("since") != Some(&Value::Null),
        || "`since` is missing for an item in Review".to_string(),
    )
}

/// What the `args` of an action have to be.
fn args_of(action: &str, args: &Fields) -> Result<&'static [Field], String> {
    Ok(match action {
        "accept" | "archive" | "unarchive" => &[],
        "rework" => &[("reason", is_filled)],
        "move" => &[("to", |it| is_one_of(it, &MOVES_TO))],
        "block" | "unblock" => &[("reason", is_text_or_null)],
        "add_to_sprint" | "remove_from_sprint" => &[("sprint", is_filled)],
        // Only one of the two.
        "rank" if args.contains_key("after") => &[("after", is_filled)],
        "rank" => &[("before", is_filled)],
        "edit" => &[("fields", Value::is_object)],
        "create" => &[
            ("sprint", |it| it.is_null() || is_filled(it)),
            ("fields", Value::is_object),
        ],
        "add_dependency" | "remove_dependency" => &[("on", is_filled)],
        _ => return Err(format!("there is no action {action:?}")),
    })
}

/// What the human has `seen` before they ask for an action, other than `edit`.
fn seen_of(action: &str) -> &'static [Field] {
    match action {
        "create" => &[],
        "accept" | "rework" => &[
            ("status", is_status),
            ("since", |it| it.is_null() || is_time(it)),
            ("reported_at", |it| it.is_null() || is_time(it)),
        ],
        _ => &[("status", is_status)],
    }
}

/// Check the fields that `edit` or `create` set.
fn check_item(action: &str, fields: &Fields, seen: &Fields) -> Checked {
    check_known("`fields`", fields, &OF_ITEM)?;
    if action == "create" {
        return ensure(fields.contains_key("title"), || {
            "`fields`: `title` is missing".to_string()
        });
    }
    ensure(!fields.is_empty(), || "`fields` is empty".to_string())?;
    check_known("`seen`", seen, &OF_ITEM)?;
    let has_same = fields.len() == seen.len() && fields.keys().all(|it| seen.contains_key(it));
    ensure(has_same, || {
        "`seen` and `fields` do not have the same fields".to_string()
    })
}

fn check_answer(message: &Message, payload: &Fields, earlier: &[Message]) -> Checked {
    let about = payload.get("message").and_then(Value::as_str);
    let about = about.ok_or("the answer: `message` is missing")?;
    let asked = earlier.iter().find(|it| {
        it.id == about
            && it.kind == "change"
            && it.board == message.board
            && (&it.from, &it.to) == (&message.to, &message.from)
    });
    let asked = asked.ok_or("`message` is no request of the machine that gets the answer")?;
    let mut answers = earlier.iter().filter(|it| ANSWERS.contains(&&*it.kind));
    ensure(!answers.any(|it| it.contents()["message"] == about), || {
        "the request was answered before".to_string()
    })?;

    // What was wrong with the request is no reason to answer in another form.
    let request = asked.contents();
    if message.kind == "changed" {
        return check_changed(payload, &request);
    }
    let is_stale = payload.get("code") == Some(&json!("stale"));
    let mut fields: Vec<Field> = vec![
        ("format", Value::is_number),
        ("message", is_filled),
        ("code", |it| is_one_of(it, &CODES)),
        ("reason", is_filled),
    ];
    if request.get("key").is_some() {
        fields.push(("key", is_filled));
    }
    if is_stale {
        fields.push(("now", Value::is_object));
    }
    if is_stale && payload.contains_key("left_out") {
        fields.push(("left_out", Value::is_array));
    }
    if is_stale && request.get("key").is_some() {
        fields.extend(last_entry(payload));
    }
    check_fields("the answer", payload, &fields)?;
    check_key(payload, &request)?;
    match is_stale {
        true => check_now(payload, &request),
        false => Ok(()),
    }
}

/// The last entry in the history of the item. An older main machine does not say it.
fn last_entry(payload: &Fields) -> Option<Field> {
    let is_number: Field = ("last_entry", |it| is_number(it, 1, u64::MAX));
    payload.contains_key("last_entry").then_some(is_number)
}

/// The answer is about the same item. `null` stands for none in both.
fn check_key(payload: &Fields, request: &Value) -> Checked {
    let key = payload.get("key").unwrap_or(&Value::Null);
    ensure(*key == request["key"], || {
        "`key` is not that of the request".to_string()
    })
}

fn check_changed(payload: &Fields, request: &Value) -> Checked {
    let mut fields: Vec<Field> = vec![
        ("format", Value::is_number),
        ("key", is_filled),
        ("message", is_filled),
        ("status", is_status),
        ("next", |it| {
            it.is_null() || is_one_of(it, &["checking", "merging", "returning"])
        }),
        ("notes", |it| {
            it.as_array().is_some_and(|notes| notes.iter().all(is_line))
        }),
    ];
    fields.extend(last_entry(payload));
    check_fields("the answer", payload, &fields)?;
    let action = &request["action"];
    // Only the answer says which number a new item has.
    if action != "create" {
        check_key(payload, request)?;
    }
    let Some(next) = payload["next"].as_str() else {
        return Ok(());
    };
    let comes_after = match next {
        "returning" => "rework",
        _ => "accept",
    };
    ensure(action == comes_after, || {
        format!("{next} does not come after {action}")
    })?;
    ensure(payload["status"] == "review", || {
        format!("the item stays in Review while it is {next}")
    })
}

/// Check what a `stale` answer says about the item or the board as it is now.
fn check_now(payload: &Fields, request: &Value) -> Checked {
    let now = object("`now`", &payload["now"])?;
    let (args, seen) = (&request["args"], &request["seen"]);
    let action = request["action"].as_str().unwrap_or_default();
    let fields = match action {
        "edit" => &OF_ITEM[..],
        _ => seen_of(action),
    };
    for (name, value) in now {
        let (is_right, before) = match &**name {
            "archived" if !["archive", "unarchive", "create"].contains(&action) => {
                (*value == json!(true), None)
            }
            "sprint" => {
                // `null` is for a new item in the Backlog, which no sprint is in the way of.
                let wanted = args.get("sprint").filter(|sprint| !sprint.is_null());
                let is_sprint = value.is_null() || is_filled(value);
                (wanted.is_some() && is_sprint, wanted)
            }
            _ => {
                let field = fields.iter().find(|(known, _)| known == name);
                let is_right = field.is_some_and(|(_, fits)| fits(value));
                (seen.get(name).is_some() && is_right, seen.get(name))
            }
        };
        ensure(is_right, || {
            format!("`now`: {value} is no `{name}` that the request has seen")
        })?;
        ensure(before.is_none_or(|before| !is_same(before, value)), || {
            format!("`now`: `{name}` is as the human has seen it")
        })?;
    }
    check_since(|name| now.get(name).or_else(|| seen.get(name)))?;

    let Some(left_out) = payload.get("left_out") else {
        ensure(!now.is_empty(), || "`now` is empty".to_string())?;
        // Then the main machine has nothing to write, or only the other fields of an edit, and
        // answers `changed`. What was left out may be anything.
        let is_as_wanted = (now.iter()).all(|(name, value)| is_wanted(action, args, name, value));
        return ensure(!is_as_wanted, || {
            "`now`: all of it is as wanted already".to_string()
        });
    };
    let names = left_out.as_array().map(Vec::as_slice).unwrap_or_default();
    ensure(!names.is_empty(), || "`left_out` is empty".to_string())?;
    for (index, name) in names.iter().enumerate() {
        let is_right = is_one_of(name, &LONG)
            && name
                .as_str()
                .is_some_and(|name| seen.get(name).is_some() && !now.contains_key(name))
            && !names[..index].contains(name);
        ensure(is_right, || format!("`left_out`: {name} is not left out"))?;
    }
    Ok(())
}

/// Whether a field of an item has the `value` already that the request wants it to have. For the
/// other actions, the protocol does not count that, or an answer does not show it.
fn is_wanted(action: &str, args: &Value, name: &str, value: &Value) -> bool {
    let wanted = match (action, name) {
        ("move", "status") => args.get("to"),
        ("edit", _) => args["fields"].get(name),
        _ => None,
    };
    wanted.is_some_and(|wanted| is_same(wanted, value))
}

/// Blanks around a text do not matter.
fn is_same(one: &Value, other: &Value) -> bool {
    match (one, other) {
        (Value::String(one), Value::String(other)) => one.trim() == other.trim(),
        _ => one == other,
    }
}

fn ensure(is_right: bool, problem: impl FnOnce() -> String) -> Checked {
    match is_right {
        true => Ok(()),
        false => Err(problem()),
    }
}

fn object<'a>(what: &str, value: &'a Value) -> Result<&'a Fields, String> {
    let fields = value.as_object();
    fields.ok_or_else(|| format!("{what} is no object"))
}

/// Check that an object has all of these fields, and no other.
fn check_fields(what: &str, object: &Fields, fields: &[Field]) -> Checked {
    for (name, _) in fields {
        ensure(object.contains_key(*name), || {
            format!("{what}: `{name}` is missing")
        })?;
    }
    check_known(what, object, fields)
}

/// Check that an object has only fields that there are.
fn check_known(what: &str, object: &Fields, fields: &[Field]) -> Checked {
    for (name, value) in object {
        let field = fields.iter().find(|(known, _)| known == name);
        let (_, fits) = field.ok_or_else(|| format!("{what}: there is no `{name}` here"))?;
        ensure(fits(value), || {
            format!("{what}: `{name}` cannot be {value}")
        })?;
    }
    Ok(())
}

fn is_one_of(value: &Value, known: &[&str]) -> bool {
    value.as_str().is_some_and(|it| known.contains(&it))
}

fn is_status(value: &Value) -> bool {
    is_one_of(value, &STATUSES)
}

fn is_number(value: &Value, least: u64, most: u64) -> bool {
    value
        .as_u64()
        .is_some_and(|it| (least..=most).contains(&it))
}

fn is_text_or_null(value: &Value) -> bool {
    value.is_null() || value.is_string()
}

/// A text that says something.
fn is_filled(value: &Value) -> bool {
    value.as_str().is_some_and(|it| !it.trim().is_empty())
}

/// The same in one line. Blanks around it do not matter.
fn is_line(value: &Value) -> bool {
    let has_more = |text: &str| text.trim().contains(['\n', '\r']);
    is_filled(value) && !value.as_str().is_some_and(has_more)
}

/// A day, such as `2027-01-31`.
fn is_date(value: &Value) -> bool {
    let is_written_so = |text: &str| {
        let date = text.parse::<Date>();
        date.is_ok_and(|date| date.to_string() == text)
    };
    value.as_str().is_some_and(is_written_so)
}

/// A time in UTC by RFC 3339, such as `2026-12-28T23:10:00Z`. The seconds may have decimals.
fn is_time(value: &Value) -> bool {
    let is_written_so = |text: &str| {
        let Some((seconds, decimals)) = text
            .strip_suffix('Z')
            .and_then(|text| text.split_at_checked(19))
        else {
            return false;
        };
        let is_in_place = seconds.char_indices().all(|(index, it)| match index {
            4 | 7 => it == '-',
            10 => it == 'T',
            13 | 16 => it == ':',
            _ => it.is_ascii_digit(),
        });
        let digits = decimals.strip_prefix('.');
        let are_decimals = decimals.is_empty()
            || digits.is_some_and(|it| !it.is_empty() && it.bytes().all(|it| it.is_ascii_digit()));
        is_in_place && are_decimals && text.parse::<Timestamp>().is_ok()
    };
    value.as_str().is_some_and(is_written_so)
}
