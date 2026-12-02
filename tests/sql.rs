//! The SQL of the query scope for each enabled driver. Nothing connects: the URLs point at a closed port.
//! `cargo test --features mysql --test sql`, and the same with `postgres` and `sqlite`.

use laravel::config::database::{ConnectionConfig, Database};
use laravel::db;
use laravel::testing::prelude::*;
use schemaless_attributes::with_attributes;
use serde_json::json;

const URLS: &[(&str, &str)] = &[
    #[cfg(feature = "mysql")]
    ("mysql", "mysql://nobody@127.0.0.1:1/none"),
    #[cfg(feature = "postgres")]
    ("postgres", "postgres://nobody@127.0.0.1:1/none"),
    #[cfg(feature = "sqlite")]
    ("sqlite", "sqlite::memory:"),
];

fn app() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_config(|config, _| {
            for (name, url) in URLS {
                config.section_mut::<Database>().add_connection(*name, ConnectionConfig::new(*url));
            }
        })
        .create()
}

fn sql<V: Into<db::Value<'static>>>(driver: &str, column: &str, name: &str, value: V) -> Result<String, String> {
    let query = db::connection(driver).unwrap().table("printers").filter(with_attributes(column, [(name, value)]));
    query.to_sql().map(|sql| format!("{} {:?}", sql.text(), sql.bindings())).map_err(|error| error.to_string())
}

#[laravel::test(app = app)]
async fn scalar_json_values_are_bound_like_native_ones() {
    for (driver, _) in URLS {
        for (json, native) in [
            (json!("A4"), db::Value::Text(Some("A4".into()))),
            (json!(2), db::Value::BigInteger(Some(2))),
            (json!(true), db::Value::Boolean(Some(true))),
            (json!(1.5), db::Value::Double(Some(1.5))),
        ] {
            assert_eq!(sql(driver, "config", "a->b", json), sql(driver, "config", "a->b", native), "{driver}");
        }
        // A null is compared as SQL compares it, with `in (NULL)`: never true, and neither is its negation.
        for null in [json!(null).into(), db::Value::BigInteger(None), db::Value::Text(None), db::Value::Json(None)] {
            let text = sql(driver, "config", "a", null).unwrap();
            assert!(text.contains(" in (") && text.contains("Text(None)"), "{driver}: {text}");
            assert!(!text.to_lowercase().contains("is null"), "{driver}: {text}");
        }
    }
}

#[laravel::test(app = app)]
async fn names_never_reach_the_sql_unescaped() {
    for (driver, _) in URLS {
        for name in ["a') or 1=1 --", "a\"b", "a`b", "a\\", "año", ""] {
            let error = sql(driver, "config", name, db::Value::BigInteger(Some(1))).unwrap_err();
            assert!(error.contains("must contain only"), "{driver} {name}: {error}");
        }
        let quote = if *driver == "postgres" { '"' } else { '`' };
        let hostile = format!("config{quote} = 1 or 1=1 --");
        let doubled = format!("config{quote}{quote} = 1 or 1=1 --");
        let text = sql(driver, &hostile, "a", db::Value::BigInteger(Some(1))).unwrap();
        assert!(text.contains(&doubled), "{driver}: {text}");
    }
}

/// MySQL keeps the type of a prepared parameter, so numbers, dates and the rest must not share a statement
/// (`tests/mysql.rs` shows what happens otherwise). The added predicates are constant.
#[laravel::test(app = app)]
async fn numbers_dates_and_texts_are_different_statements() {
    let date = db::Value::Date(Some("2026-01-02".parse().unwrap()));
    for (driver, _) in URLS {
        let text = |value: db::Value<'static>| {
            sql(driver, "config", "a", value).unwrap().split(" [").next().unwrap().to_owned()
        };
        let number = text(db::Value::BigInteger(Some(1)));
        let string = text(db::Value::Text(Some("1".into())));
        let day = text(date.clone());
        // None of them is the statement `attribute(..).eq(..)` writes, which has no marks.
        assert_eq!(number.matches(" and 1 = 1").count(), 1, "{driver}: {number}");
        assert_eq!(string.matches(" and 1 = 1").count(), 2, "{driver}: {string}");
        assert_eq!(day.matches(" and 1 = 1").count(), 3, "{driver}: {day}");
        assert_eq!(text(db::Value::Double(Some(1.5))), number, "{driver}");
    }
}

/// A number that would have to be rounded to be bound is refused when the query is built or run, instead of
/// matching its neighbours. From 2^53 an integer is also compared as text, since MySQL compares it as a float.
#[laravel::test(app = app)]
async fn numbers_are_bound_exactly_or_not_at_all() {
    for (driver, _) in URLS {
        for text in ["9007199254740992", "9223372036854775807", "18446744073709551615", "-9007199254740993"] {
            let value: serde_json::Value = serde_json::from_str(text).unwrap();
            let query = sql(driver, "config", "a", value).unwrap();
            assert!(query.contains("like") && query.contains(&format!("\"{text}\"")), "{driver}: {query}");
        }
        for value in [json!(9_007_199_254_740_991_i64), json!(-5), json!(1.5)] {
            let query = sql(driver, "config", "a", value).unwrap();
            assert!(!query.contains("like"), "{driver}: {query}");
        }
    }
}
