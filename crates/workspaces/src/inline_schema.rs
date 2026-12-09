//! A question's JSON Schema on an agent's command line.
//!
//! Some agents take the schema as an argument, and a system takes only so much there: Windows
//! 32,767 characters for the whole command line, Linux 131,072 bytes for one argument. The first
//! cut's schema reaches Windows' limit once a workspace's library is full and a video has many
//! clips.
//!
//! Most of what grows are lists of ids: the images a layer may show, the music a cut may play.
//! A step that reads an answer against its own list, and leaves out what names an id it didn't
//! offer, builds that list with [`checked`]. A schema that doesn't fit is given without such
//! lists, longest first, so the agent loses a check the step makes anyway. A list whose step
//! fails on an unknown id, such as a cut's clip, is never left out.
//!
//! The schema written to a file, for agents that read one, is always whole.

use serde::Serialize;
use serde_json::{Value, json};

/// Marks a list built with [`checked`]. Never sent: [`unmarked`] takes it out.
const CHECKED: &str = "x-checked";

/// What Windows takes on one command line, the program's path included.
const WINDOWS_LINE: usize = 32_767;
/// Kept on a Windows line for the program's path and, when it is started through another
/// program, its script's: each at most 260 characters unless long paths are turned on.
const PROGRAM_ROOM: usize = 1_024;
/// What Linux takes as one argument, its ending included. macOS takes more.
const UNIX_ARGUMENT: usize = 131_072;

pub(crate) const TOO_LONG: &str = "This question is too long for the agent's command line";

/// The schema of one of `ids`, for a step that leaves out what names any other.
pub(crate) fn checked(ids: impl Serialize) -> Value {
    json!({"enum": ids, CHECKED: true})
}

