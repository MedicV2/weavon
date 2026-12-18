use crate::CrateResult as Result;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::{Attr, Block, Caption, Format, Inline, MetaValue};

use super::{Boundaries, comment, fixed, heading, lookup_pos};
use crate::reader::Parser;
use crate::reader::directives::{Affiliated, attributes, block_parameters, directive, words};
use crate::reader::lists::marker;
use crate::reader::tables::grid_table_len;
use crate::shared::code_line;

impl Parser<'_> {
    pub(in crate::reader) fn caption(
        &mut self,
        affiliated: &Affiliated<'_>,
        depth: usize,
    ) -> Result<Caption> {
        let text = self.inlines(&affiliated.caption, depth + 1)?;
        Ok(Caption {
            short: None,
            long: if text.is_empty() {
                vec![]
            } else {
                vec![Block::Plain(text)]
            },
        })
    }

    pub(super) fn figure(
        &mut self,
        mut inlines: Vec<Inline>,
        affiliated: &Affiliated<'_>,
        depth: usize,
    ) -> Result<Block> {
        if !affiliated.caption.is_empty() {
            return Ok(Block::figure(
                affiliated.attr(),
                self.caption(affiliated, depth)?,
                vec![Block::Plain(inlines)],
            ));
        }
        if let Some(Inline::Image(b)) = inlines.first_mut() {
            let (attr, _, target) = &mut **b;
            *attr = affiliated.attr();
            if !affiliated.id.is_empty() {
                target.title = weavon_core::shared::text_from(affiliated.id);
            }
        }
        Ok(Block::Para(inlines))
    }

    /// Pandoc removes the smallest indentation of the body lines.
    pub(super) fn body_blocks(&mut self, lines: &[&str], depth: usize) -> Result<Vec<Block>> {
        let indent = common_indent(lines);
        let body: Vec<&str> = lines
            .iter()
            .map(|line| {
                let leading = line.len() - line.trim_start_matches([' ', '\t']).len();
                weavon_core::shared::str_from(line, leading.min(indent))
            })
            .collect();
        self.blocks(&body, depth)
    }

    pub(super) fn greater(
        &mut self,
        name: &str,
        args: &str,
        lines: &[&str],
        affiliated: &Affiliated<'_>,
        depth: usize,
    ) -> Result<Vec<Block>> {
        let kind = name.to_ascii_lowercase();
        let block = match kind.as_str() {
            "comment" => return Ok(vec![]),
            "quote" => Block::BlockQuote(self.body_blocks(lines, depth + 1)?),
            "export" | "html" | "latex" | "ascii" => {
                let format = if kind == "export" {
                    args.split_whitespace()
                        .next()
                        .unwrap_or_default()
                        .to_ascii_lowercase()
                } else {
                    kind
                };
                Block::raw_block(
                    Format::new(format),
                    weavon_core::shared::text_owned(block_text(lines, false, false)),
                )
            }
            "src" | "example" => {
                let (mut attr, preserve) =
                    code_attributes(&kind, args, affiliated).unwrap_or_default();
                if matches!(attr.get("exports"), Some("none" | "results")) {
                    return Ok(vec![]);
                }
                if attr.id.is_empty() {
                    attr.id = weavon_core::shared::text_from(affiliated.id);
                }
                let code = Block::code_block(
                    attr,
                    weavon_core::shared::text_owned(block_text(lines, preserve, true)),
                );
                if affiliated.caption.is_empty() {
                    code
                } else {
                    let title = Block::div(
                        Attr::new("", vec![weavon_core::shared::text_from("caption")], vec![]),
                        self.caption(affiliated, depth)?.long,
                    );
                    Block::div(
                        Attr::new(
                            "",
                            vec![weavon_core::shared::text_from("captioned-content")],
                            vec![],
                        ),
                        vec![title, code],
                    )
                }
            }
            "verse" => {
                let mut verse = Vec::new();
                let common = common_indent(lines);
                for line in lines {
                    let text = line.trim_start_matches([' ', '\t']);
                    let mut inlines = self.inlines(text, depth + 1)?;
                    let indent = (line.len() - text.len()).saturating_sub(common);
                    if indent > 0 && !inlines.is_empty() {
                        match inlines.first_mut() {
                            Some(Inline::Str(str)) => str.insert_str(0, &"\u{a0}".repeat(indent)),
                            _ => inlines.insert(
                                0,
                                Inline::Str(weavon_core::shared::text_owned(
                                    "\u{a0}".repeat(indent),
                                )),
                            ),
                        }
                    }
                    verse.push(inlines);
                }
                Block::LineBlock(verse)
            }
            "abstract" if name == "abstract" => {
                let body = self.body_blocks(lines, depth + 1)?;
                self.meta.insert("abstract", MetaValue::MetaBlocks(body));
                return Ok(vec![]);
            }
            _ => {
                let mut body = self.body_blocks(lines, depth + 1)?;
                let mut attr = affiliated.attr();
                if let Some(class) = attr.get("class") {
                    attr.classes = class.split_whitespace().map(Into::into).collect();
                    attr.attributes.retain(|(key, _)| key != "class");
                }
                if weavon_ast::is_name!(
                    kind.as_str(),
                    "note" | "tip" | "important" | "caution" | "warning"
                ) {
                    let title = weavon_data::concat2(
                        &(weavon_core::shared::str_to(&kind, 1).to_ascii_uppercase()),
                        weavon_core::shared::str_from(&kind, 1),
                    );
                    body.insert_at(
                        0,
                        Block::div(
                            Attr::new("", vec![weavon_core::shared::text_from("title")], vec![]),
                            vec![Block::Para(vec![Inline::Str(
                                weavon_core::shared::text_owned(title),
                            )])],
                        ),
                    );
                    attr.classes.push(weavon_core::shared::text_owned(kind));
                } else {
                    attr.classes.push(weavon_core::shared::text_from(name));
                    attr.attributes.extend(block_parameters(args));
                }
                Block::div(attr, body)
            }
        };
        Ok(vec![block])
    }
}

