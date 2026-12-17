use std::fmt::{Debug, Formatter, Result};

use crate::render::Attr;
use crate::style::{Font, StyleReq};
use crate::{Doc, Node, items, steps};

enum Out<'a> {
    Doc(&'a Doc),
    Value(&'a dyn Debug),
    Text(&'static str),
    Open(&'static str),
    Close(&'static str),
    PlainSpace,
    Start,
    End { last: bool },
}

/// Gives the text that `#[derive(Debug)]` gives for the flat list of items
/// of a concatenation, `Doc(Concat([Doc(..), ..]))`, in both the plain and
/// the alternate form, without recursion. Each number and string gets the
/// flags of the caller, such as the sign, the width and hexadecimal.
impl Debug for Doc {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result {
        let alternate = f.alternate();
        let mut depth = 0usize;
        let mut work = vec![Out::Doc(self)];
        while let Some(out) = work.pop() {
            steps::count(1);
            match out {
                Out::Doc(doc) => work.extend(group("Doc(", ")", vec![node(doc)]).into_iter().rev()),
                Out::Value(value) => value.fmt(f)?,
                Out::Text(text) => f.write_str(text)?,
                Out::Open(name) => {
                    f.write_str(name)?;
                    depth += 1;
                    if alternate {
                        f.write_str("\n")?;
                    }
                }
                Out::Close(bracket) => {
                    depth -= 1;
                    if alternate {
                        f.write_str(&"    ".repeat(depth))?;
                    }
                    f.write_str(bracket)?;
                }
                Out::PlainSpace => {
                    if !alternate {
                        f.write_str(" ")?;
                    }
                }
                Out::Start => {
                    if alternate {
                        f.write_str(&"    ".repeat(depth))?;
                    }
                }
                Out::End { last } => {
                    if alternate {
                        f.write_str(",\n")?;
                    } else if !last {
                        f.write_str(", ")?;
                    }
                }
            }
        }
        Ok(())
    }
}

fn node(doc: &Doc) -> Vec<Out<'_>> {
    let inner = |doc| vec![Out::Doc(doc)];
    match &doc.0 {
        Node::Empty => vec![Out::Text("Empty")],
        Node::BreakingSpace => vec![Out::Text("BreakingSpace")],
        Node::CarriageReturn => vec![Out::Text("CarriageReturn")],
        Node::NewLine => vec![Out::Text("NewLine")],
        Node::Text(width, text) => group("Text(", ")", vec![value(width), value(text)]),
        Node::VFill(width, text) => group("VFill(", ")", vec![value(width), value(text)]),
        Node::AfterBreak(text) => group("AfterBreak(", ")", vec![value(text)]),
        Node::BlankLines(count) => group("BlankLines(", ")", vec![value(count)]),
        Node::Block(width, lines) => {
            let lines = lines.iter().map(|line| {
                record(
                    "BlockLine {",
                    vec![
                        ("spaces: ", value(&line.spaces)),
                        ("line: ", list(line.line.iter().map(attr))),
                    ],
                )
            });
            group("Block(", ")", vec![value(width), list(lines)])
        }
        Node::Concat(..) => group(
            "Concat(",
            ")",
            vec![list(items(doc).into_iter().map(inner))],
        ),
        Node::Prefixed(prefix, doc) => group("Prefixed(", ")", vec![value(prefix), inner(doc)]),
        Node::BeforeNonBlank(_, doc) => group("BeforeNonBlank(", ")", vec![inner(doc)]),
        Node::Flush(_, doc) => group("Flush(", ")", vec![inner(doc)]),
        Node::Styled(style, doc) => group("Styled(", ")", vec![self::style(style), inner(doc)]),
        Node::Linked(target, doc) => group("Linked(", ")", vec![value(target), inner(doc)]),
    }
}

fn value(value: &dyn Debug) -> Vec<Out<'_>> {
    vec![Out::Value(value)]
}

fn group<'a>(open: &'static str, close: &'static str, fields: Vec<Vec<Out<'a>>>) -> Vec<Out<'a>> {
    if fields.is_empty() {
        return vec![Out::Text(open), Out::Text(close)];
    }
    let count = fields.len();
    let mut out = vec![Out::Open(open)];
    for (index, field) in fields.into_iter().enumerate() {
        out.push(Out::Start);
        out.extend(field);
        out.push(Out::End {
            last: index + 1 == count,
        });
    }
    out.push(Out::Close(close));
    out
}

fn list<'a>(items: impl Iterator<Item = Vec<Out<'a>>>) -> Vec<Out<'a>> {
    group("[", "]", items.collect())
}

fn record<'a>(name: &'static str, fields: Vec<(&'static str, Vec<Out<'a>>)>) -> Vec<Out<'a>> {
    let fields = fields
        .into_iter()
        .map(|(label, field)| std::iter::once(Out::Text(label)).chain(field).collect())
        .collect();
    let mut out = group(name, "}", fields);
    out.insert(1, Out::PlainSpace);
    out.insert(out.len() - 1, Out::PlainSpace);
    out
}

fn option<T: Debug>(option: &Option<T>) -> Vec<Out<'_>> {
    match option {
        Some(inner) => group("Some(", ")", vec![value(inner)]),
        None => value(option),
    }
}

fn style(style: &StyleReq) -> Vec<Out<'_>> {
    match style {
        StyleReq::Foreground(color) => group("Foreground(", ")", vec![value(color)]),
        StyleReq::Background(color) => group("Background(", ")", vec![value(color)]),
        other => value(other),
    }
}

fn attr(attr: &Attr) -> Vec<Out<'_>> {
    record(
        "Attr {",
        vec![
            ("link: ", option(&attr.link)),
            ("font: ", font(&attr.font)),
            ("text: ", value(&attr.text)),
        ],
    )
}

fn font(font: &Font) -> Vec<Out<'_>> {
    record(
        "Font {",
        vec![
            ("bold: ", value(&font.bold)),
            ("italic: ", value(&font.italic)),
            ("underline: ", value(&font.underline)),
            ("strikeout: ", value(&font.strikeout)),
            ("foreground: ", option(&font.foreground)),
            ("background: ", option(&font.background)),
        ],
    )
}
