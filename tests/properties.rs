//! Property tests of paths and deserialization.

use proptest::prelude::*;
use schemaless_attributes::{MAX_DEPTH, Schemaless};
use serde_json::{Value, json};

fn key() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("a".to_owned()),
        Just("b".to_owned()),
        Just("0".to_owned()),
        Just("1".to_owned()),
        Just("01".to_owned()),
        Just("*".to_owned()),
        Just("{first}".to_owned()),
        Just("{last}".to_owned()),
        Just("\\*".to_owned()),
        Just(String::new()),
        "[a-z0-9.ñ ]{0,4}",
    ]
}

fn value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        (-1000_i32..1000).prop_map(|n| Value::from(f64::from(n) / 8.0)),
        "[ -~ñ]{0,6}".prop_map(Value::from),
    ];
    leaf.prop_recursive(4, 48, 5, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..5).prop_map(Value::from),
            prop::collection::vec((key(), inner), 0..5)
                .prop_map(|members| Value::Object(members.into_iter().collect())),
        ]
    })
}

fn path() -> impl Strategy<Value = String> {
    prop_oneof![
        4 => prop::collection::vec(key(), 0..6).prop_map(|keys| keys.join(".")),
        1 => ".{0,40}",
        1 => (0..300_usize).prop_map(|segments| vec!["a"; segments].join(".")),
    ]
}

/// Few keys, so that lists of them name the same things often: nested, repeated and with a literal dot.
fn crowded_key() -> impl Strategy<Value = String> {
    prop_oneof![Just("a"), Just("b"), Just("0"), Just("1"), Just("a.b"), Just("")].prop_map(str::to_owned)
}

fn crowded_value() -> impl Strategy<Value = Value> {
    Just(json!(1)).prop_recursive(4, 64, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..5).prop_map(Value::from),
            prop::collection::vec((crowded_key(), inner), 0..6)
                .prop_map(|members| Value::Object(members.into_iter().collect())),
        ]
    })
}

/// `Arr::forget` of one key, the plain way: the literal key if there is one, otherwise the dot path.
fn forget_one(data: &mut Schemaless, key: &str) {
    if data.keys().any(|name| name == key) {
        data.forget_in([key]);
    } else {
        data.forget_in(key.split('.'));
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2_000))]

    #[test]
    fn writes_never_panic_and_what_they_leave_reads_back(
        start in value(),
        writes in prop::collection::vec((0..4_u8, path(), value()), 0..8),
    ) {
        let mut data = Schemaless::from_value(start);
        for (kind, path, value) in writes {
            let before = data.clone();
            let accepted = match kind {
                0 => data.try_set(&path, value).is_ok(),
                1 => data.try_fill(&path, value).is_ok(),
                2 => data.try_set_in(path.split('.'), value).is_ok(),
                _ => {
                    data.forget(&path);
                    true
                }
            };
            if !accepted {
                prop_assert_eq!(&data, &before);
            }
            prop_assert!(path.split('.').count() <= MAX_DEPTH || accepted == (kind == 3));
            let text = data.to_json();
            let reread = Schemaless::try_from_json(&text).unwrap();
            prop_assert_eq!(&reread.to_json(), &text);
            prop_assert_eq!(data.is_set(&path), data.get(&path).is_some_and(|value| !value.is_null()));
        }
    }

    #[test]
    fn what_is_written_under_literal_keys_is_read_there(
        start in value(),
        keys in prop::collection::vec(key(), 1..5),
        new in value(),
    ) {
        let mut data = Schemaless::from_value(start);
        data.try_set_in(&keys, new.clone()).unwrap();
        let expected = Schemaless::from_value(json!([new])).get("0");
        prop_assert_eq!(data.get_in(&keys), expected);
        data.forget_in(&keys);
        prop_assert_eq!(data.get_in(&keys), None);
    }

    #[test]
    fn serde_and_the_text_reader_agree(document in value()) {
        let text = document.to_string();
        let strict = Schemaless::try_from_json(&text);
        let serde = serde_json::from_str::<Schemaless>(&text);
        prop_assert_eq!(strict.is_ok(), serde.is_ok());
        prop_assert_eq!(strict.is_ok(), matches!(document, Value::Null | Value::Array(_) | Value::Object(_)));
        if let (Ok(strict), Ok(serde)) = (strict, serde) {
            prop_assert_eq!(strict.to_json(), serde.to_json());
            prop_assert_eq!(strict.to_json(), Schemaless::from_json(&text).to_json());
            prop_assert_eq!(strict.to_json(), serde_json::to_string(&strict).unwrap());
        }
    }

    #[test]
    fn any_text_is_read_without_panicking(text in ".{0,200}") {
        let _ = Schemaless::try_from_json(&text);
        let _ = Schemaless::from_json(&text).get(&text);
    }

    #[test]
    fn a_double_wildcard_concatenates_the_values_of_every_array(elements in prop::collection::vec(value(), 0..8)) {
        let data = Schemaless::from_value(json!({ "x": elements }));
        let stored = data.get("x.*").and_then(|value| value.as_array().cloned()).unwrap_or_default();
        let expected: Vec<Value> = stored
            .into_iter()
            .flat_map(|element| match element {
                Value::Array(list) => list,
                Value::Object(map) => map.into_iter().map(|(_, member)| member).collect(),
                _ => Vec::new(),
            })
            .collect();
        // `to_value` rewrites a list the same way on both sides.
        prop_assert_eq!(data.get("x.*.*"), Some(Value::Array(expected)));
    }

    #[test]
    fn forgetting_many_keys_is_forgetting_them_one_by_one(
        start in crowded_value(),
        keys in prop::collection::vec(prop::collection::vec(crowded_key(), 1..5).prop_map(|keys| keys.join(".")), 0..24),
    ) {
        let mut at_once = Schemaless::from_value(start);
        let mut one_by_one = at_once.clone();
        at_once.forget_many(&keys);
        for key in &keys {
            forget_one(&mut one_by_one, key);
        }
        // As text: what stays keeps its order.
        prop_assert_eq!(at_once.to_json(), one_by_one.to_json());
    }
}
