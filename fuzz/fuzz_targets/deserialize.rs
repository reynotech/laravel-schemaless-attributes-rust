//! Any bytes: the readers agree, never panic, and a value that is read is stable.
#![no_main]

use libfuzzer_sys::fuzz_target;
use schemaless_attributes::Schemaless;
use serde_json::Value;

fuzz_target!(|bytes: &[u8]| {
    let Ok(text) = std::str::from_utf8(bytes) else { return };
    let strict = Schemaless::try_from_json(text);
    let serde = serde_json::from_str::<Schemaless>(text);
    assert_eq!(strict.is_ok(), serde.is_ok(), "{text}");
    let lenient = Schemaless::from_json(text);
    let Ok(strict) = strict else {
        assert!(lenient.is_empty());
        return;
    };
    assert_eq!(lenient, strict);
    let json = strict.to_json();
    assert_eq!(Schemaless::try_from_json(&json).expect("stable").to_json(), json, "{text}");
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        assert_eq!(Schemaless::from_value(value).to_json(), json);
    }
    let _ = lenient.get("*.*.*");
    let _ = lenient.get("{first}.{last}.*");
});
