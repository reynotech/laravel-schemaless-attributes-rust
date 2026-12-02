//! The model cast and the query scope on MySQL: values, concurrent writes, isolation and query plans.
//!
//! The tests are ignored unless asked for, and need a server URL without a database, from a user that may create
//! and drop databases:
//!
//! ```sh
//! SCHEMALESS_TEST_MYSQL_URL=mysql://user:password@127.0.0.1:3306 \
//!     cargo test --features mysql --test mysql -- --ignored
//! ```
//!
//! Each test creates a database of its own, `schemaless_test_<process>_<time>_<number>`, and drops that one and no
//! other when it passes. A test that fails leaves its database behind to look at.

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use laravel::config::database::{ConnectionConfig, Database};
use laravel::db::{self, Condition, Values, col, sqlx::AssertSqlSafe};
use laravel::model::{create, model, update};
use laravel::numeric::Decimal;
use laravel::task;
use laravel::testing::prelude::*;
use schemaless_attributes::{Error, Schemaless, attribute, with_attributes};
use serde_json::{Value, json};

const SERVER_URL: &str = "SCHEMALESS_TEST_MYSQL_URL";
const SERVER: &str = "sch_server";
const CONNECTION: &str = "sch";
/// Another pool on the same database: what runs here is outside the transactions of [`CONNECTION`].
const OTHER: &str = "sch_other";
/// The same database without the cache of prepared statements.
const UNCACHED: &str = "sch_uncached";

thread_local! {
    /// The database of the test running on this thread.
    static DATABASE: RefCell<String> = const { RefCell::new(String::new()) };
}

#[model]
pub struct Printer {
    pub id: i64,
    pub name: String,
    pub config: Schemaless,
    pub data: Option<Schemaless>,
}

/// A name no other test, process or earlier run has.
fn unique_database() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let time = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_nanos());
    format!("schemaless_test_{}_{time}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))
}

fn database() -> String {
    DATABASE.with_borrow(Clone::clone)
}

fn app() -> Application {
    let server = std::env::var(SERVER_URL).unwrap_or_else(|_| panic!("set {SERVER_URL}, see tests/mysql.rs"));
    let server = server.trim_end_matches('/').to_owned();
    DATABASE.set(unique_database());
    let url = format!("{server}/{}", database());
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("DB_CONNECTION", CONNECTION)
        .with_config(move |config, _| {
            let databases = config.section_mut::<Database>();
            databases.add_connection(CONNECTION, ConnectionConfig::new(url.clone()));
            databases.add_connection(OTHER, ConnectionConfig::new(url.clone()));
            databases.add_connection(UNCACHED, ConnectionConfig::new(format!("{url}?statement-cache-capacity=0")));
            databases.add_connection(SERVER, ConnectionConfig::new(server.clone()));
        })
        .create()
}

async fn run(connection: &str, sql: impl Into<String>) {
    db::connection(connection).unwrap().query(AssertSqlSafe(sql.into())).unprepared().await.unwrap();
}

async fn prepare() {
    // No `IF NOT EXISTS`: a name that is taken is not ours to use, or to drop later.
    run(SERVER, format!("CREATE DATABASE `{}` CHARACTER SET utf8mb4", database())).await;
    run(
        CONNECTION,
        "CREATE TABLE printers (
            id BIGINT AUTO_INCREMENT PRIMARY KEY,
            name VARCHAR(255) NOT NULL,
            config JSON NULL,
            data JSON NULL
        )",
    )
    .await;
}

/// Drops the database this test created.
async fn clean_up() {
    run(SERVER, format!("DROP DATABASE `{}`", database())).await;
}

async fn stored(id: i64, column: &str) -> (String, Value) {
    let rows = db::connection(CONNECTION)
        .unwrap()
        .query(AssertSqlSafe(format!(
            "SELECT JSON_TYPE(`{column}`) AS kind, CAST(`{column}` AS CHAR) AS text FROM printers WHERE id = {id}"
        )))
        .select()
        .await
        .unwrap();
    let kind: String = rows[0].try_get("kind").unwrap();
    let text: String = rows[0].try_get("text").unwrap();
    (kind, serde_json::from_str(&text).unwrap())
}

async fn printer(id: i64) -> Printer {
    Printer::query().filter(Printer::id.eq(id)).get().await.unwrap().remove(0)
}

fn names(printers: &[Printer]) -> Vec<&str> {
    printers.iter().map(|printer| printer.name.as_str()).collect()
}

/// The names of the rows a condition finds, in the order they were created.
async fn matching(condition: Condition) -> Vec<String> {
    let found = Printer::query().filter(condition).order_by(Printer::id.asc()).get().await.unwrap();
    names(&found).into_iter().map(str::to_owned).collect()
}