pub(super) fn raw_org(line: &str) -> Block {
    Block::raw_block(
        Format::new("org"),
        weavon_core::shared::text_from(line.trim_start()),
    )
}

/// Returns the lines of the results of a source block: the element after a
/// `#+RESULTS:` line, or an element whose affiliated keywords include one.
pub(super) fn result_range(
    lines: &[&str],
    boundaries: &Boundaries,
    index: usize,
    fancy: bool,
) -> Option<(usize, usize)> {
    let offset = lines
        .get(index..)
        .unwrap_or_default()
        .iter()
        .position(|line| !line.trim().is_empty())?;
    let mark = index + offset;
    if results_marker(lines.get(mark).copied().unwrap_or("")) {
        return Some((mark + 1, result_end(lines, boundaries, mark + 1, fancy)));
    }
    let keywords = affiliated_lines(lines.get(mark..).unwrap_or_default());
    lines
        .get(mark..mark + keywords)
        .unwrap_or_default()
        .iter()
        .any(|line| results_marker(line))
        .then(|| (mark, result_end(lines, boundaries, mark, fancy)))
}

fn results_marker(line: &str) -> bool {
    !line.starts_with([' ', '\t'])
        && directive(line)
            .is_some_and(|(key, value)| key.eq_ignore_ascii_case("results") && value.is_empty())
}

pub(in crate::reader) fn silent_greater_block(
    name: &str,
    args: &str,
    affiliated: &Affiliated<'_>,
) -> bool {
    if name.eq_ignore_ascii_case("comment") || name == "abstract" {
        return true;
    }
    if name.eq_ignore_ascii_case("src") || name.eq_ignore_ascii_case("example") {
        let kind = name.to_ascii_lowercase();
        let (attr, _) = code_attributes(&kind, args, affiliated).unwrap_or_default();
        return matches!(attr.get("exports"), Some("none" | "results"));
    }
    false
}

fn affiliated_lines(lines: &[&str]) -> usize {
    let mut affiliated = Affiliated::default();
    lines
        .iter()
        .take_while(|line| affiliated.read(line))
        .count()
}

