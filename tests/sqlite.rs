//! The model integration on an in-memory SQLite database: `cargo test --features sqlite`.

use laravel::config::database::{ConnectionConfig, Database};
use laravel::db::{self, Condition, Value as Bound, sqlx::AssertSqlSafe};
use laravel::model::{create, model, update};
use laravel::testing::prelude::*;
use schemaless_attributes::{MAX_DEPTH, Schemaless, attribute, with_attributes};
use serde_json::json;

#[model]
pub struct Printer {
    pub id: i64,
    pub name: String,
    pub config: Schemaless,
    pub data: Option<Schemaless>,
}

fn app() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("DB_CONNECTION", "memory")
        .with_config(|config, _| {
            config.section_mut::<Database>().add_connection("memory", ConnectionConfig::new("sqlite::memory:"));
        })
        .create()
}

async fn run(sql: impl Into<String>) {
    db::connection("memory").unwrap().query(AssertSqlSafe(sql.into())).unprepared().await.unwrap();
}

async fn prepare() {
    run("CREATE TABLE printers (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, config TEXT NULL, \
         data TEXT NULL)")
    .await;
}

async fn named(name: &str) -> laravel::Result<Printer> {
    Ok(Printer::query().filter(Printer::name.eq(name)).get().await?.remove(0))
}

async fn insert(name: &str, config: &str) {
    run(format!("INSERT INTO printers (name, config) VALUES ('{name}', '{config}')")).await;
}

async fn sample() -> Printer {
    prepare().await;
    let mut config = Schemaless::new();
    config.set("paper.size", "A4").set("copies", 2).set("duplex", true).set("note", json!(null));
    create!(Printer { name: "a", config: config }).await.unwrap()
}

async fn matches(condition: Condition) -> usize {
    Printer::query().filter(condition).get().await.unwrap().len()
}

#[laravel::test(app = app)]
async fn a_model_writes_and_reads_the_column() {
    let created = sample().await;
    let read = named("a").await.unwrap();
    assert_eq!(read.config, created.config);
    assert_eq!(read.config.get("paper.size"), Some(json!("A4")));
    assert_eq!(read.data, None);
}

