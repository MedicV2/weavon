//! The `json` reader and writer.

use std::sync::Arc;
use weavon_core::shared::IntoText;

use weavon_ast::{Pandoc, Text, json};
use weavon_core::{
    Context, Error, FormatId, Limits, Reader, ReaderOptions, Result, Sources, Uncaught, Writer,
    WriterOptions,
};

/// Returns the reader when the format name is `json`.
pub(crate) fn reader(format: &str) -> Option<Reader> {
    (format == FormatId::Json).then(|| Reader::Text(Arc::new(read)))
}

/// Returns the writer when the format name is `json`.
pub(crate) fn writer(format: &str) -> Option<Writer> {
    (format == FormatId::Json).then(|| Writer::Text(Arc::new(write)))
}

/// The JSON nesting levels that one level of the document tree can use.
const JSON_LEVELS_PER_NODE: usize = 2;

/// Reads each source as one document and joins the documents, as Pandoc does.
///
/// The blocks are joined in order. For a metadata field in more than one
/// document, the value of the last document wins. The first error stops the reader.
fn read(sources: &Sources, _: &ReaderOptions, context: &mut Context) -> Result<Pandoc> {
    let mut joined = Pandoc::default();
    for source in &sources.0 {
        // The padding adds only white space after the value, so it changes
        // only the text of an error. The text is copied only for an error.
        let doc = decode(&source.text, &context.limits)
            .or_else(|_| decode(&parser_text(&source.text), &context.limits))
            .map_err(|error| {
                if error.stops_scientific() && context.compat_mode().is_compat() {
                    scientific_stop()
                } else {
                    parse_error(&error)
                }
            })?;
        joined.blocks.extend(doc.blocks);
        joined.meta.0.extend(doc.meta.0);
    }
    Ok(joined)
}

/// Reads one JSON document as it is, without the newlines that the reader
/// adds to each source. The server reads a request text this way.
pub fn read_document_unpadded(text: &str, limits: &Limits) -> Result<Pandoc> {
    decode(text, limits).map_err(|error| parse_error(&error))
}

fn decode(text: &str, limits: &Limits) -> std::result::Result<Pandoc, json::JsonError> {
    let max_depth = limits
        .max_nesting_depth
        .saturating_mul(JSON_LEVELS_PER_NODE);
    json::from_json_with_limit(text, max_depth)
}

/// Returns the error with which Pandoc stops when the Haskell library
/// `scientific` cannot convert a number of an `Int` field
/// ([`json::JsonError::stops_scientific`]).
pub fn scientific_stop() -> Error {
    Error::uncaught("magnitude: with negative argument", Uncaught::Scientific)
}

fn parse_error(error: &json::JsonError) -> Error {
    Error::Parse(weavon_ast::join_text!("JSON parse error: ", error).into_text())
}

/// Pandoc gives the JSON parser the source text with a final newline and one
/// more newline. The text of a syntax error shows these newlines.
fn parser_text(text: &str) -> Text {
    let mut out = Text::with_capacity(text.len() + 2);
    out.push_str(text);
    if !text.ends_with('\n') {
        out.push('\n');
    }
    out.push('\n');
    out
}

fn write(doc: &Pandoc, _: &WriterOptions, _: &mut Context) -> Result<Text> {
    Ok(json::to_json(doc).into_text())
}

#[cfg(test)]
mod tests {
    use super::*;

    const EMPTY: &str = r#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[]}"#;

    #[test]
    fn the_writer_adds_no_final_newline() {
        // `pandoc -f json -t json -s` prints the document with no final newline.
        // The program adds the newline when the output is not standalone.
        let mut context = Context::pure();
        let doc = read(
            &Sources::from_text(EMPTY),
            &ReaderOptions::default(),
            &mut context,
        )
        .unwrap();
        let text = write(&doc, &WriterOptions::default(), &mut context).unwrap();
        assert_eq!(text, EMPTY);
    }

    #[test]
    fn a_syntax_error_is_a_parse_error_with_exit_code_64() {
        let mut context = Context::pure();
        let error = read(
            &Sources::from_text("{"),
            &ReaderOptions::default(),
            &mut context,
        )
        .unwrap_err();
        assert_eq!(error.exit_code(), 64);
        assert_eq!(
            error.to_string(),
            "JSON parse error: Unexpected end-of-input, expecting record key literal or }"
        );
    }

    #[test]
    fn an_int_that_stops_scientific_stops_compat_mode_like_pandoc() {
        let text = r#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"Header","c":[1e-9223372036854775808,["",[],[]],[]]}]}"#;
        let mut context = Context::pure();
        let error = read(
            &Sources::from_text(text),
            &ReaderOptions::default(),
            &mut context,
        )
        .unwrap_err();
        assert_eq!(error.exit_code(), 1);
        assert!(error.to_string().starts_with(
            "pandoc: magnitude: with negative argument\nCallStack (from HasCallStack):\n"
        ));
        context.set_compat_mode(weavon_core::CompatMode::Native);
        let error = read(
            &Sources::from_text(text),
            &ReaderOptions::default(),
            &mut context,
        )
        .unwrap_err();
        assert_eq!(error.exit_code(), 64);
        assert_eq!(
            error.to_string(),
            "JSON parse error: Error in $.blocks[0]: parsing Int failed, value is either floating or will cause over or underflow 1.0e-9223372036854775808"
        );
    }

    #[test]
    fn input_deeper_than_the_limit_is_rejected() {
        let mut context = Context::pure();
        context.limits.max_nesting_depth = 2;
        let deep = format!("{}{}", "[".repeat(5), "]".repeat(5));
        let error = read(
            &Sources::from_text(deep),
            &ReaderOptions::default(),
            &mut context,
        )
        .unwrap_err();
        assert_eq!(error.exit_code(), 64);
        assert!(error.to_string().contains("nested too deeply"));
        let shallow = format!("{}{}", "[".repeat(4), "]".repeat(4));
        let error = read(
            &Sources::from_text(shallow),
            &ReaderOptions::default(),
            &mut context,
        )
        .unwrap_err();
        assert!(!error.to_string().contains("nested too deeply"));
    }

    #[test]
    fn each_source_is_a_separate_document() {
        // The expected result is from Pandoc.
        use weavon_ast::MetaValue;
        use weavon_core::Source;
        let one = r#"{"pandoc-api-version":[1,23,1,2],"meta":{"a":{"t":"MetaString","c":"1"},"k":{"t":"MetaString","c":"1"}},"blocks":[{"t":"HorizontalRule"}]}"#;
        let two = r#"{"pandoc-api-version":[1,23,1,2],"meta":{"k":{"t":"MetaString","c":"2"}},"blocks":[{"t":"Plain","c":[]}]}"#;
        let source = |name: &str, text: &str| Source {
            name: name.into(),
            text: text.into(),
        };
        let sources = Sources(vec![source("a", one), source("b", two)]);
        let doc = read(&sources, &ReaderOptions::default(), &mut Context::pure()).unwrap();
        assert_eq!(doc.blocks.len(), 2);
        assert_eq!(doc.meta.get("k"), Some(&MetaValue::MetaString("2".into())));
        assert_eq!(doc.meta.get("a"), Some(&MetaValue::MetaString("1".into())));
        let bad = Sources(vec![source("a", one), source("b", "hello")]);
        let error = read(&bad, &ReaderOptions::default(), &mut Context::pure()).unwrap_err();
        assert_eq!(
            error.to_string(),
            r#"JSON parse error: Unexpected "hello\n\n", expecting JSON value"#
        );
    }
}
