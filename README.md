# laravel-schemaless-attributes

A Rust port of [`spatie/laravel-schemaless-attributes`](https://github.com/spatie/laravel-schemaless-attributes): a JSON
column you read and write with dot paths, and query with the model scope.

It is not an official Spatie package. The behaviour is Spatie's and Laravel's, and the tests prove it by running the
real PHP code (see [Tested against PHP](#tested-against-php)).

```rust
use schemaless_attributes::Schemaless;

# fn main() -> Result<(), serde_json::Error> {
let mut config = Schemaless::new();
config.set("printer.paper.size", "A4").set("printer.copies", 2);

assert_eq!(config.get("printer.paper.size"), Some("A4".into()));
assert_eq!(config.get_as::<u8>("printer.copies")?, Some(2));
assert_eq!(config.to_json(), r#"{"printer":{"paper":{"size":"A4"},"copies":2}}"#);
# Ok(())
# }
```

## Install

```toml
[dependencies]
laravel-schemaless-attributes = "0.2"
```

To use it as the type of a model field in [Laravel for Rust](https://crates.io/crates/laravel-rust), enable the
feature of your database. The framework does not compile without a driver.

```toml
laravel-schemaless-attributes = { version = "0.2", features = ["mysql"] }  # or "postgres", or "sqlite"
```

The `laravel` feature alone is for an application that already enables the driver on its own `laravel-rust`
dependency. Requires Rust 1.99 or later (the version `laravel-rust` needs).

The crate turns on `serde_json/preserve_order`, which Cargo applies to your whole application: every
`serde_json::Map` in it keeps insertion order.

## Paths and documents from outside

```rust
use schemaless_attributes::{Error, Schemaless};

# fn main() -> Result<(), Error> {
let request_path = "a.".repeat(10_000);
let request_key = "*";
let mut prefs = Schemaless::new();

// A path that would nest too deep is an error. `set` would panic.
assert!(matches!(prefs.try_set(&request_path, 1), Err(Error::TooDeep)));

// A key that is data goes in as a literal. In a `set` path, `*` would overwrite every preference.
prefs.try_set_in(["prefs", request_key], "value")?;
assert_eq!(prefs.get_in(["prefs", request_key]), Some("value".into()));

// Text that cannot be read is an error. `from_json` would read it as empty.
assert!(Schemaless::try_from_json("not json").is_err());
# Ok(())
# }
```

- **Depth.** A document nests at most `MAX_DEPTH` (127) objects and lists, counting itself, which is what `serde_json`
  reads back. The segments of a path plus the nesting of the value must fit. `try_set`, `try_fill` and `try_merge`
  return `Error::TooDeep`; `set`, `fill` and `merge` panic with the same message. Nothing is changed either way.
  Wrapping the document in a struct or a list adds levels when `serde_json` parses it, and a database may allow less
  (a MySQL `JSON` column stops at 100).
- **Two keys are reserved**: `$serde_json::private::Number` and `$serde_json::private::RawValue`. `serde_json` reads
  an object with one of them as something else (`laravel-rust` turns on the feature that does it), so the `try_`
  functions return `Error::ReservedKey`, `set`, `fill` and `merge` panic, and `from_value` reads the document as empty.
- **Paths are a language.** `.`, `*`, `{first}`, `{last}` and `->` (in queries) mean something. Never build a path from
  text you do not control: use `get_in`, `try_set_in` and `forget_in`, which take one literal key per level.
- **Types.** `Deserialize` accepts an object, a list or `null`. A string, number or boolean is an error, so a request
  with the wrong type cannot erase the attributes. `from_value`, `from_json`, `From<Value>` and `merge` stay lenient,
  and `try_from_value`, `try_from_json` and `try_merge` do not.
- **Size.** The crate does not limit how many elements a document has or how long a value is. Limit the request.

## In a model

`Schemaless` is the cast: give a model field this type and the column reads and writes through it.

> **Change a copy, then update with it.** `printer.config.set(..)` followed by `update!` writes **nothing** and
> returns `Ok`. This is the opposite of `$model->extra->set(..); $model->save();` in PHP.
>
> `laravel-rust` does not remember what it read from the database. `update!` compares the values it is given with
> the ones the model holds at that moment, and writes the columns that differ.

```rust,ignore
use laravel::model::{create, model, update};
use schemaless_attributes::{Schemaless, with_attributes};

#[model]
pub struct Printer {
    pub id: i64,
    pub name: String,
    pub config: Schemaless,        // a NULL column reads as empty
    pub data: Option<Schemaless>,  // a NULL column reads as None
}

let mut config = Schemaless::new();
config.set("paper.size", "A4");
let mut printer = create!(Printer { name: "front desk", config: config }).await?;

// Wrong: the model already holds the new value, so there is nothing to write.
// printer.config.set("copies", 2);

// Right:
let mut config = printer.config.clone();
config.set("copies", 2);
update!(printer { config }).await?;

// Model::withSchemalessAttributes('config', ['paper->size' => 'A4'])
let a4 = Printer::query().filter(with_attributes("config", [("paper->size", "A4")])).get().await?;
```

`tests/sqlite.rs` runs both cases against SQLite.

- Use a `JSON` column.
- `NULL` and a JSON scalar read as empty. Text that is not JSON, or nests deeper than `MAX_DEPTH`, fails the query
  with a decoding error instead of reading as empty.
- A change that only reorders keys is not written: values are compared without their order.
- A MySQL `JSON` column does not keep the order of keys (nor does PostgreSQL `jsonb`): what `{first}`, `{last}`,
  `keys` and `iter` answer after reading is the order of the database. `{"1":"b","0":"a"}` comes back as the list
  `["a","b"]`.
- A MySQL `JSON` column stops at 100 levels. A deeper document, which this crate accepts up to 127, fails the write.

### Writes from several requests

`update!` writes the whole column. Two requests that read the same row and change different keys both succeed, and
only the later change stays. To keep both, read the row again inside a transaction, with a lock:

```rust,ignore
db::transaction_with_attempts(5, async move |_| {
    let mut printer = Printer::query().filter(Printer::id.eq(id)).lock_for_update().get().await?.remove(0);
    let mut config = printer.config.clone();
    config.set("hits", config.get_as::<i64>("hits")?.unwrap_or(0) + 1);
    update!(printer { config }).await?;
    Ok(())
})
.await?;
```

- Read **inside** the closure. A rolled back `update!` leaves the new value in the model, so retrying with a model
  from outside writes nothing.
- On MySQL (`REPEATABLE READ`) a plain read inside a transaction keeps answering what it first saw, also after
  others have committed: only the locking read is current.
- To change one key without reading, the query builder runs `JSON_SET`:
  `db::table("printers").filter(col("id").eq(id)).update(Values::new().set("config->by->name", 1))`. It does
  **nothing, without an error**, when the parent object is missing, when the document is `[]` (how an empty value is
  stored) or when the column is `NULL`.

`tests/mysql.rs` runs each of these against MySQL.

### Querying

`with_attributes` compares each attribute with `=`. For another operator use `attribute("config", "copies").gt(1)`.

- Nest with `->`, and index a list with `[0]`: `trays[0]`. (`trays->0` looks up the key `"0"`, not the first element.)
- `laravel-rust` accepts only ASCII letters, digits, `_` and `-` in a key. `año`, `x y` or `paper.size` can be stored
  and read, but not filtered on: the query fails when it runs.
- A name with `->` reaches into nested values. Check names that come from outside against the ones you allow.
- **No attributes match every row**, as in PHP. Check before a mass update or delete.
- Pass the values of one Rust type. To mix them, pass `db::Value`s or chain calls. A scalar `serde_json::Value` given
  to `with_attributes` is compared by its type; `attribute(..).eq(json!(..))` binds it as JSON.

**A null matches nothing** in `with_attributes` (`None`, `Value::Null`, the answer of `get` for a `null` or missing
attribute), negated or not. This is deliberately **unlike PHP**, so that a value that is unexpectedly absent never
widens the result. Ask for those rows explicitly:

```rust,ignore
Printer::query().filter(attribute("config", "note").is_null()); // `null` or missing
Printer::query().filter(attribute("config", "note").is_not_null());
```

(`attribute(..).eq(None::<i64>)` is `laravel-rust`'s own comparison and also means `is_null`.)

**A number is never rounded to be compared.** From 2^53 MySQL compares as floats, so `with_attributes` also requires
the same text: `9007199254740993` does not find `9007199254740992`. A `Decimal` or JSON number that is neither a
64-bit integer nor exactly a float (`18446744073709551617`, `0.1000000000000000000001`) makes the query fail when it
runs. A float is
compared as a float, whether it is an `f64` or a JSON number with a fraction or an exponent: from 2^53 it also finds
the integers next to it (`18446744073709551615.0` finds `18446744073709551614`). Pass an integer for an identifier.
`attribute(..)` does none of this.

On MySQL the attribute is compared as text (`json_unquote`), as Laravel does:

- `true` also matches the string `"true"`, and the string `"2"` also matches the number `2`.
- **A number is compared as a number**, converting what is stored: `7` also matches `"07"` and `"7x"`, and `0`
  matches every string that does not start with a number, and `true`. Compare strings with strings.
- An object or a list given to `with_attributes` matches nothing (on SQLite it does match).

**Do not mix kinds of value in `attribute(..)` comparisons on MySQL.** MySQL keeps the type a parameter of a
prepared statement had, and the driver caches the statement per connection: after `attribute("config", "code")
.eq(7)`, the same SQL with `.eq("abc")` compares numerically and finds rows that hold other words. `with_attributes`
writes SQL of its own for numbers, for dates and for everything else, different from what `attribute(..).eq(..)`
writes, so neither affects the other. For your own comparisons keep
one kind per column and name, or add `?statement-cache-capacity=0` to the database URL (every statement is then
prepared again). This applies to any `laravel-rust` query, not only to JSON.

### Indexing on MySQL

A JSON column has no index of its own. Without one, every filter reads the whole table.

For strings and booleans, a generated column over **the expression the query writes**, in `utf8mb4_bin`, is used by
`with_attributes` as it is:

```sql
ALTER TABLE printers
  ADD COLUMN paper_size VARCHAR(191) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin
    GENERATED ALWAYS AS (json_unquote(json_extract(config, '$."paper"."size"'))) VIRTUAL,
  ADD INDEX printers_paper_size (paper_size);
```

or, with no column to see, a functional index:

```sql
ALTER TABLE printers
  ADD INDEX printers_paper_size ((CAST(config->>'$."paper"."size"' AS CHAR(191)) COLLATE utf8mb4_bin));
```

For numbers and ranges, make a column that holds only numbers and filter on it by name
(`col("copies_number").gt(2)`):

```sql
ALTER TABLE printers
  ADD COLUMN copies_number DECIMAL(30,10) GENERATED ALWAYS AS (
    CASE WHEN JSON_TYPE(JSON_EXTRACT(config, '$."copies"')) IN ('INTEGER', 'UNSIGNED INTEGER', 'DOUBLE', 'DECIMAL')
         THEN JSON_UNQUOTE(JSON_EXTRACT(config, '$."copies"')) END) VIRTUAL,
  ADD INDEX printers_copies (copies_number);
```

What `EXPLAIN` showed on MySQL 8.4 (`tests/mysql.rs` checks it; MariaDB was not tried):

| Filter | Uses the index |
|---|---|
| `with_attributes` with a string or a boolean | the text column or functional index above |
| `with_attributes` with a number | no, with a text index: filter on the numeric column, or pass the string `"7"` |
| `attribute(..).is_null()` | no |
| `col("copies_number")` with `eq` or `gt` | the numeric column |

- **Keep `utf8mb4_bin`.** MySQL puts the column in place of the expression, with the column's rules: with the default
  collation the same query starts to ignore case.
- Do not index the plain expression with a numeric type: the query then finds `7.4` when asked for `7`, and writing
  a string or `null` there fails.
- The path must be spelled as the query writes it, each key quoted: an index on `'$.paper.size'` is not used.
- An index limits what can be stored: a string longer than the column fails the write.

On PostgreSQL the SQL is `"config"->'paper'->>'size' = $1` for a string and `"config"::jsonb->'copies' = $1` for a
number or boolean (types are kept apart), so the indexes would be on `((config->'paper'->>'size'))` and
`((config->'copies'))`. Not run against PostgreSQL.

## API

| Rust | Laravel |
|---|---|
| `get(path)` (`None` where Laravel answers its default), `get_or`, `get_as::<T>` | `get($key, $default)` |
| `set(path, value)`, `try_set` | `set($key, $value)` |
| `merge(object_or_list)`, `try_merge` | `set([...])` |
| `forget(key)`, `forget_many(keys)` | `forget($keys)` |
| `fill(path, value)`, `try_fill` | `data_fill` |
| `get_in(keys)`, `try_set_in(keys, value)`, `forget_in(keys)` | none: literal keys |
| `is_set(path)`, `has(key)` | `isset($attributes->path)`, `isset($attributes['key'])` |
| `len`, `is_empty`, `keys`, `iter` | `count`, `getIterator` |
| `to_value`, `to_json`, `from_value`, `from_json`, `try_from_value`, `try_from_json` | `toArray`, `toJson`, the cast |
| `with_attributes(column, pairs)`, `attribute(column, name)` | `withSchemalessAttributes` scope |

Paths are Laravel's: `a.b.0.c`, `*` for every element (`items.*.name`), `{first}` and `{last}`. `\*`, `\{first}` and
`\{last}` read the key of that name, but only when reading: `set("a.\\*", 1)` writes a key with the backslash, as PHP
does. A top-level key that exists is forgotten before its dot path is tried, as in `Arr::forget`.

`Schemaless` implements `Serialize` and `Deserialize` as plain JSON, so it works in any struct.

## It is a PHP array, not a `serde_json::Value`

Laravel stores a PHP array, and the rules of PHP arrays show in the JSON. They are kept, so a row written here and a
row written by Laravel hold the same value:

| | |
|---|---|
| Empty | `[]` |
| `NULL` or a scalar in the column | reads as empty |
| `{"0":"a","1":"b"}` | is the list `["a","b"]` |
| A list after `forget("list.0")` | is `{"1":"b","2":"c"}`; it is not renumbered |
| A key `"12"` | is the same as `12` (`"012"` is not) |
| `2.0` | is stored as `2`, as `json_encode` does (below `1e17`, and only if nothing is lost) |
| `merge` of lists | renumbers the keys, as `array_merge` does |
| `fill("a.b", 2)` when `a` is `1` | leaves `{"a":[]}`, as `data_fill` does |
| `forget("items.*.seen")` | does nothing: `Arr::forget` has no wildcards |
| `==` | ignores the order of keys, as between PHP arrays |

The bytes can differ in a `TEXT` column: `json_encode` as Laravel calls it escapes `/` and non-ASCII text, and this
crate does not; very small and very large floats can also be spelled differently (`0.00006` for `6.0e-5`).

### Numbers

- A float read from JSON keeps every digit (`serde_json/float_roundtrip`).
- `NaN` and infinity cannot be JSON and are stored as `null`, silently. PHP throws instead: check them first.
- If anything in your application enables `serde_json/arbitrary_precision` (`laravel-rust` 0.1 did; 0.2 does not, so turn it on yourself if you want this), numbers keep their
  original text: `1.50` stays `1.50` and differs from `1.5`, and huge integers are kept. A whole number written as a
  float (`2.0`) is still stored as an integer, but only when that integer is exactly what was written:
  `9007199254740993.0` and `10000000000000000.5` are left as they are. Without it they become the
  nearest `f64`, and a number out of range, such as `1e400`, makes the text unreadable.

## What is not ported

- The PHP class forwards any `Collection` method (`$model->extra->map(...)`) and writes the result back. Use
  `iter()`, or `to_value()` and the iterator of your choice.
- Magic properties (`$model->extra->name`). Use `get` and `set`.
- The `SchemalessAttributesTrait` that registers the casts. A field type does that job.
- The `$table->schemalessAttributes('column')` migration macro. Declare a nullable JSON column.
- Saving a model after changing the field in place (see [In a model](#in-a-model)).
- `Column::path` and `Column::json_contains` of `laravel-rust` for a `Schemaless` column: the oldest supported
  framework version has no way to add them. Use `attribute(column, name)`.
- Reading `{first}` or `{last}` of a scalar throws in PHP; here the path finds nothing.

## Tested against PHP

`tests/fixtures/php_oracle.json` holds 3,000 random documents with up to seven operations each (about 11,800
operations). `tests/fixtures/generate.php` makes it by running the real `spatie/laravel-schemaless-attributes` and
Laravel 13 on a model with no database, and the Rust test replays the operations and compares every answer and the
stored JSON after each one. The fixture is in the repository, not in the published package. To make it again, point the
generator at a Laravel app that requires the package:

```sh
VENDOR=/path/to/app/vendor php tests/fixtures/generate.php     # SEED=1 COUNT=5000 for more
cargo test
```

## Development

```sh
cargo test                        # the core, without laravel-rust or arbitrary_precision
cargo test --features sqlite      # also the models, on SQLite in memory
cargo test --features mysql       # the SQL of the scope; the MySQL tests stay ignored (see tests/mysql.rs)
cargo test --features postgres    # the same; tests/postgres.rs is prepared and has not been run
cargo bench                       # costs of reading and of forgetting many keys
cargo +nightly fuzz run paths     # also: deserialize
```

## License

MIT. See [LICENSE.md](LICENSE.md). The behaviour it ports is that of Spatie's package, which is also MIT.