#[laravel::test(app = app)]
async fn null_and_scalars_read_as_empty() {
    prepare().await;
    run("INSERT INTO printers (name, config) VALUES ('null', NULL)").await;
    insert("json-null", "null").await;
    insert("scalar", "5").await;
    insert("text", r#""A4""#).await;
    for name in ["null", "json-null", "scalar", "text"] {
        assert!(named(name).await.unwrap().config.is_empty(), "{name}");
    }
}

#[laravel::test(app = app)]
async fn a_column_that_cannot_be_read_is_an_error_not_an_empty_value() {
    prepare().await;
    let deep = format!("{}1{}", r#"{"a":"#.repeat(MAX_DEPTH + 1), "}".repeat(MAX_DEPTH + 1));
    insert("invalid", "not json").await;
    insert("deep", &deep).await;
    for name in ["invalid", "deep"] {
        let error = named(name).await.map(drop).expect_err(name);
        assert!(error.to_string().contains("decoding column config"), "{name}: {error}");
    }
}

/// The trap of coming from PHP: this is what laravel-rust does, and the README says so.
#[laravel::test(app = app)]
async fn changing_the_field_in_place_and_updating_writes_nothing() {
    let created = sample().await;
    let mut printer = named("a").await.unwrap();
    printer.config.set("copies", 3);
    let config = printer.config.clone();
    update!(printer { config }).await.unwrap();
    assert_eq!(named("a").await.unwrap().config, created.config);

    // Updating another column does not take the change along either.
    update!(printer { name: "a" }).await.unwrap();
    assert_eq!(named("a").await.unwrap().config, created.config);
}

/// The way that works, as the README shows it.
#[laravel::test(app = app)]
async fn changing_a_copy_and_updating_with_it_writes_it() {
    sample().await;
    let mut printer = named("a").await.unwrap();

    let mut config = printer.config.clone();
    config.set("copies", 3).forget("duplex");
    update!(printer { config }).await.unwrap();

    let stored = named("a").await.unwrap().config;
    assert_eq!(stored.get("copies"), Some(json!(3)));
    assert!(!stored.has("duplex"));
    assert_eq!(printer.config, stored);
}

#[laravel::test(app = app)]
async fn the_scope_filters_on_native_values() {
    sample().await;
    assert_eq!(matches(with_attributes("config", [("paper->size", "A4")])).await, 1);
    assert_eq!(matches(with_attributes("config", [("paper->size", "A3")])).await, 0);
    assert_eq!(matches(with_attributes("config", [("copies", 2)])).await, 1);
    assert_eq!(matches(with_attributes("config", [("duplex", true)])).await, 1);
    assert_eq!(matches(attribute("config", "copies").gt(1)).await, 1);
}

/// A null finds nothing, as an equality in SQL: not the rows with a `null`, not the ones without the attribute, and
/// not every row when negated. Unlike PHP. `is_null` on [`attribute`] is how to ask for those.
#[laravel::test(app = app)]
async fn a_null_finds_nothing() {
    sample().await;
    insert("b", "{}").await;
    for name in ["note", "missing", "copies"] {
        for condition in [
            with_attributes("config", [(name, None::<i64>)]),
            with_attributes("config", [(name, None::<&str>)]),
            with_attributes("config", [(name, json!(null))]),
            with_attributes("config", [(name, Bound::Json(None))]),
        ] {
            assert_eq!(matches(condition.clone()).await, 0, "{name}");
            assert_eq!(matches(!condition).await, 0, "negated {name}");
        }
    }
    let both = with_attributes("config", [("copies", Bound::BigInteger(Some(2))), ("note", Bound::Text(None))]);
    assert_eq!(matches(both).await, 0);
    assert_eq!(matches(attribute("config", "note").is_null()).await, 2);
    assert_eq!(matches(with_attributes("config", [("copies", 2)]) & attribute("config", "note").is_null()).await, 1);
    assert_eq!(matches(attribute("config", "copies").is_not_null()).await, 1);
}

#[laravel::test(app = app)]
async fn the_scope_compares_a_scalar_json_value_by_its_type() {
    let printer = sample().await;
    // What `get` answers can be passed straight back, except a `null`, which finds nothing.
    for (name, found) in [("paper->size", 1), ("copies", 1), ("duplex", 1), ("note", 0), ("missing", 0)] {
        let value = printer.config.get(&name.replace("->", ".")).unwrap_or_default();
        assert_eq!(matches(with_attributes("config", [(name, value)])).await, found, "{name}");
    }
    assert_eq!(matches(with_attributes("config", [("copies", json!("2"))])).await, 0);
    assert_eq!(matches(with_attributes("config", [("paper", json!({"size": "A4"}))])).await, 1);
}

/// Borrowed values compile: the bindings need not be `'static`.
fn by_size(size: &str) -> Condition {
    with_attributes("config", [("paper->size", size)])
}

#[laravel::test(app = app)]
async fn the_scope_takes_borrowed_and_mixed_values() {
    sample().await;
    let size = String::from("A4");
    assert_eq!(matches(by_size(&size)).await, 1);
    let mixed = with_attributes(
        "config",
        [("paper->size", Bound::Text(Some("A4".into()))), ("copies", Bound::BigInteger(Some(2)))],
    );
    assert_eq!(matches(mixed).await, 1);
}

#[laravel::test(app = app)]
async fn no_attributes_match_every_row() {
    sample().await;
    insert("b", "{}").await;
    assert_eq!(matches(with_attributes("config", Vec::<(String, i64)>::new())).await, 2);
}

/// A limit of laravel-rust: these keys can be stored but not filtered on. It refuses them instead of writing them
/// into the SQL.
#[laravel::test(app = app)]
async fn keys_that_would_need_escaping_are_rejected_when_the_query_runs() {
    sample().await;
    for name in ["año", "x y", "paper.size", "", "a') or 1=1 --", "a\"b"] {
        let condition = with_attributes("config", [(name, 1)]);
        let error = Printer::query().filter(condition).get().await.map(drop).expect_err(name);
        assert!(error.to_string().contains("must contain only letters"), "{name}: {error}");
    }
}

#[laravel::test(app = app)]
async fn a_hostile_column_name_stays_an_identifier() {
    sample().await;
    let condition = with_attributes("config`\" = 1 or 1=1 --", [("a", 1)]);
    let error = Printer::query().filter(condition).get().await.map(drop).unwrap_err();
    assert!(error.to_string().contains("no such column"), "{error}");
}

#[laravel::test(app = app)]
async fn big_numbers_find_themselves_only_or_fail() {
    prepare().await;
    insert("n92", r#"{"c":9007199254740992}"#).await;
    insert("n93", r#"{"c":9007199254740993}"#).await;
    insert("max", r#"{"c":9223372036854775807}"#).await;
    assert_eq!(matches(with_attributes("config", [("c", 9_007_199_254_740_993_i64)])).await, 1);
    assert_eq!(matches(with_attributes("config", [("c", i64::MAX)])).await, 1);
    assert_eq!(matches(with_attributes("config", [("c", i64::MAX - 1)])).await, 0);
    // `laravel-rust` 0.1 turned `serde_json/arbitrary_precision` on, so these numbers kept their text and could not be compared
    // exactly. `laravel-rust` 0.2 does not: without it they are read as floats and the checks below do not apply.
    let keeps_text = serde_json::from_str::<serde_json::Value>("18446744073709551617").unwrap().to_string()
        == "18446744073709551617";
    for text in ["18446744073709551617", "0.1000000000000000000001", "9007199254740993.0", "1e400"] {
        if !keeps_text {
            break;
        }
        let value: serde_json::Value = serde_json::from_str(text).unwrap();
        let condition = with_attributes("config", [("c", value)]);
        let error = Printer::query().filter(condition).get().await.map(drop).expect_err(text);
        assert!(error.to_string().contains("cannot be compared exactly"), "{text}: {error}");
    }
}

/// `serde_json` and `Display` can write the same float with a different last digit: neither is a rounding.
#[laravel::test(app = app)]
async fn a_float_with_two_shortest_spellings_is_compared() {
    prepare().await;
    insert("tie", r#"{"c":233115890514796.13}"#).await;
    for text in ["233115890514796.13", "233115890514796.12"] {
        let value: serde_json::Value = serde_json::from_str(text).unwrap();
        assert_eq!(matches(with_attributes("config", [("c", value)])).await, 1, "{text}");
    }
    assert_eq!(matches(with_attributes("config", [("c", json!(233_115_890_514_796.13))])).await, 1);
}
