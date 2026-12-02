//! `Schemaless` as the type of a model field backed by a JSON column, and the query scope of the PHP package.
//! The guide is in the README; `tests/sqlite.rs` runs it.

use laravel::db::{self, AnyRow, Condition, Decode, Expr, JsonElement, Nullable, Value as Bound, col};

use serde::ser::{Error as _, Serialize, Serializer};

use crate::array::same_number;
use crate::{Error, Schemaless};

impl Decode for Schemaless {
    /// Laravel reads a `NULL` column as an empty value, so `NULL` is decoded here instead of failing.
    const NULLABLE: bool = true;

    /// `NULL` and a JSON scalar read as empty, as in Laravel. Text that is not JSON, or nests deeper than
    /// [`MAX_DEPTH`](crate::MAX_DEPTH), is an error: reading it as empty would let the next save destroy it.
    fn decode(row: &AnyRow, index: usize) -> laravel::Result<Self> {
        let Some(value) = Option::<serde_json::Value>::decode(row, index)? else {
            return Ok(Self::new());
        };
        match Self::try_from_value(value) {
            Ok(attributes) => Ok(attributes),
            Err(Error::NotAnArray) => Ok(Self::new()),
            Err(error) => Err(error.into()),
        }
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
        Self::json(attributes)
    }
}

impl From<&Schemaless> for Bound<'_> {
    fn from(attributes: &Schemaless) -> Self {
        Self::json(attributes)
    }
}

impl From<&&Schemaless> for Bound<'_> {
    fn from(attributes: &&Schemaless) -> Self {
        Self::json(attributes)
    }
}

/// The value at `name` inside the JSON `column`, to compare with (`where("column->name", ...)`). Nest with `->` and
/// index a list with `[0]`.
///
/// `column` and `name` are identifiers, not data: `->` in `name` reaches into nested values, so check a name that
/// comes from outside against a list of the ones you allow. The framework accepts only ASCII letters, digits, `_`
/// and `-` in a key and rejects the rest when the query runs.
#[must_use]
pub fn attribute(column: &str, name: &str) -> Expr {
    col(format!("{column}->{name}"))
}

/// `Model::withSchemalessAttributes('column', ['name' => $value, ...])`: every attribute equals its value.
///
/// **With no attributes the condition matches every row**, as in PHP: check for that before a mass update or delete.
/// The values are of one Rust type; to mix types pass `db::Value` (`Value::from(..)`) or chain calls. A scalar
/// `serde_json::Value`, such as the answer of [`Schemaless::get`], is compared as the string, number or boolean it
/// holds. That conversion is of this function only: [`attribute`] binds what you give it. The names follow the rules
/// of [`attribute`].
///
/// **A null matches nothing**, negated or not, **unlike PHP**: `None`, `Value::Null` and `db::Value`'s nulls are
/// compared as SQL compares them, so a value that is unexpectedly absent never widens the result. To find the rows
/// where an attribute is `null` or missing, say so: `attribute("config", "note").is_null()`.
///
/// **On MySQL a number is compared as a number**: a string attribute is converted, so `7` also finds `"07"` and
/// `"7x"`, and `0` finds every string that does not start with a number. Compare a string with a string.
///
/// A number is never rounded to be compared. From 2^53, where MySQL's comparison stops being exact, an integer must
/// also be written with the same text. A decimal or a JSON number that is neither a 64-bit integer nor exactly a float
/// (`18446744073709551617`, `0.1000000000000000000001`) makes the query fail when it runs. A float is compared as a
/// float, so a large one also finds the integers next to it: pass an integer for an identifier.
///
/// The SQL differs from that of [`attribute`] and between numbers, dates and the rest (constant predicates are
/// added). MySQL keeps the type a parameter of a prepared statement had, and the statement cache keeps the statement:
/// without the difference, a text bound after a number would be compared as a number. [`attribute`] has no such
/// protection: see the README.
pub fn with_attributes<'a, I, K, V>(column: &str, attributes: I) -> Condition
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<str>,
    V: Into<Bound<'a>>,
{
    db::all(attributes.into_iter().map(|(name, value)| equals(column, name.as_ref(), native(value.into()))))
}

/// One attribute equals `value`.
fn equals<'a>(column: &str, name: &str, value: Bound<'a>) -> Condition {
    let target = || attribute(column, name);
    let (condition, marks) = if is_null(&value) {
        // `eq` would write `is null`. `in (NULL)` is never true, and neither is its negation.
        (target().is_in([Bound::Text(None)]), 2)
    } else {
        let marks = marks(&value);
        match beyond_float(&value) {
            // MySQL compares as floats, which would also find the neighbours.
            Some(text) => (target().eq(value) & target().like(text), marks),
            None => (target().eq(value), marks),
        }
    };
    // `is_not_in` of nothing is always true and names no column.
    (0..marks).fold(condition, |all, _| all & col(column).is_not_in(Vec::<i64>::new()))
}

