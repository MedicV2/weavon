use crate::CrateResult as Result;
use weavon_ast::{Attr, Inline, MathType, QuoteType};
use weavon_core::WrapOption;

use super::{Dialect, Piece, Renderer, Task, anchor, push_decorate, push_emit};
use crate::inline::url_start;

impl Renderer<'_> {
    pub(super) fn inline<'a>(
        &self,
        inline: &'a Inline,
        depth: usize,
        tasks: &mut Vec<Task<'a>>,
    ) -> Result<()> {
        let x = self.dialect == Dialect::XWiki;
        let (open, items, close) = match inline {
            Inline::Emph(items) => ("//", items, "//"),
            Inline::Strong(items) => ("**", items, "**"),
            Inline::Underline(items) => ("__", items, "__"),
            Inline::Strikeout(items) => {
                let mark = if x { "--" } else { "~~" };
                (mark, items, mark)
            }
            Inline::Superscript(items) => {
                if x {
                    ("^^", items, "^^")
                } else {
                    ("^{", items, "}")
                }
            }
            Inline::Subscript(items) => {
                if x {
                    (",,", items, ",,")
                } else {
                    ("_{", items, "}")
                }
            }
            Inline::SmallCaps(items) => ("", items, ""),
            Inline::Cite(b) => {
                let (_, items) = &**b;
                ("", items, "")
            }
            Inline::Quoted(QuoteType::SingleQuote, items) => ("‘", items, "’"),
            Inline::Quoted(QuoteType::DoubleQuote, items) => ("“", items, "”"),
            Inline::Span(b) => {
                let (attr, items) = &**b;
                push_decorate(
                    tasks,
                    if x { anchor(attr) } else { String::new() },
                    String::new(),
                    0,
                );
                tasks.push(Task::Inlines(items, depth + 1));
                return Ok(());
            }
            Inline::Link(b) => {
                let (_, items, target) = &**b;
                let url = &target.url;
                if x {
                    if matches!(items.as_slice(), [Inline::Str(text)] if text == url)
                        && url_start(url)
                    {
                        self.depth(depth + 1)?;
                        push_emit(tasks, Piece::text(url.as_str()));
                    } else {
                        tasks.push(Task::Link(url));
                        tasks.push(Task::Inlines(items, depth + 1));
                    }
                } else {
                    self.depth(depth + 1)?;
                    if let [Inline::Str(label)] = items.as_slice() {
                        let out = if url.starts_with("mailto:") {
                            weavon_data::concat3("<", label, ">")
                        } else if label == url {
                            label.to_string()
                        } else if self.table_depth > 0 {
                            weavon_data::concat3("[[", url.strip_prefix('/').unwrap_or(url), "]]")
                        } else {
                            weavon_data::concat5(
                                "[[",
                                url.strip_prefix('/').unwrap_or(url),
                                "|",
                                label,
                                "]]",
                            )
                        };
                        push_emit(tasks, Piece::text(out));
                    } else {
                        tasks.push(Task::ZimLink(items, url));
                        tasks.push(Task::Inlines(items, depth + 1));
                    }
                }
                return Ok(());
            }
            Inline::Image(b) => {
                let (attr, items, target) = &**b;
                tasks.push(Task::Image(attr, &target.url, &target.title));
                tasks.push(Task::Inlines(items, depth + 1));
                return Ok(());
            }
            Inline::Note(blocks) => {
                let (open, close) = if x {
                    ("{{footnote}}", "{{/footnote}}")
                } else {
                    (" **{Note:** ", "**}**")
                };
                push_decorate(tasks, open.into(), close.into(), 0);
                tasks.push(Task::Blocks(blocks, depth + 1));
                return Ok(());
            }
            _ => {
                let text = match inline {
                    Inline::Str(value) => self.escape(value)?,
                    Inline::Space => " ".into(),
                    Inline::SoftBreak => {
                        if !x && self.options.wrap_text == WrapOption::WrapPreserve {
                            "\n".into()
                        } else {
                            " ".into()
                        }
                    }
                    Inline::LineBreak => {
                        if x {
                            "\\\\".into()
                        } else {
                            "\n".into()
                        }
                    }
                    Inline::Code(b) => {
                        let (attr, text) = &**b;
                        if x {
                            let lang = attr
                                .classes
                                .iter()
                                .find(|class| crate::writer::is_highlight_language(class));
                            let language = lang.map_or_else(String::new, |lang| {
                                weavon_data::concat3(" language=\"", lang, "\"")
                            });
                            weavon_data::concat5("{{code", &language, "}}", text, "{{/code}}")
                        } else {
                            weavon_data::concat3("''", text, "''")
                        }
                    }
                    Inline::Math(kind, text) => {
                        let text = text.replace('\n', " ");
                        if x {
                            weavon_data::concat3("{{formula}}", &text, "{{/formula}}")
                        } else {
                            let mark = if *kind == MathType::DisplayMath {
                                "$$"
                            } else {
                                "$"
                            };
                            weavon_data::concat3(mark, &text, mark)
                        }
                    }
                    Inline::RawInline(b) if b.0.as_str() == if x { "xwiki" } else { "zimwiki" } => {
                        b.1.to_string()
                    }
                    _ => String::new(),
                };
                push_emit(tasks, Piece::text(text));
                return Ok(());
            }
        };
        push_decorate(tasks, open.into(), close.into(), 0);
        tasks.push(Task::Inlines(items, depth + 1));
        Ok(())
    }

    fn escape(&self, value: &str) -> Result<String> {
        let x = self.dialect == Dialect::XWiki;
        self.output_size(value.len())?;
        let mut escaped = String::new();
        let mut start = 0;
        let mut len = value.len();
        for (at, &byte) in value.as_bytes().iter().enumerate() {
            if at < start {
                continue;
            }
            if x && byte == b'~' {
                len = len.saturating_add(1);
                self.output_size(len)?;
                escaped.push_str(weavon_core::shared::str_range(value, start, at));
                escaped.push_str("~~");
                start = at + 1;
            } else if (if x {
                matches!(byte, b'*' | b'-' | b'/' | b',' | b'^')
            } else {
                matches!(byte, b'*' | b'/' | b'_' | b'~')
            }) && value.as_bytes().get(at + 1) == Some(&byte)
            {
                len = len.saturating_add(if x { 2 } else { 4 });
                self.output_size(len)?;
                escaped.push_str(weavon_core::shared::str_range(value, start, at));
                let ch = char::from(byte);
                if x {
                    escaped.extend(['~', ch, '~', ch]);
                } else {
                    escaped.extend(['\'', '\'', ch, ch, '\'', '\'']);
                }
                start = at + 2;
            }
        }
        escaped.push_str(weavon_core::shared::str_from(value, start));
        Ok(escaped)
    }

    pub(super) fn quote(&self, body: Piece) -> Result<Piece> {
        let x = self.dialect == Dialect::XWiki;
        // A ZimWiki quote prefixes the lines of its body as Haskell `lines`
        // splits them: no line for an empty body or after a final newline.
        let content = if x {
            body.text.as_str()
        } else if body.text.is_empty() {
            return Ok(Piece::block("", 2));
        } else {
            body.text.strip_suffix('\n').unwrap_or(&body.text)
        };
        let lines = content.bytes().filter(|&b| b == b'\n').count() + 1;
        let prefix = if x { ">" } else { "> " };
        let final_marker = x && body.after > 1 && !body.text.ends_with('\n');
        let len = body
            .text
            .len()
            .saturating_add(lines.saturating_mul(prefix.len()))
            .saturating_add(2 * usize::from(final_marker));
        self.output_size(len)?;
        let mut text = String::with_capacity(len);
        for (i, line) in content.split('\n').enumerate() {
            if i > 0 {
                text.push('\n');
            }
            text.push_str(prefix);
            text.push_str(line);
        }
        if final_marker {
            text.push_str("\n>");
        }
        Ok(Piece::block(text, if x { 1 } else { 2 }))
    }

    pub(super) fn image(&self, attr: &Attr, label: String, target: &str, title: &str) -> String {
        if self.dialect == Dialect::XWiki {
            let mut options = Vec::new();
            if !label.is_empty() {
                options.push(weavon_data::concat3("alt=\"", &label, "\""));
            }
            if !title.is_empty() {
                options.push(weavon_data::concat3("title=\"", title, "\""));
            }
            let options = if options.is_empty() {
                String::new()
            } else {
                weavon_data::concat2("||", &(options.join(" ")))
            };
            weavon_data::concat4("[[image:", target, &options, "]]")
        } else {
            let width = dimensions(attr.get("width"), self.options.dpi);
            let height = dimensions(attr.get("height"), self.options.dpi);
            let size = match (width, height) {
                (None, None) => String::new(),
                (Some(width), None) => weavon_data::prefix_u64("?", width),
                (width, Some(height)) => weavon_data::concat4(
                    "?",
                    &weavon_data::u64_str(width.unwrap_or(0)),
                    "x",
                    &weavon_data::u64_str(height),
                ),
            };
            let label = if title.is_empty() { &label } else { title };
            if label.is_empty() {
                weavon_data::concat4("{{", target, &size, "}}")
            } else {
                weavon_data::concat_slices(&["{{", target, &size, "|", label, "}}"])
            }
        }
    }
}

fn dimensions(value: Option<&str>, dpi: i64) -> Option<u64> {
    let value = value?;
    let end = value
        .find(|c: char| !matches!(c, '0'..='9' | '.'))
        .unwrap_or(value.len());
    let size = weavon_core::shared::str_to(value, end)
        .parse::<f64>()
        .ok()?;
    let factor = weavon_ast::match_name! { weavon_core::shared::str_from(value, end),
        "" | "px" => 1.0,
        "in" => dpi as f64,
        "cm" => dpi as f64 / 2.54,
        "mm" => dpi as f64 / 25.4,
        "pt" => dpi as f64 / 72.0,
        _ => return None,
    };
    Some((size * factor) as u64)
}
