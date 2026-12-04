# Changelog

## 0.3.0 - 2026-12-03

### Breaking

- The `laravel` feature now requires `laravel-rust` 0.2 (it was 0.1). There is no API change in this crate; a 0.1 application stays on 0.2.0.
- `laravel-rust` 0.2 no longer turns on `serde_json/arbitrary_precision` (0.1 did, through its `laravel-rust-workflow`). Without it, numbers in JSON are read as floats: `1.50` becomes `1.5` and a huge integer loses its digits before this crate sees it. Enable the feature in your own `Cargo.toml` if you relied on that. The `laravel` test suite no longer assumes it.

## 0.2.0

### Behaviour changes

Read these before upgrading.

- `set`, `fill` and `merge` **panic** when the document would nest more than `MAX_DEPTH` (127) levels. Before, a long
  path aborted the whole process with a stack overflow, and a document deeper than 127 levels was written but later read
  as empty. Use `try_set`, `try_fill` or `try_merge` for input from outside.
- `from_value` and `From<Value>` read a value deeper than `MAX_DEPTH` as empty.
- `Deserialize` rejects a string, number or boolean, and a value deeper than `MAX_DEPTH`. Before, they read as empty.
  `null`, objects and lists are read as before.
- Decoding a column nested deeper than `MAX_DEPTH` is an error (as it already was for text that is not JSON).
- Whole floats from `1e15` to below `1e17` are stored as integers, with the digits PHP writes (under
  `arbitrary_precision`, only if the written number is exactly that integer).
- `with_attributes` binds a scalar `serde_json::Value` by its type. Before, it was bound as JSON and matched nothing
  (checked on SQLite).
- **`with_attributes` with a null matches nothing**, negated or not, unlike PHP. `Value::Null` already matched nothing;
  `None::<T>` and `db::Value`'s nulls matched the `null` or missing attributes in 0.1.0. For those rows write
  `attribute(column, name).is_null()`.
- `with_attributes` makes the query fail for a decimal or JSON number that would have to be rounded, and requires the
  same text for integers from 2^53.
- A key `$serde_json::private::Number` or `...::RawValue` is refused (`Error::ReservedKey`; `from_value` reads the
  document as empty).
- `serde_json/float_roundtrip` is enabled: floats are no longer changed in their last digit when read.
- `with_attributes` adds constant predicates after each comparison (`and 1 = 1`: once for numbers, twice for strings
  and the rest, three times for dates), so each is a different SQL statement and differs from `attribute(..).eq(..)`.
  Tests that compare the exact SQL will notice.

### Added

- `MAX_DEPTH`, `Error`, `try_set`, `try_fill`, `try_merge`, `try_from_value`, `try_from_json`.
- Literal-key operations: `get_in`, `try_set_in`, `forget_in`.
- Features `mysql`, `postgres` and `sqlite`, which enable `laravel` and the driver.

### Fixed

- MySQL: after `with_attributes` had compared a name with a number, the same comparison with a string on the same
  connection was made numerically (`"abc"` found every non-numeric string and `0`; `"7"` found `"07"` and `"7x"`),
  because the cached prepared statement keeps the type of its parameter. The same happened to a number after
  `attribute(..).eq(date)`, which shared its SQL. `attribute(..)` comparisons written by hand are still subject to it
  among themselves: see "Querying" in the README.
- `with_attributes` no longer rounds a large integer or a long decimal to an `f64`, which found neighbouring values.
- Under `arbitrary_precision`, reading `9007199254740993.0` or `10000000000000000.5` no longer changes the number.
- `try_set`, `try_set_in` and the others no longer accept a key that made the document unreadable.
- `forget_many` takes linear instead of quadratic time (50,000 keys: 5.1 s before, 6 ms now).
- A long path in `set` or `fill` no longer overflows the stack.
- A path with two or more wildcards (`a.*.*`) takes linear instead of quadratic time.
- `get`, `is_set` and serialization no longer clone the whole document first.
- `with_attributes` accepts borrowed values.
- The published package no longer contains a test that could not compile without the fixture left out of it, nor
  the PHP generator, which now requires `VENDOR` instead of defaulting to a local path.
- The MySQL tests no longer drop databases made by other runs. They are ignored by default and read the server URL
  from `SCHEMALESS_TEST_MYSQL_URL`.

### Documentation

- Changing the field of a model in place and then calling `update!` writes nothing (this is how `laravel-rust` works).
  The README and the API documentation said otherwise by omission; they now show the way that works.
- Limits of the query scope, number handling, and what is not ported.
- Concurrent writes, transactions, key order and depth of `JSON` columns, and how to index the filters on MySQL.

### Tests

- `tests/mysql.rs` covers concurrent writes, isolation, the comparison of each type and the query plans.
- `tests/postgres.rs` is prepared (`SCHEMALESS_TEST_POSTGRES_URL`, ignored by default) and has not been run.

## 0.1.0

- `Schemaless`: get, set, fill, merge and forget with Laravel's dot paths (`*`, `{first}`, `{last}`), over a model of
  the PHP array Laravel stores.
- `laravel` feature: the type of a model field backed by a JSON column (`NULL` reads as empty), and the
  `withSchemalessAttributes` scope as `with_attributes` and `attribute`.
- Tested against the real Spatie package and Laravel 13.43 with generated fixtures, and against MySQL.
