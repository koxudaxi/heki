//! The JSON Schemas heki prints for its JSON objects, checked against the objects the
//! end-to-end tests get.

use serde_json::Value;

/// The errors of `value` against `schema`, a JSON Schema using only the keywords this function
/// knows (any other fails the test, so that the schema cannot say more than is checked).
pub fn errors(schema: &Value, value: &Value) -> Vec<String> {
    let mut errors = Vec::new();
    check(schema, schema, value, "", &mut errors);
    errors.sort();
    errors
}

/// Whether `value` meets `schema`, a part of the schema `root`.
fn matches(root: &Value, schema: &Value, value: &Value) -> bool {
    let mut errors = Vec::new();
    check(root, schema, value, "", &mut errors);
    errors.is_empty()
}

fn check(root: &Value, schema: &Value, value: &Value, at: &str, errors: &mut Vec<String>) {
    let here = if at.is_empty() { "/" } else { at };
    let rules = schema.as_object().unwrap();
    for (keyword, rule) in rules {
        match keyword.as_str() {
            "$schema" | "$id" | "$defs" | "title" | "description" | "format" | "default" => {}
            "$ref" => {
                let name = rule.as_str().unwrap().strip_prefix("#/$defs/").unwrap();
                check(root, &root["$defs"][name], value, at, errors);
            }
            "type" => {
                let types: Vec<&str> = match rule {
                    Value::String(t) => vec![t.as_str()],
                    _ => rule
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|t| t.as_str().unwrap())
                        .collect(),
                };
                let matches = |t: &str| match t {
                    "object" => value.is_object(),
                    "array" => value.is_array(),
                    "string" => value.is_string(),
                    "integer" => value.is_u64() || value.is_i64(),
                    "number" => value.is_number(),
                    "boolean" => value.is_boolean(),
                    "null" => value.is_null(),
                    other => panic!("unknown type `{other}`"),
                };
                if !types.iter().any(|t| matches(t)) {
                    errors.push(format!(
                        "{here}: {value} is not of type {}",
                        types.join(" or ")
                    ));
                }
            }
            "const" => {
                if value != rule {
                    errors.push(format!("{here}: {value} is not {rule}"));
                }
            }
            "enum" => {
                if !rule.as_array().unwrap().contains(value) {
                    errors.push(format!("{here}: {value} is not one of {rule}"));
                }
            }
            "minimum" => {
                if value.as_f64().is_some_and(|v| v < rule.as_f64().unwrap()) {
                    errors.push(format!("{here}: {value} is below {rule}"));
                }
            }
            "maximum" => {
                if value.as_f64().is_some_and(|v| v > rule.as_f64().unwrap()) {
                    errors.push(format!("{here}: {value} is above {rule}"));
                }
            }
            // The patterns the schemas use: a string that is not blank, and one of a few
            // spellings, `^(py312|3\.12)$`.
            "pattern" => {
                let pattern = rule.as_str().unwrap();
                if pattern == r"\S" {
                    if value.as_str().is_some_and(|v| v.trim().is_empty()) {
                        errors.push(format!("{here}: {value} is blank"));
                    }
                } else {
                    let spellings = pattern
                        .strip_prefix("^(")
                        .and_then(|rest| rest.strip_suffix(")$"))
                        .expect("the schema uses a pattern the test does not check");
                    let spellings: Vec<_> = spellings
                        .split('|')
                        .map(|word| word.replace("\\.", "."))
                        .collect();
                    assert!(
                        spellings.iter().all(|word| word
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '.')),
                        "the schema uses a pattern the test does not check: {pattern}"
                    );
                    if value
                        .as_str()
                        .is_some_and(|v| !spellings.iter().any(|word| word == v))
                    {
                        errors.push(format!("{here}: {value} is none of {spellings:?}"));
                    }
                }
            }
            "minItems" | "maxItems" => {
                let bound = rule.as_u64().unwrap();
                let len = value.as_array().map(|a| a.len() as u64);
                let outside = len.is_some_and(|n| match keyword.as_str() {
                    "minItems" => n < bound,
                    _ => n > bound,
                });
                if outside {
                    errors.push(format!("{here}: {value} breaks {keyword} {bound}"));
                }
            }
            "anyOf" | "oneOf" => {
                let matching = rule
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|option| {
                        let mut inner = Vec::new();
                        check(root, option, value, at, &mut inner);
                        inner.is_empty()
                    })
                    .count();
                if matching == 0 || (keyword == "oneOf" && matching > 1) {
                    errors.push(format!(
                        "{here}: {value} matches {matching} of its {keyword}"
                    ));
                }
            }
            "required" => {
                for key in rule.as_array().unwrap() {
                    let key = key.as_str().unwrap();
                    if value.as_object().is_some_and(|o| !o.contains_key(key)) {
                        errors.push(format!("{here}: no `{key}`"));
                    }
                }
            }
            "properties" => {
                for (key, inner) in value.as_object().into_iter().flatten() {
                    if let Some(property) = rule.get(key) {
                        check(root, property, inner, &format!("{at}/{key}"), errors);
                    }
                }
            }
            "additionalProperties" => {
                let declared = rules.get("properties");
                let extra = value
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(key, _)| declared.is_none_or(|d| d.get(key.as_str()).is_none()));
                for (key, inner) in extra {
                    match rule {
                        Value::Bool(false) => {
                            errors.push(format!("{here}: `{key}` is not allowed"))
                        }
                        Value::Bool(true) => {}
                        _ => check(root, rule, inner, &format!("{at}/{key}"), errors),
                    }
                }
            }
            "items" => {
                for (i, item) in value.as_array().into_iter().flatten().enumerate() {
                    check(root, rule, item, &format!("{at}/{i}"), errors);
                }
            }
            other => panic!("the schema uses `{other}`, which the test does not check"),
        }
    }
}