/// A row for several writers to change.
async fn counter() -> i64 {
    create!(Printer { name: "counter", config: Schemaless::from_value(json!({"hits": 0})) }).await.unwrap().id
}

/// `SELECT ... FOR UPDATE`: waits for whoever holds the row and reads what it left.
async fn locked(id: i64) -> Printer {
    Printer::query().filter(Printer::id.eq(id)).lock_for_update().get().await.unwrap().remove(0)
}

async fn hits_seen_by(connection: &str, id: i64) -> i64 {
    let sql = format!("SELECT CAST(config->>'$.hits' AS SIGNED) AS hits FROM printers WHERE id = {id}");
    db::connection(connection).unwrap().query(AssertSqlSafe(sql)).select().await.unwrap()[0].try_get("hits").unwrap()
}

#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn a_model_writes_and_reads_the_column() {
    prepare().await;
    let mut config = Schemaless::new();
    config.set("paper.size", "A4").set("copies", 2).set("trays.0", "main");
    let created = create!(Printer { name: "write", config: config.clone() }).await.unwrap();

    let (kind, json) = stored(created.id, "config").await;
    assert_eq!(kind, "OBJECT");
    assert_eq!(json, json!({"paper": {"size": "A4"}, "copies": 2, "trays": ["main"]}));

    let read = printer(created.id).await;
    assert_eq!(read.config, config);
    assert_eq!(read.config.get("paper.size"), Some(json!("A4")));
    assert_eq!(read.data, None);
    clean_up().await;
}

#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn a_null_column_reads_as_empty_like_laravel() {
    prepare().await;
    run(CONNECTION, "INSERT INTO printers (name, config, data) VALUES ('null', NULL, NULL)").await;
    let read = Printer::query().filter(Printer::name.eq("null")).get().await.unwrap().remove(0);
    assert!(read.config.is_empty());
    assert_eq!(read.data, None);
    clean_up().await;
}

#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn rows_written_by_php_read_back_the_same() {
    prepare().await;
    // What `json_encode` writes for an empty array, a list that lost its first element, and keys 0, 1.
    for (name, json, expected) in [
        ("php-empty", "[]", "[]"),
        ("php-object", "{}", "[]"),
        ("php-gap", r#"{"1":"b"}"#, r#"{"1":"b"}"#),
        ("php-list", r#"{"0":"a","1":"b"}"#, r#"["a","b"]"#),
        ("php-scalar", "5", "[]"),
        ("php-whole-float", r#"{"price":2.0}"#, r#"{"price":2}"#),
    ] {
        run(CONNECTION, format!("INSERT INTO printers (name, config) VALUES ('{name}', '{json}')")).await;
        let read = Printer::query().filter(Printer::name.eq(name)).get().await.unwrap().remove(0);
        assert_eq!(read.config.to_json(), expected, "{name}");
    }
    clean_up().await;
}

#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn an_empty_value_is_written_as_an_array_like_laravel() {
    prepare().await;
    let created = create!(Printer { name: "empty", config: Schemaless::new() }).await.unwrap();
    assert_eq!(stored(created.id, "config").await, ("ARRAY".to_owned(), json!([])));
    clean_up().await;
}

#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn an_update_writes_the_changed_value() {
    prepare().await;
    let mut config = Schemaless::new();
    config.set("a", 1).set("b.c", 2);
    let mut created = create!(Printer { name: "update", config: config.clone() }).await.unwrap();

    config.forget("b.c").set("d", "x");
    update!(created { config: config.clone() }).await.unwrap();

    assert_eq!(stored(created.id, "config").await.1, json!({"a": 1, "b": [], "d": "x"}));
    assert_eq!(printer(created.id).await.config, config);
    clean_up().await;
}

#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn the_scope_filters_on_attributes() {
    prepare().await;
    for (name, config) in [
        ("scope-a4", json!({"paper": {"size": "A4"}, "copies": 2})),
        ("scope-a3", json!({"paper": {"size": "A3"}, "copies": 2})),
        ("scope-none", json!({"copies": 5})),
    ] {
        create!(Printer { name: name, config: Schemaless::from_value(config) }).await.unwrap();
    }
    let like = Printer::name.contains("scope-");

    let a4 =
        Printer::query().filter(like.clone() & with_attributes("config", [("paper->size", "A4")])).get().await.unwrap();
    assert_eq!(names(&a4), ["scope-a4"]);

    let two = Printer::query().filter(like.clone() & with_attributes("config", [("copies", 2)])).get().await.unwrap();
    assert_eq!(names(&two), ["scope-a4", "scope-a3"]);

    let both = Printer::query()
        .filter(
            like.clone()
                & with_attributes("config", [("copies", 2)])
                & with_attributes("config", [("paper->size", "A3")]),
        )
        .get()
        .await
        .unwrap();
    assert_eq!(names(&both), ["scope-a3"]);

    let many = Printer::query().filter(like & attribute("config", "copies").gt(2)).get().await.unwrap();
    assert_eq!(names(&many), ["scope-none"]);
    clean_up().await;
}

