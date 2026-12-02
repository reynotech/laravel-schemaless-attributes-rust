//! The model cast and the query scope on PostgreSQL. **Prepared, never run**: the expectations come from the SQL the
//! framework compiles and from the PostgreSQL documentation, not from a server.
//!
//! The tests are ignored unless asked for, and need a server URL without a database, from a user that may create
//! and drop databases (PostgreSQL 13 or later):
//!
//! ```sh
//! SCHEMALESS_TEST_POSTGRES_URL=postgres://user:password@127.0.0.1:5432 \
//!     cargo test --features postgres --test postgres -- --ignored
//! ```
//!
//! Each test creates a database of its own, `schemaless_test_<process>_<time>_<number>`, and drops that one and no
//! other when it passes. A test that fails leaves its database behind to look at. The server's own `postgres`
//! database is only connected to for creating and dropping them.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use laravel::config::database::{ConnectionConfig, Database};
use laravel::db::{self, Condition, sqlx::AssertSqlSafe};
use laravel::model::{create, model, update};
use laravel::task;
use laravel::testing::prelude::*;
use schemaless_attributes::{MAX_DEPTH, Schemaless, attribute, with_attributes};
use serde_json::json;

const SERVER_URL: &str = "SCHEMALESS_TEST_POSTGRES_URL";
const SERVER: &str = "sch_server";
const CONNECTION: &str = "sch";
/// Another pool on the same database: what runs here is outside the transactions of [`CONNECTION`].
const OTHER: &str = "sch_other";

thread_local! {
    /// The database of the test running on this thread.
    static DATABASE: RefCell<String> = const { RefCell::new(String::new()) };
}

#[model]
pub struct Printer {
    pub id: i64,
    pub name: String,
    /// `jsonb`.
    pub config: Schemaless,
    /// `json`.
    pub data: Option<Schemaless>,
}

fn unique_database() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let time = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_nanos());
    format!("schemaless_test_{}_{time}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))
}

fn database() -> String {
    DATABASE.with_borrow(Clone::clone)
}

fn app() -> Application {
    let server = std::env::var(SERVER_URL).unwrap_or_else(|_| panic!("set {SERVER_URL}, see tests/postgres.rs"));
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
            databases.add_connection(SERVER, ConnectionConfig::new(format!("{server}/postgres")));
        })
        .create()
}

async fn run(connection: &str, sql: impl Into<String>) {
    db::connection(connection).unwrap().query(AssertSqlSafe(sql.into())).unprepared().await.unwrap();
}

async fn prepare() {
    // `CREATE DATABASE` fails for a name that is taken: it is not ours to use, or to drop later.
    run(SERVER, format!("CREATE DATABASE \"{}\"", database())).await;
    run(
        CONNECTION,
        "CREATE TABLE printers (id BIGSERIAL PRIMARY KEY, name TEXT NOT NULL, config JSONB NULL, data JSON NULL)",
    )
    .await;
}

/// Drops the database this test created, closing the connections of its own pools.
async fn clean_up() {
    run(SERVER, format!("DROP DATABASE \"{}\" WITH (FORCE)", database())).await;
}

async fn printer(id: i64) -> Printer {
    Printer::query().filter(Printer::id.eq(id)).get().await.unwrap().remove(0)
}

async fn locked(id: i64) -> Printer {
    Printer::query().filter(Printer::id.eq(id)).lock_for_update().get().await.unwrap().remove(0)
}

async fn counter() -> i64 {
    create!(Printer { name: "counter", config: Schemaless::from_value(json!({"hits": 0})) }).await.unwrap().id
}

async fn matching(condition: Condition) -> Vec<String> {
    let found = Printer::query().filter(condition).order_by(Printer::id.asc()).get().await.unwrap();
    found.into_iter().map(|printer| printer.name).collect()
}

async fn hits_seen_by(connection: &str, id: i64) -> i64 {
    let sql = format!("SELECT (config->>'hits')::bigint AS hits FROM printers WHERE id = {id}");
    db::connection(connection).unwrap().query(AssertSqlSafe(sql)).select().await.unwrap()[0].try_get("hits").unwrap()
}

