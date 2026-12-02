//! Compares every answer with the real `spatie/laravel-schemaless-attributes` running in PHP.
//! `tests/fixtures/php_oracle.json` is made by `php tests/fixtures/generate.php`.

use schemaless_attributes::Schemaless;
use serde_json::Value;

fn text<'a>(op: &'a Value, field: &str) -> &'a str {
    op[field].as_str().unwrap_or_else(|| panic!("`{field}` in {op}"))
}

/// Applies one operation; returns what a read answered, as the fixture writes it.
fn apply(attributes: &mut Schemaless, op: &Value) -> Option<Value> {
    match text(op, "op") {
        "get" => Some(match attributes.get(text(op, "path")) {
            Some(value) => serde_json::json!({ "found": true, "value": value }),
            None => serde_json::json!({ "found": false }),
        }),
        "set" => {
            attributes.set(text(op, "path"), op["value"].clone());
            None
        }
        "fill" => {
            attributes.fill(text(op, "path"), op["value"].clone());
            None
        }
        "merge" => {
            attributes.merge(op["value"].clone());
            None
        }
        "forget" => {
            attributes.forget(text(op, "path"));
            None
        }
        "forget_many" => {
            let paths: Vec<&str> = op["paths"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
            attributes.forget_many(paths);
            None
        }
        "is_set" => Some(Value::Bool(attributes.is_set(text(op, "path")))),
        "has" => Some(Value::Bool(attributes.has(text(op, "path")))),
        "len" => Some(Value::from(attributes.len())),
        other => panic!("unknown operation {other}"),
    }
}

#[test]
fn every_operation_answers_and_stores_what_php_does() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/php_oracle.json")).unwrap();
    let mut failures = Vec::new();
    let mut compared = 0;

    for (number, case) in fixture["cases"].as_array().unwrap().iter().enumerate() {
        let mut attributes = case["initial"].as_str().map_or_else(Schemaless::new, Schemaless::from_json);
        for (index, op) in case["ops"].as_array().unwrap().iter().enumerate() {
            if op.get("error").is_some() {
                continue; // PHP threw (`{first}` on a scalar); there is nothing to compare
            }
            let answer = apply(&mut attributes, op);
            compared += 1;
            let state = attributes.to_json();
            let expected = op["expect"].to_string();
            // Compared as text so the order of an object's keys counts too.
            #[allow(clippy::cmp_owned)]
            let wrong_answer = answer.as_ref().is_some_and(|answer| answer.to_string() != expected);
            if wrong_answer || state != text(op, "state") {
                failures.push(format!(
                    "case {number} op {index} {op}\n  initial {}\n  here    answer {answer:?} state {state}",
                    case["initial"]
                ));
            }
        }
    }

    assert!(
        failures.is_empty(),
        "{} of {compared} operations differ from PHP:\n{}",
        failures.len(),
        failures.iter().take(12).cloned().collect::<Vec<_>>().join("\n")
    );
}
