use std::borrow::Cow;
use std::fmt;

use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::Error;
use crate::array::{self, Items, Key, Node, View, merge};
use crate::path::{self, Segment, Step};

/// How many objects and lists a document may nest, counting the document itself: `{"a":{"b":1}}` has two levels.
///
/// It is what `serde_json` reads (its recursion limit), so whatever a [`Schemaless`] holds can be read back with
/// [`Schemaless::from_json`]. A struct or list wrapped around the document counts against the same limit when it is
/// parsed, and a database may allow less (MySQL `JSON` columns stop at 100).
pub const MAX_DEPTH: usize = 127;

/// A JSON column read and written with dot paths, like `Spatie\SchemalessAttributes\SchemalessAttributes`.
///
/// It is a PHP array, not a `serde_json::Value`: what you store is what PHP would store. An empty value is `[]`, a
/// column that is `NULL` or holds a scalar reads as empty, and a list that loses its first element becomes an object
/// (`{"1":"b"}`), as it does in Laravel. It never nests more than [`MAX_DEPTH`] levels.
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
///
/// Two values are equal when they hold the same keys and values, **in any order**, like `==` between PHP arrays.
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

    /// Reads a decoded JSON value, leniently: an object or a list is kept; anything else, and a value nested deeper
    /// than [`MAX_DEPTH`], reads as empty. Use [`Schemaless::try_from_value`] to tell those apart.
    #[must_use]
    pub fn from_value(value: Value) -> Self {
        Self::try_from_value(value).unwrap_or_default()
    }

    /// Reads a decoded JSON value: an object or a list, or `null` for an empty one.
    ///
    /// # Errors
    ///
    /// [`Error::NotAnArray`] for a string, number or boolean, [`Error::TooDeep`] beyond [`MAX_DEPTH`], and
    /// [`Error::ReservedKey`].
    pub fn try_from_value(value: Value) -> Result<Self, Error> {
        match value {
            Value::Null => Ok(Self::new()),
            Value::Array(_) | Value::Object(_) => match prepare(value, 0)? {
                Node::Array(items) => Ok(Self { items }),
                Node::Scalar(_) => Err(Error::NotAnArray),
            },
            _ => Err(Error::NotAnArray),
        }
    }

    /// Reads a JSON text, leniently: text that is not a JSON object or list reads as empty, as in Laravel. That
    /// includes text `serde_json` cannot parse, such as one nested deeper than [`MAX_DEPTH`].
    ///
    /// Saving the result over the original text would lose it: use [`Schemaless::try_from_json`] when the text
    /// matters.
    #[must_use]
    pub fn from_json(json: &str) -> Self {
        Self::try_from_json(json).unwrap_or_default()
    }

    /// Reads a JSON text: an object or a list, or `null` for an empty one.
    ///
    /// # Errors
    ///
    /// [`Error::Json`] when the text cannot be parsed, otherwise as [`Schemaless::try_from_value`].
    pub fn try_from_json(json: &str) -> Result<Self, Error> {
        Self::try_from_value(serde_json::from_str(json).map_err(Error::Json)?)
    }

    /// The value as JSON: a list while the keys are `0, 1, 2...`, an object otherwise, `[]` when empty.
    #[must_use]
    pub fn to_value(&self) -> Value {
        array::to_value(&self.items)
    }

    /// The value as JSON text.
    #[must_use]
    pub fn to_json(&self) -> String {
        self.to_string()
    }

    /// The value at a dot path, `None` where Laravel answers its default. `*` reads every element
    /// (`items.*.name`), and `{first}` and `{last}` the first and last key.
    ///
    /// The path has a syntax: do not build it from untrusted text, use [`Schemaless::get_in`].
    #[must_use]
    pub fn get(&self, path: &str) -> Option<Value> {
        self.lookup(&path::parse(path)).map(|node| match node {
            Cow::Borrowed(node) => node.to_value(),
            Cow::Owned(node) => node.into_value(),
        })
    }

    /// The value under these literal keys, one level each: `.`, `*`, `{first}` and `{last}` mean nothing special.
    /// A canonical integer such as `"12"` is the integer key, as everywhere in a PHP array. `None` when there is
    /// nothing there or `keys` is empty.
    ///
    /// ```
    /// use schemaless_attributes::Schemaless;
    ///
    /// let mut prefs = Schemaless::new();
    /// let name = "*"; // from a request
    /// prefs.try_set_in(["prefs", name], 1)?;
    /// assert_eq!(prefs.get_in(["prefs", name]), Some(1.into()));
    /// assert_eq!(prefs.to_json(), r#"{"prefs":{"*":1}}"#);
    /// # Ok::<(), schemaless_attributes::Error>(())
    /// ```
    #[must_use]
    pub fn get_in<I, K>(&self, keys: I) -> Option<Value>
    where
        I: IntoIterator<Item = K>,
        K: AsRef<str>,
    {
        // No document is deeper than `MAX_DEPTH`, so a longer list of keys finds nothing.
        let segments: Vec<Segment> =
            keys.into_iter().take(MAX_DEPTH + 1).map(|key| Segment::Key(Key::parse(key.as_ref()))).collect();
        if segments.len() > MAX_DEPTH {
            return None;
        }
        self.lookup(&segments).map(|node| node.to_value())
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
        self.lookup(&path::parse(path)).is_some_and(|node| !node.is_null())
    }

    /// Whether the top-level key holds something other than `null` (`isset($attributes['key'])`). The key is not a
    /// path.
    #[must_use]
    pub fn has(&self, key: &str) -> bool {
        self.items.get(&Key::parse(key)).is_some_and(|node| !node.is_null())
    }

    /// Sets the value at a dot path, creating what is missing on the way. `*` sets every element. A scalar on the way
    /// is replaced, as in `data_set`.
    ///
    /// The path has a syntax: for a key that comes from outside use [`Schemaless::try_set_in`].
    ///
    /// A value JSON cannot express (`NaN`, infinity) is already `null` once it is a `serde_json::Value`.
    ///
    /// # Panics
    ///
    /// When the segments of the path plus the nesting of the value exceed [`MAX_DEPTH`], or a key is one of
    /// [`Error::ReservedKey`]; nothing is changed. Use
    /// [`Schemaless::try_set`] when the path or the value comes from outside.
    #[track_caller]
    pub fn set(&mut self, path: &str, value: impl Into<Value>) -> &mut Self {
        match self.write_path(path, value.into(), true) {
            Ok(()) => self,
            Err(error) => refuse(&error),
        }
    }

    /// [`Schemaless::set`] that returns an error instead of panicking.
    ///
    /// # Errors
    ///
    /// [`Error::TooDeep`] when the result would exceed [`MAX_DEPTH`], and [`Error::ReservedKey`] for such a key in
    /// the path or the value. Nothing is changed.
    pub fn try_set(&mut self, path: &str, value: impl Into<Value>) -> Result<&mut Self, Error> {
        self.write_path(path, value.into(), true)?;
        Ok(self)
    }

    /// Sets the value under these literal keys (see [`Schemaless::get_in`]), creating what is missing on the way.
    ///
    /// # Errors
    ///
    /// [`Error::EmptyPath`] without keys, [`Error::TooDeep`] when the result would exceed [`MAX_DEPTH`], and
    /// [`Error::ReservedKey`]. Nothing is changed.
    pub fn try_set_in<I, K>(&mut self, keys: I, value: impl Into<Value>) -> Result<&mut Self, Error>
    where
        I: IntoIterator<Item = K>,
        K: AsRef<str>,
    {
        let value = value.into();
        let steps: Vec<Step> =
            keys.into_iter().take(MAX_DEPTH + 1).map(|key| Step::Key(Key::parse(key.as_ref()))).collect();
        if steps.is_empty() {
            array::discard(value);
            return Err(Error::EmptyPath);
        }
        let node = prepare(value, steps.len())?;
        writable(&steps)?;
        self.write(&steps, &node, true);
        Ok(self)
    }

    /// Sets the value at a dot path only when it is missing (`data_fill`). Like `data_fill`, a scalar on the way to a
    /// deeper path is replaced by an array.
    ///
    /// # Panics
    ///
    /// As [`Schemaless::set`]; use [`Schemaless::try_fill`] for a path or value that comes from outside.
    #[track_caller]
    pub fn fill(&mut self, path: &str, value: impl Into<Value>) -> &mut Self {
        match self.write_path(path, value.into(), false) {
            Ok(()) => self,
            Err(error) => refuse(&error),
        }
    }

    /// [`Schemaless::fill`] that returns an error instead of panicking.
    ///
    /// # Errors
    ///
    /// As [`Schemaless::try_set`].
    pub fn try_fill(&mut self, path: &str, value: impl Into<Value>) -> Result<&mut Self, Error> {
        self.write_path(path, value.into(), false)?;
        Ok(self)
    }

    /// Merges an object or a list into the top level (`$attributes->set([...])`): the keys are not paths, a later
    /// key replaces an earlier one, and the keys of a list are renumbered. Anything else is ignored.
    ///
    /// # Panics
    ///
    /// When `values` nests more than [`MAX_DEPTH`] levels; use [`Schemaless::try_merge`] for values from outside.
    #[track_caller]
    pub fn merge(&mut self, values: impl Into<Value>) -> &mut Self {
        match self.merge_value(values.into()) {
            Ok(()) | Err(Error::NotAnArray) => self,
            Err(error) => refuse(&error),
        }
    }

    /// [`Schemaless::merge`] that reports what it cannot merge.
    ///
    /// # Errors
    ///
    /// [`Error::NotAnArray`] for anything but an object or a list, [`Error::TooDeep`] beyond [`MAX_DEPTH`], and
    /// [`Error::ReservedKey`]. Nothing is changed.
    pub fn try_merge(&mut self, values: impl Into<Value>) -> Result<&mut Self, Error> {
        self.merge_value(values.into())?;
        Ok(self)
    }

    /// Removes the key, or the dot path if there is no such key at the top level (`Arr::forget`). `*` is not a
    /// wildcard here.
    pub fn forget(&mut self, key: &str) -> &mut Self {
        self.forget_many([key])
    }

    /// Removes what is under these literal keys (see [`Schemaless::get_in`]), if anything.
    pub fn forget_in<I, K>(&mut self, keys: I) -> &mut Self
    where
        I: IntoIterator<Item = K>,
        K: AsRef<str>,
    {
        let keys: Vec<Key> = keys.into_iter().take(MAX_DEPTH + 1).map(|key| Key::parse(key.as_ref())).collect();
        if keys.len() <= MAX_DEPTH {
            path::forget_parts(&mut self.items, &keys);
        }
        self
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

    /// Whether there are no keys at all.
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
        self.items.iter().map(|(key, node)| (key.name(), node.to_value()))
    }

    fn lookup(&self, segments: &[Segment]) -> Option<Cow<'_, Node>> {
        path::get(&self.items, segments)
    }

    fn write_path(&mut self, path: &str, value: Value, overwrite: bool) -> Result<(), Error> {
        // Counted before collecting: a hostile path is not even split.
        let node = prepare(value, path.split('.').take(MAX_DEPTH + 1).count())?;
        let steps: Vec<Step> = path.split('.').map(Step::parse).collect();
        writable(&steps)?;
        self.write(&steps, &node, overwrite);
        Ok(())
    }

    fn write(&mut self, steps: &[Step], value: &Node, overwrite: bool) {
        let mut root = Node::Array(std::mem::take(&mut self.items));
        path::set(&mut root, steps, value, overwrite);
        // A write with at least one step always leaves an array.
        if let Node::Array(items) = root {
            self.items = items;
        }
    }

    fn merge_value(&mut self, values: Value) -> Result<(), Error> {
        if !matches!(values, Value::Array(_) | Value::Object(_)) {
            return Err(Error::NotAnArray);
        }
        if let Node::Array(other) = prepare(values, 0)? {
            self.items = merge(std::mem::take(&mut self.items), other);
        }
        Ok(())
    }
}