#[laravel::test(app = app)]
#[ignore = "needs PostgreSQL: see the top of tests/postgres.rs"]
async fn a_model_writes_reads_and_updates_both_column_types() {
    prepare().await;
    let mut config = Schemaless::new();
    config.set("paper.size", "A4").set("copies", 2).set("trays.0", "main").set("big", u64::MAX).set("ñ", "é/");
    let mut created =
        create!(Printer { name: "write", config: config.clone(), data: Some(config.clone()) }).await.unwrap();
    let read = printer(created.id).await;
    assert_eq!(read.config, config);
    assert_eq!(read.data, Some(config.clone()));

    config.forget("paper.size").set("d", "x");
    update!(created { config: config.clone() }).await.unwrap();
    assert_eq!(printer(created.id).await.config, config);

    run(CONNECTION, "INSERT INTO printers (name, config, data) VALUES ('null', NULL, NULL), ('scalar', '5', '5')")
        .await;
    for (name, data) in [("null", None), ("scalar", Some(Schemaless::new()))] {
        let read = Printer::query().filter(Printer::name.eq(name)).get().await.unwrap().remove(0);
        assert!(read.config.is_empty(), "{name}");
        assert_eq!(read.data, data, "{name}");
    }

    // Unlike MySQL, there is no limit of 100 levels.
    let deep = Schemaless::from_value((0..MAX_DEPTH).fold(json!(1), |inner, _| json!({ "a": inner })));
    let created = create!(Printer { name: "deep", config: deep.clone() }).await.unwrap();
    assert_eq!(printer(created.id).await.config, deep);
    clean_up().await;
}

#[laravel::test(app = app)]
#[ignore = "needs PostgreSQL: see the top of tests/postgres.rs"]
async fn jsonb_reorders_the_keys_and_json_keeps_them() {
    prepare().await;
    let mut config = Schemaless::new();
    config.set("zeta", 1).set("a", 2).set("beta", 3);
    let created = create!(Printer { name: "order", config: config.clone(), data: Some(config) }).await.unwrap();
    let read = printer(created.id).await;
    assert_eq!(read.config.keys().collect::<Vec<_>>(), ["a", "beta", "zeta"]);
    assert_eq!(read.data.unwrap().keys().collect::<Vec<_>>(), ["zeta", "a", "beta"]);
    clean_up().await;
}

#[laravel::test(app = app)]
#[ignore = "needs PostgreSQL: see the top of tests/postgres.rs"]
async fn the_scope_compares_each_type() {
    prepare().await;
    for (name, config) in [
        ("native", json!({"copies": 2, "duplex": true, "note": null, "paper": {"size": "A4"}})),
        ("text", json!({"copies": "2", "duplex": "true", "note": "null", "paper": {"size": "a4"}})),
        ("bare", json!({})),
    ] {
        create!(Printer { name: name, config: Schemaless::from_value(config) }).await.unwrap();
    }
    // A number or a boolean is compared as `jsonb`, with its type; a string is compared with the text of the value.
    assert_eq!(matching(with_attributes("config", [("copies", 2)])).await, ["native"]);
    assert_eq!(matching(with_attributes("config", [("duplex", true)])).await, ["native"]);
    assert_eq!(matching(with_attributes("config", [("copies", "2")])).await, ["native", "text"]);
    assert_eq!(matching(with_attributes("config", [("copies", json!(2))])).await, ["native"]);
    assert_eq!(matching(with_attributes("config", [("paper->size", "A4")])).await, ["native"]);
    assert!(matching(with_attributes("config", [("note", None::<i64>)])).await.is_empty());
    assert!(matching(!with_attributes("config", [("note", json!(null))])).await.is_empty());
    assert_eq!(matching(attribute("config", "note").is_null()).await, ["native", "bare"]);
    assert_eq!(matching(with_attributes("config", [("paper", json!({"size": "A4"}))])).await, ["native"]);
    assert!(matching(attribute("config", "copies").gt(2)).await.is_empty());

    // The same statements, again and in another order: the kinds of value do not share one.
    for _ in 0..2 {
        assert_eq!(matching(with_attributes("config", [("copies", "2")])).await, ["native", "text"]);
        assert_eq!(matching(with_attributes("config", [("copies", 2)])).await, ["native"]);
    }
    clean_up().await;
}