/// The property names `values` use in each object the schema describes by a name of its `$defs`
/// (`Diagnostic`), found by following `value` through the schema: `$ref`, the option of
/// `anyOf` / `oneOf` it matches, `properties`, `items`, and `additionalProperties`. A test
/// compares them with the schema's own property names, so that a field no output shows is
/// found, next to the `additionalProperties: false` that finds a field the schema lacks.
pub fn seen_properties(
    schema: &Value,
    values: &[Value],
) -> std::collections::BTreeMap<String, std::collections::BTreeSet<String>> {
    let mut seen = std::collections::BTreeMap::new();
    for value in values {
        walk(schema, schema, value, &mut seen);
    }
    seen
}

fn walk(
    root: &Value,
    schema: &Value,
    value: &Value,
    seen: &mut std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
) {
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        let name = reference.strip_prefix("#/$defs/").unwrap();
        if let Some(object) = value.as_object() {
            seen.entry(name.to_owned())
                .or_default()
                .extend(object.keys().cloned());
        }
        walk(root, &root["$defs"][name], value, seen);
        return;
    }
    for keyword in ["anyOf", "oneOf"] {
        if let Some(options) = schema.get(keyword).and_then(Value::as_array)
            && let Some(option) = options.iter().find(|o| matches(root, o, value))
        {
            walk(root, option, value, seen);
        }
    }
    match value {
        Value::Object(object) => {
            for (key, inner) in object {
                if let Some(property) = schema.get("properties").and_then(|p| p.get(key)) {
                    walk(root, property, inner, seen);
                } else if let Some(extra) = schema.get("additionalProperties") {
                    walk(root, extra, inner, seen);
                }
            }
        }
        Value::Array(items) => {
            if let Some(item) = schema.get("items") {
                for inner in items {
                    walk(root, item, inner, seen);
                }
            }
        }
        _ => {}
    }
}

/// The property names the `$defs` entry `name` declares.
pub fn declared_properties(schema: &Value, name: &str) -> std::collections::BTreeSet<String> {
    schema["$defs"][name]["properties"]
        .as_object()
        .unwrap_or_else(|| panic!("`{name}` declares no properties"))
        .keys()
        .cloned()
        .collect()
}
