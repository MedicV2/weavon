use weavon_ast::slicing::EditExt as _;
use weavon_ast::{Attr, Block, Inline};

pub(crate) fn merge(target: &mut Attr, other: Attr) {
    if !other.id.is_empty() {
        target.id = other.id;
    }
    target.classes.extend(other.classes);
    for (key, value) in other.attributes {
        if let Some((_, old)) = target.attributes.iter_mut().find(|(k, _)| *k == key) {
            *old = value;
        } else {
            target.attributes.push((key, value));
        }
    }
}

pub(crate) fn block(attr: Attr, block: Block) -> Block {
    if attr.is_empty() {
        return block;
    }
    let mut block = block;
    match &mut block {
        Block::CodeBlock(b) => {
            let (old, _) = &mut **b;
            let mut attr = attr;
            merge(&mut attr, std::mem::take(old));
            *old = attr;
        }
        Block::Header(b) => {
            let (_, old, _) = &mut **b;
            let mut attr = attr;
            merge(&mut attr, std::mem::take(old));
            *old = attr;
        }
        Block::Div(b) => {
            let (old, _) = &mut **b;
            let mut attr = attr;
            merge(&mut attr, std::mem::take(old));
            *old = attr;
        }
        Block::Figure(b) => {
            let (old, _, _) = &mut **b;
            let mut attr = attr;
            merge(&mut attr, std::mem::take(old));
            *old = attr;
        }
        Block::Table(table) => {
            merge(&mut table.attr, attr);
        }
        _ => {
            let mut attr = attr;
            let position = attr
                .attributes
                .iter()
                .position(|(key, _)| key == "data-pos")
                .unwrap_or(attr.attributes.len());
            attr.attributes.insert_at(
                position,
                (
                    weavon_core::shared::text_from("wrapper"),
                    weavon_core::shared::text_from("1"),
                ),
            );
            block = Block::div(attr, vec![block]);
        }
    }
    block
}

pub(crate) fn inline(attr: Attr, mut inline: Inline) -> Inline {
    if attr.is_empty() {
        return inline;
    }
    match &mut inline {
        Inline::Code(b) => {
            let (old, _) = &mut **b;
            merge(old, attr);
            inline
        }
        Inline::Image(b) | Inline::Link(b) => {
            let (old, _, _) = &mut **b;
            merge(old, attr);
            inline
        }
        Inline::Span(b) => {
            let (old, _) = &mut **b;
            merge(old, attr);
            inline
        }
        _ => {
            let mut attr = attr;
            let position = attr
                .attributes
                .iter()
                .position(|(key, _)| key == "data-pos")
                .unwrap_or(attr.attributes.len());
            attr.attributes.insert_at(
                position,
                (
                    weavon_core::shared::text_from("wrapper"),
                    weavon_core::shared::text_from("1"),
                ),
            );
            Inline::span(attr, vec![inline])
        }
    }
}

pub(crate) fn parse(mut text: &str) -> Option<(Attr, &str)> {
    text = text.strip_prefix('{')?;
    let mut attr = Attr::default();
    loop {
        text = text.trim_start();
        if let Some(rest) = text.strip_prefix('}') {
            return Some((attr, rest));
        }
        if let Some(comment) = text.strip_prefix('%') {
            let end = comment.find(['%', '}'])?;
            text = if comment.as_bytes().get(end).copied().unwrap_or(0) == b'%' {
                weavon_core::shared::str_from(comment, end + 1)
            } else {
                weavon_core::shared::str_from(comment, end)
            };
            continue;
        }
        let first = text.as_bytes().first().copied()?;
        if matches!(first, b'#' | b'.') {
            let body = weavon_core::shared::str_from(text, 1);
            let end = body
                .find(|c: char| c.is_whitespace() || matches!(c, '}' | '{' | '=' | '"'))
                .unwrap_or(body.len());
            if end == 0 {
                return None;
            }
            if first == b'#' {
                attr.id = weavon_core::shared::text_from(body.get(..end).unwrap_or_default());
            } else {
                attr.classes.push(weavon_core::shared::text_from(
                    body.get(..end).unwrap_or_default(),
                ));
            }
            text = body.get(end..).unwrap_or_default();
            continue;
        }
        let end = text.find(|c: char| c.is_whitespace() || matches!(c, '=' | '}' | '{'))?;
        let key = weavon_core::shared::str_to(text, end);
        if key.is_empty()
            || !key
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | ':'))
        {
            return None;
        }
        let body = weavon_core::shared::str_from(text, end).strip_prefix('=')?;
        let value;
        if let Some(body) = body.strip_prefix('"') {
            let mut chars = body.char_indices();
            let mut result = String::new();
            loop {
                let (offset, c) = chars.next()?;
                if c == '"' {
                    text = body.get(offset + 1..).unwrap_or_default();
                    break;
                }
                if c == '\\'
                    && let Some((_, next)) = chars.next()
                {
                    result.push(next);
                } else {
                    result.push(c);
                }
            }
            value = result;
        } else {
            let end = body
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':')))
                .unwrap_or(body.len());
            if end == 0 {
                return None;
            }
            value = body.get(..end).unwrap_or_default().into();
            text = body.get(end..).unwrap_or_default();
        }
        attr.attributes.push((
            weavon_core::shared::text_from(key),
            weavon_core::shared::text_owned(value),
        ));
    }
}
