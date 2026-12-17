use weavon_archive::xml::XmlElement;
use weavon_ast::{Meta, MetaValue};
use weavon_plugin_kit::doc::{DocumentWriter, meta_text};
use weavon_plugin_kit::markup::{Dialect, Role, Walker};
use weavon_plugin_kit::xml::{attr, find, text};
use weavon_plugin_sdk::{Failure, Output};

struct AkomaNtoso;

impl Dialect for AkomaNtoso {
    fn role(&self, element: &XmlElement) -> Role {
        match element.name.local.as_str() {
            "meta" | "eop" | "noteRef" | "caption" | "componentRef" => Role::Skip,
            "book" | "tome" | "part" | "subpart" | "title" | "subtitle" | "chapter"
            | "subchapter" | "section" | "subsection" | "article" | "paragraph"
            | "subparagraph" | "clause" | "subclause" | "division" | "subdivision" | "level"
            | "hcontainer" | "rule" | "subrule" | "proviso" | "list" | "point" | "indent"
            | "alinea" | "transitional" | "tblock" => Role::Section,
            "num" | "heading" | "subheading" => Role::Title,
            "preface" | "preamble" | "conclusions" | "coverPage" | "intro" | "wrapUp" | "p"
            | "formula" | "listIntroduction" | "listWrapUp" | "longTitle" | "citations"
            | "citation" | "recitals" | "recital" | "blockContainer" | "introduction"
            | "background" | "arguments" | "remedies" | "motivation" | "decision" | "speech"
            | "question" | "answer" => Role::Para,
            "blockList" | "toc" | "ul" => Role::List { ordered: false },
            "ol" => Role::List { ordered: true },
            "item" | "tocItem" | "li" => Role::Item,
            "quotedStructure" | "embeddedStructure" => Role::Quote,
            "table" => Role::Table,
            "tr" => Role::Row,
            "td" => Role::Cell,
            "th" => Role::HeaderCell,
            "b" => Role::Strong,
            "i" => Role::Emph,
            "u" | "ins" => Role::Underline,
            "del" => Role::Strike,
            "sup" => Role::Superscript,
            "sub" => Role::Subscript,
            "br" | "eol" => Role::Break,
            "ref" | "rref" | "a" => Role::Link("href"),
            "img" => Role::Image("src"),
            "authorialNote" => Role::Note,
            _ => Role::Transparent,
        }
    }

    fn id<'e>(&self, element: &'e XmlElement) -> Option<&'e str> {
        attr(element, "eId").or_else(|| attr(element, "id"))
    }
}

fn meta(document: &XmlElement) -> Meta {
    let mut meta = Meta::default();
    let title = find(document, "docTitle").or_else(|| find(document, "shortTitle"));
    if let Some(title) = title.and_then(|title| meta_text(&text(title))) {
        meta.insert("title", title);
    }
    let date = document
        .child_local("meta")
        .and_then(|meta| find(meta, "FRBRWork"))
        .and_then(|work| work.child_local("FRBRdate"))
        .and_then(|date| attr(date, "date"));
    if let Some(date) = date {
        meta.insert("date", MetaValue::MetaString(date.into()));
    }
    meta
}

pub(crate) fn write(root: &XmlElement, output: &mut Output) -> Result<(), Failure> {
    let document = root.elements().next().ok_or(Failure::Malformed)?;
    let mut doc = DocumentWriter::start(output, &meta(document))?;
    Walker::new(&AkomaNtoso).write(&document.children, 1, &mut doc)?;
    doc.finish()
}
