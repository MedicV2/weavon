use weavon_ast::{Attr, Format, Inline, MathType};
use weavon_core::shared::IntoText as _;

use super::index::Index;
use super::{Token, TokenItem, entities, token};
use crate::reader::{Parser, blocks};

impl Parser<'_> {
    pub(super) fn backslash(&self, text: &str, index: &Index, pos: usize) -> Token {
        let tail = text.get(pos..)?;
        if let Some(rest) = tail.strip_prefix("\\\\") {
            let trimmed = rest.trim_start_matches([' ', '\t']);
            if trimmed.starts_with('\n') || trimmed.is_empty() {
                return token(
                    (text.len() - trimmed.len() + 1).min(text.len()),
                    Inline::LineBreak,
                );
            }
        }
        if let Some((end, body, kind)) = latex_math(text, index, pos) {
            return token(
                end,
                Inline::Math(kind, weavon_core::shared::text_from(body)),
            );
        }
        let command = tail.strip_prefix('\\')?;
        let name_len = command.bytes().take_while(u8::is_ascii_alphabetic).count();
        let (name, command) = command.split_at_checked(name_len)?;
        if name.is_empty() {
            return None;
        }
        let end = text.len() - command.len();
        if matches!(name, "begin" | "end") && self.setting("tex", "t") != "verbatim" {
            return self.math_environment(text, index, pos);
        }
        let digits = command.bytes().take_while(u8::is_ascii_digit).count();
        let digit_boundary = digits > 0 && !command.get(digits..)?.starts_with(char::is_alphabetic);
        let exact = (1..=4)
            .contains(&digits)
            .then(|| entities::get(text.get(pos + 1..end + digits)?))
            .flatten()
            .map(|value| (end + digits, value));
        let fallback = || entities::get(name).map(|value| (end, value));
        if let Some((end, entity)) = exact.or_else(|| (!digit_boundary).then(fallback).flatten()) {
            let close = end + usize::from(text.get(end..)?.starts_with("{}")) * 2;
            let content = if self.setting("e", "t") == "nil" {
                text.get(pos..close)?
            } else {
                entity
            };
            return token(close, Inline::Str(weavon_core::shared::text_from(content)));
        }
        let arg = command.starts_with('{').then(|| index.group(end)).flatten();
        let close = arg.map_or(end, |end| end + 1) + if digit_boundary { digits } else { 0 };
        let raw = text.get(pos..close)?;
        if self.setting("tex", "t") == "nil" {
            return Some((close, TokenItem::Skip));
        }
        if self.setting("tex", "t") == "verbatim" {
            return token(close, Inline::Str(weavon_core::shared::text_from(raw)));
        }
        let argument = arg.and_then(|last| text.get(end + 1..last));
        if entities::latex_function(name) {
            let mut atoms = vec![Inline::Str(weavon_core::shared::text_from(name))];
            let suffix = latex_argument(&mut atoms, "\u{2006}", argument, digit_boundary);
            return Some((
                if digit_boundary { end } else { close },
                TokenItem::Latex(atoms, suffix),
            ));
        }
        if let Some(value) = entities::latex_relation(name) {
            if digit_boundary || argument.is_some() {
                let mut atoms = vec![
                    Inline::Str(weavon_core::shared::text_from("\u{2004}")),
                    Inline::Str(weavon_core::shared::text_from(value)),
                ];
                let suffix = latex_argument(&mut atoms, "\u{2004}", argument, digit_boundary);
                return Some((
                    if digit_boundary { end } else { close },
                    TokenItem::Latex(atoms, suffix),
                ));
            }
            return token(close, Inline::Str(weavon_core::shared::text_from(value)));
        }
        if digit_boundary {
            if name == "therefore" {
                return Some((
                    end,
                    TokenItem::Latex(
                        vec![
                            Inline::Str(weavon_core::shared::text_from("∴")),
                            Inline::Str(weavon_core::shared::text_from("\u{2006}")),
                        ],
                        "",
                    ),
                ));
            }
            if let Some((value, emphatic)) = entities::latex_digit_entity(name) {
                let value = Inline::Str(weavon_core::shared::text_from(value));
                let item = if emphatic {
                    Inline::Emph(vec![value])
                } else {
                    value
                };
                return Some((end, TokenItem::Latex(vec![item], "")));
            }
            if weavon_ast::is_name!(name, "dots" | "ldots" | "cdots")
                && let Some(value) = entities::get(name)
            {
                return token(end, Inline::Str(weavon_core::shared::text_from(value)));
            }
            let number = Inline::Str(command.get(..digits)?.into_text());
            let item = weavon_ast::match_name! { name,
                "textbf" => Inline::Strong(vec![number]),
                "textit" => Inline::Emph(vec![number]),
                "texttt" => Inline::code(
                    Attr::default(),
                    weavon_core::shared::text_from(weavon_core::shared::str_to(command, digits)),
                ),
                "textrm" => number,
                _ => Inline::raw_inline(Format::new("latex"), weavon_core::shared::text_from(raw)),
            };
            return token(close, item);
        }
        let literal = arg
            .map(|last| weavon_core::shared::str_range(text, end + 1, last))
            .filter(|body| !body.contains(['\\', '{', '}']));
        let item = match (name, literal) {
            ("textbf", Some(body)) => {
                Inline::Strong(vec![Inline::Str(weavon_core::shared::text_from(body))])
            }
            ("textit", Some(body)) => {
                Inline::Emph(vec![Inline::Str(weavon_core::shared::text_from(body))])
            }
            ("texttt", Some(body)) => {
                Inline::code(Attr::default(), weavon_core::shared::text_from(body))
            }
            ("LaTeX" | "TeX", Some("")) => Inline::raw_inline(
                Format::new("latex"),
                weavon_core::shared::text_from(weavon_core::shared::str_range(text, pos, end)),
            ),
            _ => Inline::raw_inline(Format::new("latex"), weavon_core::shared::text_from(raw)),
        };
        token(close, item)
    }
}

