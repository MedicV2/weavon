mod blocks;
mod inlines;
mod standalone;
mod tables;
mod uri;

use crate::CrateResult as Result;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Block, Pandoc, Text};
use weavon_core::{Context, Error, WrapOption, WriterOptions};
use weavon_layout::{Doc, Parts, Stream, literal, nest, vcat, vsep};

struct Writer<'a> {
    options: &'a WriterOptions,
    context: &'a mut Context,
    notes: Vec<(Vec<Block>, usize)>,
    links: Vec<Doc>,
    link_urls: Vec<(String, String)>,
    images: Vec<Doc>,
    /// `true` when the last image definition ends with a field that
    /// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> writes with no line end.
    last_image_open: bool,
    image_number: usize,
    image_ids: Vec<(String, Image)>,
    raw_tex: bool,
    in_citation: bool,
    style: Style,
}

#[derive(Clone, Copy, PartialEq)]
enum Style {
    Marked,
    Unmarked,
    TextOnly,
}

#[derive(PartialEq)]
struct Image {
    attr: Attr,
    url: String,
    target: Option<String>,
}

impl Writer<'_> {
    fn check_depth(&self, depth: usize) -> Result<()> {
        if depth >= self.context.limits.max_nesting_depth.min(128) {
            return Err(crate::BoxError::from(Error::Parse(
                weavon_core::shared::text_from(
                    "The reStructuredText document is nested too deeply.",
                ),
            )));
        }
        Ok(())
    }

    fn width(&self) -> Option<usize> {
        (self.options.wrap_text == WrapOption::WrapAuto)
            .then(|| usize::try_from(self.options.columns).ok())
            .flatten()
    }

    /// Adds the notes, the link targets and the image definitions. Gives
    /// `true` when the text ends with no line end, and `None` when there is
    /// no definition.
    fn append_definitions(&mut self, out: &mut impl Parts) -> Result<Option<bool>> {
        let mut notes = Vec::new();
        let mut last_note_open = false;
        while notes.len() < self.notes.len() {
            let number = notes.len() + 1;
            let (blocks, depth) = std::mem::take(self.notes.at_mut(number - 1));
            last_note_open = blocks::ends_open(&blocks);
            let body = self.blocks(&blocks, depth)?;
            notes.push(
                literal(crate::concat_slices(&[
                    ".. [",
                    &crate::usize_str(number),
                    "]",
                ]))
                .above(nest(3, body)),
            );
        }
        self.notes.clear();
        let open = if !self.images.is_empty() {
            Some(self.last_image_open)
        } else if !self.links.is_empty() {
            Some(true)
        } else {
            (!notes.is_empty()).then_some(last_note_open)
        };
        out.push_below_blank(vsep(notes));
        out.push_below_blank(vcat(std::mem::take(&mut self.links)));
        out.push_below_blank(vcat(std::mem::take(&mut self.images)));
        Ok(open)
    }
}

pub(super) fn write(doc: &Pandoc, options: &WriterOptions, context: &mut Context) -> Result<Text> {
    let mut writer = Writer {
        options,
        context,
        notes: Vec::new(),
        links: Vec::new(),
        link_urls: Vec::new(),
        images: Vec::new(),
        last_image_open: false,
        image_number: 0,
        image_ids: Vec::new(),
        raw_tex: false,
        in_citation: false,
        style: Style::Marked,
    };
    if options.template.is_some() {
        writer.standalone(doc).map(Text::from)
    } else {
        let mut out = Stream::new(writer.width());
        writer.render_blocks_into(&doc.blocks, 0, false, &mut out)?;
        let open = (writer.append_definitions(&mut out)?)
            .unwrap_or_else(|| blocks::ends_open(&doc.blocks));
        let mut output = out.finish();
        if !open && !output.is_empty() && !output.ends_with('\n') {
            output.push('\n');
        }
        Ok(weavon_core::shared::text_owned(output))
    }
}
