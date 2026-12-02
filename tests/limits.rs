//! Depth limits, strict readers, literal keys and the behaviours worth pinning down.

use schemaless_attributes::{Error, MAX_DEPTH, Schemaless};
use serde_json::{Value, json};

/// The stack of a usual worker thread. Without a limit a long path aborts the whole process here.
fn on_a_small_stack(test: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new().stack_size(2 << 20).spawn(test).unwrap().join().unwrap();
}

fn path(segments: usize) -> String {
    vec!["a"; segments].join(".")
}

/// `levels` objects, one inside the other.
fn nested(levels: usize) -> Value {
    (0..levels).fold(json!(1), |inner, _| Value::Object([("a".to_owned(), inner)].into_iter().collect()))
}

fn nested_text(levels: usize) -> String {
    format!("{}1{}", r#"{"a":"#.repeat(levels), "}".repeat(levels))
}

/// Dropping a deep `Value` recurses too, so tests that build one take it apart by hand.
fn unwrap_all(mut value: Value) {
    while let Value::Object(map) = &mut value {
        let Some(inner) = map.remove("a") else { break };
        value = inner;
    }
}

#[test]
fn a_long_path_is_refused_instead_of_overflowing_the_stack() {
    on_a_small_stack(|| {
        let mut data = Schemaless::from_value(json!({"keep": 1}));
        for segments in [MAX_DEPTH + 1, 5_000, 1_000_000] {
            let long = path(segments);
            assert!(matches!(data.try_set(&long, 1), Err(Error::TooDeep)), "{segments}");
            assert!(matches!(data.try_fill(&long, 1), Err(Error::TooDeep)), "{segments}");
            assert!(matches!(data.try_set_in(long.split('.'), 1), Err(Error::TooDeep)), "{segments}");
            assert_eq!(data.get(&long), None);
            assert!(!data.is_set(&long));
            assert_eq!(data.get_in(long.split('.')), None);
            data.forget(&long).forget_in(long.split('.'));
        }
        assert_eq!(data.to_json(), r#"{"keep":1}"#);
    });
}

#[test]
#[should_panic(expected = "more than 127 levels")]
fn set_panics_rather_than_abort_the_process() {
    Schemaless::new().set(&path(100_000), 1);
}

#[test]
#[should_panic(expected = "more than 127 levels")]
fn fill_panics_beyond_the_limit() {
    Schemaless::new().fill(&path(MAX_DEPTH + 1), 1);
}

#[test]
#[should_panic(expected = "more than 127 levels")]
fn merge_panics_beyond_the_limit() {
    Schemaless::new().merge(nested(MAX_DEPTH + 1));
}

#[test]
fn a_refused_set_leaves_the_value_as_it_was_after_the_panic() {
    let mut data = Schemaless::from_value(json!({"keep": 1}));
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        data.set(&path(MAX_DEPTH + 1), 1);
    }));
    assert!(panicked.is_err());
    assert_eq!(data.to_json(), r#"{"keep":1}"#);
}

#[test]
fn the_limit_counts_the_path_and_the_value_together() {
    on_a_small_stack(|| {
        for (segments, levels) in [(MAX_DEPTH, 0), (1, MAX_DEPTH - 1), (60, MAX_DEPTH - 60)] {
            let mut data = Schemaless::new();
            data.try_set(&path(segments), nested(levels)).unwrap();
            // Everything accepted can be read back.
            assert_eq!(Schemaless::try_from_json(&data.to_json()).unwrap(), data, "{segments}+{levels}");
            assert!(data.is_set(&path(segments + levels)));
            let copy = data.clone();
            assert_eq!(copy, data);

            let mut refused = Schemaless::new();
            assert!(matches!(refused.try_set(&path(segments), nested(levels + 1)), Err(Error::TooDeep)));
            assert!(matches!(refused.try_fill(&path(segments), nested(levels + 1)), Err(Error::TooDeep)));
            assert!(refused.is_empty());
        }
        // A wildcard counts as a level too.
        let mut data = Schemaless::from_value(json!({"a": [{}]}));
        assert!(matches!(data.try_set("a.*.b", nested(MAX_DEPTH - 2)), Err(Error::TooDeep)));
        data.try_set("a.*.b", nested(MAX_DEPTH - 3)).unwrap();
        assert_eq!(Schemaless::try_from_json(&data.to_json()).unwrap(), data);
    });
}

