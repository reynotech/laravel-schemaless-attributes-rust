use std::fmt;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::array::{Items, Key, Node, merge};
use crate::path;

/// A JSON column read and written with dot paths, like `Spatie\SchemalessAttributes\SchemalessAttributes`.
///
/// It is a PHP array, not a `serde_json::Value`: what you store is what PHP would store. An empty value is `[]`, a
/// column that is `NULL`, a scalar or invalid JSON reads as empty, and a list that loses its first element becomes an
/// object (`{"1":"b"}`), as it does in Laravel.
///
/// ```
/// use schemaless_attributes::Schemaless;
///
/// let mut config = Schemaless::new();
/// config.set("printer.paper.size", "A4").set("printer.copies", 2);
///
/// assert_eq!(config.get("printer.paper.size"), Some("A4".into()));
/// assert_eq!(config.get_or("printer.duplex", false), serde_json::json!(false));
/// assert_eq!(config.to_json(), r#"{"printer":{"paper":{"size":"A4"},"copies":2}}"#);
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Schemaless {
    items: Items,
}

impl Schemaless {
    /// An empty value.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads a decoded JSON value. An object or a list is kept; anything else reads as empty.
    #[must_use]
    pub fn from_value(value: Value) -> Self {
        match Node::from_value(value) {
            Node::Array(items) => Self { items },
            Node::Scalar(_) => Self::new(),
        }
    }

    /// Reads a JSON text. Text that is not a JSON object or list reads as empty, as in Laravel.
    #[must_use]
    pub fn from_json(json: &str) -> Self {
        serde_json::from_str(json).map(Self::from_value).unwrap_or_default()
    }

    /// The value as JSON: a list while the keys are `0, 1, 2...`, an object otherwise, `[]` when empty.
    #[must_use]
    pub fn to_value(&self) -> Value {
        Node::Array(self.items.clone()).into_value()
    }

    /// The value as JSON text.
    #[must_use]
    pub fn to_json(&self) -> String {
        self.to_value().to_string()
    }

    /// The value at a dot path, `None` where Laravel answers its default. `*` reads every element
    /// (`items.*.name`), and `{first}` and `{last}` the first and last key.
    #[must_use]
    pub fn get(&self, path: &str) -> Option<Value> {
        let segments: Vec<&str> = path.split('.').collect();
        let root = Node::Array(self.items.clone());
        path::get(&root, &segments).map(Node::into_value)
    }

    /// The value at a dot path, or `default` where there is none.
    #[must_use]
    pub fn get_or(&self, path: &str, default: impl Into<Value>) -> Value {
        self.get(path).unwrap_or_else(|| default.into())
    }

    /// The value at a dot path as `T`: `Ok(None)` where there is none or it is `null`.
    ///
    /// # Errors
    ///
    /// Returns an error when the value cannot be read as `T`.
    pub fn get_as<T: DeserializeOwned>(&self, path: &str) -> Result<Option<T>, serde_json::Error> {
        match self.get(path) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => serde_json::from_value(value).map(Some),
        }
    }

    /// Whether the dot path holds something other than `null` (`isset($attributes->path)`).
    #[must_use]
    pub fn is_set(&self, path: &str) -> bool {
        self.get(path).is_some_and(|value| !value.is_null())
    }

    /// Whether the top-level key holds something other than `null` (`isset($attributes['key'])`). The key is not a
    /// path.
    #[must_use]
    pub fn has(&self, key: &str) -> bool {
        self.items.get(&Key::parse(key)).is_some_and(|node| *node != Node::null())
    }

    /// Sets the value at a dot path, creating what is missing on the way. `*` sets every element.
    pub fn set(&mut self, path: &str, value: impl Into<Value>) -> &mut Self {
        self.write(path, value.into(), true)
    }

    /// Sets the value at a dot path only when it is missing (`data_fill`).
    pub fn fill(&mut self, path: &str, value: impl Into<Value>) -> &mut Self {
        self.write(path, value.into(), false)
    }

    /// Merges an object or a list into the top level (`$attributes->set([...])`): the keys are not paths, a later
    /// key replaces an earlier one, and the keys of a list are renumbered. Anything else is ignored.
    pub fn merge(&mut self, values: impl Into<Value>) -> &mut Self {
        if let Node::Array(other) = Node::from_value(values.into()) {
            self.items = merge(std::mem::take(&mut self.items), other);
        }
        self
    }

    /// Removes the key, or the dot path if there is no such key at the top level (`Arr::forget`).
    pub fn forget(&mut self, key: &str) -> &mut Self {
        self.forget_many([key])
    }

    /// Removes several keys or dot paths.
    pub fn forget_many<I, K>(&mut self, keys: I) -> &mut Self
    where
        I: IntoIterator<Item = K>,
        K: AsRef<str>,
    {
        let keys: Vec<K> = keys.into_iter().collect();
        let keys: Vec<&str> = keys.iter().map(AsRef::as_ref).collect();
        path::forget(&mut self.items, &keys);
        self
    }

    /// How many top-level keys there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The top-level keys, in order.
    pub fn keys(&self) -> impl Iterator<Item = String> + '_ {
        self.items.keys().map(Key::name)
    }

    /// The top-level keys and values, in order.
    pub fn iter(&self) -> impl Iterator<Item = (String, Value)> + '_ {
        self.items.iter().map(|(key, node)| (key.name(), node.clone().into_value()))
    }

    fn write(&mut self, path: &str, value: Value, overwrite: bool) -> &mut Self {
        let segments: Vec<&str> = path.split('.').collect();
        let mut root = Node::Array(std::mem::take(&mut self.items));
        path::set(&mut root, &segments, &Node::from_value(value), overwrite);
        if let Node::Array(items) = root {
            self.items = items;
        }
        self
    }
}

impl fmt::Display for Schemaless {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.to_json())
    }
}

impl Serialize for Schemaless {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_value().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Schemaless {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Value::deserialize(deserializer).map(Self::from_value)
    }
}

impl From<Value> for Schemaless {
    fn from(value: Value) -> Self {
        Self::from_value(value)
    }
}

impl From<Schemaless> for Value {
    fn from(attributes: Schemaless) -> Self {
        attributes.to_value()
    }
}
