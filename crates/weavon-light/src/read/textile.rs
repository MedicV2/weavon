use crate::CrateResult as Result;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Block, Format as RawFormat, Inline};
use weavon_core::shared::IntoText as _;

use super::{
    State, block_html, collect_delimited, expand_tabs, joined, paragraph_end, split_textile_html,
    textile_block,
};
use crate::Format;

impl State<'_> {
    pub(super) fn textile_line(
        &mut self,
        lines: &[&str],
        mut i: usize,
        trim: &str,
        depth: usize,
        out: &mut Vec<Block>,
        last_pre_close: &mut Option<Option<usize>>,
    ) -> Result<Option<usize>> {
        let format = self.inline.format;
        let line = lines[i];
        if format == Format::Textile {
            if let Some((name, attr, extended, body)) = textile_block(line) {
                i += 1;
                if name == "table" {
                    return Ok(Some(i));
                }
                let start = i;
                while i < lines.len()
                    && (extended || !lines[i].trim().is_empty())
                    && (!extended || textile_block(lines[i]).is_none())
                {
                    i += 1;
                }
                if name == "###" {
                    return Ok(Some(i));
                }
                let text = joined(body, lines.get(start..i).unwrap_or_default());
                let text = text.trim_end_matches('\n');
                let block = weavon_ast::match_name! { name,
                    "bc" | "pre" => Block::code_block(
                        Attr::default(),
                        weavon_core::shared::text_owned(expand_tabs(
                            text,
                            self.inline.options.tab_stop,
                        )),
                    ),
                    "bq" => {
                        Block::BlockQuote(vec![Block::Para(self.inline.parse(text, depth + 1)?)])
                    },
                    _ => {
                        let para = Block::Para(self.inline.parse(text, depth)?);
                        if attr.is_empty() {
                            para
                        } else {
                            Block::div(attr, vec![para])
                        }
                    }
                };
                out.push(block);
                return Ok(Some(i));
            }
            if let Some(body) = line.strip_prefix("<pre>") {
                let last = last_pre_close
                    .get_or_insert_with(|| lines.iter().rposition(|line| line.contains("</pre>")));
                if last.is_some_and(|last| last >= i) {
                    let (text, end) = collect_delimited(lines, i, body, "</pre>");
                    out.push(Block::code_block(
                        Attr::default(),
                        expand_tabs(text.trim_matches('\n'), self.inline.options.tab_stop)
                            .into_text(),
                    ));
                    i = end.unwrap_or(lines.len());
                } else {
                    out.push(Block::raw_block(
                        RawFormat::new("html"),
                        weavon_core::shared::text_from("<pre>"),
                    ));
                    i += 1;
                    if !body.trim().is_empty() {
                        let start = i;
                        i = paragraph_end(format, lines, i);
                        let text = joined(body.trim(), lines.get(start..i).unwrap_or_default());
                        split_textile_html(self.inline.parse(&text, depth)?, out);
                    }
                }
                return Ok(Some(i));
            }
            if let Some(body) = line.strip_prefix("<notextile>") {
                let (text, end) = collect_delimited(lines, i, body, "</notextile>");
                out.push(Block::Para(vec![Inline::Str(
                    weavon_core::shared::text_owned(text),
                )]));
                i = end.unwrap_or(lines.len());
                return Ok(Some(i));
            }
            if block_html(trim)
                && let Some(end) = line.find('>')
            {
                out.push(Block::raw_block(
                    RawFormat::new("html"),
                    weavon_core::shared::text_from(line.at(..=end)),
                ));
                if !weavon_core::shared::str_from(line, end + 1)
                    .trim()
                    .is_empty()
                {
                    split_textile_html(
                        self.inline
                            .parse(weavon_core::shared::str_from(line, end + 1), depth)?,
                        out,
                    );
                }
                i += 1;
                return Ok(Some(i));
            }
        }
        Ok(None)
    }
}