#[laravel::test(app = app)]
#[ignore = "needs PostgreSQL: see the top of tests/postgres.rs"]
async fn concurrent_changes_without_a_lock_lose_all_but_one() {
    const WRITERS: usize = 8;
    prepare().await;
    let id = counter().await;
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
    assert_eq!(printer(id).await.config.get("by").unwrap().as_object().unwrap().len(), 1);
    clean_up().await;
}

#[laravel::test(app = app)]
#[ignore = "needs PostgreSQL: see the top of tests/postgres.rs"]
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

/// `READ COMMITTED`, the default of PostgreSQL: unlike MySQL, a plain read sees what others have committed since,
/// and nothing that they have not.
#[laravel::test(app = app)]
#[ignore = "needs PostgreSQL: see the top of tests/postgres.rs"]
async fn a_transaction_sees_committed_writes_and_no_others() {
    prepare().await;
    let id = counter().await;
    db::connection(CONNECTION)
        .unwrap()
        .transaction(async |_| {
            assert_eq!(printer(id).await.config.get("hits"), Some(json!(0)));
            run(OTHER, format!("UPDATE printers SET config = '{{\"hits\":1}}' WHERE id = {id}")).await;
            assert_eq!(printer(id).await.config.get("hits"), Some(json!(1)));
            let mut printer = locked(id).await;
            let mut config = printer.config.clone();
            config.set("hits", 2);
            update!(printer { config }).await?;
            assert_eq!(hits_seen_by(OTHER, id).await, 1, "a dirty read");
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(hits_seen_by(OTHER, id).await, 2);
    clean_up().await;
}

/// The plan of the query the scope runs, with sequential scans discouraged so a small table can show its indexes.
async fn plan(condition: Condition) -> String {
    let sql = db::connection(CONNECTION).unwrap().table("printers").filter(condition).to_sql().unwrap();
    db::connection(CONNECTION)
        .unwrap()
        .transaction(async |_| {
            run(CONNECTION, "SET LOCAL enable_seqscan = off").await;
            let mut explain = db::connection(CONNECTION)?.query(AssertSqlSafe(format!("EXPLAIN {}", sql.text())));
            for binding in sql.bindings() {
                explain = explain.bind(binding.clone());
            }
            let mut lines = Vec::new();
            for row in explain.select().await? {
                lines.push(row.try_get::<String>("QUERY PLAN")?);
            }
            Ok(lines.join("\n"))
        })
        .await
        .unwrap()
}

#[laravel::test(app = app)]
#[ignore = "needs PostgreSQL: see the top of tests/postgres.rs"]
async fn expression_indexes_serve_the_scope() {
    prepare().await;
    for number in 0..50_i64 {
        let config = json!({"paper": {"size": format!("S{number}")}, "copies": number});
        create!(Printer { name: "row", config: Schemaless::from_value(config) }).await.unwrap();
    }
    run(CONNECTION, "CREATE INDEX paper_size_index ON printers ((config->'paper'->>'size'))").await;
    run(CONNECTION, "CREATE INDEX copies_index ON printers ((config->'copies'))").await;
    run(CONNECTION, "ANALYZE printers").await;
    let text = plan(with_attributes("config", [("paper->size", "S7")])).await;
    assert!(text.contains("paper_size_index"), "{text}");
    let number = plan(with_attributes("config", [("copies", 7)])).await;
    assert!(number.contains("copies_index"), "{number}");
    let range = plan(attribute("config", "copies").gt(40)).await;
    assert!(range.contains("copies_index"), "{range}");
    assert_eq!(matching(with_attributes("config", [("copies", 7)])).await.len(), 1);
    clean_up().await;
}

#[test]
fn each_test_gets_a_database_of_its_own() {
    let names: std::collections::HashSet<String> = (0..1_000).map(|_| unique_database()).collect();
    assert_eq!(names.len(), 1_000);
    // PostgreSQL truncates names at 63 bytes.
    assert!(names.iter().all(|name| name.len() <= 63 && name.starts_with("schemaless_test_")));
}