#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn the_scope_compares_each_type_as_documented() {
    prepare().await;
    for (name, config) in [
        ("native", json!({"copies": 2, "price": 1.5, "duplex": true, "note": null, "paper": {"size": "A4"}})),
        ("text", json!({"copies": "2", "price": "1.5", "duplex": "true", "note": "null", "paper": {"size": "a4"}})),
        ("bare", json!({})),
    ] {
        create!(Printer { name: name, config: Schemaless::from_value(config) }).await.unwrap();
    }
    // Compared as text on MySQL: the number 2 and the string "2" both match, and so do `true` and "true".
    for condition in [
        with_attributes("config", [("copies", 2)]),
        with_attributes("config", [("copies", "2")]),
        with_attributes("config", [("price", 1.5)]),
        with_attributes("config", [("duplex", true)]),
        with_attributes("config", [("copies", json!(2))]),
        with_attributes("config", [("duplex", json!(true))]),
    ] {
        assert_eq!(matching(condition).await, ["native", "text"]);
    }
    // The comparison of text is exact about case.
    assert_eq!(matching(with_attributes("config", [("paper->size", "A4")])).await, ["native"]);
    assert_eq!(matching(with_attributes("config", [("paper->size", json!("a4"))])).await, ["text"]);
    // A null finds nothing, negated or not, and neither does it turn into the string "null". Unlike PHP.
    for condition in [
        with_attributes("config", [("note", None::<i64>)]),
        with_attributes("config", [("note", None::<&str>)]),
        with_attributes("config", [("note", json!(null))]),
        with_attributes("config", [("missing", json!(null))]),
    ] {
        assert!(matching(condition.clone()).await.is_empty());
        assert!(matching(!condition).await.is_empty());
    }
    // `null` and missing are asked for explicitly; the string "null" is neither.
    assert_eq!(matching(attribute("config", "note").is_null()).await, ["native", "bare"]);
    assert_eq!(matching(attribute("config", "note").is_not_null()).await, ["text"]);
    assert_eq!(
        matching(with_attributes("config", [("copies", 2)]) & attribute("config", "note").is_null()).await,
        ["native"]
    );
    // An object or a list given to the scope matches nothing here, unlike on SQLite.
    assert!(matching(with_attributes("config", [("paper", json!({"size": "A4"}))])).await.is_empty());
    clean_up().await;
}

#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn a_json_column_does_not_keep_the_order_of_keys() {
    prepare().await;
    let mut config = Schemaless::new();
    config.set("zeta", 1).set("a", 2).set("beta", 3);
    let created = create!(Printer { name: "order", config: config.clone() }).await.unwrap();
    let read = printer(created.id).await;
    assert_eq!(read.config.keys().collect::<Vec<_>>(), ["a", "beta", "zeta"]);
    assert_eq!(read.config.get("{first}"), Some(json!(2)));
    assert_eq!(read.config, config);

    // Keys 0 and 1 written backwards are an object here and come back as a list.
    let reversed = Schemaless::from_json(r#"{"1":"b","0":"a"}"#);
    assert_eq!(reversed.to_json(), r#"{"1":"b","0":"a"}"#);
    let created = create!(Printer { name: "list", config: reversed }).await.unwrap();
    assert_eq!(printer(created.id).await.config.to_json(), r#"["a","b"]"#);
    clean_up().await;
}

#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn a_json_column_stops_at_a_hundred_levels() {
    prepare().await;
    let nested = |levels| (0..levels).fold(json!(1), |inner, _| json!({ "a": inner }));
    let fits = Schemaless::from_value(nested(100));
    let created = create!(Printer { name: "fits", config: fits.clone() }).await.unwrap();
    assert_eq!(printer(created.id).await.config, fits);

    // The crate accepts up to `MAX_DEPTH`; MySQL refuses the write, it does not truncate.
    let deeper = Schemaless::from_value(nested(101));
    assert!(!deeper.is_empty());
    let error = create!(Printer { name: "deeper", config: deeper }).await.map(drop).unwrap_err();
    assert!(error.to_string().contains("maximum depth"), "{error}");
    assert_eq!(Printer::query().filter(Printer::name.eq("deeper")).get().await.unwrap().len(), 0);
    clean_up().await;
}

#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn changing_the_field_in_place_writes_nothing_and_a_copy_does() {
    prepare().await;
    let id = counter().await;
    let mut printer = printer(id).await;
    printer.config.set("hits", 1);
    let config = printer.config.clone();
    update!(printer { config }).await.unwrap();
    assert_eq!(stored(id, "config").await.1, json!({"hits": 0}));

    let mut printer = self::printer(id).await;
    let mut config = printer.config.clone();
    config.set("hits", 1);
    update!(printer { config }).await.unwrap();
    assert_eq!(stored(id, "config").await.1, json!({"hits": 1}));
    clean_up().await;
}

