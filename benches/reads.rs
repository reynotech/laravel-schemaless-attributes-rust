//! Costs of reading a document, and of forgetting many keys. Run with `cargo bench`; it needs no extra dependency.
//! Each line is the best of five samples, per call.

use std::hint::black_box;
use std::time::{Duration, Instant};

use schemaless_attributes::Schemaless;
use serde_json::{Map, Value, json};

fn measure<R>(name: &str, size: usize, mut call: impl FnMut() -> R) {
    let mut iterations = 1_u32;
    // Grow the batch until one sample takes 20 ms, so the clock does not matter.
    loop {
        let start = Instant::now();
        for _ in 0..iterations {
            black_box(call());
        }
        if start.elapsed() >= Duration::from_millis(20) {
            break;
        }
        iterations *= 2;
    }
    let best = (0..5)
        .map(|_| {
            let start = Instant::now();
            for _ in 0..iterations {
                black_box(call());
            }
            start.elapsed() / iterations
        })
        .min()
        .unwrap_or_default();
    println!("{name:<24} n={size:<6} {best:?}");
}

/// Like [`measure`] for a call that consumes its input: the copy of the document is made outside the clock.
fn measure_on_copy(name: &str, size: usize, data: &Schemaless, mut call: impl FnMut(&mut Schemaless)) {
    let best = (0..5)
        .map(|_| {
            let mut copy = data.clone();
            let start = Instant::now();
            call(black_box(&mut copy));
            let elapsed = start.elapsed();
            black_box(copy);
            elapsed
        })
        .min()
        .unwrap_or_default();
    println!("{name:<24} n={size:<6} {best:?}");
}

/// A document with `size` top-level keys, and `target` among them.
fn flat(size: usize) -> Schemaless {
    let mut map: Map<String, Value> =
        (1..size).map(|i| (format!("key{i}"), json!({"name": "value", "n": i}))).collect();
    map.insert("target".to_owned(), json!(7));
    Schemaless::from_value(Value::Object(map))
}

fn main() {
    for size in [10, 1_000, 10_000] {
        let data = flat(size);
        measure("get(literal)", size, || data.get(black_box("target")));
        measure("get(missing)", size, || data.get(black_box("nope.deeper")));
        measure("is_set(literal)", size, || data.is_set(black_box("target")));
        measure("is_set(subtree)", size, || data.is_set(black_box("key1")));
        measure("to_value", size, || data.to_value());
        measure("to_json", size, || data.to_json());
        measure("serde_json::to_string", size, || serde_json::to_string(&data).ok());
    }
    for size in [2_000, 4_000, 8_000, 16_000] {
        let data = Schemaless::from_value(json!({ "a": vec![json!([[1]]); size] }));
        measure("get(a.*)", size, || data.get(black_box("a.*")));
        measure("get(a.*.*)", size, || data.get(black_box("a.*.*")));
        measure("get(a.*.*.*)", size, || data.get(black_box("a.*.*.*")));
    }
    for size in [10, 1_000, 10_000, 50_000] {
        let members: Map<String, Value> = (0..size).map(|i| (format!("key{i}"), json!(i))).collect();
        let top = Schemaless::from_value(Value::Object(members.clone()));
        let nested = Schemaless::from_value(json!({ "in": members }));
        let keys: Vec<String> = (0..size).map(|i| format!("key{i}")).collect();
        let paths: Vec<String> = (0..size).map(|i| format!("in.key{i}")).collect();
        measure_on_copy("forget_many(all)", size, &top, |data| {
            data.forget_many(&keys);
        });
        measure_on_copy("forget_many(nested)", size, &nested, |data| {
            data.forget_many(&paths);
        });
        measure_on_copy("forget_many(two)", size, &top, |data| {
            data.forget_many([&keys[0], &keys[size / 2]]);
        });
        measure_on_copy("forget(first)", size, &top, |data| {
            data.forget(&keys[0]);
        });
        measure_on_copy("forget(last)", size, &top, |data| {
            data.forget(&keys[size - 1]);
        });
    }
}
