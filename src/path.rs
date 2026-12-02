//! Laravel's `data_get`, `data_set` and `Arr::forget`, on a PHP array.
//!
//! Recursion here only goes as deep as the document, which is at most [`MAX_DEPTH`](crate::MAX_DEPTH), or as the
//! steps of a write, which the caller has checked against the same limit.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use crate::array::{Items, Key, Merge, Node};

/// One segment of a read path.
pub enum Segment {
    /// `*`: every element. `collapse` says there is another `*` further on, so the results are flattened.
    Each {
        collapse: bool,
    },
    First,
    Last,
    Key(Key),
}

/// A read path, `explode('.')`d. `*` reads every element, `{first}` and `{last}` the first and last key, and `\*`,
/// `\{first}` and `\{last}` the text itself.
pub fn parse(path: &str) -> Vec<Segment> {
    let mut segments: Vec<Segment> = path
        .split('.')
        .map(|segment| match segment {
            "*" => Segment::Each { collapse: false },
            "\\*" => Segment::Key(Key::Str("*".to_owned())),
            "\\{first}" => Segment::Key(Key::Str("{first}".to_owned())),
            "\\{last}" => Segment::Key(Key::Str("{last}".to_owned())),
            "{first}" => Segment::First,
            "{last}" => Segment::Last,
            text => Segment::Key(Key::parse(text)),
        })
        .collect();
    // Marked once, from the end: looking ahead at every element would cost the length of the path each time.
    let mut later = false;
    for segment in segments.iter_mut().rev() {
        if let Segment::Each { collapse } = segment {
            *collapse = later;
            later = true;
        }
    }
    segments
}

/// `data_get($target, $path)`: `None` is where Laravel answers its default, and also the answer to no segments.
///
/// What is found by key is borrowed; only what a `*` assembles is owned.
pub fn get<'a>(items: &'a Items, segments: &[Segment]) -> Option<Cow<'a, Node>> {
    let (segment, rest) = segments.split_first()?;
    let next = match segment {
        Segment::Each { collapse: flatten } => {
            let results = items.values().map(|item| descend(item, rest).unwrap_or_else(|| Cow::Owned(Node::null())));
            return Some(Cow::Owned(if *flatten { collapse(results) } else { list(results) }));
        }
        Segment::First => items.get(&edge(items.first())),
        Segment::Last => items.get(&edge(items.last())),
        Segment::Key(key) => items.get(key),
    };
    descend(next?, rest)
}

fn descend<'a>(target: &'a Node, segments: &[Segment]) -> Option<Cow<'a, Node>> {
    if segments.is_empty() {
        return Some(Cow::Borrowed(target));
    }
    match target {
        Node::Array(items) => get(items, segments),
        // PHP throws on `{first}` of a scalar ("Items cannot be represented by a scalar value"); here every segment
        // under a scalar is a path that finds nothing.
        Node::Scalar(_) => None,
    }
}

/// `array_key_first` or `array_key_last`; an empty array has none, and PHP then looks up the key `""`.
fn edge(pair: Option<(&Key, &Node)>) -> Key {
    pair.map_or_else(|| Key::Str(String::new()), |(key, _)| key.clone())
}

fn list<'a>(results: impl Iterator<Item = Cow<'a, Node>>) -> Node {
    Node::Array(results.enumerate().map(|(index, node)| (Key::index(index), node.into_owned())).collect())
}

/// `Arr::collapse`: one level flatter, with a single `array_merge`; what is not an array is dropped.
fn collapse<'a>(results: impl Iterator<Item = Cow<'a, Node>>) -> Node {
    let mut merged = Merge::default();
    for node in results {
        match node {
            Cow::Borrowed(Node::Array(items)) => {
                for (key, node) in items {
                    merged.push(key.clone(), node.clone());
                }
            }
            Cow::Owned(Node::Array(items)) => {
                for (key, node) in items {
                    merged.push(key, node);
                }
            }
            Cow::Borrowed(Node::Scalar(_)) | Cow::Owned(Node::Scalar(_)) => {}
        }
    }
    Node::Array(merged.finish())
}

