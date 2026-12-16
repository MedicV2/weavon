//! The tests of the object syntax, the cross-reference chain, the object
//! streams, the filters, the repair scan, the cancel checks, the
//! incremental writer, the reads of a large file, the page tree, the page
//! edits and the new files of the page operations.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a fixture error must stop the test"
)]

mod assemble;
mod cancel;
mod common;
mod edit;
mod filters;
mod incremental;
mod objstm;
mod pages;
mod random_access;
mod repair;
mod syntax;
mod xref;
