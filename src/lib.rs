//! A Rust port of [`spatie/laravel-schemaless-attributes`](https://github.com/spatie/laravel-schemaless-attributes):
//! a JSON column you read and write with dot paths.
//!
//! [`Schemaless`] behaves like the PHP array Laravel keeps, so a row written here and a row written by Laravel are
//! the same JSON. See the crate README for the exact rules and for how it is tested against PHP.

mod array;
mod attributes;
mod path;

#[cfg(feature = "laravel")]
mod laravel;

pub use attributes::Schemaless;

#[cfg(feature = "laravel")]
pub use laravel::{attribute, with_attributes};
