//! Laravel's `data_get`, `data_set` and `Arr::forget`, on a PHP array.

use crate::array::{Items, Key, Node, merge};

/// `data_get($target, $path)`: `None` is where Laravel answers its default.
///
/// A path is `explode('.')`d. `*` reads every element, `{first}` and `{last}` the first and last key, and `\*`,
/// `\{first}` and `\{last}` the text itself.
pub fn get(target: &Node, segments: &[&str]) -> Option<Node> {
    let Some((segment, rest)) = segments.split_first() else {
        return Some(target.clone());
    };

    if *segment == "*" {
        let Node::Array(items) = target else { return None };
        let results = items.values().map(|item| get(item, rest).unwrap_or_else(Node::null));
        return Some(if rest.contains(&"*") { collapse(results) } else { list(results) });
    }

    let key = match *segment {
        "\\*" => Key::Str("*".to_owned()),
        "\\{first}" => Key::Str("{first}".to_owned()),
        "\\{last}" => Key::Str("{last}".to_owned()),
        "{first}" => edge(target, false)?,
        "{last}" => edge(target, true)?,
        text => Key::parse(text),
    };

    match target {
        Node::Array(items) => get(items.get(&key)?, rest),
        Node::Scalar(_) => None,
    }
}

/// `array_key_first` or `array_key_last`; an empty array has none, and PHP then looks up the key `""`.
fn edge(target: &Node, last: bool) -> Option<Key> {
    let Node::Array(items) = target else {
        // PHP throws "Items cannot be represented by a scalar value"; here it is a path that finds nothing.
        return None;
    };
    let key = if last { items.last() } else { items.first() };
    Some(key.map_or_else(|| Key::Str(String::new()), |(key, _)| key.clone()))
}

fn list(results: impl Iterator<Item = Node>) -> Node {
    Node::Array(results.enumerate().map(|(index, node)| (Key::Int(i64::try_from(index).unwrap_or(i64::MAX)), node)).collect())
}

/// `Arr::collapse`: one level flatter; what is not an array is dropped.
fn collapse(results: impl Iterator<Item = Node>) -> Node {
    let merged = results.fold(Items::new(), |merged, node| match node {
        Node::Array(items) => merge(merged, items),
        Node::Scalar(_) => merged,
    });
    Node::Array(merged)
}

/// `data_set($target, $path, $value, $overwrite)`. With `overwrite` false it only fills what is missing.
pub fn set(target: &mut Node, segments: &[&str], value: &Node, overwrite: bool) {
    let Some((segment, rest)) = segments.split_first() else { return };

    if *segment == "*" {
        if !matches!(target, Node::Array(_)) {
            *target = Node::empty();
        }
        let Node::Array(items) = target else { return };
        if !rest.is_empty() {
            for inner in items.values_mut() {
                set(inner, rest, value, overwrite);
            }
        } else if overwrite {
            for inner in items.values_mut() {
                *inner = value.clone();
            }
        }
        return;
    }

    let key = Key::parse(segment);
    let Node::Array(items) = target else {
        // Neither an array nor an object: PHP throws the old value away and starts an empty array. What it
        // recurses into is a missing slot, which is `null`, so a fill that goes deeper finds nothing to fill.
        let mut items = Items::new();
        if rest.is_empty() {
            if overwrite {
                items.insert(key, value.clone());
            }
        } else {
            let mut inner = Node::null();
            set(&mut inner, rest, value, overwrite);
            items.insert(key, inner);
        }
        *target = Node::Array(items);
        return;
    };
    if rest.is_empty() {
        if overwrite || !items.contains_key(&key) {
            items.insert(key, value.clone());
        }
    } else {
        let inner = items.entry(key).or_insert_with(Node::empty);
        set(inner, rest, value, overwrite);
    }
}

/// `Arr::forget($array, $keys)`: a key that exists at the top level goes first; otherwise it is a dot path, which
/// stops quietly at anything that is not an array.
pub fn forget(items: &mut Items, keys: &[&str]) {
    for key in keys {
        if items.shift_remove(&Key::parse(key)).is_some() {
            continue;
        }
        let parts: Vec<&str> = key.split('.').collect();
        forget_parts(items, &parts);
    }
}

fn forget_parts(items: &mut Items, parts: &[&str]) {
    match parts {
        [] => {}
        [last] => {
            items.shift_remove(&Key::parse(last));
        }
        [first, rest @ ..] => {
            if let Some(Node::Array(inner)) = items.get_mut(&Key::parse(first)) {
                forget_parts(inner, rest);
            }
        }
    }
}