#[test]
fn a_huge_value_is_refused_without_recursing_over_it() {
    on_a_small_stack(|| {
        let mut data = Schemaless::new();
        assert!(matches!(data.try_set("a", nested(200_000)), Err(Error::TooDeep)));
        assert!(matches!(data.try_set(&path(1_000), nested(200_000)), Err(Error::TooDeep)));
        assert!(matches!(data.try_set_in(Vec::<&str>::new(), nested(200_000)), Err(Error::EmptyPath)));
        assert!(matches!(data.try_merge(nested(200_000)), Err(Error::TooDeep)));
        assert!(matches!(Schemaless::try_from_value(nested(200_000)), Err(Error::TooDeep)));
        assert!(Schemaless::from_value(nested(200_000)).is_empty());
        assert!(data.is_empty());
    });
}

#[test]
fn a_document_deeper_than_the_limit_is_an_error_not_silently_empty() {
    assert!(!Schemaless::from_json(&nested_text(MAX_DEPTH)).is_empty());
    assert!(Schemaless::try_from_json(&nested_text(MAX_DEPTH)).is_ok());
    for levels in [MAX_DEPTH + 1, 200, 5_000] {
        assert!(matches!(Schemaless::try_from_json(&nested_text(levels)), Err(Error::Json(_))), "{levels}");
        // The lenient reader stays as it was.
        assert!(Schemaless::from_json(&nested_text(levels)).is_empty(), "{levels}");
    }
    let deep = nested(MAX_DEPTH + 1);
    assert!(matches!(Schemaless::try_from_value(deep.clone()), Err(Error::TooDeep)));
    assert!(serde_json::from_value::<Schemaless>(deep.clone()).is_err());
    unwrap_all(deep);
}

#[test]
fn the_strict_readers_say_what_was_wrong() {
    for text in ["5", "true", r#""text""#, r#""{\"a\":1}""#] {
        assert!(matches!(Schemaless::try_from_json(text), Err(Error::NotAnArray)), "{text}");
    }
    for text in ["", "not json", r#"{"a":"#, "[1] trailing"] {
        assert!(matches!(Schemaless::try_from_json(text), Err(Error::Json(_))), "{text}");
    }
    for text in ["null", "[]", "{}"] {
        assert!(Schemaless::try_from_json(text).unwrap().is_empty(), "{text}");
    }
    assert!(std::error::Error::source(&Schemaless::try_from_json("").unwrap_err()).is_some());
}

