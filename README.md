# laravel-schemaless-attributes

A Rust port of [`spatie/laravel-schemaless-attributes`](https://github.com/spatie/laravel-schemaless-attributes): a JSON
column you read and write with dot paths, and query with the model scope.

It is not an official Spatie package. The behaviour is Spatie's and Laravel's, and the tests prove it by running the
real PHP code (see [Tested against PHP](#tested-against-php)).

```rust
use schemaless_attributes::Schemaless;

let mut config = Schemaless::new();
config.set("printer.paper.size", "A4").set("printer.copies", 2);

assert_eq!(config.get("printer.paper.size"), Some("A4".into()));
assert_eq!(config.get_as::<u8>("printer.copies")?, Some(2));
assert_eq!(config.to_json(), r#"{"printer":{"paper":{"size":"A4"},"copies":2}}"#);
```

## Install

```toml
[dependencies]
laravel-schemaless-attributes = "0.1"
```

Add the `laravel` feature to use it as the type of a model field in [Laravel for Rust](https://crates.io/crates/laravel-rust):

```toml
laravel-schemaless-attributes = { version = "0.1", features = ["laravel"] }
```

Requires Rust 1.99 or later.

## In a model

`Schemaless` is the cast: give a model field this type and the column reads and writes through it.

```rust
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
let mut printer = create!(Printer { name: "front desk", config: config.clone() }).await?;

config.set("copies", 2);
update!(printer { config }).await?;           // writes only if the value changed

// Model::withSchemalessAttributes('config', ['paper->size' => 'A4'])
let a4 = Printer::query().filter(with_attributes("config", [("paper->size", "A4")])).get().await?;
```

- Use a `JSON` column.
- `with_attributes` compares each attribute with `=`. For another operator, use
  `attribute("config", "copies").gt(1)`; nest with `->`.
- A model finds what changed by comparing values, so there is no dirty flag to keep.

## API

| Rust | Laravel |
|---|---|
| `get(path)` (`None` where Laravel answers its default), `get_or`, `get_as::<T>` | `get($key, $default)` |
| `set(path, value)` | `set($key, $value)` |
| `merge(object_or_list)` | `set([...])` |
| `forget(key)`, `forget_many(keys)` | `forget($keys)` |
| `fill(path, value)` | `data_fill` |
| `is_set(path)`, `has(key)` | `isset($attributes->path)`, `isset($attributes['key'])` |
| `len`, `is_empty`, `keys`, `iter` | `count`, `getIterator` |
| `to_value`, `to_json`, `from_value`, `from_json` | `toArray`, `toJson`, the cast |
| `with_attributes(column, pairs)`, `attribute(column, name)` | `withSchemalessAttributes` scope |

Paths are Laravel's: `a.b.0.c`, `*` for every element (`items.*.name`), `{first}` and `{last}`, and `\*` for a key
that is a star. A top-level key that exists is forgotten before its dot path is tried, as in `Arr::forget`.

`Schemaless` implements `Serialize` and `Deserialize` as plain JSON, so it works in any struct.

## It is a PHP array, not a `serde_json::Value`

Laravel stores a PHP array, and the rules of PHP arrays show in the JSON. They are kept, so a row written here and a
row written by Laravel are the same:

| | |
|---|---|
| Empty | `[]` |
| `NULL`, a scalar or invalid JSON | reads as empty |
| `{"0":"a","1":"b"}` | is the list `["a","b"]` |
| A list after `forget("list.0")` | is `{"1":"b","2":"c"}`; it is not renumbered |
| A key `"12"` | is the same as `12` (`"012"` is not) |
| `2.0` | is stored as `2`, as `json_encode` does |
| `merge` of lists | renumbers the keys, as `array_merge` does |

## What is not ported

- The PHP class forwards any `Collection` method (`$model->extra->map(...)`) and writes the result back. Use
  `iter()`, or `to_value()` and the iterator of your choice.
- Magic properties (`$model->extra->name`). Use `get` and `set`.
- The `SchemalessAttributesTrait` that registers the casts. A field type does that job.
- Reading `{first}` or `{last}` of a scalar throws in PHP; here the path finds nothing.

## Tested against PHP

`tests/fixtures/php_oracle.json` holds 3,000 random documents with up to seven operations each (about 11,800
operations). `tests/fixtures/generate.php` makes it by running the real `spatie/laravel-schemaless-attributes` and
Laravel 13 on a model with no database, and the Rust test replays the operations and compares every answer and the
stored JSON after each one. To make it again, point it at a Laravel app that requires the package:

```sh
VENDOR=/path/to/app/vendor php tests/fixtures/generate.php     # SEED=1 COUNT=5000 for more
cargo test
```

The model tests (`tests/mysql.rs`) need MySQL: start it, then run `cargo test --features laravel`.

## License

MIT. See [LICENSE.md](LICENSE.md). The behaviour it ports is that of Spatie's package, which is also MIT.
