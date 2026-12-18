//! Utilities that two or more format crates need, with the results of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
//!
//! - The plain text of a tree: [`stringify()`], [`stringify_blocks`], [`stringify_meta`].
//! - Blocks as inline text: [`blocks_to_inlines`].
//! - Automatic identifiers: [`auto_identifier`] and [`IdentifierSet`] (Pandoc
//!   rules), [`ascii_auto_identifier_into`] and [`FastIdentifierSet`] (the
//!   same rules, with a fast path for ASCII text),
//!   [`commonmark_auto_identifier`] and [`CommonmarkIdentifierSet`] (rules of
//!   the CommonMark reader).
//! - HTML character references: [`named_entity`], [`numeric_entity`].
//! - HTML escapes and URL percent escapes: [`escape_html`], [`percent_encode`],
//!   [`percent_decode`].
//! - The attribute names that HTML5 writes without a `data-` prefix: [`is_html5_attribute`].
//! - Emoji: [`emoji_from_alias`], [`alias_from_emoji`], [`replace_emoji_with_aliases`].
//! - The default abbreviations of the `smart` extension: [`default_abbreviations`].
//! - Unicode Normalization Form C: [`nfc`], [`is_nfc_quick`].
//! - The Haskell `show` of a string and of a character: [`show_string`], [`show_char`].
//! - BCP 47 language tags and their lookup fallbacks: [`Bcp47Lang`].
//! - Inline builders and views: [`words_to_inlines`], [`ascii_words_to_inlines`],
//!   [`drain_trimmed_exact`], [`block_kind_name`].
//! - Text parsers: [`read_as_int`], [`normalize_line_endings`], [`parse_a1_range`].
//! - URL tests: [`is_scheme_url`], [`is_non_local_url`].
//! - The time of archive formats: [`archive_timestamp`].
//! - The length of an image attribute: [`Dimension`], [`Unit`], [`show_fixed`].
//! - A hasher with a fixed seed and its maps: [`FxHasher`], [`FastHashMap`], [`FastHashSet`].
//!
//! `tools/shared_tables.py` writes the tables. `tools/shared_oracle.py` writes
//! the oracle results that the test `tests/shared_replay.rs` replays.
//! `tools/abbreviations.py` writes the abbreviation table and its sample.
//! `tools/shared_nfc.py` writes the NFC tables and their oracle results.
//! `build.rs` compresses the cold tables in `data/`: the crate inflates each
//! one on its first use.

mod abbreviations;
#[cfg(test)]
#[rustfmt::skip]
mod classes_reference;
#[rustfmt::skip]
mod abbreviation_table;
pub mod chunks;
mod date;
mod digest;
mod dimension;
mod emoji;
mod entities;
mod escape;
mod fast_identifiers;
mod flatten;
mod fx_hash;
mod html_attributes;
mod identifiers;
mod inlines;
mod lang;
mod md5;
pub mod meta_context;
mod nfc;
mod packed;
mod schemes;
#[rustfmt::skip]
mod nfc_tables;
#[rustfmt::skip]
mod tables;
pub mod sections;
mod text;
pub mod toc;
pub mod xml_scan;

pub use abbreviations::default_abbreviations;
pub use date::{archive_timestamp, civil_date};
pub use digest::{Sha256Hasher, sha256, sha256_hex, sha256_parts};
pub use dimension::{Dimension, Unit, show_fixed};
pub use emoji::{alias_from_emoji, emoji_from_alias, replace_emoji_with_aliases};
pub use entities::{entity_name, named_entity, numeric_entity};
pub use escape::{
    Quotes, escape_html, escape_html_into, image_file_name, percent_decode, percent_encode,
};
pub use fast_identifiers::{FastIdentifierSet, ascii_auto_identifier_into};
pub use flatten::blocks_to_inlines;
pub use fx_hash::{FastHashMap, FastHashSet, FxHasher};
pub use html_attributes::is_html5_attribute;
pub use identifiers::{
    CommonmarkIdentifierSet, IdentifierSet, auto_identifier, commonmark_auto_identifier,
    is_haskell_alphanum, is_haskell_space,
};
pub use md5::md5_parts;

pub use inlines::{ascii_words_to_inlines, block_kind_name, drain_trimmed_exact, words_to_inlines};
pub use lang::Bcp47Lang;
pub use nfc::{is_nfc_quick, nfc, nfc_with_spans};
pub use schemes::{is_non_local_url, is_scheme_url, is_uri_scheme};
pub use text::{
    normalize_line_endings, parse_a1_range, parse_roman_numeral, read_as_int, stringify,
    stringify_blocks, stringify_meta,
};
pub use weavon_ast::json::{show_char, show_string};

/// Converts a string to document text through a shared function.
/// This keeps one panic location for each input type.
pub trait IntoText {
    /// Converts the string to document text.
    fn into_text(self) -> weavon_ast::Text;
}

impl IntoText for &str {
    #[inline]
    fn into_text(self) -> weavon_ast::Text {
        text_from(self)
    }
}

impl IntoText for String {
    #[inline]
    fn into_text(self) -> weavon_ast::Text {
        text_owned(self)
    }
}

/// Converts a string slice into a [`weavon_ast::Text`] out-of-line so cold call
/// sites do not inline `CompactString::new` or emit per-site panic locations.
#[inline(never)]
pub fn text_from(s: &str) -> weavon_ast::Text {
    weavon_ast::Text::from(s)
}

/// Converts an owned `String` into a [`weavon_ast::Text`] out-of-line so cold
/// call sites do not inline `CompactString::from(String)` panic locations.
#[inline(never)]
pub fn text_owned(s: String) -> weavon_ast::Text {
    weavon_ast::Text::from(s)
}

/// Splits a space-delimited literal into a `Vec<Text>` out-of-line.
#[inline(never)]
pub fn text_words(s: &str) -> Vec<weavon_ast::Text> {
    s.split(' ').map(weavon_ast::Text::from).collect()
}

/// Returns `s[start..end]`, or `""` if out of bounds or off a char boundary,
/// without emitting a per-site panic location.
#[inline(never)]
pub fn str_range(s: &str, start: usize, end: usize) -> &str {
    s.get(start..end).unwrap_or("")
}

/// Returns `s[start..]`, or `""` if out of bounds or off a char boundary.
#[inline(never)]
pub fn str_from(s: &str, start: usize) -> &str {
    s.get(start..).unwrap_or("")
}

/// Returns `s[..end]`, or `""` if out of bounds or off a char boundary.
#[inline(never)]
pub fn str_to(s: &str, end: usize) -> &str {
    s.get(..end).unwrap_or("")
}
