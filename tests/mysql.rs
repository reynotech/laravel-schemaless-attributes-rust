//! The model cast and the query scope on MySQL (Quay service `tenancy-mysql`: `quay start tenancy-mysql`,
//! 127.0.0.1:33081). The binary makes its own database, `sch_<pid>`, and drops the ones earlier runs left.

use laravel::config::database::{ConnectionConfig, Database};
use laravel::db::{self, sqlx::AssertSqlSafe};
use laravel::model::{create, model, update};
use laravel::testing::prelude::*;
use schemaless_attributes::{Schemaless, attribute, with_attributes};
use serde_json::{Value, json};

const SERVER_URL: &str = "mysql://root:secret@127.0.0.1:33081";
const SERVER: &str = "sch_server";
const CONNECTION: &str = "sch";

static PREPARED: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();

#[model]
pub struct Printer {
    pub id: i64,
    pub name: String,
    pub config: Schemaless,
    pub data: Option<Schemaless>,
}

fn database() -> String {
    format!("sch_{}", std::process::id())
}

fn app() -> Application {
    let url = format!("{SERVER_URL}/{}", database());
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("DB_CONNECTION", CONNECTION)
        .with_config(move |config, _| {
            let databases = config.section_mut::<Database>();
            databases.add_connection(CONNECTION, ConnectionConfig::new(url.clone()));
            databases.add_connection(SERVER, ConnectionConfig::new(SERVER_URL));
        })
        .create()
}

async fn run(connection: &str, sql: impl Into<String>) {
    db::connection(connection).unwrap().query(AssertSqlSafe(sql.into())).unprepared().await.unwrap();
}

async fn prepare() {
    PREPARED
        .get_or_init(|| async {
            let rows = db::connection(SERVER)
                .unwrap()
                .query(AssertSqlSafe(
                    "SELECT schema_name AS name FROM information_schema.schemata WHERE schema_name REGEXP '^sch_[0-9]+$'"
                        .to_owned(),
                ))
                .select()
                .await
                .unwrap();
            for row in rows {
                let name: String = row.try_get("name").unwrap();
                run(SERVER, format!("DROP DATABASE IF EXISTS `{name}`")).await;
            }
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
        })
        .await;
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

#[laravel::test(app = app)]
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
}

#[laravel::test(app = app)]
async fn a_null_column_reads_as_empty_like_laravel() {
    prepare().await;
    run(CONNECTION, "INSERT INTO printers (name, config, data) VALUES ('null', NULL, NULL)").await;
    let read = Printer::query().filter(Printer::name.eq("null")).get().await.unwrap().remove(0);
    assert!(read.config.is_empty());
    assert_eq!(read.data, None);
}

#[laravel::test(app = app)]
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
}

#[laravel::test(app = app)]
async fn an_empty_value_is_written_as_an_array_like_laravel() {
    prepare().await;
    let created = create!(Printer { name: "empty", config: Schemaless::new() }).await.unwrap();
    assert_eq!(stored(created.id, "config").await, ("ARRAY".to_owned(), json!([])));
}

#[laravel::test(app = app)]
async fn an_update_writes_the_changed_value() {
    prepare().await;
    let mut config = Schemaless::new();
    config.set("a", 1).set("b.c", 2);
    let mut created = create!(Printer { name: "update", config: config.clone() }).await.unwrap();

    config.forget("b.c").set("d", "x");
    update!(created { config: config.clone() }).await.unwrap();

    assert_eq!(stored(created.id, "config").await.1, json!({"a": 1, "b": [], "d": "x"}));
    assert_eq!(printer(created.id).await.config, config);
}

#[laravel::test(app = app)]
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

    let a4 = Printer::query().filter(like.clone() & with_attributes("config", [("paper->size", "A4")])).get().await.unwrap();
    assert_eq!(names(&a4), ["scope-a4"]);

    let two = Printer::query().filter(like.clone() & with_attributes("config", [("copies", 2)])).get().await.unwrap();
    assert_eq!(names(&two), ["scope-a4", "scope-a3"]);

    let both = Printer::query()
        .filter(like.clone() & with_attributes("config", [("copies", 2)]) & with_attributes("config", [("paper->size", "A3")]))
        .get()
        .await
        .unwrap();
    assert_eq!(names(&both), ["scope-a3"]);

    let many = Printer::query().filter(like & attribute("config", "copies").gt(2)).get().await.unwrap();
    assert_eq!(names(&many), ["scope-none"]);
}