/// Turns a value into a node that can sit under `above` keys without the document exceeding [`MAX_DEPTH`].
fn prepare(value: Value, above: usize) -> Result<Node, Error> {
    let levels = MAX_DEPTH.checked_sub(above).ok_or(Error::TooDeep);
    match levels.and_then(|levels| array::check(&value, levels)) {
        Ok(()) => Ok(Node::from_value(value)),
        Err(error) => {
            array::discard(value);
            Err(error)
        }
    }
}

/// Whether none of the keys of a path is one that cannot be stored.
fn writable(steps: &[Step]) -> Result<(), Error> {
    let reserved = |step: &Step| matches!(step, Step::Key(Key::Str(name)) if array::is_reserved(name));
    if steps.iter().any(reserved) { Err(Error::ReservedKey) } else { Ok(()) }
}

#[cold]
#[track_caller]
fn refuse(error: &Error) -> ! {
    panic!("{error}; use try_set, try_fill or try_merge for input that comes from outside")
}

/// Compact JSON, as [`Schemaless::to_json`].
impl fmt::Display for Schemaless {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let json = serde_json::to_string(&View(&self.items)).map_err(|_| fmt::Error)?;
        formatter.write_str(&json)
    }
}

impl Serialize for Schemaless {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        View(&self.items).serialize(serializer)
    }
}

/// Strict: an object, a list or `null`. A string, number or boolean is an error, not an empty value, so a request
/// that sends the wrong type cannot silently erase the attributes. So is a value beyond [`MAX_DEPTH`].
impl<'de> Deserialize<'de> for Schemaless {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::try_from_value(Value::deserialize(deserializer)?).map_err(D::Error::custom)
    }
}

/// Lenient, as [`Schemaless::from_value`].
impl From<Value> for Schemaless {
    fn from(value: Value) -> Self {
        Self::from_value(value)
    }
}

impl From<Schemaless> for Value {
    fn from(attributes: Schemaless) -> Self {
        Node::Array(attributes.items).into_value()
    }
}
