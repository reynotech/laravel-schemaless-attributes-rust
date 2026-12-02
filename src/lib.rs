//! A Rust port of [`spatie/laravel-schemaless-attributes`](https://github.com/spatie/laravel-schemaless-attributes):
//! a JSON column you read and write with dot paths.
//!
//! [`Schemaless`] behaves like the PHP array Laravel keeps, so a row written here and a row written by Laravel are
//! the same JSON. See the crate README for the exact rules and for how it is tested against PHP.
//!
//! Paths and documents that come from outside need three things: [`Schemaless::try_set`] and friends instead of the
//! panicking forms, the literal-key forms such as [`Schemaless::try_set_in`] when part of a path is data, and
//! [`Schemaless::try_from_json`] when unreadable text must not count as empty.
//!
//! The `laravel` feature (enabled by `mysql`, `postgres` or `sqlite`) makes [`Schemaless`] the type of a model field.
//! **Changing the field of a model in place and then updating writes nothing**: change a copy and give it to
//! `update!`, as the README shows under "In a model".

mod array;
mod attributes;
mod error;
mod path;

#[cfg(feature = "laravel")]
mod laravel;

pub use attributes::{MAX_DEPTH, Schemaless};
pub use error::Error;

#[cfg(feature = "laravel")]
pub use laravel::{attribute, with_attributes};

// Compiles and runs the Rust examples of the README.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
