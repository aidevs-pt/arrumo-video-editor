//! A stand-in agent for the generation tests. It is the program of the `mock-agent` plugin in
//! `tests/fixtures`, only built with the `generation-tests` feature and never part of a release.
//!
//! The question's JSON Schema comes as a file (`--schema`) or, the way some agents take it, as an
//! argument (`--schema-text`), which the `mock-inline-agent` plugin uses.
//!
//! For each question it writes the smallest answer the question's JSON Schema allows, changed by
//! the scenario file named in `ARRUMO_MOCK_SCENARIO`. A scenario's `answers` are keyed by a
//! property of the answer that tells the questions apart, such as `sections` for the script.
//! Under `failures`, the same keys make it fail the way agents do: `{"exit": 1, "lines": [..]}`
//! ends with that code after printing the lines as errors, and `{"raw": ..}` writes that value
//! as the answer without completing it, to break the schema. Each question asked is added to
//! the file named in `ARRUMO_MOCK_LOG`, when set, and the prompt it came with is kept in the
//! folder named in `ARRUMO_MOCK_PROMPTS`, numbered in order. Under `delays`, the same keys give
//! the seconds it waits before answering, to be caught mid-work.

use std::{env, error::Error, fs, process::ExitCode};

use serde_json::{Map, Value, json};

/// The variant of a schema an answer of this shape belongs to: the object one for an object.
fn variant<'a>(schema: &'a Value, wanted: &Value) -> &'a Value {
    let Some(options) = schema.get("anyOf").and_then(Value::as_array) else {
        return schema;
    };
    let kind = |option: &Value| {
        option
            .get("type")
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let name = match wanted {
        Value::Object(_) => "object",
        Value::Array(_) => "array",
        Value::String(_) => "string",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::Null => "null",
    };
    options
        .iter()
        .find(|option| {
            kind(option).as_deref() == Some(name)
                || (name == "object" && option.get("properties").is_some())
        })
        .unwrap_or(&options[0])
}

fn allows_null(schema: &Value) -> bool {
    let named = |kind: &Value| match kind {
        Value::String(kind) => kind == "null",
        Value::Array(kinds) => kinds.iter().any(|kind| kind == "null"),
        _ => false,
    };
    schema.get("type").is_some_and(named)
        || schema
            .get("anyOf")
            .and_then(Value::as_array)
            .is_some_and(|options| options.iter().any(allows_null))
        || schema
            .get("enum")
            .and_then(Value::as_array)
            .is_some_and(|values| values.contains(&Value::Null))
}

/// The smallest value a schema allows: null where it may be, no optional list items, the first
/// of a fixed set, the lowest number.
fn smallest(schema: &Value) -> Value {
    if allows_null(schema) {
        return Value::Null;
    }
    if let Some(first) = schema.get("enum").and_then(|values| values.get(0)) {
        return first.clone();
    }
    if let Some(options) = schema.get("anyOf").and_then(Value::as_array) {
        return options.first().map_or(Value::Null, smallest);
    }
    let kind = match schema.get("type") {
        Some(Value::String(kind)) => kind.as_str(),
        Some(Value::Array(kinds)) => kinds.first().and_then(Value::as_str).unwrap_or("null"),
        _ if schema.get("properties").is_some() => "object",
        _ => "null",
    };
    match kind {
        "object" => {
            let properties = schema.get("properties");
            let required = schema.get("required").and_then(Value::as_array);
            Value::Object(
                required
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(|key| {
                        let property = properties.and_then(|all| all.get(key));
                        (key.to_owned(), property.map_or(Value::Null, smallest))
                    })
                    .collect(),
            )
        }
        "array" => {
            let count = schema.get("minItems").and_then(Value::as_u64).unwrap_or(0);
            let item = schema.get("items").map_or(Value::Null, smallest);
            Value::Array((0..count).map(|_| item.clone()).collect())
        }
        "string" => {
            let length = schema.get("minLength").and_then(Value::as_u64).unwrap_or(0);
            Value::String("x".repeat(length.max(1) as usize))
        }
        "number" | "integer" => schema.get("minimum").cloned().unwrap_or(json!(0)),
        "boolean" => Value::Bool(false),
        _ => Value::Null,
    }
}

/// The scenario's value laid over the smallest one: an object keeps the required fields it
/// doesn't name, and each list item is completed the same way.
fn completed(schema: &Value, wanted: &Value) -> Value {
    let schema = variant(schema, wanted);
    match wanted {
        Value::Object(fields) => {
            let mut whole = match smallest(schema) {
                Value::Object(whole) => whole,
                _ => Map::new(),
            };
            for (key, value) in fields {
                let property = schema.get("properties").and_then(|all| all.get(key));
                let value =
                    property.map_or_else(|| value.clone(), |property| completed(property, value));
                whole.insert(key.clone(), value);
            }
            Value::Object(whole)
        }
        Value::Array(items) => {
            let item = schema.get("items");
            Value::Array(
                items
                    .iter()
                    .map(|value| item.map_or_else(|| value.clone(), |item| completed(item, value)))
                    .collect(),
            )
        }
        other => other.clone(),
    }
}