#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn readers_never_see_half_of_a_write() {
    const WRITES: i64 = 80;
    /// A document whose every number is the same.
    fn generation(number: i64) -> Schemaless {
        Schemaless::from_value(json!({"a": number, "list": vec![number; 200], "z": {"b": number}}))
    }
    prepare().await;
    let id = create!(Printer { name: "torn", config: generation(0) }).await.unwrap().id;
    let done = Arc::new(AtomicBool::new(false));
    let readers: Vec<_> = (0..6)
        .map(|_| {
            let done = done.clone();
            task::spawn(async move {
                let mut seen = HashSet::new();
                while !done.load(Ordering::Acquire) {
                    let config = printer(id).await.config;
                    let number = config.get_as::<i64>("a").unwrap().unwrap();
                    assert_eq!(config, generation(number));
                    seen.insert(number);
                }
                seen
            })
        })
        .collect();

    let mut writer = printer(id).await;
    for number in 1..=WRITES {
        update!(writer { config: generation(number) }).await.unwrap();
    }
    done.store(true, Ordering::Release);
    let mut seen = HashSet::new();
    for reader in readers {
        seen.extend(reader.await.unwrap());
    }
    // The readers did run between the writes.
    assert!(seen.len() > 2, "{seen:?}");
    clean_up().await;
}

/// The whole column is written: of two changes made from the same read, only the later one stays.
#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn concurrent_changes_without_a_lock_lose_all_but_one() {
    const WRITERS: usize = 8;
    prepare().await;
    let id = counter().await;
    // Every writer reads before any of them writes.
    let all_have_read = Arc::new(tokio::sync::Barrier::new(WRITERS));
    let writers: Vec<_> = (0..WRITERS)
        .map(|number| {
            let all_have_read = all_have_read.clone();
            task::spawn(async move {
                let mut printer = printer(id).await;
                all_have_read.wait().await;
                let mut config = printer.config.clone();
                config.set("hits", 1).set(&format!("by.t{number}"), true);
                update!(printer { config }).await.unwrap();
            })
        })
        .collect();
    for writer in writers {
        writer.await.unwrap();
    }
    let config = printer(id).await.config;
    assert_eq!(config.get("hits"), Some(json!(1)));
    assert_eq!(config.get("by").unwrap().as_object().unwrap().len(), 1, "{config}");

    // Another column is another write: nothing is lost between `config` and `data`.
    let (mut first, mut second) = (printer(id).await, printer(id).await);
    let mut config = first.config.clone();
    config.set("hits", 2);
    let data = Some(Schemaless::from_value(json!({"seen": true})));
    let (written, also) = task::join!(update!(first { config }), update!(second { data }));
    written.unwrap();
    also.unwrap();
    let read = printer(id).await;
    assert_eq!(read.config.get("hits"), Some(json!(2)));
    assert_eq!(read.data.unwrap().get("seen"), Some(json!(true)));
    clean_up().await;
}

/// The way to change a document that others change: read it again inside a transaction, with a lock.
#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn a_locked_read_in_a_transaction_keeps_every_change() {
    const WRITERS: i64 = 40;
    prepare().await;
    let id = counter().await;
    let writers: Vec<_> = (0..WRITERS)
        .map(|number| {
            task::spawn(db::transaction_with_attempts(5, async move |_| {
                let mut printer = locked(id).await;
                let mut config = printer.config.clone();
                config.set("hits", config.get_as::<i64>("hits")?.unwrap_or(0) + 1);
                config.set(&format!("by.t{number}"), true);
                update!(printer { config }).await?;
                Ok(())
            }))
        })
        .collect();
    for writer in writers {
        writer.await.unwrap().unwrap();
    }
    let config = printer(id).await.config;
    assert_eq!(config.get("hits"), Some(json!(WRITERS)));
    assert_eq!(config.get("by").unwrap().as_object().unwrap().len(), usize::try_from(WRITERS).unwrap());
    clean_up().await;
}

#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn a_transaction_reads_a_snapshot_until_it_locks() {
    prepare().await;
    let id = counter().await;
    db::connection(CONNECTION)
        .unwrap()
        .transaction(async |_| {
            assert_eq!(printer(id).await.config.get("hits"), Some(json!(0)));
            // Another session writes and commits.
            run(OTHER, format!("UPDATE printers SET config = JSON_OBJECT('hits', 1) WHERE id = {id}")).await;
            // `REPEATABLE READ`, the default of MySQL: a plain read still answers the old document, so what is
            // derived from it and written would undo the other change.
            assert_eq!(printer(id).await.config.get("hits"), Some(json!(0)));
            assert_eq!(locked(id).await.config.get("hits"), Some(json!(1)));
            Ok(())
        })
        .await
        .unwrap();
    clean_up().await;
}