/// How many constant predicates follow a comparison with `value`, so that no statement receives two kinds of
/// parameter that MySQL would convert into one another. Numbers convert exactly among themselves. Never zero: that is
/// the statement [`attribute`] writes.
fn marks(value: &Bound<'_>) -> usize {
    match value {
        Bound::SmallInteger(_)
        | Bound::Integer(_)
        | Bound::BigInteger(_)
        | Bound::UnsignedInteger(_)
        | Bound::Real(_)
        | Bound::Double(_)
        | Bound::Decimal(_) => 1,
        Bound::Date(_) | Bound::Time(_) | Bound::DateTime(_) | Bound::Timestamp(_) => 3,
        _ => 2,
    }
}

fn is_null(value: &Bound<'_>) -> bool {
    matches!(
        value,
        Bound::Boolean(None)
            | Bound::SmallInteger(None)
            | Bound::Integer(None)
            | Bound::BigInteger(None)
            | Bound::UnsignedInteger(None)
            | Bound::Real(None)
            | Bound::Double(None)
            | Bound::Text(None)
            | Bound::Binary(None)
            | Bound::Date(None)
            | Bound::Time(None)
            | Bound::DateTime(None)
            | Bound::Timestamp(None)
            | Bound::Decimal(None)
            | Bound::Json(None)
            | Bound::Uuid(None)
            | Bound::Ulid(None)
            | Bound::Vector(None)
    )
}

/// The text of an integer that a float cannot tell from its neighbours.
fn beyond_float(value: &Bound<'_>) -> Option<String> {
    const EXACT: u64 = 1 << 53;
    match value {
        Bound::BigInteger(Some(integer)) if integer.unsigned_abs() >= EXACT => Some(integer.to_string()),
        Bound::UnsignedInteger(Some(integer)) if *integer >= EXACT => Some(integer.to_string()),
        _ => None,
    }
}

/// A JSON scalar as the binding of its own type, and a decimal checked. Bound as JSON a scalar equals no attribute
/// (checked on SQLite).
fn native(value: Bound<'_>) -> Bound<'_> {
    if let Bound::Decimal(Some(decimal)) = &value {
        let mut text = decimal.to_string();
        if text.contains('.') && !text.contains(['e', 'E']) {
            text.truncate(text.trim_end_matches('0').trim_end_matches('.').len());
        }
        return match number(&text) {
            // The decimal says it as well as a float does.
            Bound::Double(_) => value,
            other => other,
        };
    }
    let Bound::Json(Some(encoded)) = &value else { return value };
    // Arrays and objects stay JSON, and so does a value that failed to serialize: the query reports it.
    match serde_json::to_value(encoded) {
        Ok(serde_json::Value::Null) => Bound::Json(None),
        Ok(serde_json::Value::Bool(flag)) => Bound::Boolean(Some(flag)),
        Ok(serde_json::Value::String(text)) => Bound::Text(Some(text.into())),
        Ok(serde_json::Value::Number(written)) => number(&written.to_string()),
        _ => value,
    }
}

/// The number `text` writes, as a binding that loses nothing, or else one that makes the query fail.
fn number(text: &str) -> Bound<'static> {
    if let Ok(integer) = text.parse::<i64>() {
        return Bound::BigInteger(Some(integer));
    }
    if let Ok(integer) = text.parse::<u64>() {
        return Bound::UnsignedInteger(Some(integer));
    }
    match text.parse::<f64>() {
        // An integer beyond 64 bits is refused even if a float holds it: MySQL would find its neighbours.
        Ok(float) if text.contains(['.', 'e', 'E']) && writes(float, text) => Bound::Double(Some(float)),
        _ => Bound::json(Inexact(text.to_owned())),
    }
}

/// Whether `text` is how a finite `float` is written. `Display` and `serde_json` both give shortest digits, which can
/// differ in the last one.
fn writes(float: f64, text: &str) -> bool {
    serde_json::Number::from_f64(float)
        .is_some_and(|number| same_number(text, &number.to_string()) || same_number(text, &float.to_string()))
}

/// Fails to serialize, which the query reports when it runs.
struct Inexact(String);

impl Serialize for Inexact {
    fn serialize<S: Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
        Err(S::Error::custom(format_args!("the number {} cannot be compared exactly", self.0)))
    }
}
