//! The tests of the object syntax, the cross-reference chain, the object
//! streams, the filters, the repair scan, the cancel checks, the
//! incremental writer and the reads of a large file.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a fixture error must stop the test"
)]

mod cancel;
mod common;
mod filters;
mod incremental;
mod objstm;
mod random_access;
mod repair;
mod syntax;
mod xref;
