//! The Pandoc document model for Weavon.
//!
//! This crate defines the same abstract syntax tree (AST) as the Haskell
//! package `pandoc-types` 1.23.1.2, which <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> uses. The JSON form of
//! the tree is the same as the output of `pandoc -t json`.
//!
//! ```
//! use weavon_ast::{Block, Inline, Pandoc, json};
//!
//! let doc = Pandoc {
//!     meta: Default::default(),
//!     blocks: vec![Block::Para(vec![Inline::Str("Hello".into())])],
//! };
//! let text = json::to_json(&doc);
//! assert_eq!(json::from_json(&text).unwrap(), doc);
//! ```
//!
//! # Depth of a tree
//!
//! The tree types use the derived `Clone`, `PartialEq` and `Drop`. These
//! operations recurse one time for each nested level. On a thread with a 2 MB
//! stack, a tree is safe when it has at most 200 nested tables (a table in a
//! table cell) or at most 510 nested levels of the other containers. A test
//! of this crate proves these depths for nested table cells, block quotes,
//! emphasis and metadata lists. A deeper tree can overflow the stack, and
//! Rust cannot catch a stack overflow.
//!
//! [`drop_deep`] frees a tree of any depth without recursion. It uses a work
//! list on the heap, so the stack depth stays constant. Use it when a tree
//! can be deeper than these limits, for example a tree that code in a host
//! language builds. The types do not implement `Drop` themselves, because a
//! `Drop` impl forbids a move of a field out of a value (error E0509) and so
//! breaks code that destructures a node by value. `Clone`, `PartialEq` and
//! the walk functions stay recursive.
//!
//! A tree from a reader is inside these depths. The readers of Weavon stop at
//! a depth limit (128 levels by default). [`json::from_json`] stops at
//! [`json::DEFAULT_MAX_DEPTH`] JSON levels, which permits 510 nested block
//! quotes and 127 nested tables. If you build a deeper tree in your own code,
//! do the work on a thread with a larger stack, or free it with
//! [`drop_deep`]. The `weavon` program uses a thread with a 1 GiB stack and
//! permits 16384 levels.

#![cfg_attr(not(test), deny(clippy::disallowed_methods))]

pub mod align;
pub mod callout;
pub mod diff;
#[doc(hidden)]
pub mod display;
mod drop;
pub mod json;
#[doc(hidden)]
pub mod keyword;
#[doc(hidden)]
pub mod slicing;
pub mod sort;
pub mod source;
#[cfg(test)]
mod type_tests;
pub use weavon_ast_core::ucd;
pub mod walk;

pub use drop::{DropDeep, drop_deep};
pub use sort::SortCold;
pub use weavon_ast_core::*;
