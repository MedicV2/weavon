use std::io::Write;

use weavon_ast::json::ToJson;
use weavon_ast::{API_VERSION, Block, Inline, Meta, MetaValue};
use weavon_plugin_sdk::Failure;

pub(crate) struct DocumentWriter<'a> {
    out: &'a mut dyn Write,
    json: Vec<u8>,
    needs_comma: bool,
}

fn encode<T: ToJson + ?Sized>(value: &T, json: &mut Vec<u8>) {
    value.encode(json);
}

impl<'a> DocumentWriter<'a> {
    pub(crate) fn start(out: &'a mut dyn Write, meta: &Meta) -> Result<Self, Failure> {
        let [major, minor, patch, build] = API_VERSION;
        let mut json =
            format!("{{\"pandoc-api-version\":[{major},{minor},{patch},{build}],\"meta\":")
                .into_bytes();
        encode(meta, &mut json);
        json.extend_from_slice(b",\"blocks\":[");
        let mut doc = DocumentWriter {
            out,
            json,
            needs_comma: false,
        };
        doc.write()?;
        Ok(doc)
    }

    fn write(&mut self) -> Result<(), Failure> {
        let result = self.out.write_all(&self.json);
        self.json.clear();
        result.map_err(|_| Failure::Output)
    }

    pub(crate) fn block(&mut self, block: &Block) -> Result<(), Failure> {
        if self.needs_comma {
            self.json.push(b',');
        }
        self.needs_comma = true;
        encode(block, &mut self.json);
        self.write()
    }

    pub(crate) fn finish(mut self) -> Result<(), Failure> {
        self.json.extend_from_slice(b"]}");
        self.write()
    }
}

pub(crate) fn is_space(c: char) -> bool {
    u8::try_from(c).is_ok_and(is_space_byte)
}

pub(crate) fn is_space_byte(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0C)
}

pub(crate) fn first_space(text: &str) -> usize {
    text.bytes().position(is_space_byte).unwrap_or(text.len())
}

pub(crate) fn first_non_space(text: &str) -> usize {
    text.bytes()
        .position(|byte| !is_space_byte(byte))
        .unwrap_or(text.len())
}

pub(crate) fn push_words(inlines: &mut Vec<Inline>, text: &str) {
    let mut rest = text;
    while !rest.is_empty() {
        let word_end = first_space(rest);
        let (word, tail) = rest.split_at(word_end);
        if !word.is_empty() {
            match inlines.last_mut() {
                Some(Inline::Str(last)) => last.push_str(word),
                _ => inlines.push(Inline::Str(word.into())),
            }
        }
        let space_end = first_non_space(tail);
        if space_end > 0 && !matches!(inlines.last(), None | Some(Inline::Space)) {
            inlines.push(Inline::Space);
        }
        rest = tail.get(space_end..).unwrap_or_default();
    }
}

pub(crate) fn words(text: &str) -> Vec<Inline> {
    let mut inlines = Vec::new();
    push_words(&mut inlines, text);
    trim_end(&mut inlines);
    inlines
}

pub(crate) fn trim_end(inlines: &mut Vec<Inline>) {
    while matches!(
        inlines.last(),
        Some(Inline::Space | Inline::SoftBreak | Inline::LineBreak)
    ) {
        inlines.pop();
    }
}

pub(crate) fn meta_text(text: &str) -> Option<MetaValue> {
    let inlines = words(text);
    (!inlines.is_empty()).then_some(MetaValue::MetaInlines(inlines))
}

pub(crate) fn insert_values(meta: &mut Meta, key: &str, mut values: Vec<MetaValue>) {
    match values.len() {
        0 => {}
        1 => {
            if let Some(value) = values.pop() {
                meta.insert(key, value);
            }
        }
        _ => {
            meta.insert(key, MetaValue::MetaList(values));
        }
    }
}
