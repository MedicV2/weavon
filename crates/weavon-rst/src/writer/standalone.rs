use std::cell::RefCell;
use weavon_ast::slicing::CellExt as _;

use crate::CrateResult as Result;
use weavon_ast::{Block, Inline, MetaValue, Pandoc};
use weavon_core::shared::meta_context::meta_to_context;
use weavon_layout::{Doc, Parts, blankline, cr, empty, literal};
use weavon_templates::Val;

use super::{
    Writer,
    blocks::{ends_with_blank, leads_with_blank},
};

impl Writer<'_> {
    pub(super) fn standalone(&mut self, doc: &Pandoc) -> Result<String> {
        let options = self.options;
        let max_depth = self.context.limits.max_nesting_depth.min(128);
        let shared = RefCell::new(&mut *self);
        let mut fields = meta_to_context(
            &doc.meta,
            &options.variables,
            max_depth,
            &mut |blocks| (shared.write_ref().blocks(blocks, 0)).map_err(Into::into),
            &mut |inlines| (shared.write_ref().inlines(inlines, 0)).map_err(Into::into),
        )?;
        if matches!(doc.meta.get("abstract"), Some(MetaValue::MetaBlocks(blocks))
            if matches!(blocks.last(), Some(Block::Para(_))))
            && !doc.blocks.first().is_some_and(leads_with_blank)
            && options.variables.get("abstract").is_none()
            && let Some(Val::Simple(abstract_doc)) = fields.get("abstract")
        {
            fields.insert(
                "abstract",
                Val::Simple(abstract_doc.clone() + literal("\n\n")),
            );
        }
        let title = adorn(fields.get("title"), '=');
        let subtitle = adorn(fields.get("subtitle"), '-');
        let titleblock = title.above(subtitle);
        if !titleblock.is_empty() {
            fields.insert("titleblock", Val::Simple(titleblock));
        }
        if options.table_of_contents {
            fields.insert("toc", Val::Bool(true));
        }
        if options.number_sections {
            fields.insert("number-sections", Val::Bool(true));
        }
        fields.insert("toc-depth", Val::text(options.toc_depth.to_string()));
        let Some(template) = &options.template else {
            return Ok(String::new());
        };
        fields.0.remove("body");
        if !has_raw_tex(&doc.blocks) {
            if self.raw_tex {
                fields.insert("rawtex", Val::Bool(true));
            }
            if let Some(mut out) = self
                .context
                .template_body(template, &mut fields, self.width())
            {
                self.body_into(&doc.blocks, &mut out)?;
                if let Some(text) = self.context.finish_template_body(out)? {
                    return Ok(text);
                }
                fields.insert("body", Val::Simple(Doc::default()));
                return (self
                    .context
                    .render_template_owned(template, fields, self.width()))
                .map_err(Into::into);
            }
        }
        let mut body = Doc::default();
        self.body_into(&doc.blocks, &mut body)?;
        fields.insert("body", Val::Simple(body));
        if self.raw_tex {
            fields.insert("rawtex", Val::Bool(true));
        }
        (self
            .context
            .render_template_owned(template, fields, self.width()))
        .map_err(Into::into)
    }

    /// Adds the body of a template with its definitions, and the blank lines
    /// of its first and last part.
    fn body_into(&mut self, blocks: &[Block], out: &mut impl Parts) -> Result<()> {
        self.render_blocks_into(blocks, 0, true, out)?;
        let end = self.body_end(blocks.last());
        self.append_definitions(out)?;
        out.push(end);
        Ok(())
    }

    fn body_end(&self, last_block: Option<&Block>) -> Doc {
        let line_end = || cr() + cr();
        if !self.images.is_empty() {
            line_end()
        } else if !self.links.is_empty() {
            empty()
        } else if !self.notes.is_empty() {
            line_end()
        } else if last_block.is_some_and(ends_with_blank) {
            blankline()
        } else {
            empty()
        }
    }
}

fn has_raw_tex(blocks: &Vec<Block>) -> bool {
    let mut found = false;
    weavon_ast::walk::query_inlines(blocks, |inline| {
        found |= matches!(inline, Inline::RawInline(raw) if super::inlines::is_tex(&raw.0));
    });
    found
}

fn adorn(value: Option<&Val>, mark: char) -> Doc {
    let Some(Val::Simple(doc)) = value.filter(|v| matches!(v, Val::Simple(d) if !d.is_empty()))
    else {
        return Doc::default();
    };
    let rule = literal(mark.to_string().repeat(doc.offset()));
    rule.clone().above(doc.clone()).above(rule)
}
