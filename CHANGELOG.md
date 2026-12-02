# Changelog

## 0.1.0

- `Schemaless`: get, set, fill, merge and forget with Laravel's dot paths (`*`, `{first}`, `{last}`), over a model of
  the PHP array Laravel stores.
- `laravel` feature: the type of a model field backed by a JSON column (`NULL` reads as empty), and the
  `withSchemalessAttributes` scope as `with_attributes` and `attribute`.
- Tested against the real Spatie package and Laravel 13.43 with generated fixtures, and against MySQL.
