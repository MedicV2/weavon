use weavon_ast::json::{from_json, write_json};
use weavon_ast::{Attr, Block, Inline, MetaValue};

fn attr_text(attr: &Attr) -> String {
    let mut text = String::new();
    for class in &attr.classes {
        text.push('.');
        text.push_str(class);
    }
    if !attr.id.is_empty() {
        text.push('#');
        text.push_str(&attr.id);
    }
    for (key, value) in &attr.attributes {
        text.push_str(&format!("[{key}={value}]"));
    }
    text
}

pub(crate) fn inline_text(inlines: &[Inline]) -> String {
    inlines
        .iter()
        .map(|inline| match inline {
            Inline::Str(text) => text.to_string(),
            Inline::Space => " ".to_owned(),
            Inline::SoftBreak => "\\n".to_owned(),
            Inline::LineBreak => "<br>".to_owned(),
            Inline::Strong(inner) => format!("[b:{}]", inline_text(inner)),
            Inline::Emph(inner) => format!("[i:{}]", inline_text(inner)),
            Inline::Underline(inner) => format!("[u:{}]", inline_text(inner)),
            Inline::Strikeout(inner) => format!("[s:{}]", inline_text(inner)),
            Inline::Superscript(inner) => format!("[sup:{}]", inline_text(inner)),
            Inline::Subscript(inner) => format!("[sub:{}]", inline_text(inner)),
            Inline::SmallCaps(inner) => format!("[sc:{}]", inline_text(inner)),
            Inline::Code(code) => format!("`{}`", code.1),
            Inline::Link(link) => format!("[{}]({})", inline_text(&link.1), link.2.url),
            Inline::Image(image) => format!("![{}]({})", inline_text(&image.1), image.2.url),
            Inline::Span(span) => format!("[span{}:{}]", attr_text(&span.0), inline_text(&span.1)),
            other => format!("{other:?}"),
        })
        .collect()
}

fn block_lines(blocks: &[Block], prefix: &str, lines: &mut Vec<String>) {
    for block in blocks {
        match block {
            Block::Para(inlines) => lines.push(format!("{prefix}para: {}", inline_text(inlines))),
            Block::Plain(inlines) => lines.push(format!("{prefix}plain: {}", inline_text(inlines))),
            Block::Header(header) => lines.push(format!(
                "{prefix}h{}{}: {}",
                header.0,
                attr_text(&header.1),
                inline_text(&header.2)
            )),
            Block::Div(div) if div.1.is_empty() => {
                lines.push(format!("{prefix}div{} (empty)", attr_text(&div.0)));
            }
            Block::Div(div) => {
                block_lines(
                    &div.1,
                    &format!("{prefix}div{}> ", attr_text(&div.0)),
                    lines,
                );
            }
            Block::Figure(figure) => {
                let mut caption = Vec::new();
                block_lines(&figure.1.long, "", &mut caption);
                let caption = caption.join(" ").replace("plain: ", "");
                let prefix = format!("{prefix}figure{} ({caption})> ", attr_text(&figure.0));
                block_lines(&figure.2, &prefix, lines);
            }
            Block::BlockQuote(inner) => block_lines(inner, &format!("{prefix}> "), lines),
            Block::BulletList(items) => {
                for item in items {
                    block_lines(item, &format!("{prefix}- "), lines);
                }
            }
            Block::OrderedList(list) => {
                for (number, item) in (list.0.start..).zip(&list.1) {
                    block_lines(item, &format!("{prefix}{number}. "), lines);
                }
            }
            Block::CodeBlock(code) => {
                lines.push(format!("{prefix}code: {}", code.1.replace('\n', "\\n")));
            }
            Block::HorizontalRule => lines.push(format!("{prefix}hr")),
            other => lines.push(format!("{prefix}{other:?}")),
        }
    }
}

fn meta_text(value: &MetaValue) -> String {
    match value {
        MetaValue::MetaInlines(inlines) => inline_text(inlines),
        MetaValue::MetaString(text) => text.to_string(),
        MetaValue::MetaList(items) => {
            let items: Vec<String> = items.iter().map(meta_text).collect();
            format!("[{}]", items.join("; "))
        }
        MetaValue::MetaBlocks(blocks) => {
            let mut lines = Vec::new();
            block_lines(blocks, "", &mut lines);
            format!("{{{}}}", lines.join(" | "))
        }
        other => format!("{other:?}"),
    }
}

pub(crate) fn canonical_outline(output: &[u8]) -> String {
    let text = std::str::from_utf8(output).expect("the output is UTF-8");
    let doc = from_json(text).expect("the output is Pandoc JSON");
    let mut canonical = Vec::new();
    write_json(&doc, &mut canonical).expect("the document writes");
    assert_eq!(
        String::from_utf8_lossy(&canonical),
        text,
        "the output is the canonical JSON of its document"
    );
    let mut lines: Vec<String> = doc
        .meta
        .0
        .iter()
        .map(|(key, value)| format!("meta {key}: {}", meta_text(value)))
        .collect();
    block_lines(&doc.blocks, "", &mut lines);
    lines.join("\n")
}
