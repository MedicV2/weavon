//! Readers and writers for XML document formats.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::disallowed_methods))]

mod entities;
mod read;
mod table;
mod validate;
mod write;

pub(crate) use weavon_core::error::BoxError;

pub(crate) type CrateResult<T> = std::result::Result<T, BoxError>;

#[cfg(test)]
mod wave9_tests;

use std::sync::Arc;

use weavon_archive::xml::XmlError;
use weavon_core::{Error, FormatId, Reader, Writer};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dialect {
    DocBook4,
    DocBook5,
    Archiving,
    Publishing,
    ArticleAuthoring,
    Fb2,
    Tei,
}

impl Dialect {
    fn docbook(self) -> bool {
        matches!(self, Self::DocBook4 | Self::DocBook5)
    }

    fn name(self) -> &'static str {
        match self {
            Self::DocBook4 | Self::DocBook5 => "DocBook",
            Self::Archiving | Self::Publishing | Self::ArticleAuthoring => "JATS",
            Self::Fb2 => "FB2",
            Self::Tei => "TEI",
        }
    }

    fn jats(self) -> bool {
        matches!(
            self,
            Self::Archiving | Self::Publishing | Self::ArticleAuthoring
        )
    }
}

/// Returns the reader for a supported format name.
pub fn reader(format: &str) -> Option<Reader> {
    let dialect = match FormatId::from_name(format) {
        Some(FormatId::Docbook) => Dialect::DocBook5,
        Some(FormatId::Jats | FormatId::Bits) => Dialect::Archiving,
        Some(FormatId::Fb2) => Dialect::Fb2,
        _ => return None,
    };
    Some(Reader::Text(Arc::new(read::XmlReader(dialect))))
}

/// Returns the writer for a supported format name.
pub fn writer(format: &str) -> Option<Writer> {
    let dialect = match FormatId::from_name(format) {
        Some(FormatId::Docbook | FormatId::Docbook5) => Dialect::DocBook5,
        Some(FormatId::Docbook4) => Dialect::DocBook4,
        Some(FormatId::Jats | FormatId::JatsArchiving) => Dialect::Archiving,
        Some(FormatId::JatsPublishing) => Dialect::Publishing,
        Some(FormatId::JatsArticleauthoring) => Dialect::ArticleAuthoring,
        Some(FormatId::Fb2) => Dialect::Fb2,
        Some(FormatId::Tei) => Dialect::Tei,
        _ => return None,
    };
    Some(Writer::Text(Arc::new(write::XmlWriter(dialect))))
}

fn xml_error(error: XmlError) -> Error {
    Error::Xml {
        file: weavon_ast::Text::default(),
        message: error.format_pandoc(),
    }
}

// Bound recursive conversion and destruction of the XML and AST trees.
fn limit_error(kind: &str, limit: usize) -> Error {
    Error::App(weavon_ast::join_text!(kind, " exceeds the limit of ", limit).into())
}
