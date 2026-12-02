//! A model of a PHP array: ordered, with integer and string keys.
//!
//! Laravel keeps a JSON column as a PHP array, and PHP arrays are not JSON values: `"12"` and `12` are the same key,
//! removing an element does not renumber a list, and an array is written as a JSON list only while its keys are
//! `0, 1, 2...`. This module keeps those rules so what is stored is what PHP would store.

use indexmap::IndexMap;
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Serialize, Serializer};
use serde_json::{Map, Number, Value};

use crate::Error;

/// A PHP array key: a string that reads as a canonical decimal integer is that integer.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Int(i64),
    Str(String),
}

impl Key {
    /// The key PHP makes of `text`: `"12"` is `12`, but `"012"`, `"-0"`, `"+1"` and `"1.5"` stay text.
    pub fn parse(text: &str) -> Self {
        match text.parse::<i64>() {
            Ok(number) if number.to_string() == text => Self::Int(number),
            _ => Self::Str(text.to_owned()),
        }
    }

    /// The key of the element at `index` of a list.
    pub fn index(index: usize) -> Self {
        Self::Int(i64::try_from(index).unwrap_or(i64::MAX))
    }

    /// The key as a JSON object member name.
    pub fn name(&self) -> String {
        match self {
            Self::Int(number) => number.to_string(),
            Self::Str(text) => text.clone(),
        }
    }
}

/// The elements of a PHP array, in order.
pub type Items = IndexMap<Key, Node>;

/// A PHP value as JSON can carry it: an array, or a scalar (null, bool, number or string).
///
/// [`Schemaless`](crate::Schemaless) never holds more than [`MAX_DEPTH`](crate::MAX_DEPTH) nested arrays, so the
/// recursion over a `Node` (including the derived `Clone`, `PartialEq` and drop) is bounded.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Scalar(Value),
    Array(Items),
}

impl Node {
    pub const fn null() -> Self {
        Self::Scalar(Value::Null)
    }

    pub fn empty() -> Self {
        Self::Array(Items::new())
    }

    /// Reads a decoded JSON value the way `json_decode($json, true)` does. The caller has checked [`fits`].
    pub fn from_value(value: Value) -> Self {
        match value {
            Value::Array(list) => {
                let mut items = Items::with_capacity(list.len());
                for (index, element) in list.into_iter().enumerate() {
                    items.insert(Key::index(index), Self::from_value(element));
                }
                Self::Array(items)
            }
            Value::Object(map) => {
                let mut items = Items::with_capacity(map.len());
                for (name, member) in map {
                    items.insert(Key::parse(&name), Self::from_value(member));
                }
                Self::Array(items)
            }
            Value::Number(number) => Self::Scalar(Value::Number(integral(number))),
            scalar => Self::Scalar(scalar),
        }
    }

    /// Writes the value the way `json_encode` does: a list when the keys are `0, 1, 2...`, an object otherwise.
    pub fn into_value(self) -> Value {
        match self {
            Self::Scalar(value) => value,
            Self::Array(items) => {
                if is_list(&items) {
                    Value::Array(items.into_values().map(Self::into_value).collect())
                } else {
                    let mut map = Map::with_capacity(items.len());
                    for (key, node) in items {
                        map.insert(key.name(), node.into_value());
                    }
                    Value::Object(map)
                }
            }
        }
    }

    /// [`Node::into_value`] of a borrowed node: only the strings, numbers and keys are copied.
    pub fn to_value(&self) -> Value {
        match self {
            Self::Scalar(value) => value.clone(),
            Self::Array(items) => to_value(items),
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Scalar(Value::Null))
    }
}

/// An array as a `serde_json::Value`, written as `json_encode` would.
pub fn to_value(items: &Items) -> Value {
    if is_list(items) {
        Value::Array(items.values().map(Node::to_value).collect())
    } else {
        let mut map = Map::with_capacity(items.len());
        for (key, node) in items {
            map.insert(key.name(), node.to_value());
        }
        Value::Object(map)
    }
}

/// Serializes an array as [`to_value`] would write it, without building the `Value` first.
pub struct View<'a>(pub &'a Items);

impl Serialize for View<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let items = self.0;
        if is_list(items) {
            let mut list = serializer.serialize_seq(Some(items.len()))?;
            for node in items.values() {
                list.serialize_element(node)?;
            }
            list.end()
        } else {
            let mut map = serializer.serialize_map(Some(items.len()))?;
            for (key, node) in items {
                match key {
                    Key::Int(number) => map.serialize_entry(&number.to_string(), node)?,
                    Key::Str(text) => map.serialize_entry(text, node)?,
                }
            }
            map.end()
        }
    }
}

impl Serialize for Node {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Scalar(value) => value.serialize(serializer),
            Self::Array(items) => View(items).serialize(serializer),
        }
    }
}

