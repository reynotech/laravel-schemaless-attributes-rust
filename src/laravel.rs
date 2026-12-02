//! `Schemaless` as the type of a model field backed by a JSON column, and the query scope of the PHP package.
//!
//! ```ignore
//! #[model]
//! pub struct Printer {
//!     pub id: i64,
//!     pub config: Schemaless,          // NULL reads as empty
//!     pub data: Option<Schemaless>,    // NULL reads as `None`
//! }
//!
//! let a4 = Printer::query().filter(with_attributes("config", [("paper->size", "A4")])).get().await?;
//! ```
//!
//! The column should be a `JSON` column. A model compares the value it read with the one it holds to know what an
//! update has to write, so there is no dirty flag to keep.

use laravel::db::{self, AnyRow, Condition, Decode, Expr, JsonElement, Nullable, Value as Bound, col};

use crate::Schemaless;

impl Decode for Schemaless {
    /// Laravel reads a `NULL` column as an empty value, so `NULL` is decoded here instead of failing.
    const NULLABLE: bool = true;

    fn decode(row: &AnyRow, index: usize) -> laravel::Result<Self> {
        Ok(Option::<serde_json::Value>::decode(row, index)?.map_or_else(Self::new, Self::from_value))
    }
}

impl JsonElement for Schemaless {}

impl Nullable for Schemaless {
    fn null() -> Bound<'static> {
        Bound::Json(None)
    }
}

impl From<Schemaless> for Bound<'_> {
    fn from(attributes: Schemaless) -> Self {
        Self::json(attributes.to_value())
    }
}

impl From<&Schemaless> for Bound<'_> {
    fn from(attributes: &Schemaless) -> Self {
        Self::json(attributes.to_value())
    }
}

impl From<&&Schemaless> for Bound<'_> {
    fn from(attributes: &&Schemaless) -> Self {
        Self::json(attributes.to_value())
    }
}

/// The value at `name` inside the JSON `column`, to compare with (`where("column->name", ...)`). Nest with `->`.
#[must_use]
pub fn attribute(column: &str, name: &str) -> Expr {
    col(format!("{column}->{name}"))
}

/// `Model::withSchemalessAttributes('column', ['name' => $value, ...])`: every attribute equals its value.
pub fn with_attributes<I, K, V>(column: &str, attributes: I) -> Condition
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<str>,
    V: Into<Bound<'static>>,
{
    db::all(attributes.into_iter().map(|(name, value)| attribute(column, name.as_ref()).eq(value)))
}