/// Returns the end of the element that starts at `start`. Affiliated keywords
/// before an element that does not take them are each an element of their own.
fn result_end(lines: &[&str], boundaries: &Boundaries, start: usize, fancy: bool) -> usize {
    let keywords = affiliated_lines(lines.get(start..).unwrap_or_default());
    let element = start + keywords;
    let first = lines.get(element).copied().unwrap_or_default();
    if let Some(count) = grid_table_len(lines.get(element..).unwrap_or_default()) {
        element + count
    } else if first.trim_start().starts_with('|') {
        element
            + lines
                .get(element..)
                .unwrap_or_default()
                .iter()
                .take_while(|line| line.trim_start().starts_with('|'))
                .count()
    } else if let Some(end) = lookup_pos(&boundaries.ends, element) {
        end + 1
    } else if keywords > 0 {
        start + 1
    } else if fixed(first).is_some() {
        element
            + lines
                .get(element..)
                .unwrap_or_default()
                .iter()
                .take_while(|line| fixed(line).is_some())
                .count()
    } else {
        element
            + lines
                .get(element..)
                .unwrap_or_default()
                .iter()
                .take_while(|line| {
                    !line.trim().is_empty()
                        && !comment(line)
                        && directive(line).is_none()
                        && heading(line).is_none()
                        && marker(line, fancy).is_none()
                })
                .count()
    }
}

fn common_indent(lines: &[&str]) -> usize {
    lines
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.len() - line.trim_start_matches([' ', '\t']).len())
        .min()
        .unwrap_or(0)
}

fn block_text(lines: &[&str], preserve: bool, unescape: bool) -> String {
    let indent = if preserve { 0 } else { common_indent(lines) };
    let mut text = String::new();
    for line in lines {
        let leading = line.len() - line.trim_start_matches([' ', '\t']).len();
        let line = weavon_core::shared::str_from(line, leading.min(indent));
        if unescape {
            text.push_str(&code_line(line, false));
        } else {
            text.push_str(line);
        }
        text.push('\n');
    }
    text
}

/// Adds the classes and attributes for the language of a source block.
pub(in crate::reader) fn language(lang: &str, attr: &mut Attr) {
    if let Some(lang) = lang.strip_prefix("jupyter-") {
        attr.classes.extend([
            weavon_core::shared::text_from(lang),
            weavon_core::shared::text_from("code"),
        ]);
        return;
    }
    let mapped = weavon_ast::match_name! { lang,
        "C" => "c",
        "R" => "r",
        "emacs-lisp" | "lisp" => "commonlisp",
        "js" => "javascript",
        "sh" => "bash",
        "sqlite" => "sql",
        _ => lang,
    };
    attr.classes.push(weavon_core::shared::text_from(mapped));
    if mapped != lang {
        attr.attributes.push((
            weavon_core::shared::text_from("org-language"),
            weavon_core::shared::text_from(lang),
        ));
    }
}

pub(super) fn code_attributes(
    kind: &str,
    args: &str,
    affiliated: &Affiliated<'_>,
) -> Option<(Attr, bool)> {
    let mut attr = Attr::default();
    let mut args = words(args).peekable();
    if kind == "src"
        && let Some(lang) = args.next()
    {
        if !lang
            .chars()
            .all(|c| c.is_alphanumeric() || "-_".contains(c))
        {
            return None;
        }
        language(lang, &mut attr);
    }
    let mut preserve = false;
    if args.next_if_eq(&"-i").is_some() {
        preserve = true;
    }
    if args.next_if_eq(&"-l").is_some() {
        args.next()?;
    }
    if let Some(flag) = args.next_if(|word| matches!(*word, "-n" | "+n")) {
        let start = args
            .next_if(|word| word.parse::<i64>().is_ok())
            .unwrap_or_default();
        if !start.is_empty() && args.peek().is_some() {
            return None;
        }
        attr.classes
            .push(weavon_core::shared::text_from("numberLines"));
        if flag == "+n" {
            attr.classes
                .push(weavon_core::shared::text_from("continuedSourceBlock"));
        }
        attr.attributes.push((
            weavon_core::shared::text_from("startFrom"),
            weavon_core::shared::text_from(start),
        ));
    }
    if args.peek().is_some_and(|word| !word.starts_with(':')) {
        return None;
    }
    for (key, value) in &affiliated.html {
        if key == "id" {
            attr.id.clone_from(value);
        } else {
            attr.attributes.push((key.clone(), value.clone()));
        }
    }
    if !affiliated.id.is_empty() {
        attr.id = weavon_core::shared::text_from(affiliated.id);
    }
    attr.attributes
        .extend(attributes(&args.collect::<Vec<_>>().join(" ")));
    Some((attr, preserve))
}