/// One segment of a write.
pub enum Step {
    /// `*`: every element.
    Each,
    Key(Key),
}

impl Step {
    pub fn parse(segment: &str) -> Self {
        if segment == "*" { Self::Each } else { Self::Key(Key::parse(segment)) }
    }
}

/// `data_set($target, $path, $value, $overwrite)`. With `overwrite` false it only fills what is missing.
pub fn set(target: &mut Node, steps: &[Step], value: &Node, overwrite: bool) {
    let Some((step, rest)) = steps.split_first() else { return };

    let key = match step {
        Step::Each => {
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
        Step::Key(key) => key,
    };

    let Node::Array(items) = target else {
        // Neither an array nor an object: PHP throws the old value away and starts an empty array. What it
        // recurses into is a missing slot, which is `null`, so a fill that goes deeper finds nothing to fill.
        let mut items = Items::new();
        if rest.is_empty() {
            if overwrite {
                items.insert(key.clone(), value.clone());
            }
        } else {
            let mut inner = Node::null();
            set(&mut inner, rest, value, overwrite);
            items.insert(key.clone(), inner);
        }
        *target = Node::Array(items);
        return;
    };
    if rest.is_empty() {
        if overwrite || !items.contains_key(key) {
            items.insert(key.clone(), value.clone());
        }
    } else {
        let inner = items.entry(key.clone()).or_insert_with(Node::empty);
        set(inner, rest, value, overwrite);
    }
}

/// Up to this many removals from one array are done one by one.
const FEW: usize = 4;

/// `Arr::forget($array, $key)` for each key in turn, as the PHP package calls it: a key that exists at the top level
/// goes first; otherwise it is a dot path, which stops quietly at anything that is not an array.
///
/// What goes is only marked while the keys are read, and each array is then rewritten once. Removing as we go would
/// shift the rest of the map for every key.
pub fn forget(items: &mut Items, keys: &[&str]) {
    let mut removals = Removals::default();
    for key in keys {
        let literal = Key::parse(key);
        // A key already marked is gone for the keys that follow, which then read their text as a path.
        if items.contains_key(&literal) && removals.here.insert(literal) {
            continue;
        }
        removals.mark(items, key);
    }
    removals.apply(items);
}

/// What [`forget`] has marked in one array, and in the arrays under it.
#[derive(Default)]
struct Removals {
    here: HashSet<Key>,
    below: HashMap<Key, Removals>,
}

impl Removals {
    /// Marks what the dot path names in `items`, if it is still there.
    fn mark(&mut self, mut items: &Items, path: &str) {
        let mut parts = path.split('.').map(Key::parse);
        let Some(mut part) = parts.next() else { return };
        let mut removals = self;
        for next in parts {
            if removals.here.contains(&part) {
                return;
            }
            // Only into arrays that exist, so this tree is never deeper than the document.
            let Some(Node::Array(inner)) = items.get(&part) else { return };
            items = inner;
            removals = removals.below.entry(part).or_default();
            part = next;
        }
        if items.contains_key(&part) {
            removals.here.insert(part);
        }
    }

    /// Removes what was marked, keeping the order of what stays.
    fn apply(self, items: &mut Items) {
        // Compacting rebuilds the whole map, which costs several times what one removal shifts. Either way the cost
        // of an array stays linear.
        if self.here.len() <= FEW {
            for key in &self.here {
                items.shift_remove(key);
            }
        } else {
            items.retain(|key, _| !self.here.contains(key));
        }
        for (key, removals) in self.below {
            if let Some(Node::Array(inner)) = items.get_mut(&key) {
                removals.apply(inner);
            }
        }
    }
}

/// Removes what is at `parts`, key by key.
pub fn forget_parts(items: &mut Items, parts: &[Key]) {
    match parts {
        [] => {}
        [last] => {
            items.shift_remove(last);
        }
        [first, rest @ ..] => {
            if let Some(Node::Array(inner)) = items.get_mut(first) {
                forget_parts(inner, rest);
            }
        }
    }
}
