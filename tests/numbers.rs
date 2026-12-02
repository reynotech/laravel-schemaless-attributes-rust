//! Numbers. These run without `serde_json/arbitrary_precision`, as for an application that uses only the core, and
//! with it under the `mysql`, `postgres` and `sqlite` features.

use proptest::prelude::*;
use schemaless_attributes::Schemaless;

fn stored(json: &str) -> String {
    Schemaless::from_json(json).to_json()
}

#[test]
fn a_float_written_by_php_is_not_changed_by_reading_it() {
    for json in [r#"{"x":970.4732520000001}"#, r#"{"x":0.30000000000000004}"#, r#"{"x":-1.7976931348623157e+308}"#] {
        assert_eq!(stored(json).replace('+', ""), json.replace('+', ""));
    }
}

/// The expected text is what PHP 8.5 writes with `json_encode` for the same float.
#[test]
fn whole_floats_are_stored_as_integers_up_to_where_php_switches_to_an_exponent() {
    for (float, expected) in [
        (999_999_999_999_999.0, "999999999999999"),
        (1e15, "1000000000000000"),
        (2e15, "2000000000000000"),
        (-1e16, "-10000000000000000"),
        (9_007_199_254_740_992.0, "9007199254740992"),
        (12_345_678_901_234_568.0, "12345678901234568"),
        (72_057_594_037_927_936.0, "72057594037927940"),
        (99_999_999_999_999_984.0, "99999999999999980"),
    ] {
        let mut data = Schemaless::new();
        data.set("x", float);
        assert_eq!(data.to_json(), format!(r#"{{"x":{expected}}}"#));
        assert_eq!(data.get_as::<i64>("x").unwrap(), Some(expected.parse().unwrap()));
    }
    for float in [1e17, -1e17, 1e300, -0.0, 0.5] {
        let mut data = Schemaless::new();
        data.set("x", float);
        assert!(data.get("x").unwrap().is_f64(), "{float}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(20_000))]

    #[test]
    fn a_stored_number_is_stable(bits in any::<u64>()) {
        let float = f64::from_bits(bits);
        prop_assume!(float.is_finite());
        let mut data = Schemaless::new();
        data.set("x", float);
        let first = data.to_json();
        prop_assert_eq!(&stored(&first), &first);
        // Nothing but the rewrite of whole floats from 2^53 (to the digits PHP writes) may change the value.
        if float.abs() < 9_007_199_254_740_992.0 || float.abs() >= 1e17 {
            prop_assert_eq!(data.get("x").and_then(|value| value.as_f64()), Some(float));
        }
    }
}

/// With `arbitrary_precision` a number keeps its text. It is rewritten as an integer only when that integer is
/// exactly what the text says.
#[test]
fn a_number_is_rewritten_as_an_integer_only_when_nothing_is_lost() {
    let keeps_text = stored(r#"{"x":1.50}"#) == r#"{"x":1.50}"#;
    for (text, stored_as) in [
        ("2.0", "2"),
        ("100.000", "100"),
        ("-2.50e1", "-25"),
        ("1e2", "100"),
        ("0.0", "0"),
        ("1000000000000000.0", "1000000000000000"),
    ] {
        assert_eq!(stored(&format!(r#"{{"x":{text}}}"#)), format!(r#"{{"x":{stored_as}}}"#), "{text}");
    }
    if !keeps_text {
        return; // The parser has already made an `f64` of these.
    }
    for text in [
        "9007199254740993.0",
        "10000000000000000.5",
        "1.00000000000000000001",
        "72057594037927936.0",
        "-9007199254740993.0",
    ] {
        let json = format!(r#"{{"x":{text}}}"#);
        assert_eq!(stored(&json), json);
    }
}
