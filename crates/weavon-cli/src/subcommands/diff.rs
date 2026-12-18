//! `weavon diff`: a semantic diff of two documents (ADR 34 item 7).

use std::collections::HashMap;
use std::io::IsTerminal;
use weavon::shared::IntoText;

use weavon::ast::Text;
use weavon::ast::diff::{DiffOptions, DiffStats, diff_documents, render_criticmarkup_diff};
use weavon::ast::walk::{VisitorMut, walk_mut};
use weavon::ast::{Inline, Pandoc};
use weavon::{
    CompatMode, Context, Error, Extension, FormatId, MediaBag, Output, Result, WriterOptions,
    default_extensions, formats,
};
use weavon_archive::media::{hashed_media_path, sha1_hex};

use super::args::{Arg, Args};
use super::document::{LoadOptions, load, native_context, note, write_output};

const KNOWN: &str =
    "from from-old from-new to author date no-word-level stats standalone output exit-code help";

/// The output forms of a diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffFormat {
    CriticMarkup,
    Html,
    Markdown,
    Docx,
    Json,
    Pdf,
}

impl DiffFormat {
    fn parse(name: &str) -> Option<Self> {
        Some(match (FormatId::from_name(name), name) {
            (_, "criticmarkup") => Self::CriticMarkup,
            (Some(FormatId::Html | FormatId::Html5), _) => Self::Html,
            (Some(FormatId::Markdown), _) | (_, "md") => Self::Markdown,
            (Some(FormatId::Docx), _) => Self::Docx,
            (Some(FormatId::Json), _) => Self::Json,
            (Some(FormatId::Pdf), _) => Self::Pdf,
            _ => return None,
        })
    }

    fn for_output(path: Option<&str>) -> Self {
        let extension = path
            .and_then(|path| path.rsplit_once('.'))
            .map(|(_, extension)| extension.to_ascii_lowercase());
        match extension.as_deref() {
            Some("docx") => Self::Docx,
            Some("html" | "htm") => Self::Html,
            Some("md" | "markdown") => Self::Markdown,
            Some("json") => Self::Json,
            Some("pdf") => Self::Pdf,
            _ => Self::CriticMarkup,
        }
    }
}

