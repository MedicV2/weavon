use std::io::Write;

use weavon_ast::json::value_to_json;
use weavon_ast::{API_VERSION, Attr, Block, Meta, MetaValue};
use weavon_plugin_sdk::Failure;

use crate::text::inlines;

const PREVIEW_NOTICE: &str =
    "The package has a preview image and no text that the iwork plugin can read.";

pub(crate) struct DocumentWriter<'a> {
    out: &'a mut dyn Write,
    unwritten_meta: Option<Meta>,
    placeholders: Vec<Block>,
    needs_comma: bool,
    open_divs: usize,
}

impl<'a> DocumentWriter<'a> {
    pub(crate) fn new(out: &'a mut dyn Write) -> Self {
        DocumentWriter {
            out,
            unwritten_meta: Some(Meta::default()),
            placeholders: Vec::new(),
            needs_comma: false,
            open_divs: 0,
        }
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), Failure> {
        self.out.write_all(bytes).map_err(|_| Failure::Output)
    }

    fn start(&mut self) -> Result<(), Failure> {
        let Some(meta) = self.unwritten_meta.take() else {
            return Ok(());
        };
        let [major, minor, patch, build] = API_VERSION;
        let start = format!(
            "{{\"pandoc-api-version\":[{major},{minor},{patch},{build}],\"meta\":{},\"blocks\":[",
            value_to_json(&meta)
        );
        self.write(start.as_bytes())
    }

    fn separate(&mut self) -> Result<(), Failure> {
        self.start()?;
        if self.needs_comma {
            self.write(b",")?;
        }
        self.needs_comma = true;
        Ok(())
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.unwritten_meta.is_some()
    }

    fn write_placeholders(&mut self) -> Result<(), Failure> {
        for block in std::mem::take(&mut self.placeholders) {
            self.separate()?;
            self.write(value_to_json(&block).as_bytes())?;
        }
        Ok(())
    }

    pub(crate) fn block(&mut self, block: &Block) -> Result<(), Failure> {
        self.write_placeholders()?;
        self.separate()?;
        self.write(value_to_json(block).as_bytes())
    }

    pub(crate) fn placeholder(&mut self, block: Block) -> Result<(), Failure> {
        if self.is_empty() {
            self.placeholders.push(block);
            Ok(())
        } else {
            self.block(&block)
        }
    }

    pub(crate) fn open_div(&mut self, attr: &Attr) -> Result<(), Failure> {
        self.write_placeholders()?;
        self.separate()?;
        let start = format!("{{\"t\":\"Div\",\"c\":[{},[", value_to_json(attr));
        self.write(start.as_bytes())?;
        self.needs_comma = false;
        self.open_divs += 1;
        Ok(())
    }

    pub(crate) fn close_div(&mut self) -> Result<(), Failure> {
        if self.open_divs > 0 {
            self.open_divs -= 1;
            self.needs_comma = true;
            self.write(b"]]}")?;
        }
        Ok(())
    }

    pub(crate) fn preview_notice(&mut self, name: &str) -> Result<(), Failure> {
        self.placeholders.clear();
        if let Some(meta) = &mut self.unwritten_meta {
            meta.insert("iwork-preview", MetaValue::MetaString(name.into()));
            meta.insert(
                "iwork-notice",
                MetaValue::MetaInlines(inlines(PREVIEW_NOTICE)?),
            );
        }
        let attr = Attr::new("", vec!["iwork-notice".into()], Vec::new());
        self.block(&Block::div(
            attr,
            vec![Block::Para(inlines(PREVIEW_NOTICE)?)],
        ))
    }

    pub(crate) fn finish(mut self) -> Result<(), Failure> {
        self.write_placeholders()?;
        self.start()?;
        while self.open_divs > 0 {
            self.close_div()?;
        }
        self.write(b"]}")
    }
}

#[cfg(test)]
mod tests {
    use weavon_ast::json::from_json;
    use weavon_ast::{Attr, Block, Inline};

    use super::DocumentWriter;

    #[test]
    fn block_after_an_empty_div_is_the_next_block() {
        let mut out = Vec::new();
        let mut doc = DocumentWriter::new(&mut out);
        let para = Block::Para(vec![Inline::Str("x".into())]);
        assert_eq!(doc.open_div(&Attr::default()), Ok(()));
        assert_eq!(doc.close_div(), Ok(()));
        assert_eq!(doc.block(&para), Ok(()));
        assert_eq!(doc.finish(), Ok(()));
        let blocks = from_json(std::str::from_utf8(&out).unwrap_or_default()).map(|doc| doc.blocks);
        assert_eq!(
            blocks.ok(),
            Some(vec![Block::div(Attr::default(), Vec::new()), para])
        );
    }
}