/// A rolled back write is never seen outside, but the model in memory keeps it.
#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn a_rollback_leaves_the_column_but_not_the_model_as_they_were() {
    prepare().await;
    let id = counter().await;
    let mut printer = printer(id).await;
    let mut config = printer.config.clone();
    config.set("hits", 1);
    let outcome: laravel::Result<()> = db::connection(CONNECTION)
        .unwrap()
        .transaction(async |_| {
            update!(printer { config: config.clone() }).await?;
            assert_eq!(hits_seen_by(OTHER, id).await, 0, "a dirty read");
            Err(Error::EmptyPath.into())
        })
        .await;
    assert!(outcome.is_err());
    assert_eq!(hits_seen_by(OTHER, id).await, 0);

    // So trying again with the same model writes nothing: read the model again, inside the retried closure.
    assert_eq!(printer.config, config);
    update!(printer { config }).await.unwrap();
    assert_eq!(hits_seen_by(OTHER, id).await, 0);
    clean_up().await;
}

/// `update` on the query builder with `column->key` changes one key in place (`JSON_SET`), without a read.
#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn writing_one_key_in_place_needs_the_objects_on_the_way() {
    async fn write(id: i64, path: &str) {
        let row = db::connection(CONNECTION).unwrap().table("printers").filter(col("id").eq(id));
        row.update(Values::new().set(path, 1)).await.unwrap();
    }
    prepare().await;
    let id = create!(Printer { name: "in-place", config: Schemaless::from_value(json!({"by": {"start": 1}})) })
        .await
        .unwrap()
        .id;
    let writers: Vec<_> =
        (0..16).map(|number| task::spawn(async move { write(id, &format!("config->by->t{number}")).await })).collect();
    for writer in writers {
        writer.await.unwrap();
    }
    assert_eq!(printer(id).await.config.get("by").unwrap().as_object().unwrap().len(), 17);

    // Nothing happens, and no error, when the parent is missing, when the document is the `[]` that an empty
    // value is stored as, or when the column is `NULL`.
    write(id, "config->missing->key").await;
    assert_eq!(printer(id).await.config.get("missing"), None);
    let empty = create!(Printer { name: "empty", config: Schemaless::new() }).await.unwrap().id;
    write(empty, "config->key").await;
    write(empty, "data->key").await;
    assert_eq!(stored(empty, "config").await, ("ARRAY".to_owned(), json!([])));
    assert_eq!(printer(empty).await.data, None);
    clean_up().await;
}

/// The names of what `condition` finds through `connection`.
async fn found_through(connection: &str, condition: Condition) -> Vec<String> {
    let query = db::connection(connection).unwrap().table("printers").filter(condition).order_by(col("id").asc());
    let rows = query.into_query().select().await.unwrap();
    rows.iter().map(|row| row.try_get("name").unwrap()).collect()
}

async fn mixed_values() {
    prepare().await;
    run(
        CONNECTION,
        r#"INSERT INTO printers (name, config) VALUES ('seven', '{"c":7}'), ('padded', '{"c":"07"}'),
           ('suffixed', '{"c":"7x"}'), ('word', '{"c":"abc"}'), ('zero', '{"c":0}'), ('flag', '{"c":true}'),
           ('day', '{"c":"2026-01-02"}'), ('loose', '{"c":"2026-1-2"}')"#,
    )
    .await;
}

fn c_is(value: impl Into<db::Value<'static>>) -> Condition {
    with_attributes("config", [("c", value.into())])
}

/// MySQL converts a string to compare it with a number, as for the same query in Laravel.
#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn a_number_also_finds_the_strings_that_convert_to_it() {
    mixed_values().await;
    assert_eq!(matching(c_is(7_i64)).await, ["seven", "padded", "suffixed"]);
    assert_eq!(matching(c_is(0_i64)).await, ["word", "zero", "flag"]);
    assert_eq!(matching(c_is("7")).await, ["seven"]);
    clean_up().await;
}

/// On one connection, so every statement is prepared and cached there.
#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn a_text_is_not_compared_as_a_number_after_a_number_was() {
    mixed_values().await;
    db::connection(CONNECTION)
        .unwrap()
        .transaction(async |_| {
            for _ in 0..2 {
                assert_eq!(matching(c_is(7_i64)).await, ["seven", "padded", "suffixed"]);
                assert!(matching(c_is(7.5)).await.is_empty());
                assert_eq!(matching(c_is("abc")).await, ["word"]);
                assert_eq!(matching(c_is("07")).await, ["padded"]);
                assert_eq!(matching(c_is(true)).await, ["flag"]);
                assert_eq!(matching(c_is(json!("abc"))).await, ["word"]);
                let day = db::Value::Date(Some("2026-01-02".parse().unwrap()));
                assert_eq!(matching(c_is(day)).await, ["day", "loose"]);
                assert_eq!(matching(c_is("2026-1-2")).await, ["loose"]);
                // A comparison written by hand with a number is another statement too.
                assert_eq!(matching(attribute("config", "c").eq(7)).await, ["seven", "padded", "suffixed"]);
                assert_eq!(matching(c_is("abc")).await, ["word"]);
            }
            Ok(())
        })
        .await
        .unwrap();
    clean_up().await;
}

