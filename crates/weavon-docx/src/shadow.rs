use weavon_ast::{Attr, Block, Pandoc};
use weavon_core::shared::IntoText;
use weavon_core::{BlockHash, hash_block};

/// Identifies the complete document, including metadata stored outside the body blocks.
pub(crate) fn document_hash(doc: &Pandoc) -> BlockHash {
    hash_block(&Block::raw_block(
        weavon_ast::Format::new("weavon-docx-document"),
        weavon_ast::json::to_json(doc).into_text(),
    ))
}

/// Identifies an originally read core-property value so shadow replay only
/// updates `docProps/core.xml` when metadata actually differs from what was read.
pub(crate) fn meta_property_hash(key: &str, value: &str) -> BlockHash {
    hash_block(&Block::raw_block(
        weavon_ast::Format::new("weavon-docx-meta"),
        weavon_ast::join_text!(key, "\0", value).into_text(),
    ))
}

/// Identifies a native field in the document and in the side table.
pub(crate) fn field_attr(key: &str, instruction: &str) -> Attr {
    Attr::new(
        "",
        vec!["word-field".into_text()],
        vec![
            ("field-key".into_text(), key.into_text()),
            ("instruction".into_text(), instruction.into_text()),
        ],
    )
}