#[inline(never)]
pub(super) fn run(arguments: &[String]) -> Result<i32> {
    let mut args = Args::new("diff", KNOWN, arguments);
    let (mut from, mut from_old, mut from_new) = (None, None, None);
    let mut to = None;
    let mut options = DiffOptions::default();
    let (mut stats, mut standalone, mut exit_code) = (false, false, false);
    let mut output = None;
    let mut inputs = Vec::new();
    while let Some(arg) = args.next_arg() {
        match arg {
            Arg::Option(name, value) => weavon::ast::match_name! { name.as_str(),
                "-f" | "--from" => from = Some(args.value(&name, value)?),
                "--from-old" => from_old = Some(args.value(&name, value)?),
                "--from-new" => from_new = Some(args.value(&name, value)?),
                "-t" | "--to" => {
                    let format = args.value(&name, value)?;
                    to = Some(DiffFormat::parse(&format).ok_or_else(|| {
                        crate::opt_err_fmt(format_args!(
                            "weavon diff: unknown output format '{format}'. The formats are criticmarkup, html, markdown, docx, json and pdf."
                        ))
                    })?);
                },
                "--author" => options.author = Some(args.value(&name, value)?.into_text()),
                "--date" => options.date = Some(args.value(&name, value)?.into_text()),
                "--no-word-level" => {
                    args.flag(&name, value)?;
                    options.word_level = false;
                },
                "--stats" => {
                    args.flag(&name, value)?;
                    stats = true;
                },
                "-s" | "--standalone" => {
                    args.flag(&name, value)?;
                    standalone = true;
                },
                "--exit-code" => {
                    args.flag(&name, value)?;
                    exit_code = true;
                },
                "-o" | "--output" => output = Some(args.value(&name, value)?),
                _ => return Err(args.unknown(&name)),
            },
            Arg::Positional(path) if inputs.len() < 2 => inputs.push(path),
            Arg::Positional(path) => return Err(args.extra(&path)),
        }
    }
    let [old_path, new_path] = inputs.as_slice() else {
        return Err(crate::opt_err(
            "weavon diff: give two inputs, OLD and NEW.\nTry weavon diff --help for more information.",
        ));
    };
    // A binary output to a terminal fails before any read or render.
    let format = to.unwrap_or_else(|| DiffFormat::for_output(output.as_deref()));
    let binary = match format {
        DiffFormat::Docx => Some("docx"),
        DiffFormat::Pdf => Some("pdf"),
        _ => None,
    };
    if let Some(name) = binary
        && output.is_none()
        && std::io::stdout().is_terminal()
    {
        return Err(crate::app_err_fmt(format_args!(
            "Cannot write {name} output to terminal.\nSpecify an output file using the -o option."
        )));
    }
    let mut media = MediaNames::new(binary.is_some());
    let mut read = |path: &str, format: Option<String>| -> Result<Pandoc> {
        let options = LoadOptions {
            from: format,
            ..LoadOptions::default()
        };
        let mut context = native_context();
        let mut doc = load(Some(path), &options, &mut context)?.doc;
        walk_mut(
            &mut doc,
            &mut NameMedia {
                from: &context.media,
                names: &mut media,
            },
        );
        Ok(doc)
    };
    let old = read(old_path, from_old.or_else(|| from.clone()))?;
    let new = read(new_path, from_new.or(from))?;
    let result = diff_documents(&old, &new, &options);
    if stats {
        note(&stats_line(&result.stats));
    }
    let bytes = render(&result.document, format, standalone, media.bag)?;
    write_output(output.as_deref(), &bytes)?;
    let differs = old.meta != new.meta
        || result.stats.blocks_added > 0
        || result.stats.blocks_removed > 0
        || result.stats.blocks_modified > 0
        || result.stats.words_added > 0
        || result.stats.words_removed > 0;
    Ok(if exit_code && differs { 1 } else { 0 })
}

/// The output name of each image of the two inputs, and the media of the
/// output. Equal bytes get one name, so an image that only moved or got a new
/// name is no change. A package output names each image by its content hash.
/// A text output keeps the input path, and a path that the other input uses
/// for different bytes becomes the hash name.
struct MediaNames {
    hashed: bool,
    by_digest: HashMap<String, Text>,
    bag: MediaBag,
}

impl MediaNames {
    fn new(hashed: bool) -> Self {
        Self {
            hashed,
            by_digest: HashMap::new(),
            bag: MediaBag::default(),
        }
    }

    fn name(&mut self, url: &str, item: &weavon::MediaItem) -> Text {
        let digest = sha1_hex(&item.contents);
        if let Some(name) = self.by_digest.get(&digest) {
            return name.clone();
        }
        let name: Text = if self.hashed || self.bag.get(url).is_some() {
            hashed_media_path(url, &item.contents)
        } else {
            url.into_text()
        };
        self.bag.insert(name.clone(), item.clone());
        self.by_digest.insert(digest, name.clone());
        name
    }
}

struct NameMedia<'a> {
    from: &'a MediaBag,
    names: &'a mut MediaNames,
}

impl VisitorMut for NameMedia<'_> {
    fn inline(&mut self, inline: &mut Inline) {
        let Inline::Image(image) = inline else {
            return;
        };
        let target = &mut image.2;
        if let Some(item) = self.from.get(&target.url) {
            target.url = self.names.name(&target.url, item);
        }
    }
}

fn stats_line(stats: &DiffStats) -> String {
    format!(
        "Blocks: {} unchanged, {} added, {} removed, {} modified. Words: {} added, {} removed.",
        stats.blocks_unchanged,
        stats.blocks_added,
        stats.blocks_removed,
        stats.blocks_modified,
        stats.words_added,
        stats.words_removed
    )
}