/// Both orders: whoever runs first, the other keeps its own statement and so its own parameter types.
#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn the_scope_and_attribute_never_share_a_statement() {
    mixed_values().await;
    let date = || db::Value::Date(Some("2026-01-02".parse().unwrap()));
    let word = || db::Value::Text(Some("abc".into()));
    let number = || db::Value::BigInteger(Some(7));
    let by_hand = |value: db::Value<'static>| attribute("config", "c").eq(value);
    // Each pair on a connection of its own history: a fresh pool every time.
    for first in [date(), word(), number()] {
        db::manager().purge(CONNECTION);
        db::connection(CONNECTION)
            .unwrap()
            .transaction(async |_| {
                matching(by_hand(first.clone())).await;
                assert_eq!(matching(c_is(7_i64)).await, ["seven", "padded", "suffixed"], "after {first:?}");
                assert_eq!(matching(c_is("abc")).await, ["word"], "after {first:?}");
                assert_eq!(matching(c_is(date())).await, ["day", "loose"], "after {first:?}");
                Ok(())
            })
            .await
            .unwrap();
        db::manager().purge(CONNECTION);
        db::connection(CONNECTION)
            .unwrap()
            .transaction(async |_| {
                matching(c_is(first.clone())).await;
                assert_eq!(matching(by_hand(word())).await, ["word"], "before {first:?}");
                Ok(())
            })
            .await
            .unwrap();
        db::manager().purge(CONNECTION);
        db::connection(CONNECTION)
            .unwrap()
            .transaction(async |_| {
                matching(c_is(first.clone())).await;
                assert_eq!(matching(by_hand(date())).await, ["day", "loose"], "before {first:?}");
                Ok(())
            })
            .await
            .unwrap();
    }
    clean_up().await;
}

/// MySQL compares a number with an attribute as floats, whatever type is bound: the scope adds a comparison of the
/// text from 2^53, and refuses what it could only bind rounded.
#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn a_big_number_does_not_find_its_neighbours() {
    prepare().await;
    run(
        CONNECTION,
        r#"INSERT INTO printers (name, config) VALUES ('n92', '{"c":9007199254740992}'),
           ('n93', '{"c":9007199254740993}'), ('s93', '{"c":"9007199254740993"}'), ('max-1', '{"c":18446744073709551614}'),
           ('max', '{"c":18446744073709551615}'), ('low', '{"c":-9223372036854775807}'), ('tenth', '{"c":0.1}')"#,
    )
    .await;
    assert_eq!(matching(c_is(9_007_199_254_740_993_i64)).await, ["n93", "s93"]);
    assert_eq!(matching(c_is(9_007_199_254_740_992_i64)).await, ["n92"]);
    assert_eq!(matching(c_is(json!(9_007_199_254_740_993_u64))).await, ["n93", "s93"]);
    assert_eq!(matching(c_is(db::Value::UnsignedInteger(Some(u64::MAX)))).await, ["max"]);
    assert_eq!(matching(c_is(json!(u64::MAX - 1))).await, ["max-1"]);
    assert!(matching(c_is(i64::MIN)).await.is_empty());
    let decimal = |text: &str| db::Value::Decimal(Some(std::borrow::Cow::Owned(text.parse::<Decimal>().unwrap())));
    assert_eq!(matching(c_is(decimal("9007199254740993"))).await, ["n93", "s93"]);
    assert_eq!(matching(c_is(decimal("0.1"))).await, ["tenth"]);
    assert_eq!(matching(c_is(0.1)).await, ["tenth"]);
    // The documented limit: a float is compared as a float.
    assert_eq!(matching(c_is(18_446_744_073_709_551_615.0)).await, ["max-1", "max"]);
    let json_number = |text: &str| serde_json::from_str::<Value>(text).unwrap();
    for condition in [
        c_is(json_number("18446744073709551617")),
        c_is(json_number("0.1000000000000000000001")),
        c_is(json_number("9007199254740993.0")),
        c_is(decimal("18446744073709551617")),
        c_is(decimal("0.1000000000000000000001")),
    ] {
        for condition in [condition.clone(), !condition] {
            let error = Printer::query().filter(condition).get().await.map(drop).unwrap_err();
            assert!(error.to_string().contains("cannot be compared exactly"), "{error}");
        }
    }
    clean_up().await;
}

