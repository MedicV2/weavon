use std::collections::HashMap;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::{IntoText, text_from};

use crate::schema::{
    NumberFormat, Object, array, budget_error, charge, decoding, encode, invalid, metadata, object,
    text, validate_text,
};
use weavon_archive::media::{
    base64_decode_lenient, decode_percent_bytes, extension_for_mime, sha1_hex,
};
use weavon_ast::{
    Attr, Block, Format, Inline, Meta, MetaValue, Pandoc, Target, Text,
    json::{JsonKind, JsonValue, parse_value},
    walk::walk_inlines_mut,
};
use weavon_core::{
    Context, Extension, FormatId, IpynbOutput, MediaItem, ReaderOptions, Result, Sources,
};

fn required<'a>(map: &Object<'a>, key: &str) -> Result<JsonValue<'a>> {
    map.get(key).copied().ok_or_else(invalid)
}

fn optional<'a>(map: &Object<'a>, key: &str) -> Option<JsonValue<'a>> {
    map.get(key)
        .copied()
        .filter(|value| value.kind() != JsonKind::Null)
}

fn optional_object<'a>(map: &Object<'a>, key: &str) -> Result<Object<'a>> {
    optional(map, key)
        .map(object)
        .transpose()
        .map(Option::unwrap_or_default)
}

fn as_string(value: JsonValue<'_>) -> Result<&str> {
    value.as_str().ok_or_else(invalid)
}

fn string<'a>(map: &Object<'a>, key: &str) -> Result<&'a str> {
    as_string(required(map, key)?)
}

fn integer(value: JsonValue<'_>) -> Result<i64> {
    crate::schema::integer(value).ok_or_else(invalid)
}

fn optional_count(map: &Object<'_>, key: &str) -> Result<Option<i64>> {
    optional(map, key).map(integer).transpose()
}

pub(crate) fn read(
    sources: &Sources,
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    let size = sources
        .0
        .iter()
        .map(|source| source.text.len() as u64)
        .fold(0, u64::saturating_add);
    if size > context.limits.max_input_size {
        return Err(budget_error());
    }
    let mut source = sources.concat();
    source.push('\n');
    let tape = parse_value(&source, context.limits.max_nesting_depth).map_err(|error| {
        if error.is_too_deep() {
            decoding("Notebook exceeds the nesting limit")
        } else {
            let message = error.to_string();
            if message == "Trailing garbage" {
                invalid()
            } else {
                decoding(&message)
            }
        }
    })?;
    let root = tape.root();
    let root = object(root).map_err(|_| {
        decoding(&weavon_ast::join_text!(
            "Error in $: parsing Notebook failed, expected Object, but encountered ",
            root.type_name()
        ))
    })?;
    let version = optional(&root, "nbformat")
        .map(|value| {
            integer(value).map_err(|_| match value.kind() {
                JsonKind::Number(source) => decoding(&weavon_ast::join_text!("Error in $.nbformat: parsing Int failed, value is either floating or will cause over or underflow ", source)),
                _ => decoding(&weavon_ast::join_text!("Error in $.nbformat: parsing Int failed, expected Number, but encountered ", value.type_name())),
            })
        })
        .transpose()?
        .unwrap_or_default();
    if version > 4 {
        return Err(invalid());
    }
    let minor = optional_count(&root, "nbformat_minor")?.unwrap_or_default();
    let fields = optional_object(&root, "metadata")?;
    let mut notebook = Notebook {
        options,
        budget: usize::try_from(
            context
                .limits
                .max_input_size
                .min(context.limits.max_archive_size)
                .min(size.max(1024).saturating_mul(64)),
        )
        .unwrap_or(usize::MAX),
        context,
    };
    let language = fields
        .get("kernelspec")
        .and_then(|value| value.lookup("language"))
        .and_then(|value| value.as_str())
        .unwrap_or("python");
    let cells = if version == 4 {
        array(required(&root, "cells")?)?.collect::<Vec<_>>()
    } else {
        let worksheets = root
            .get("worksheets")
            .ok_or_else(|| decoding("Error in $: key \"worksheets\" not found"))?;
        let mut cells = Vec::new();
        for sheet in array(*worksheets)? {
            cells.extend(array(required(&object(sheet)?, "cells")?)?);
        }
        cells
    };
    let mut meta = std::collections::BTreeMap::new();
    for (key, value) in fields {
        meta.insert(key.into_text(), metadata(value, &mut notebook.budget)?);
    }
    meta.insert(
        "nbformat".into_text(),
        MetaValue::MetaString(version.to_string().into_text()),
    );
    meta.insert(
        "nbformat_minor".into_text(),
        MetaValue::MetaString(minor.to_string().into_text()),
    );
    let mut blocks = Vec::with_capacity(cells.len());
    for cell in cells {
        blocks.push(notebook.cell(&object(cell)?, language, version < 4)?);
    }
    let mut doc_meta = std::collections::BTreeMap::new();
    doc_meta.insert("jupyter".into_text(), MetaValue::MetaMap(meta));
    Ok(Pandoc {
        meta: Meta(doc_meta),
        blocks,
    })
}