fn render(doc: &Pandoc, format: DiffFormat, standalone: bool, media: MediaBag) -> Result<Vec<u8>> {
    let mut context = native_context();
    context.media = media;
    let (writer, extra) = match format {
        DiffFormat::CriticMarkup => {
            let mut text = render_criticmarkup_diff(doc);
            if !text.ends_with('\n') {
                text.push('\n');
            }
            return Ok(text.into_bytes());
        }
        DiffFormat::Html => ("html", None),
        DiffFormat::Markdown => ("markdown", Some(Extension::XCriticmarkup)),
        DiffFormat::Docx => ("docx", None),
        DiffFormat::Json => ("json", None),
        // The embedded engine draws the `insertion` and `deletion` marks
        // as colored, underlined and struck-through text.
        DiffFormat::Pdf => {
            let mut options = WriterOptions::default();
            options.native_features = true;
            return weavon_pdf::write_embedded_pdf_from_writer_options(doc, &options, &mut context);
        }
    };
    let mut options = WriterOptions::default();
    options.extensions = default_extensions(writer);
    options.native_features = true;
    if let Some(extension) = extra {
        options.extensions.enable(extension);
    }
    let output = write(doc, writer, &options, &mut context)?;
    Ok(match output {
        Output::Binary(bytes) => bytes,
        Output::Text(mut text) => {
            if !text.ends_with('\n') {
                text.push('\n');
            }
            if format == DiffFormat::Html && standalone {
                html_page(&text).into_bytes()
            } else {
                text.into_string().into_bytes()
            }
        }
    })
}

fn write(
    doc: &Pandoc,
    name: &str,
    options: &WriterOptions,
    context: &mut Context,
) -> Result<Output> {
    formats::writer_with_mode(name, CompatMode::Native)
        .ok_or_else(|| Error::UnknownWriter(name.into_text()))?
        .write(doc, options, context)
}

/// Returns a complete HTML page around a diff fragment.
fn html_page(body: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n<title>Diff</title>\n<style>\n\
         ins, .insertion {{ background: #e6ffec; text-decoration: none; }}\n\
         del, .deletion {{ background: #ffebe9; text-decoration: line-through; }}\n\
         div.insertion {{ border-left: 3px solid #2da44e; padding-left: 0.75em; }}\n\
         div.deletion {{ border-left: 3px solid #cf222e; padding-left: 0.75em; }}\n\
         </style>\n</head>\n<body>\n{body}</body>\n</html>\n"
    )
}

#[cfg(test)]
mod tests {
    use weavon::ast::diff::{DiffOptions, diff_documents};
    use weavon::ast::{Block, Inline, Meta, Pandoc};

    use super::{DiffFormat, render};

    fn para(text: &str) -> Block {
        Block::Para(vec![Inline::Str(text.into())])
    }

    #[test]
    fn standalone_html_diff_styles_block_insertions_and_deletions() {
        let old = Pandoc {
            meta: Meta::default(),
            blocks: vec![para("Kept."), para("Removed.")],
        };
        let new = Pandoc {
            meta: Meta::default(),
            blocks: vec![para("Kept."), para("Added."), para("Extra.")],
        };
        let diff = diff_documents(&old, &new, &DiffOptions::default());
        let rendered = render(
            &diff.document,
            DiffFormat::Html,
            true,
            weavon::MediaBag::default(),
        );
        let html = String::from_utf8(rendered.unwrap()).unwrap();
        assert!(html.contains("<div class=\"insertion\">"), "{html}");
        assert!(html.contains("<div class=\"deletion\">"), "{html}");
        assert!(html.contains(".insertion"), "{html}");
        assert!(html.contains(".deletion"), "{html}");
        assert!(html.contains("div.insertion"), "{html}");
        assert!(html.contains("div.deletion"), "{html}");
    }
}