#[test]
fn deserializing_a_scalar_is_an_error_not_an_empty_value() {
    #[derive(serde::Deserialize, Debug)]
    struct Request {
        extra: Schemaless,
    }
    for body in [r#"{"extra":5}"#, r#"{"extra":true}"#, r#"{"extra":1.5}"#, r#"{"extra":"{\"a\":1}"}"#] {
        let error = serde_json::from_str::<Request>(body).unwrap_err();
        assert!(error.to_string().contains("expected a JSON object or list"), "{body}: {error}");
    }
    for (body, expected) in [
        (r#"{"extra":null}"#, "[]"),
        (r#"{"extra":{}}"#, "[]"),
        (r#"{"extra":[1]}"#, "[1]"),
        (r#"{"extra":{"a":1}}"#, r#"{"a":1}"#),
    ] {
        assert_eq!(serde_json::from_str::<Request>(body).unwrap().extra.to_json(), expected, "{body}");
    }
    // The conversions that cannot fail stay lenient.
    assert!(Schemaless::from(json!("oops")).is_empty());
}

#[test]
fn merge_ignores_a_scalar_and_try_merge_reports_it() {
    let mut data = Schemaless::from_value(json!({"a": 1}));
    data.merge("oops").merge(5).merge(json!(null));
    assert!(matches!(data.try_merge("oops"), Err(Error::NotAnArray)));
    assert!(matches!(data.try_merge(json!(null)), Err(Error::NotAnArray)));
    data.try_merge(json!({"b": 2})).unwrap();
    assert_eq!(data.to_json(), r#"{"a":1,"b":2}"#);
}

#[test]
fn literal_keys_have_no_syntax() {
    let original = json!({"prefs": {"a": 1, "b": 2}});
    for key in ["*", "{first}", "{last}", "a.b", "", "\\*", "x->y", "año"] {
        let mut data = Schemaless::from_value(original.clone());
        assert_eq!(data.get_in(["prefs", key]), None, "{key}");
        data.try_set_in(["prefs", key], "new").unwrap();
        assert_eq!(data.get_in(["prefs", key]), Some(json!("new")), "{key}");
        assert_eq!(data.get_in(["prefs", "a"]), Some(json!(1)), "{key} reached another key");
        assert_eq!(data.get_in(["prefs", "b"]), Some(json!(2)), "{key} reached another key");
        data.forget_in(["prefs", key]);
        assert_eq!(data.to_value(), original, "{key}");
    }
}

#[test]
fn literal_keys_follow_the_rules_of_php_array_keys() {
    let mut data = Schemaless::new();
    data.try_set_in(["list", "0"], "a").unwrap().try_set_in(["list", "1"], "b").unwrap();
    assert_eq!(data.to_json(), r#"{"list":["a","b"]}"#);
    assert_eq!(data.get_in(["list", "01"]), None);
    // Nothing to name: no value, nothing removed, nothing written.
    assert_eq!(data.get_in(Vec::<&str>::new()), None);
    data.forget_in(Vec::<&str>::new()).forget_in(["list", "0", "deeper"]).forget_in(["missing", "x"]);
    assert!(matches!(data.try_set_in(Vec::<&str>::new(), 1), Err(Error::EmptyPath)));
    assert_eq!(data.to_json(), r#"{"list":["a","b"]}"#);
    // A scalar on the way is replaced, as with `set`.
    data.try_set_in(["list", "0", "x"], 1).unwrap();
    assert_eq!(data.to_json(), r#"{"list":[{"x":1},"b"]}"#);
}

#[test]
fn the_text_path_keeps_the_php_syntax() {
    let mut data = Schemaless::from_value(json!({"prefs": {"a": 1, "b": 2}}));
    data.set("prefs.*", "all");
    assert_eq!(data.to_json(), r#"{"prefs":{"a":"all","b":"all"}}"#);
    // `\*` escapes a read only: written, it is a key with a backslash (as in PHP).
    let mut data = Schemaless::new();
    data.set("a.\\*", 1);
    assert_eq!(data.to_json(), r#"{"a":{"\\*":1}}"#);
    assert_eq!(data.get("a.\\*"), None);
}

#[test]
fn behaviours_inherited_from_php() {
    // "Only if missing" still replaces a scalar that is in the way.
    let mut data = Schemaless::from_value(json!({"a": 1}));
    data.fill("a.b", 2);
    assert_eq!(data.to_json(), r#"{"a":[]}"#);
    // `Arr::forget` has no wildcards.
    let mut data = Schemaless::from_value(json!({"items": [{"seen": true}]}));
    data.forget("items.*.seen");
    assert_eq!(data.to_json(), r#"{"items":[{"seen":true}]}"#);
    // Equality ignores the order, like `==` of PHP arrays.
    assert_eq!(Schemaless::from_json(r#"{"a":1,"b":2}"#), Schemaless::from_json(r#"{"b":2,"a":1}"#));
    // JSON has no NaN or infinity: they are `null` by the time they are a `Value`.
    let mut data = Schemaless::new();
    data.set("a", f64::NAN).set("b", f64::INFINITY);
    assert_eq!(data.to_json(), r#"{"a":null,"b":null}"#);
}

#[test]
fn double_wildcards_flatten_one_level_per_extra_wildcard() {
    let data = Schemaless::from_value(json!({"a": [[{"k": 1}], [], {"z": {"k": 2}}, 7]}));
    // What is not an array is dropped; the keys of what is flattened are renumbered.
    assert_eq!(data.get("a.*.*"), Some(json!([{"k": 1}, {"k": 2}])));
    assert_eq!(data.get("a.*.*.k"), Some(json!([1, 2])));
    assert_eq!(data.get("a.*.*.*"), Some(json!([1, 2])));
    let data = Schemaless::from_value(json!({"a": [{"k": "first", "9": 1}, {"k": "second", "9": 2}]}));
    assert_eq!(data.get("a.*.*"), Some(json!(["first", 1, "second", 2])));
    assert_eq!(data.get("a.*.\\*"), Some(json!([null, null])));
}

#[test]
fn every_way_of_writing_the_document_agrees() {
    for value in
        [json!({}), json!([1, [2, {"b": null}]]), json!({"1": "gap"}), json!({"z": 1.5, "a": {"0": 1}, "ñ": "é/"})]
    {
        let data = Schemaless::from_value(value);
        let json = data.to_json();
        assert_eq!(data.to_value().to_string(), json);
        assert_eq!(data.to_string(), json);
        assert_eq!(serde_json::to_string(&data).unwrap(), json);
        assert_eq!(serde_json::to_value(&data).unwrap().to_string(), json);
        assert_eq!(Value::from(data.clone()).to_string(), json);
    }
}

/// What `Arr::forget` answers key by key, as the PHP package calls it (checked against PHP).
#[test]
fn forgetting_many_keys_goes_through_them_in_order() {
    let start = json!({"a.b": 1, "a": {"b": 2, "c": 3, "d": 4}, "z": 5, "y": 6, "x": 7});
    for (keys, expected) in [
        // The literal key goes first; asked again, the same text is the path.
        (&["a.b"][..], r#"{"a":{"b":2,"c":3,"d":4},"z":5,"y":6,"x":7}"#),
        (&["a.b", "a.b"], r#"{"a":{"c":3,"d":4},"z":5,"y":6,"x":7}"#),
        // Under a key that is already gone there is nothing left to reach.
        (&["a", "a.c", "z"], r#"{"a.b":1,"y":6,"x":7}"#),
        (&["a.c", "a", "z.deeper"], r#"{"a.b":1,"z":5,"y":6,"x":7}"#),
        // What stays keeps its order.
        (&["y", "a.c", "a.b", "missing", "y"], r#"{"a":{"b":2,"d":4},"z":5,"x":7}"#),
        // The path of a key that was there does not become a key of the top level.
        (&["a.b", "a.c", "a.d", "a.b"], r#"{"a":[],"z":5,"y":6,"x":7}"#),
    ] {
        let mut data = Schemaless::from_value(start.clone());
        data.forget_many(keys);
        assert_eq!(data.to_json(), expected, "{keys:?}");
    }
}

/// Removing one key at a time shifted the rest of the map each time: this took minutes. The bound is far above what
/// it takes now, so a slow or busy machine does not fail it.
#[test]
fn forgetting_many_keys_takes_linear_time() {
    const KEYS: usize = 100_000;
    let flat: serde_json::Map<String, Value> = (0..KEYS).map(|n| (format!("k{n}"), json!(n))).collect();
    let mut data = Schemaless::from_value(json!({ "nested": flat.clone() }));
    data.merge(Value::Object(flat));
    let top: Vec<String> = (0..KEYS).map(|n| format!("k{n}")).collect();
    let inner: Vec<String> = (0..KEYS).map(|n| format!("nested.k{n}")).collect();

    let start = std::time::Instant::now();
    data.forget_many(&top).forget_many(&inner);
    let elapsed = start.elapsed();

    assert_eq!(data.to_json(), r#"{"nested":[]}"#);
    assert!(elapsed.as_secs() < 20, "{elapsed:?}");
}

/// `serde_json` reads an object with one of these keys as something else when `arbitrary_precision` (which
/// `laravel-rust` enables) or `raw_value` is on: a document that holds one could be written and never read again.
#[test]
fn the_keys_serde_json_keeps_for_itself_are_refused() {
    for key in ["$serde_json::private::Number", "$serde_json::private::RawValue"] {
        let object = || Value::Object([(key.to_owned(), json!("x"))].into_iter().collect());
        let mut data = Schemaless::from_value(json!({"keep": 1}));
        let errors = [
            data.try_set(key, "x").map(drop).expect_err("try_set path"),
            data.try_set(&format!("a.{key}.b"), 1).map(drop).expect_err("try_set segment"),
            data.try_set("a", object()).map(drop).expect_err("try_set value"),
            data.try_set("a", json!([{"b": object()}])).map(drop).expect_err("try_set nested value"),
            data.try_fill(key, 1).map(drop).expect_err("try_fill"),
            data.try_set_in(["a", key], 1).map(drop).expect_err("try_set_in key"),
            data.try_set_in(["a"], object()).map(drop).expect_err("try_set_in value"),
            data.try_merge(object()).map(drop).expect_err("try_merge"),
            Schemaless::try_from_value(object()).map(drop).expect_err("try_from_value"),
        ];
        for error in errors {
            assert!(error.to_string().contains("reserved"), "{key}: {error}");
        }
        assert_eq!(data.to_json(), r#"{"keep":1}"#, "{key}");
        assert!(Schemaless::from_value(object()).is_empty(), "{key}");
        assert!(std::panic::catch_unwind(|| Schemaless::new().set(key, 1).len()).is_err(), "{key}");
    }
    // Only these exact keys.
    let mut data = Schemaless::new();
    data.try_set_in(["$serde_json::private::Other"], 1).unwrap();
    assert_eq!(Schemaless::try_from_json(&data.to_json()).unwrap(), data);
}