/// Whether `value` can be stored: it nests at most `levels` objects and lists, and holds no key that `serde_json`
/// keeps for itself. The recursion stops at `levels`.
pub fn check(value: &Value, levels: usize) -> Result<(), Error> {
    match value {
        Value::Array(list) => {
            let below = levels.checked_sub(1).ok_or(Error::TooDeep)?;
            list.iter().try_for_each(|element| check(element, below))
        }
        Value::Object(map) => {
            let below = levels.checked_sub(1).ok_or(Error::TooDeep)?;
            map.iter().try_for_each(|(name, member)| {
                if is_reserved(name) {
                    return Err(Error::ReservedKey);
                }
                check(member, below)
            })
        }
        _ => Ok(()),
    }
}

/// With `arbitrary_precision` or `raw_value`, `serde_json` reads an object with one of these keys as something else,
/// so a document that held one could be written and never read again.
pub fn is_reserved(key: &str) -> bool {
    matches!(key, "$serde_json::private::Number" | "$serde_json::private::RawValue")
}

/// Drops a value of any depth without recursion: the drop glue of a refused value could overflow the stack.
pub fn discard(value: Value) {
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        match value {
            Value::Array(list) => pending.extend(list),
            Value::Object(map) => pending.extend(map.into_iter().map(|(_, member)| member)),
            _ => {}
        }
    }
}

/// `json_encode(2.0)` is `2`: Laravel stores a float with no fraction as an integer, so it is read back as one.
/// PHP writes floats from 1e17 up in exponent form, so those stay floats, and so does `-0.0`.
fn integral(number: Number) -> Number {
    /// From here up the shortest digits of a float (what PHP writes) can differ from its exact integer value.
    const EXACT: f64 = 9_007_199_254_740_992.0;

    let Some(float) = number.as_f64().filter(|_| number.is_f64()) else {
        return number;
    };
    let whole = float.fract() == 0.0 && float.abs() < 1e17 && !(float == 0.0 && float.is_sign_negative());
    if !whole {
        return number;
    }
    #[allow(clippy::cast_possible_truncation)]
    let integer = if float.abs() < EXACT {
        Some(float as i64)
    } else {
        // `2^56` is written as `72057594037927940`, not `...936`: `Display` gives the same shortest digits as PHP.
        float.to_string().parse::<i64>().ok()
    };
    // With `arbitrary_precision` the number keeps its text, which may say more than the float does.
    let written = number.to_string();
    match integer {
        Some(integer) if same_number(&written, &integer.to_string()) => Number::from(integer),
        _ => number,
    }
}

/// Whether two JSON numbers are the same decimal number, however they are written.
pub fn same_number(first: &str, second: &str) -> bool {
    matches!((digits(first), digits(second)), (Some(first), Some(second)) if first == second)
}

/// The sign, the significant digits and the power of ten of the last of them.
fn digits(text: &str) -> Option<(bool, String, i64)> {
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    let (mantissa, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, exponent.parse::<i64>().ok()?),
        None => (unsigned, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let all = [whole, fraction].concat();
    let kept = all.trim_end_matches('0');
    let exponent = exponent
        .checked_sub(i64::try_from(fraction.len()).ok()?)?
        .checked_add(i64::try_from(all.len() - kept.len()).ok()?)?;
    let significant = kept.trim_start_matches('0');
    if significant.is_empty() {
        return Some((false, String::new(), 0));
    }
    Some((text.starts_with('-'), significant.to_owned(), exponent))
}

/// `array_is_list()`: the keys are exactly `0, 1, 2...` in order.
fn is_list(items: &Items) -> bool {
    items
        .keys()
        .enumerate()
        .all(|(index, key)| matches!(key, Key::Int(number) if usize::try_from(*number).is_ok_and(|n| n == index)))
}

/// Accumulates the arguments of one `array_merge`: later string keys replace earlier ones, integer keys are
/// renumbered from zero in the order they arrive.
#[derive(Default)]
pub struct Merge {
    items: Items,
    next: usize,
}

impl Merge {
    pub fn push(&mut self, key: Key, node: Node) {
        match key {
            Key::Int(_) => {
                self.items.insert(Key::index(self.next), node);
                self.next += 1;
            }
            Key::Str(_) => {
                self.items.insert(key, node);
            }
        }
    }

    pub fn finish(self) -> Items {
        self.items
    }
}

/// `array_merge($first, $second)`.
pub fn merge(first: Items, second: Items) -> Items {
    let mut merged = Merge { items: Items::with_capacity(first.len() + second.len()), next: 0 };
    for (key, node) in first.into_iter().chain(second) {
        merged.push(key, node);
    }
    merged.finish()
}