struct Notebook<'a> {
    options: &'a ReaderOptions,
    context: &'a mut Context,
    budget: usize,
}

impl Notebook<'_> {
    fn attrs(&mut self, metadata: Object<'_>, strings: bool) -> Result<Vec<(Text, Text)>> {
        let mut out = Vec::new();
        for (key, value) in metadata {
            let text = if let Some(text) = value.as_str().filter(|_| strings) {
                charge(&mut self.budget, 1 + text.len())?;
                text_from(text)
            } else {
                encode(value, NumberFormat::Compact, &mut self.budget)?.into_text()
            };
            out.push((key.into_text(), text));
        }
        Ok(out)
    }

    fn cell(&mut self, cell: &Object<'_>, language: &str, legacy: bool) -> Result<Block> {
        let kind = string(cell, "cell_type")?;
        let id = optional(cell, "id")
            .map(as_string)
            .transpose()?
            .unwrap_or_default();
        let metadata = if legacy {
            optional_object(cell, "metadata")?
        } else {
            object(required(cell, "metadata")?)?
        };
        let mut attr = Attr::new(id, vec!["cell".into_text(), kind.into_text()], Vec::new());
        let blocks = match kind {
            "markdown" if self.options.extensions.contains(Extension::RawMarkdown) => {
                vec![Block::raw_block(
                    Format("markdown".into_text()),
                    text(required(cell, "source")?)?.into_text(),
                )]
            }
            "markdown" | "heading" if kind == "markdown" || legacy => {
                let mut source = text(required(cell, "source")?)?;
                if kind == "heading" {
                    let level = integer(required(cell, "level")?)?.clamp(1, 6) as usize;
                    source = format!("{} {source}", "#".repeat(level));
                    *attr.classes.at_mut(1) = "markdown".into_text();
                }
                let mut options = self.options.clone();
                options.standalone = false;
                let mut blocks =
                    weavon_markdown::read_markdown(&source, "", &options, self.context)?.blocks;
                let attachments = optional_object(cell, "attachments")?;
                let mut media: Result<()> = Ok(());
                let native = self.context.compat_mode().is_native();
                let mut resolved = HashMap::<String, Text>::new();
                walk_inlines_mut(&mut blocks, |inline| {
                    if let Inline::Image(b) = inline
                        && let Some(name) = b.2.url.strip_prefix("attachment:")
                    {
                        if let Some(path) = resolved.get(name) {
                            b.2.url = path.clone();
                            return;
                        }
                        let mut path = if attr.id.is_empty() {
                            text_from(name)
                        } else {
                            format!("{}-{name}", attr.id).into_text()
                        };
                        let name_decoded = decode_percent_bytes(name, name.len())
                            .and_then(|bytes| String::from_utf8(bytes).ok());
                        if media.is_ok()
                            && let Some(bundle) = attachments.get(name).or_else(|| {
                                name_decoded.as_deref().and_then(|key| attachments.get(key))
                            })
                        {
                            media = (|| {
                                if let Some((mime, bytes)) = object(*bundle)?.into_iter().next() {
                                    let content_path = native
                                        && (attr.id.is_empty()
                                            || self.context.media.get(path.as_str()).is_some());
                                    let target = (!content_path).then_some(path.as_str());
                                    path = self.media(mime, bytes, target)?.into_text();
                                }
                                Ok(())
                            })();
                        }
                        resolved.insert(name.to_owned(), path.clone());
                        b.2.url = path;
                    }
                });
                media?;
                blocks
            }
            "code" => {
                let source = text(required(cell, if legacy { "input" } else { "source" })?)?;
                if let Some(count) = optional_count(
                    cell,
                    if legacy {
                        "prompt_number"
                    } else {
                        "execution_count"
                    },
                )? {
                    attr.attributes
                        .push(("execution_count".into_text(), count.to_string().into_text()));
                }
                if legacy && let Some(raw) = cell.get("language") {
                    attr.attributes
                        .push(("language".into_text(), as_string(*raw)?.into_text()));
                }
                let code = Block::code_block(
                    Attr::new("", vec![language.into_text()], vec![]),
                    source.into_text(),
                );
                let mut blocks = vec![code];
                for output in array(required(cell, "outputs")?)? {
                    blocks.push(self.output(&object(output)?, legacy)?);
                }
                blocks
            }
            "raw" => {
                let mime = ["raw_mimetype", "format"]
                    .into_iter()
                    .find_map(|key| metadata.get(key).and_then(|value| value.as_str()))
                    .unwrap_or("ipynb");
                vec![Block::raw_block(
                    Format(raw_format(mime).unwrap_or(mime).into_text()),
                    text(required(cell, "source")?)?.into_text(),
                )]
            }
            _ => return Err(invalid()),
        };
        attr.attributes.extend(self.attrs(metadata, true)?);
        Ok(Block::div(attr, blocks))
    }

    fn output(&mut self, output: &Object<'_>, legacy: bool) -> Result<Block> {
        let kind = string(output, "output_type")?;
        let kind = match (legacy, kind) {
            (true, "pyout") => "execute_result",
            (true, "pyerr") => "error",
            _ => kind,
        };
        let all = self.options.ipynb_output == IpynbOutput::All
            || self.options.output_format.as_deref() == Some(FormatId::Ipynb.as_str());
        let none = self.options.ipynb_output == IpynbOutput::None;
        let mut attr = Attr::new("", vec!["output".into_text(), kind.into_text()], vec![]);
        let blocks = weavon_ast::match_name! { kind,
            "stream" | "error" => {
                let text = if kind == "stream" {
                    attr.classes
                        .push(string(output, if legacy { "stream" } else { "name" })?.into_text());
                    text(required(output, "text")?)?
                } else {
                    for key in ["ename", "evalue"] {
                        attr.attributes
                            .push((key.into_text(), string(output, key)?.into_text()));
                    }
                    let mut trace = String::new();
                    for line in array(required(output, "traceback")?)? {
                        trace.push_str(as_string(line)?);
                        trace.push('\n');
                    }
                    trace
                };
                if none {
                    vec![]
                } else {
                    vec![Block::code_block(
                        Attr::default(),
                        if all {
                            text.into_text()
                        } else {
                            strip_terminal(&text).into_text()
                        },
                    )]
                }
            },
            "execute_result" | "display_data" => {
                if kind == "execute_result" {
                    let count = required(
                        output,
                        if legacy {
                            "prompt_number"
                        } else {
                            "execution_count"
                        },
                    )?;
                    let count = if !legacy
                        && self.context.compat_mode().is_native()
                        && count.kind() == JsonKind::Null
                    {
                        "null".into_text()
                    } else {
                        integer(count)?.to_string().into_text()
                    };
                    attr.attributes.push(("execution_count".into_text(), count));
                }
                let metadata = if legacy {
                    optional_object(output, "metadata")?
                } else {
                    object(required(output, "metadata")?)?
                };
                let mut data = if legacy {
                    [
                        ("text", "text/plain"),
                        ("html", "text/html"),
                        ("latex", "text/latex"),
                        ("svg", "image/svg+xml"),
                        ("png", "image/png"),
                        ("jpeg", "image/jpeg"),
                        ("json", "application/json"),
                    ]
                    .into_iter()
                    .filter_map(|(key, mime)| output.get(key).map(|raw| (mime, *raw)))
                    .collect()
                } else {
                    object(required(output, "data")?)?
                };
                for (mime, value) in &data {
                    if !is_json(mime) {
                        validate_text(*value)?;
                    }
                }
                if none {
                    data.clear();
                } else if !all {
                    let preferred = match self
                        .options
                        .output_format
                        .as_deref()
                        .and_then(FormatId::from_name)
                    {
                        Some(
                            FormatId::Html
                            | FormatId::Html4
                            | FormatId::Html5
                            | FormatId::Revealjs
                            | FormatId::S5
                            | FormatId::Slideous
                            | FormatId::Slidy
                            | FormatId::Dzslides,
                        ) => "text/html",
                        Some(FormatId::Latex | FormatId::Beamer) => "text/latex",
                        Some(FormatId::Markdown) => "text/markdown",
                        _ => "",
                    };
                    let best = data
                        .keys()
                        .filter_map(|mime| rank(mime, preferred).map(|rank| (rank, *mime)))
                        .min()
                        .map(|(_, mime)| mime);
                    data.retain(|mime, _| Some(*mime) == best);
                }
                let mut blocks = Vec::new();
                for (mime, raw) in data {
                    let block = if mime == "application/pdf" || mime.starts_with("image/") {
                        let path = self.media(mime, raw, None)?;
                        let image_attr = self.attrs(optional_object(&metadata, mime)?, false)?;
                        Block::Para(vec![Inline::image(
                            Attr::new("", vec![], image_attr),
                            vec![],
                            Target::new(path, ""),
                        )])
                    } else if let Some(format) = raw_format(mime) {
                        Block::raw_block(Format(format.into_text()), text(raw)?.into_text())
                    } else if is_json(mime) {
                        Block::code_block(
                            Attr::new("", vec!["json".into_text()], vec![]),
                            encode(raw, NumberFormat::Compact, &mut self.budget)?.into_text(),
                        )
                    } else if mime == "text/plain" {
                        Block::code_block(Attr::default(), text(raw)?.into_text())
                    } else {
                        continue;
                    };
                    blocks.push(block);
                }
                blocks
            },
            _ => return Err(invalid()),
        };
        Ok(Block::div(attr, blocks))
    }

    fn media(&mut self, mime: &str, raw: JsonValue<'_>, path: Option<&str>) -> Result<String> {
        let text = text(raw)?;
        let limit = usize::try_from(self.context.limits.max_resource_size)
            .unwrap_or(usize::MAX)
            .min(self.budget);
        let bytes = if mime == "image/svg+xml" {
            if text.len() > limit {
                return Err(budget_error());
            }
            text.into_bytes()
        } else {
            base64_decode_lenient(&text, limit).ok_or_else(budget_error)?
        };
        let path = path.map(str::to_owned).unwrap_or_else(|| {
            let mut name = sha1_hex(&bytes);
            if let Some(extension) = extension_for_mime(mime) {
                name.push('.');
                name.push_str(extension);
            }
            name
        });
        charge(&mut self.budget, bytes.len())?;
        self.context.media.insert(
            path.clone(),
            MediaItem {
                mime_type: mime.into_text(),
                contents: bytes,
            },
        );
        Ok(path)
    }
}

fn is_json(mime: &str) -> bool {
    mime == "application/json" || (mime.starts_with("application/") && mime.ends_with("+json"))
}

fn raw_format(mime: &str) -> Option<&str> {
    weavon_ast::match_name! { mime,
        "text/html" => Some("html"),
        "text/latex" | "application/pdf" => Some("latex"),
        "text/markdown" => Some("markdown"),
        _ => None,
    }
}

fn rank(mime: &str, preferred: &str) -> Option<u8> {
    Some(match mime {
        _ if mime == preferred => 0,
        "application/pdf" => 1,
        _ if mime.starts_with("image/") => 2,
        _ if is_json(mime) => 3,
        "text/plain" => 4,
        "text/html" => 5,
        "text/latex" => 6,
        "text/markdown" => 7,
        _ => return None,
    })
}

fn strip_terminal(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.next() == Some('[') {
            match chars.find(|c| ('@'..='~').contains(c)) {
                Some('m') => {}
                _ => break,
            }
        } else {
            out.push(c);
        }
    }
    out
}
