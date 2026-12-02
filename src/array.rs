//! A model of a PHP array: ordered, with integer and string keys.
//!
//! Laravel keeps a JSON column as a PHP array, and PHP arrays are not JSON values: `"12"` and `12` are the same key,
//! removing an element does not renumber a list, and an array is written as a JSON list only while its keys are
//! `0, 1, 2...`. This module keeps those rules so what is stored is what PHP would store.

use indexmap::IndexMap;
use serde_json::{Map, Number, Value};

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

    /// Reads a decoded JSON value the way `json_decode($json, true)` does.
    pub fn from_value(value: Value) -> Self {
        match value {
            Value::Array(list) => {
                let mut items = Items::with_capacity(list.len());
                for (index, element) in list.into_iter().enumerate() {
                    items.insert(Key::Int(i64::try_from(index).unwrap_or(i64::MAX)), Self::from_value(element));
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
}

/// `json_encode(2.0)` is `2`: Laravel stores a float with no fraction as an integer, so it is read back as one.
/// Floats from 1e15 up print in exponent form in PHP and are left alone, and so is `-0.0`.
fn integral(number: Number) -> Number {
    let Some(float) = number.as_f64().filter(|_| number.is_f64()) else {
        return number;
    };
    let whole = float.fract() == 0.0 && float.abs() < 1e15 && !(float == 0.0 && float.is_sign_negative());
    #[allow(clippy::cast_possible_truncation)]
    if whole { Number::from(float as i64) } else { number }
}

/// `array_is_list()`: the keys are exactly `0, 1, 2...` in order.
fn is_list(items: &Items) -> bool {
    items
        .keys()
        .enumerate()
        .all(|(index, key)| matches!(key, Key::Int(number) if usize::try_from(*number).is_ok_and(|n| n == index)))
}

/// `array_merge($first, $second)`: later string keys replace earlier ones, integer keys are renumbered from zero.
pub fn merge(first: Items, second: Items) -> Items {
    let mut merged = Items::with_capacity(first.len() + second.len());
    let mut next = 0_i64;
    for (key, node) in first.into_iter().chain(second) {
        match key {
            Key::Int(_) => {
                merged.insert(Key::Int(next), node);
                next += 1;
            }
            Key::Str(_) => {
                merged.insert(key, node);
            }
        }
    }
    merged
}