impl Parser<'_> {
    /// Reads a LaTeX math environment `\\begin{NAME}...\\end{NAME}` as raw LaTeX.
    /// Other environment commands are plain text.
    fn math_environment(&self, text: &str, index: &Index, pos: usize) -> Token {
        let name = weavon_core::shared::str_from(text, pos)
            .strip_prefix("\\begin{")
            .and_then(blocks::latex_name)
            .filter(|name| blocks::math_environment(name))?;
        let end = index.environment_end(name, pos)?;
        if self.setting("tex", "t") == "nil" {
            return Some((end, TokenItem::Skip));
        }
        token(
            end,
            Inline::raw_inline(
                Format::new("latex"),
                weavon_core::shared::text_from(weavon_core::shared::str_range(text, pos, end)),
            ),
        )
    }
}

fn latex_argument(
    atoms: &mut Vec<Inline>,
    space: &'static str,
    argument: Option<&str>,
    digit_boundary: bool,
) -> &'static str {
    if digit_boundary {
        atoms.push(Inline::Str(weavon_core::shared::text_from(space)));
        ""
    } else if let Some(argument) = argument.filter(|argument| !argument.is_empty()) {
        atoms.push(Inline::Str(weavon_core::shared::text_from(space)));
        atoms.push(Inline::Str(weavon_core::shared::text_from(argument)));
        ""
    } else {
        space
    }
}

pub(super) fn latex_math<'a>(
    text: &'a str,
    index: &Index,
    pos: usize,
) -> Option<(usize, &'a str, MathType)> {
    let (close, kind) = match text.get(pos..pos + 2)? {
        "\\(" => ("\\)", MathType::InlineMath),
        "\\[" => ("\\]", MathType::DisplayMath),
        _ => return None,
    };
    let end = index.find(pos + 2, close)?;
    Some((
        end + 2,
        weavon_core::shared::str_range(text, pos + 2, end),
        kind,
    ))
}