/// What the README says of comparisons written with `attribute`: this is MySQL with the statement cache of the
/// driver, and turning the cache off in the URL is the way around it.
#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn attribute_needs_one_kind_of_value_or_no_statement_cache() {
    mixed_values().await;
    let c = |value: db::Value<'static>| attribute("config", "c").eq(value);
    let number = || db::Value::BigInteger(Some(7));
    let word = || db::Value::Text(Some("abc".into()));
    for (connection, after_a_number) in [(CONNECTION, &["word", "zero", "flag"][..]), (UNCACHED, &["word"])] {
        db::connection(connection)
            .unwrap()
            .transaction(async |_| {
                assert_eq!(found_through(connection, c(word())).await, ["word"]);
                assert_eq!(found_through(connection, c(number())).await, ["seven", "padded", "suffixed"]);
                assert_eq!(found_through(connection, c(word())).await, after_a_number, "{connection}");
                Ok(())
            })
            .await
            .unwrap();
    }
    clean_up().await;
}

const SIZE_EXPRESSION: &str = r#"json_unquote(json_extract(config, '$."paper"."size"'))"#;

fn size_is(size: &str) -> Condition {
    with_attributes("config", [("paper->size", size)])
}

/// 1,000 rows with 100 sizes and 100 numbers of copies, and three that only an inexact comparison would find.
async fn indexable_rows() {
    prepare().await;
    run(
        CONNECTION,
        "INSERT INTO printers (name, config)
         WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 999)
         SELECT CONCAT('p', i), JSON_OBJECT('paper', JSON_OBJECT('size', CONCAT('S', i % 100)), 'copies', i % 100,
             'duplex', i % 100 = 0) FROM n",
    )
    .await;
    run(
        CONNECTION,
        r#"INSERT INTO printers (name, config) VALUES ('lower', '{"paper":{"size":"s7"}}'),
           ('fraction', '{"copies":7.4}'), ('text', '{"copies":"7"}')"#,
    )
    .await;
}

/// The index MySQL chooses for the query the scope runs, with its bindings, as a prepared statement.
async fn plan(condition: Condition) -> Option<String> {
    run(CONNECTION, "ANALYZE TABLE printers").await;
    let connection = db::connection(CONNECTION).unwrap();
    let sql = connection.table("printers").filter(condition).to_sql().unwrap();
    let mut explain = connection.query(AssertSqlSafe(format!("EXPLAIN {}", sql.text())));
    for binding in sql.bindings() {
        explain = explain.bind(binding.clone());
    }
    explain.select().await.unwrap()[0].try_get("key").unwrap()
}

async fn count(condition: Condition) -> usize {
    matching(condition).await.len()
}

