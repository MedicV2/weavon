//! Office Open XML helpers that read and edit part bytes in place.

mod run_text;

pub use run_text::{
    Dialect, ReplaceError, ReplacePlan, RunPiece, RunText, RunTextError, extract_run_text,
    extract_run_text_with_namespaces,
};
