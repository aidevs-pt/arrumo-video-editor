//! Says which argument a tool refused. Tools parse their arguments strictly and answer one fixed
//! message on any mismatch; checking the arguments against the tool's published schema afterwards
//! names the field and what it needs, so an agent can correct the call instead of guessing.

use serde_json::{Map, Value};

/// The first way `arguments` breaks `schema`, as one sentence naming the argument.
pub(super) fn problem(schema: &Value, arguments: &Map<String, Value>) -> Option<String> {
    check(schema, &Value::Object(arguments.clone()), "")
}

fn check(schema: &Value, value: &Value, path: &str) -> Option<String> {
    let name = if path.is_empty() {
        "The arguments".to_owned()
    } else {
        format!("`{path}`")
    };
    for key in ["oneOf", "anyOf"] {
        if let Some(choices) = schema[key].as_array() {
            let problems: Vec<String> = choices
                .iter()
                .filter_map(|choice| check(choice, value, path))
                .collect();
            if problems.len() == choices.len() {
                return problems.into_iter().next();
            }
        }
    }
    if let Some(expected) = type_names(schema)
        && !expected.iter().any(|kind| is_type(value, kind))
    {
        return Some(format!(
            "{name} must be {}, not {}",
            expected.join(" or "),
            describe(value)
        ));
    }
    if let Some(allowed) = schema["enum"].as_array()
        && !allowed.contains(value)
    {
        let listed: Vec<String> = allowed.iter().take(12).map(Value::to_string).collect();
        return Some(format!("{name} must be one of {}", listed.join(", ")));
    }
    if let Some(constant) = schema.get("const")
        && constant != value
    {
        return Some(format!("{name} must be {constant}"));
    }
    match value {
        Value::String(text) => {
            let length = text.chars().count() as u64;
            if let Some(min) = schema["minLength"].as_u64()
                && length < min
            {
                return Some(if min == 1 {
                    format!("{name} can't be empty")
                } else {
                    format!("{name} needs at least {min} characters")
                });
            }
            if let Some(max) = schema["maxLength"].as_u64()
                && length > max
            {
                return Some(format!(
                    "{name} takes up to {max} characters; it has {length}"
                ));
            }
            if let Some(pattern) = schema["pattern"].as_str()
                && regex::Regex::new(pattern).is_ok_and(|pattern| !pattern.is_match(text))
            {
                return Some(format!("{name} must match {pattern}"));
            }
        }
        Value::Number(number) => {
            let number = number.as_f64().unwrap_or_default();
            if let Some(min) = schema["minimum"].as_f64()
                && number < min
            {
                return Some(format!("{name} must be at least {min}"));
            }
            if let Some(max) = schema["maximum"].as_f64()
                && number > max
            {
                return Some(format!("{name} must be at most {max}"));
            }
        }
        Value::Array(items) => {
            if let Some(min) = schema["minItems"].as_u64()
                && (items.len() as u64) < min
            {
                return Some(format!("{name} needs at least {min} items"));
            }
            if let Some(max) = schema["maxItems"].as_u64()
                && items.len() as u64 > max
            {
                return Some(format!("{name} takes up to {max} items"));
            }
            if let Some(item) = schema.get("items").filter(|item| item.is_object()) {
                for (index, value) in items.iter().enumerate() {
                    if let Some(problem) = check(item, value, &format!("{path}[{index}]")) {
                        return Some(problem);
                    }
                }
            }
        }
        Value::Object(fields) => {
            let properties = schema["properties"].as_object();
            for required in schema["required"].as_array().into_iter().flatten() {
                if let Some(key) = required.as_str()
                    && !fields.contains_key(key)
                {
                    return Some(format!("`{}` is missing", join(path, key)));
                }
            }
            for (key, value) in fields {
                match properties.and_then(|properties| properties.get(key)) {
                    Some(property) => {
                        if let Some(problem) = check(property, value, &join(path, key)) {
                            return Some(problem);
                        }
                    }
                    None if schema["additionalProperties"] == Value::Bool(false) => {
                        let known: Vec<&str> = properties
                            .into_iter()
                            .flat_map(|properties| properties.keys())
                            .map(String::as_str)
                            .collect();
                        return Some(format!(
                            "`{}` is not an argument of this tool; it takes {}",
                            join(path, key),
                            if known.is_empty() {
                                "none".to_owned()
                            } else {
                                known.join(", ")
                            }
                        ));
                    }
                    None => {}
                }
            }
        }
        _ => {}
    }
    None
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_owned()
    } else {
        format!("{path}.{key}")
    }
}

fn type_names(schema: &Value) -> Option<Vec<&str>> {
    match &schema["type"] {
        Value::String(kind) => Some(vec![kind.as_str()]),
        Value::Array(kinds) => Some(kinds.iter().filter_map(Value::as_str).collect()),
        _ => None,
    }
}

fn is_type(value: &Value, kind: &str) -> bool {
    match kind {
        "string" => value.is_string(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        "null" => value.is_null(),
        _ => true,
    }
}

fn describe(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(number) if number.is_f64() => "a decimal number",
        Value::Number(_) => "an integer",
        Value::String(_) => "text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn arguments(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    #[test]
    fn names_the_argument_that_is_wrong() {
        let schema = json!({"type": "object", "properties": {
            "workspaceId": {"type": "integer", "minimum": 1},
            "title": {"type": "string", "minLength": 1},
            "tags": {"type": "array", "maxItems": 2, "items": {"type": "string", "maxLength": 3}}
        }, "required": ["workspaceId", "title"], "additionalProperties": false});
        let problem = |value| problem(&schema, &arguments(value));
        assert_eq!(
            problem(json!({"workspaceId": 1})).as_deref(),
            Some("`title` is missing")
        );
        assert_eq!(
            problem(json!({"workspaceId": "1", "title": "A"})).as_deref(),
            Some("`workspaceId` must be integer, not text")
        );
        assert_eq!(
            problem(json!({"workspaceId": 1, "title": ""})).as_deref(),
            Some("`title` can't be empty")
        );
        assert_eq!(
            problem(json!({"workspaceId": 1, "title": "A", "body": "x"})).as_deref(),
            Some("`body` is not an argument of this tool; it takes tags, title, workspaceId")
        );
        assert_eq!(
            problem(json!({"workspaceId": 1, "title": "A", "tags": ["long"]})).as_deref(),
            Some("`tags[0]` takes up to 3 characters; it has 4")
        );
        assert_eq!(problem(json!({"workspaceId": 1, "title": "A"})), None);
    }
}