#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn a_binary_text_index_serves_the_scope_without_changing_its_answers() {
    indexable_rows().await;
    let conditions = || {
        [
            size_is("S7"),
            size_is("s7"),
            with_attributes("config", [("copies", 7)]),
            with_attributes("config", [("copies", "7")]),
            with_attributes("config", [("duplex", true)]),
        ]
    };
    let mut without = Vec::new();
    for condition in conditions() {
        assert_eq!(plan(condition.clone()).await, None);
        without.push(matching(condition).await);
    }
    assert_eq!(without.iter().map(Vec::len).collect::<Vec<_>>(), [10, 1, 11, 11, 10]);

    // A generated column over the expression the scope writes.
    for (column, expression) in [
        ("paper_size", SIZE_EXPRESSION),
        ("copies_text", r#"json_unquote(json_extract(config, '$."copies"'))"#),
        ("duplex_text", r#"json_unquote(json_extract(config, '$."duplex"'))"#),
    ] {
        run(
            CONNECTION,
            format!(
                "ALTER TABLE printers ADD COLUMN {column} VARCHAR(64) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin \
                 GENERATED ALWAYS AS ({expression}) VIRTUAL, ADD INDEX {column}_index ({column})"
            ),
        )
        .await;
    }
    assert_eq!(plan(size_is("S7")).await.as_deref(), Some("paper_size_index"));
    assert_eq!(plan(with_attributes("config", [("copies", "7")])).await.as_deref(), Some("copies_text_index"));
    assert_eq!(plan(with_attributes("config", [("duplex", true)])).await.as_deref(), Some("duplex_text_index"));
    // A number is bound as a number, and MySQL cannot use a text index for it.
    assert_eq!(plan(with_attributes("config", [("copies", 7)])).await, None);
    // Neither can the `null`-or-missing filter use any of these.
    assert_eq!(plan(attribute("config", "paper->size").is_null()).await, None);
    for (condition, expected) in conditions().into_iter().zip(&without) {
        assert_eq!(&matching(condition).await, expected);
    }

    // The same as a functional index, with no column to see.
    run(CONNECTION, "ALTER TABLE printers DROP INDEX paper_size_index, DROP COLUMN paper_size").await;
    run(
        CONNECTION,
        r#"ALTER TABLE printers ADD INDEX paper_func
           ((CAST(config->>'$."paper"."size"' AS CHAR(64)) COLLATE utf8mb4_bin))"#,
    )
    .await;
    assert_eq!(plan(size_is("S7")).await.as_deref(), Some("paper_func"));
    assert_eq!(matching(size_is("S7")).await, without[0]);
    assert_eq!(matching(size_is("s7")).await, without[1]);

    // The path has to be written as the framework writes it, quotes included.
    run(CONNECTION, "ALTER TABLE printers DROP INDEX paper_func").await;
    run(
        CONNECTION,
        "ALTER TABLE printers ADD COLUMN unquoted VARCHAR(64) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin \
         GENERATED ALWAYS AS (config->>'$.paper.size') VIRTUAL, ADD INDEX unquoted_index (unquoted)",
    )
    .await;
    assert_eq!(plan(size_is("S7")).await, None);
    clean_up().await;
}

/// The traps of indexing: MySQL puts the column in place of the expression, with the rules of the column.
#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn an_index_of_another_type_changes_the_answers_or_refuses_writes() {
    indexable_rows().await;
    assert_eq!(count(size_is("s7")).await, 1);
    assert_eq!(count(with_attributes("config", [("copies", 7)])).await, 11);

    // The default collation ignores case, and now so does the scope.
    run(
        CONNECTION,
        format!(
            "ALTER TABLE printers ADD COLUMN folded VARCHAR(64) GENERATED ALWAYS AS ({SIZE_EXPRESSION}) VIRTUAL, \
             ADD INDEX folded_index (folded)"
        ),
    )
    .await;
    assert_eq!(plan(size_is("s7")).await.as_deref(), Some("folded_index"));
    assert_eq!(count(size_is("s7")).await, 11);
    // The column also refuses a value it cannot hold: the index limits what can be stored.
    let long = Schemaless::from_value(json!({"paper": {"size": "x".repeat(65)}}));
    assert!(create!(Printer { name: "long", config: long }).await.is_err());

    // A numeric column rounds: 7.4 is now found by 7.
    run(
        CONNECTION,
        r#"ALTER TABLE printers ADD COLUMN rounded BIGINT
           GENERATED ALWAYS AS (json_unquote(json_extract(config, '$."copies"'))) VIRTUAL,
           ADD INDEX rounded_index (rounded)"#,
    )
    .await;
    assert_eq!(count(with_attributes("config", [("copies", 7)])).await, 12);
    for value in [json!("many"), json!(null)] {
        let config = Schemaless::from_value(json!({ "copies": value }));
        assert!(create!(Printer { name: "refused", config: config }).await.is_err(), "{value}");
    }
    clean_up().await;
}

/// For numbers and ranges: a column of its own that holds only numbers, filtered by name.
#[laravel::test(app = app)]
#[ignore = "needs MySQL: see the top of tests/mysql.rs"]
async fn numbers_are_indexed_in_a_column_filtered_by_name() {
    indexable_rows().await;
    run(
        CONNECTION,
        r#"ALTER TABLE printers ADD COLUMN copies_number DECIMAL(30,10) GENERATED ALWAYS AS (
               CASE WHEN JSON_TYPE(JSON_EXTRACT(config, '$."copies"')) IN ('INTEGER', 'UNSIGNED INTEGER', 'DOUBLE', 'DECIMAL')
                    THEN JSON_UNQUOTE(JSON_EXTRACT(config, '$."copies"')) END
           ) VIRTUAL, ADD INDEX copies_number_index (copies_number)"#,
    )
    .await;
    let seven = || col("copies_number").eq(7);
    assert_eq!(plan(seven()).await.as_deref(), Some("copies_number_index"));
    assert_eq!(plan(col("copies_number").gt(98)).await.as_deref(), Some("copies_number_index"));
    // Only numbers: not the string "7", and 7.4 is not 7.
    assert_eq!(count(seven()).await, 10);
    // The scope is left as it was.
    assert_eq!(count(with_attributes("config", [("copies", 7)])).await, 11);
    assert_eq!(count(attribute("config", "copies").gt(98)).await, 10);
    for value in [json!("many"), json!(null), json!({"a": 1})] {
        let config = Schemaless::from_value(json!({ "copies": value }));
        create!(Printer { name: "accepted", config: config }).await.unwrap();
    }
    clean_up().await;
}

#[test]
fn each_test_gets_a_database_of_its_own() {
    let names: HashSet<String> = (0..1_000).map(|_| unique_database()).collect();
    assert_eq!(names.len(), 1_000);
    // MySQL allows 64 characters.
    assert!(names.iter().all(|name| name.len() <= 64 && name.starts_with("schemaless_test_")));
}
