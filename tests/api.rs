use schemaless_attributes::Schemaless;
use serde_json::json;

fn attributes(value: serde_json::Value) -> Schemaless {
    Schemaless::from_value(value)
}

#[test]
fn it_reads_and_writes_dot_paths() {
    let mut config = Schemaless::new();
    config.set("printer.paper.size", "A4").set("printer.copies", 2);

    assert_eq!(config.get("printer.paper.size"), Some(json!("A4")));
    assert_eq!(config.get("printer.paper"), Some(json!({"size": "A4"})));
    assert_eq!(config.get("printer.duplex"), None);
    assert_eq!(config.get_or("printer.duplex", false), json!(false));
    assert_eq!(config.get_as::<u8>("printer.copies").unwrap(), Some(2));
    assert_eq!(config.get_as::<u8>("printer.duplex").unwrap(), None);
    assert!(config.get_as::<u8>("printer.paper.size").is_err());
}

#[test]
fn it_sets_every_element_with_a_wildcard() {
    let mut data = attributes(json!({"items": [{"name": "a"}, {"name": "b"}]}));
    assert_eq!(data.get("items.*.name"), Some(json!(["a", "b"])));
    data.set("items.*.seen", true);
    assert_eq!(data.to_json(), r#"{"items":[{"name":"a","seen":true},{"name":"b","seen":true}]}"#);
}

#[test]
fn it_reads_the_first_and_last_key() {
    let data = attributes(json!({"steps": ["one", "two", "three"]}));
    assert_eq!(data.get("steps.{first}"), Some(json!("one")));
    assert_eq!(data.get("steps.{last}"), Some(json!("three")));
}

#[test]
fn it_fills_only_what_is_missing() {
    let mut data = attributes(json!({"a": 1}));
    data.fill("a", 2).fill("b", 3);
    assert_eq!(data.to_json(), r#"{"a":1,"b":3}"#);
}

#[test]
fn it_merges_at_the_top_level_and_the_keys_are_not_paths() {
    let mut data = attributes(json!({"a": 1, "b": 2}));
    data.merge(json!({"b": 3, "c.d": 4}));
    assert_eq!(data.to_json(), r#"{"a":1,"b":3,"c.d":4}"#);
}

#[test]
fn it_forgets_keys_and_paths() {
    let mut data = attributes(json!({"a": {"b": 1, "c": 2}, "d": 3, "e.f": 4}));
    data.forget("a.b").forget_many(["d", "e.f", "missing.deep"]);
    assert_eq!(data.to_json(), r#"{"a":{"c":2}}"#);
}

#[test]
fn a_list_that_loses_an_element_keeps_its_keys_like_php() {
    let mut data = attributes(json!({"list": ["a", "b", "c"]}));
    data.forget("list.0");
    assert_eq!(data.to_json(), r#"{"list":{"1":"b","2":"c"}}"#);
    assert_eq!(data.get("list.1"), Some(json!("b")));
}

#[test]
fn an_object_with_keys_zero_one_two_is_a_list() {
    assert_eq!(attributes(json!({"0": "a", "1": "b"})).to_json(), r#"["a","b"]"#);
    assert_eq!(attributes(json!({"1": "b"})).to_json(), r#"{"1":"b"}"#);
    assert_eq!(attributes(json!({"01": "b"})).to_json(), r#"{"01":"b"}"#);
}

#[test]
fn empty_is_an_array_and_what_is_not_an_object_or_a_list_reads_as_empty() {
    assert_eq!(Schemaless::new().to_json(), "[]");
    for json in ["null", "5", r#""text""#, "true", "", "not json", r#"{"a":"#] {
        assert!(Schemaless::from_json(json).is_empty(), "{json}");
    }
    assert_eq!(Schemaless::from_json("{}").to_json(), "[]");
}

#[test]
fn a_whole_float_is_stored_as_an_integer_like_json_encode() {
    assert_eq!(attributes(json!({"price": 2.0, "tax": 0.5})).to_json(), r#"{"price":2,"tax":0.5}"#);
}

#[test]
fn has_and_is_set_ignore_null() {
    let data = attributes(json!({"a": null, "b": 0, "c": {"d": null}}));
    assert!(!data.has("a"));
    assert!(data.has("b"));
    assert!(!data.is_set("c.d"));
    assert!(data.is_set("c"));
    assert_eq!(data.get("a"), Some(json!(null)));
}

#[test]
fn it_serializes_as_plain_json() {
    #[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
    struct Row {
        extra: Schemaless,
    }
    let row: Row = serde_json::from_str(r#"{"extra":{"a":{"b":1}}}"#).unwrap();
    assert_eq!(row.extra.get("a.b"), Some(json!(1)));
    assert_eq!(serde_json::to_string(&row).unwrap(), r#"{"extra":{"a":{"b":1}}}"#);
    let empty: Row = serde_json::from_str(r#"{"extra":null}"#).unwrap();
    assert!(empty.extra.is_empty());
}

#[test]
fn it_iterates_the_top_level() {
    let data = attributes(json!({"a": 1, "b": {"c": 2}}));
    assert_eq!(data.len(), 2);
    assert_eq!(data.keys().collect::<Vec<_>>(), ["a", "b"]);
    assert_eq!(data.iter().collect::<Vec<_>>(), [("a".to_owned(), json!(1)), ("b".to_owned(), json!({"c": 2}))]);
}