/// The schema as it is sent, and where its checked lists are, as JSON pointers to the objects
/// that hold them.
pub(crate) fn unmarked(mut schema: Value) -> (Value, Vec<String>) {
    fn visit(value: &mut Value, pointer: &mut String, found: &mut Vec<String>) {
        let length = pointer.len();
        match value {
            Value::Object(object) => {
                if object.remove(CHECKED).is_some() && object.contains_key("enum") {
                    found.push(pointer.clone());
                }
                for (key, item) in object {
                    pointer.push('/');
                    pointer.push_str(&key.replace('~', "~0").replace('/', "~1"));
                    visit(item, pointer, found);
                    pointer.truncate(length);
                }
            }
            Value::Array(items) => {
                for (index, item) in items.iter_mut().enumerate() {
                    pointer.push_str(&format!("/{index}"));
                    visit(item, pointer, found);
                    pointer.truncate(length);
                }
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    visit(&mut schema, &mut String::new(), &mut found);
    (schema, found)
}

/// How long an argument is on a Windows command line, at most: quotes around it, a backslash
/// before each quote and each backslash, and the space after it.
pub(crate) fn on_windows_line(arg: &str) -> usize {
    arg.len() + arg.matches(['"', '\\']).count() + 3
}

/// The room Windows leaves a schema beside a program's other arguments, measured as
/// [`on_windows_line`] does.
pub(crate) fn windows_room<'a>(others: impl IntoIterator<Item = &'a str>) -> usize {
    (WINDOWS_LINE - PROGRAM_ROOM).saturating_sub(others.into_iter().map(on_windows_line).sum())
}

/// The room this system leaves a schema beside a program's other arguments. Every system is
/// measured as Windows is, to keep one rule; elsewhere that only counts a little more than the
/// argument takes.
pub(crate) fn room_beside<'a>(others: impl IntoIterator<Item = &'a str>) -> usize {
    if cfg!(windows) {
        windows_room(others)
    } else {
        UNIX_ARGUMENT - 1
    }
}

/// The schema as text that takes at most `room`: whole when it fits, otherwise with the longest
/// of its checked `lists` left open. `None` when it is too long even without them.
pub(crate) fn fitting(schema: &Value, lists: &[String], room: usize) -> Option<String> {
    let mut schema = schema.clone();
    // What each list saves: a short one takes less than the type that would stand for it.
    let mut lists: Vec<(&String, usize)> = lists
        .iter()
        .filter_map(|list| {
            let ids = schema.pointer(list)?.get("enum")?;
            let saved = ids
                .to_string()
                .len()
                .checked_sub(kinds(ids.as_array()?).to_string().len())?;
            (saved > 0).then_some((list, saved))
        })
        .collect();
    lists.sort_by_key(|(_, saved)| *saved);
    loop {
        let text = schema.to_string();
        if on_windows_line(&text) <= room {
            return Some(text);
        }
        let (list, _) = lists.pop()?;
        if let Some(Value::Object(holder)) = schema.pointer_mut(list)
            && let Some(Value::Array(ids)) = holder.remove("enum")
        {
            holder.insert("type".into(), kinds(&ids));
        }
    }
}

/// The JSON Schema type that takes any of `ids` and others like them.
fn kinds(ids: &[Value]) -> Value {
    let mut kinds: Vec<&str> = Vec::new();
    for id in ids {
        let kind = match id {
            Value::Null => "null",
            Value::String(_) => "string",
            _ => "integer",
        };
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    match kinds.as_slice() {
        [kind] => json!(kind),
        _ => json!(kinds),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema() -> (Value, Vec<String>) {
        let images: Vec<i64> = (1_000..1_200).collect();
        let material: Vec<String> = (0..40).map(|id| format!("image:{id}")).collect();
        let clips: Vec<i64> = (2_000..2_300).collect();
        unmarked(json!({
            "type": "object",
            "properties": {
                "needs": {"type": "array", "items": checked(&material)},
                "answer": {"anyOf": [{"type": "null"}, {"type": "object", "properties": {
                    "clipId": {"enum": clips},
                    "a/b": checked(&images),
                    "sound": {"anyOf": [{"type": "null"}, checked([7, 8])]},
                    "replaced": checked(json!([70_000, 80_000, 90_000, 91_000, null])),
                }}]},
            },
        }))
    }

    fn answer(schema: &Value) -> &Value {
        &schema["properties"]["answer"]["anyOf"][1]["properties"]
    }

    #[test]
    fn marks_are_taken_out_and_their_lists_found() {
        let (schema, lists) = schema();
        assert!(!schema.to_string().contains(CHECKED));
        let answer = "/properties/answer/anyOf/1/properties";
        assert_eq!(
            lists,
            [
                format!("{answer}/a~1b"),
                format!("{answer}/replaced"),
                format!("{answer}/sound/anyOf/1"),
                "/properties/needs/items".to_string(),
            ]
        );
    }

    #[test]
    fn a_schema_that_fits_is_given_whole() {
        let (schema, lists) = schema();
        assert_eq!(fitting(&schema, &lists, 30_000), Some(schema.to_string()));
    }

    #[test]
    fn the_longest_checked_lists_are_left_open_first() {
        let (whole, lists) = schema();
        let room = on_windows_line(&whole.to_string());

        // One character short: the 200 images go, the rest stays.
        let fitted: Value =
            serde_json::from_str(&fitting(&whole, &lists, room - 1).unwrap()).unwrap();
        assert_eq!(answer(&fitted)["a/b"], json!({"type": "integer"}));
        assert_eq!(fitted["properties"]["needs"], whole["properties"]["needs"]);
        assert_eq!(answer(&fitted)["sound"], answer(&whole)["sound"]);

        // As short as it gets: every checked list that is longer than its type is open, to what
        // it listed. The clips, longer than any of them, stay: nothing says their step checks
        // them.
        let least = (0..room)
            .rev()
            .map_while(|room| fitting(&whole, &lists, room))
            .last()
            .unwrap();
        let fitted: Value = serde_json::from_str(&least).unwrap();
        assert_eq!(
            fitted["properties"]["needs"]["items"],
            json!({"type": "string"})
        );
        assert_eq!(answer(&fitted)["sound"], answer(&whole)["sound"]);
        assert_eq!(
            answer(&fitted)["replaced"],
            json!({"type": ["integer", "null"]})
        );
        assert_eq!(answer(&fitted)["clipId"], answer(&whole)["clipId"]);
    }

    #[test]
    fn a_schema_too_long_without_its_checked_lists_does_not_fit() {
        let (schema, lists) = schema();
        assert_eq!(fitting(&schema, &lists, 1_500), None);
    }

    /// Starts this test program, which lists the tests that an argument names: none.
    #[cfg(windows)]
    #[test]
    fn windows_starts_a_line_counted_as_full_and_no_longer_one() {
        let program = std::env::current_exe().unwrap();
        let listing = |text: &str| {
            std::process::Command::new(&program)
                .args(["--list", text])
                .output()
        };
        // As a schema is, mostly quotes. With a space, so the argument is quoted, and no
        // backslash, the count is exact: the line is the quoted program, `--list` and the
        // quoted text, and it ends where Windows stops taking it.
        let unit = r#"{"type": "string"},"#;
        let before = program.to_string_lossy().len() + 2 + " --list ".len();
        let room = WINDOWS_LINE - 1 - before + 1;
        let mut text = unit.repeat(room / on_windows_line(unit));
        while on_windows_line(&text) < room {
            text.push('x');
        }
        assert_eq!(on_windows_line(&text), room);
        let listed = listing(&text).expect("a line counted as full did not start");
        assert!(listed.status.success());

        let long = "x".repeat(WINDOWS_LINE);
        assert!(listing(&long).is_err());
    }

    #[test]
    fn quotes_and_backslashes_count_twice_on_a_windows_line() {
        assert_eq!(on_windows_line("ab"), 5);
        assert_eq!(on_windows_line(r#"{"a":"\\"}"#), 10 + 6 + 3);
        assert_eq!(windows_room(["--print", "x"]), 32_767 - 1_024 - 10 - 4);
    }
}