/// The answer's own schema: some questions wrap it in `answer`, beside what else the agent may
/// ask for.
fn answer_schema(schema: &Value) -> (&Value, bool) {
    match schema.get("properties").and_then(|all| all.get("answer")) {
        Some(inner) => (inner, true),
        None => (schema, false),
    }
}

/// The scenario's entry under `section` for this question, with the key that matched.
fn entry<'a>(
    scenario: &'a Value,
    section: &str,
    schema: &Value,
) -> Option<(&'a String, &'a Value)> {
    let (inner, _) = answer_schema(schema);
    let properties = variant(inner, &json!({})).get("properties")?.as_object()?;
    scenario
        .get(section)?
        .as_object()?
        .iter()
        .find(|(key, _)| properties.contains_key(*key))
}

fn answer(schema: &Value, scenario: &Value) -> Result<Value, Box<dyn Error>> {
    let (inner, wrapped) = answer_schema(schema);
    let wanted = entry(scenario, "answers", schema)
        .map(|(_, wanted)| wanted.clone())
        .ok_or("The scenario has no answer for this question")?;
    let inner = completed(inner, &wanted);
    if !wrapped {
        return Ok(inner);
    }
    let mut whole = match smallest(schema) {
        Value::Object(whole) => whole,
        _ => Map::new(),
    };
    whole.insert("answer".into(), inner);
    Ok(Value::Object(whole))
}

fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["status"] => {
            println!("Signed in");
            Ok(())
        }
        ["answer", from @ ("--schema" | "--schema-text"), schema, "--output", output] => {
            let schema: Value = match from {
                "--schema" => serde_json::from_slice(&fs::read(schema)?)?,
                _ => serde_json::from_str(schema)?,
            };
            let scenario = env::var_os("ARRUMO_MOCK_SCENARIO").ok_or("Set ARRUMO_MOCK_SCENARIO")?;
            let scenario: Value = serde_json::from_slice(&fs::read(scenario)?)?;
            let failure = entry(&scenario, "failures", &schema);
            let asked = failure
                .or_else(|| entry(&scenario, "answers", &schema))
                .map_or("unknown", |(key, _)| key.as_str());
            if let Some(folder) = env::var_os("ARRUMO_MOCK_PROMPTS") {
                let folder = std::path::PathBuf::from(folder);
                fs::create_dir_all(&folder)?;
                let number = fs::read_dir(&folder)?.count() + 1;
                let prompt = std::io::read_to_string(std::io::stdin())?;
                fs::write(folder.join(format!("{number:03}-{asked}.txt")), prompt)?;
            }
            if let Some(log) = env::var_os("ARRUMO_MOCK_LOG") {
                use std::io::Write;
                let mut log = fs::OpenOptions::new().create(true).append(true).open(log)?;
                writeln!(log, "{asked}")?;
            }
            if let Some(seconds) = entry(&scenario, "delays", &schema).and_then(|(_, s)| s.as_u64())
            {
                std::thread::sleep(std::time::Duration::from_secs(seconds));
            }
            if let Some((_, failure)) = failure {
                if let Some(raw) = failure.get("raw") {
                    fs::write(output, serde_json::to_vec(raw)?)?;
                    return Ok(());
                }
                for line in failure
                    .get("lines")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    eprintln!("{}", line.as_str().unwrap_or_default());
                }
                let code = failure.get("exit").and_then(Value::as_i64).unwrap_or(1);
                std::process::exit(i32::try_from(code).unwrap_or(1));
            }
            fs::write(output, serde_json::to_vec(&answer(&schema, &scenario)?)?)?;
            Ok(())
        }
        _ => Err("Usage: arrumo-mock-agent status | answer (--schema <file> | --schema-text <json>) --output <file>".into()),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scenario_names_only_what_it_changes() {
        let schema = json!({
            "type": "object",
            "required": ["needs", "answer"],
            "properties": {
                "needs": {"type": "array", "items": {"type": "string"}},
                "answer": {"anyOf": [{
                    "type": "object",
                    "required": ["summary", "cuts", "fade"],
                    "properties": {
                        "summary": {"type": "string"},
                        "fade": {"type": ["number", "null"]},
                        "cuts": {"type": "array", "minItems": 1, "items": {
                            "type": "object",
                            "required": ["clip", "start", "end", "look"],
                            "properties": {
                                "clip": {"enum": [7]},
                                "start": {"type": "number", "minimum": 0},
                                "end": {"type": "number", "minimum": 0},
                                "look": {"enum": ["none", "warm"]}
                            }
                        }}
                    }
                }, {"type": "null"}]}
            }
        });
        let scenario = json!({"answers": {"cuts": {"summary": "One cut", "cuts": [{"end": 6}]}}});
        assert_eq!(
            answer(&schema, &scenario).unwrap(),
            json!({"needs": [], "answer": {
                "summary": "One cut",
                "fade": null,
                "cuts": [{"clip": 7, "start": 0, "end": 6, "look": "none"}]
            }})
        );
        let other = json!({"answers": {"sections": {}}});
        assert!(answer(&schema, &other).is_err());
    }
}
