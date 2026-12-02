//! Any sequence of operations on any document: no panic, refused writes change nothing, and what is left reads back.
#![no_main]

use libfuzzer_sys::arbitrary::{self, Arbitrary};
use libfuzzer_sys::fuzz_target;
use schemaless_attributes::Schemaless;
use serde_json::Value;

#[derive(Arbitrary, Debug)]
struct Operation {
    kind: u8,
    path: String,
    /// Repeats the path, to get near and past the depth limit.
    repeat: u8,
    value: String,
}

fuzz_target!(|input: (String, Vec<Operation>)| {
    let (document, operations) = input;
    let mut data = Schemaless::from_json(&document);
    for operation in operations.into_iter().take(16) {
        let path = vec![operation.path.as_str(); usize::from(operation.repeat % 160) + 1].join(".");
        if path.len() > 4_096 {
            continue;
        }
        let value: Value = serde_json::from_str(&operation.value).unwrap_or_else(|_| operation.value.clone().into());
        let before = data.clone();
        // Wildcards over a large document multiply the value: keep the run small.
        if data.to_json().len() > 16_384 {
            break;
        }
        let refused = match operation.kind % 11 {
            0 => data.try_set(&path, value).is_err(),
            1 => data.try_fill(&path, value).is_err(),
            2 => data.try_merge(value).is_err(),
            3 => data.try_set_in(path.split('.'), value).is_err(),
            4 => {
                data.forget(&path);
                false
            }
            5 => {
                data.forget_in(path.split('.'));
                false
            }
            6 => {
                let _ = data.get(&path);
                false
            }
            7 => {
                let _ = data.get_in(path.split('.'));
                false
            }
            8 => {
                assert_eq!(data.is_set(&path), data.get(&path).is_some_and(|value| !value.is_null()));
                false
            }
            9 => {
                let _ = data.has(&path);
                false
            }
            _ => {
                // All at once is one by one.
                let keys: Vec<&str> = path.split(',').collect();
                let mut one_by_one = data.clone();
                for key in &keys {
                    one_by_one.forget(key);
                }
                data.forget_many(&keys);
                assert_eq!(data.to_json(), one_by_one.to_json());
                false
            }
        };
        if refused {
            assert_eq!(data, before);
        }
        let json = data.to_json();
        let reread = Schemaless::try_from_json(&json).expect("what is written is read back");
        assert_eq!(reread.to_json(), json);
        assert_eq!(data.to_value().to_string(), json);
    }
});
