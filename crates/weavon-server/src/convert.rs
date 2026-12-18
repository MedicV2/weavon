use std::sync::{Arc, OnceLock};
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::IntoText as _;

use weavon::formats;
use weavon::templates::{CompileError, Template, Val};
use weavon_archive::media::base64_encode;
use weavon_ast::json::{JsonKind, JsonValue, JsonWriter};
use weavon_ast::{Inline, MetaValue, Pandoc};
use weavon_core::{
    CancelToken, Context, ConversionLimits, Error, Extension, FormatId, FormatSpec, Limits,
    LoadedFile, LogMessage, Output, PureHost, Reader, Result, Sources,
};

use crate::http::Deadline;
use crate::params::Params;

const MAX_FILE_BYTES: usize = 16 << 20;
const PDF_HINT: &str = "To create a pdf using pandoc, use -t latex|beamer|context|ms|html5|typst\nand specify an output file with .pdf extension (-o filename.pdf).";

pub(crate) struct Message {
    verbosity: &'static str,
    message: String,
}

impl Message {
    pub(crate) fn write_json(&self, writer: &mut JsonWriter) {
        writer.object(|w| {
            w.field_str("verbosity", self.verbosity)
                .field_str("message", &self.message);
        });
    }
}

pub(crate) struct Conversion {
    pub output: Output,
    pub messages: Vec<Message>,
}

impl Conversion {
    pub(crate) fn encoded(self) -> (String, bool, Vec<Message>) {
        let (text, binary) = match self.output {
            Output::Text(text) => (text.into_string(), false),
            Output::Binary(bytes) => (base64_encode(&bytes), true),
        };
        (text, binary, self.messages)
    }
}

pub(crate) fn file_budget() -> usize {
    MAX_FILE_BYTES
}

pub(crate) fn prepare() -> Result<()> {
    static READY: OnceLock<Result<()>> = OnceLock::new();
    READY
        .get_or_init(|| {
            // The DOCX writer initializes the shared highlighting registry.
            // Do this before a request starts its conversion deadline.
            let writer =
                formats::writer("docx").ok_or_else(|| Error::UnknownWriter("docx".into_text()))?;
            let mut context = Context::pure();
            context.set_conversion_limits(ConversionLimits::restricted());
            writer.write(&Pandoc::default(), &Default::default(), &mut context)?;
            Ok(())
        })
        .clone()
}

pub(crate) fn convert(
    mut params: Params<'_>,
    file_budget: &mut usize,
    max_output: usize,
    max_body: usize,
    deadline: Deadline,
    cancel: Option<&CancelToken>,
) -> Result<Conversion> {
    let from = FormatSpec::parse(params.from);
    let to = FormatSpec::parse(params.to);
    let reader =
        formats::reader(&from.name).ok_or_else(|| Error::UnknownReader(from.name.clone()))?;
    let writer = formats::writer(&to.name).ok_or_else(|| {
        if to.name == FormatId::Pdf {
            crate::app_err_fmt(format_args!("Unknown output format 'pdf'{PDF_HINT}"))
        } else {
            Error::UnknownWriter(to.name.clone())
        }
    })?;
    params.reader.extensions = from.extensions()?;
    params.reader.output_format = Some(to.name.clone());
    params.writer.extensions = to.extensions()?;
    if params.citeproc {
        params.writer.extensions.disable(Extension::Citations);
    }

    let mut host = PureHost::default();
    for (name, encoded) in params.files {
        let bytes = decode_base64(encoded, *file_budget)?;
        *file_budget -= bytes.len();
        host.files.insert(name.into_text(), bytes);
    }
    if params.citeproc {
        crate::citations::seed(&mut host);
    }
    let mut context = Context::new(Box::new(host));
    context.set_conversion_limits(conversion_limits(max_body, max_output));
    context.set_deadline(deadline.instant());
    context.set_cancel_token(cancel.cloned());
    context.check_deadline()?;
    if let Some(path) = params.resource_path {
        context.state.resource_path = path.into_iter().map(Into::into).collect();
    }

    if let Some(path) = params.abbreviations {
        let path = find_resource(&mut context, path)
            .ok_or_else(|| Error::ResourceNotFound(path.into_text()))?;
        let bytes = context.read_file_limited(&path, MAX_FILE_BYTES)?;
        let text = utf8(bytes)?;
        params.reader.abbreviations = text.lines().map(Into::into).collect();
    }
    if params.reader.standalone && (params.template.is_some() || writer.renders_template()) {
        params.writer.template =
            compile_template(params.template, &to.name, file_budget, &mut context)?;
    }
    if params.reader.standalone && to.name == FormatId::Native && params.writer.template.is_none() {
        params.writer.template = Some(Template::default());
    }
    if let Some(variables) = params.variables {
        for (key, value) in variables.entries() {
            params.writer.variables.insert(key, template_value(value));
        }
    }
    configure_highlighting(&mut params.writer, &mut context)?;
    set_language(params.metadata.get("lang"), &mut context);

    let max_input = usize::try_from(context.limits.max_input_size).unwrap_or(usize::MAX);
    if params.text.len() > max_input {
        return Err(crate::app_err("The input exceeds the conversion limit."));
    }
    let mut doc = match reader {
        Reader::Text(_) if from.name == FormatId::Csljson => {
            weavon::citeproc::csljson::read_document_unpadded(
                params.text,
                context.limits.max_nesting_depth,
            )?
        }
        Reader::Text(_) if from.name == FormatId::Json => {
            weavon::json_format::read_document_unpadded(params.text, &context.limits)?
        }
        Reader::Text(reader) => {
            let mut text = prepare_text(
                params.text,
                &from.name,
                params.preserve_tabs,
                params.reader.tab_stop,
                max_input,
            )?;
            if markdown_reader(&from.name) {
                text = markdown_indentation(&text, params.reader.tab_stop, max_input)?;
                params.reader.tab_stop = 4;
            }
            reader.read(&Sources::from_text(text), &params.reader, &mut context)?
        }
        Reader::Binary(reader) => {
            let data = decode_base64(params.text, max_input)?;
            reader.read(&data, &params.reader, &mut context)?
        }
    };
    context.check_deadline()?;
    if markdown_reader(&from.name) {
        image_extension(&mut doc, &params.reader.default_image_extension);
    }
    doc.meta.0.extend(params.metadata);
    if params.citeproc {
        crate::citations::apply(&mut doc, &params.reader, &mut context)?;
    }
    set_language(doc.meta.get("lang"), &mut context);
    context.check_deadline()?;
    let mut output = writer.write(&doc, &params.writer, &mut context)?;
    if params.embed_resources
        && matches!(
            FormatId::from_name(to.name.as_str()),
            Some(
                FormatId::Html
                    | FormatId::Html4
                    | FormatId::Html5
                    | FormatId::Revealjs
                    | FormatId::S5
                    | FormatId::Slidy
                    | FormatId::Slideous
                    | FormatId::Dzslides
            )
        )
        && let Output::Text(text) = output
    {
        output = Output::Text(weavon_embed::embed_resources(&text, &mut context)?.into());
    }
    if params.writer.template.is_none()
        && fragment_has_final_line(&to.name)
        && let Output::Text(text) = &mut output
        && !text.is_empty()
        && !text.ends_with('\n')
    {
        text.push('\n');
    }
    context.check_deadline()?;
    let messages = context.log().iter().map(message).collect();
    Ok(Conversion { output, messages })
}

pub(crate) fn conversion_limits(max_body: usize, max_output: usize) -> ConversionLimits {
    let restricted = ConversionLimits::restricted();
    ConversionLimits::new(Limits {
        max_input_size: max_body as u64,
        max_output_size: max_output as u64,
        max_archive_size: (max_body as u64).saturating_mul(4).min(64 << 20),
        max_embedded_size: restricted.limits.max_embedded_size.min(max_output as u64),
        ..restricted.limits
    })
    .with_max_xml_memory(restricted.max_xml_memory)
}

#[cfg(test)]
#[test]
fn conversion_limits_follow_server_byte_limits() {
    let small = conversion_limits(1024, 2048);
    assert_eq!(small.limits.max_input_size, 1024);
    assert_eq!(small.limits.max_archive_size, 4096);
    assert_eq!(small.limits.max_output_size, 2048);
    assert_eq!(small.limits.max_embedded_size, 2048);
    assert_eq!(small.max_xml_memory, 16 << 20);
    assert_eq!(
        conversion_limits(128 << 20, 2048).limits.max_archive_size,
        64 << 20
    );
}

fn message(message: &LogMessage) -> Message {
    Message {
        verbosity: message.level().label(),
        message: match message {
            LogMessage::CouldNotFetchResource(path, _) => {
                weavon_ast::join_text!("Could not fetch resource ", path)
            }
            other => other.text().into_string(),
        },
    }
}

fn template_value(value: JsonValue<'_>) -> Val {
    match value.kind() {
        JsonKind::Bool(value) => Val::Bool(value),
        JsonKind::String(value) => Val::text(value),
        JsonKind::Number(value) => Val::text(value),
        JsonKind::Array => Val::List(value.items().map(template_value).collect()),
        JsonKind::Object => {
            let mut out = weavon::templates::Context::new();
            for (key, value) in value.entries() {
                out.0.insert(key.to_owned(), template_value(value));
            }
            Val::Map(out)
        }
        JsonKind::Null => Val::Null,
    }
}

/// Compiles the template. The partials that it loads use the file budget
/// of the request, which the members of a batch share.
pub(crate) fn compile_template(
    custom: Option<&str>,
    format: &str,
    budget: &mut usize,
    context: &mut Context,
) -> Result<Option<Template>> {
    compile_template_with_mode(custom, format, false, budget, context)
}

/// Compiles the default template in native mode, stamping the native Weavon
/// generator meta tag for default HTML templates.
pub(crate) fn compile_native_default_template(
    format: &str,
    budget: &mut usize,
    context: &mut Context,
) -> Result<Option<Template>> {
    compile_template_with_mode(None, format, true, budget, context)
}

fn compile_template_with_mode(
    custom: Option<&str>,
    format: &str,
    native_generator: bool,
    budget: &mut usize,
    context: &mut Context,
) -> Result<Option<Template>> {
    let Some(raw) = custom.or_else(|| weavon_data::default_template(format)) else {
        return Ok(None);
    };
    let rewritten;
    let source = if custom.is_none()
        && native_generator
        && matches!(
            FormatId::from_name(format),
            Some(FormatId::Html | FormatId::Html5 | FormatId::Html4)
        ) {
        rewritten = raw.replacen(
            "<meta name=\"generator\" content=\"pandoc $pandoc-version$\" />",
            &weavon_ast::join_text!(
                "<meta name=\"generator\" content=\"weavon ",
                weavon::WEAVON_VERSION,
                "\" />"
            ),
            1,
        );
        rewritten.as_str()
    } else {
        raw
    };
    let name = if custom.is_some() {
        weavon_ast::join_text!("custom.", format)
    } else {
        weavon_ast::join_text!("templates/default.", format)
    };
    let max_depth = context.limits.max_nesting_depth;
    let mut load = |path: &str| -> Result<String> {
        let bytes = if custom.is_some()
            && let Some(path) = find_resource(context, path)
        {
            context.read_file_limited(&path, *budget)?
        } else {
            let name = path.rsplit('/').next().unwrap_or(path);
            weavon_data::data_file(&weavon_ast::join_text!("templates/", name))
                .filter(|bytes| bytes.len() <= *budget)
                .ok_or_else(|| Error::CouldNotFindDataFile(path.into_text()))?
                .to_vec()
        };
        *budget -= bytes.len();
        utf8(bytes)
    };
    Template::compile(&name, source, max_depth, &mut load)
        .map(Some)
        .map_err(|error| match error {
            CompileError::Partial(error) => error,
            other => Error::Template(weavon_ast::join_text!("'", other, "'").into()),
        })
}

/// Replaces an empty `<title></title>` in standalone HTML with the plain text
/// of the first heading in `<body>`, falling back to `"Document"`.
pub(crate) fn fill_empty_html_title(html: String) -> String {
    const EMPTY: &str = "<title></title>";
    if !html.contains(EMPTY) {
        return html;
    }
    let body = html
        .find("<body")
        .map_or(html.as_str(), |offset| html.at(offset..));
    let title = first_html_heading_text(body)
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "Document".to_owned());
    html.replacen(
        EMPTY,
        &weavon_ast::join_text!("<title>", title, "</title>"),
        1,
    )
}

fn first_html_heading_text(html: &str) -> Option<String> {
    let bytes = html.as_bytes();
    let mut i = 0;
    while i + 3 < bytes.len() {
        if bytes.copy_at(i) == b'<'
            && matches!(bytes[i + 1], b'h' | b'H')
            && matches!(bytes[i + 2], b'1'..=b'6')
            && matches!(bytes[i + 3], b'>' | b' ' | b'\t' | b'\n' | b'\r')
        {
            let level = bytes[i + 2];
            let open_end = html.at(i..).find('>')? + i + 1;
            let close_tag = weavon_ast::join_text!("</h", level as char, ">");
            let close_end = html
                .at(open_end..)
                .find(&close_tag)
                .or_else(|| html.at(open_end..).find(&close_tag.to_ascii_uppercase()))?;
            let inner = html.at(open_end..open_end + close_end);
            let stripped = strip_html_tags(inner);
            let trimmed = stripped.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
            i = open_end + close_end + close_tag.len();
            continue;
        }
        i += 1;
    }
    None
}

fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn utf8(bytes: Vec<u8>) -> Result<String> {
    String::from_utf8(bytes)
        .map_err(|_| Error::App("A virtual file is not valid UTF-8.".into_text()))
}

/// Finds a virtual file on the resource path. The names are POSIX paths on
/// each system, as the keys of the request files are.
pub(crate) fn find_resource(context: &mut Context, name: &str) -> Option<String> {
    if name.starts_with('/') {
        return context.host().file_exists(name).then(|| name.to_owned());
    }
    let paths = context.state.resource_path.clone();
    paths
        .iter()
        .map(|dir| {
            if dir.is_empty() || dir == "." {
                name.to_owned()
            } else {
                format!("{}/{name}", dir.trim_end_matches('/'))
            }
        })
        .find(|path| context.host().file_exists(path))
}

fn set_language(language: Option<&MetaValue>, context: &mut Context) {
    use weavon::citeproc::lang::{parse_lang, render_lang};

    let text = language.map(weavon_core::shared::stringify_meta);
    let table = text
        .as_deref()
        .filter(|tag| !tag.is_empty())
        .and_then(|tag| parse_lang(tag).ok())
        .and_then(|lang| {
            let full = render_lang(&lang);
            let base = lang.language.as_str();
            let script = lang
                .script
                .as_ref()
                .filter(|_| lang.region.is_some())
                .map(|script| weavon_ast::join_text!(base, "-", script));
            [Some(full.as_str()), script.as_deref(), Some(base)]
                .into_iter()
                .flatten()
                .find_map(weavon_data::terms::term_table)
        });
    context.set_translations(table.map(|table| {
        let mut map = std::collections::BTreeMap::new();
        for &(term, value) in table {
            map.insert(term.into_text(), value.into_text());
        }
        map
    }));
}

fn configure_highlighting(
    options: &mut weavon_core::WriterOptions,
    context: &mut Context,
) -> Result<()> {
    let Some(style) = options.highlight_style.as_deref() else {
        return Ok(());
    };
    if weavon_ast::is_name!(
        style,
        "pygments"
            | "tango"
            | "espresso"
            | "zenburn"
            | "kate"
            | "monochrome"
            | "breezedark"
            | "haddock"
    ) {
        return Ok(());
    }
    if style.ends_with(".theme")
        && let Some(path) = find_resource(context, style)
    {
        options.highlight_theme = Some(LoadedFile {
            path: style.into_text(),
            bytes: Arc::from(context.read_file_limited(&path, MAX_FILE_BYTES)?),
        });
        return Ok(());
    }
    Err(Error::Option(
        weavon_ast::join_text!("Unknown highlight-style ", style).into(),
    ))
}

fn markdown_reader(format: &str) -> bool {
    matches!(
        FormatId::from_name(format),
        Some(
            FormatId::Markdown
                | FormatId::MarkdownStrict
                | FormatId::MarkdownMmd
                | FormatId::MarkdownPhpextra
                | FormatId::MarkdownGithub
        )
    )
}

fn fragment_has_final_line(format: &str) -> bool {
    matches!(
        FormatId::from_name(format),
        Some(
            FormatId::Org
                | FormatId::Asciidoc
                | FormatId::Asciidoctor
                | FormatId::AsciidocLegacy
                | FormatId::Textile
                | FormatId::Context
                | FormatId::Muse
                | FormatId::T2t
                | FormatId::Vimdoc
                | FormatId::Haddock
        )
    )
}

fn image_extension(doc: &mut Pandoc, extension: &str) {
    if extension.is_empty() {
        return;
    }
    weavon_ast::walk::walk_inlines_mut(doc, |inline| {
        if let Inline::Image(b) = inline
            && !b.2.url.starts_with("data:")
            && !b
                .2
                .url
                .rsplit('/')
                .next()
                .is_some_and(|name| name.contains('.'))
        {
            let (_, _, target) = &mut **b;
            if !extension.starts_with('.') {
                target.url.push('.');
            }
            target.url.push_str(extension);
        }
    });
}

fn prepare_text(
    text: &str,
    from: &str,
    preserve_tabs: bool,
    tab_stop: i64,
    max_bytes: usize,
) -> Result<String> {
    let text = text
        .strip_prefix('\u{feff}')
        .unwrap_or(text)
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    if preserve_tabs
        || markdown_reader(from)
        || matches!(
            FormatId::from_name(from),
            Some(FormatId::T2t | FormatId::Man | FormatId::Tsv | FormatId::Mdoc | FormatId::Native)
        )
        || !text.contains('\t')
    {
        return Ok(text);
    }
    let tab_stop = usize::try_from(tab_stop).unwrap_or(0);
    if tab_stop == 0 {
        return Ok(text);
    }
    let mut output = String::new();
    let mut column = 0;
    for c in text.chars() {
        if c == '\t' {
            let spaces = tab_stop - column % tab_stop;
            if spaces > max_bytes.saturating_sub(output.len()) {
                return Err(Error::App(
                    "Tab expansion exceeds the input limit.".into_text(),
                ));
            }
            output.extend(std::iter::repeat_n(' ', spaces));
            column += spaces;
        } else {
            if c.len_utf8() > max_bytes.saturating_sub(output.len()) {
                return Err(Error::App(
                    "Tab expansion exceeds the input limit.".into_text(),
                ));
            }
            output.push(c);
            column = if c == '\n' { 0 } else { column + 1 };
        }
    }
    Ok(output)
}

// The registry reader removes four columns from indented Markdown code.
// Adjust the indentation before the reader measures it. A tab following
// fewer than tab_stop spaces is paragraph whitespace in the server oracle.
fn markdown_indentation(text: &str, tab_stop: i64, limit: usize) -> Result<String> {
    let tab_stop = usize::try_from(tab_stop).unwrap_or(4).clamp(1, 256);
    let mut result = String::new();
    let mut fence: Option<(u8, usize)> = None;
    for line in text.split_inclusive('\n') {
        let bare = line.trim_start_matches(' ');
        let spaces = line.len() - bare.len();
        let marker = bare
            .as_bytes()
            .first()
            .copied()
            .filter(|b| matches!(b, b'`' | b'~'));
        let marker = marker.map(|byte| (byte, bare.bytes().take_while(|&b| b == byte).count()));
        let in_fence = fence.is_some();
        if let Some((byte, count)) = fence {
            if marker.is_some_and(|(first, length)| {
                byte == first && length >= count && bare.at(length..).trim().is_empty()
            }) {
                fence = None;
            }
        } else if spaces < tab_stop && marker.is_some_and(|(_, count)| count >= 3) {
            fence = marker;
        }

        if in_fence || fence.is_some() || bare.trim().is_empty() || spaces == 0 {
            result.push_str(line);
        } else if spaces >= tab_stop {
            result.extend(std::iter::repeat_n(' ', 4));
            result.push_str(line.at(tab_stop..));
        } else {
            let indent = spaces.min(3);
            result.extend(std::iter::repeat_n(' ', indent));
            result.push_str(bare.trim_start_matches('\t'));
        }
        if result.len() > limit {
            return Err(Error::App(
                "Markdown indentation exceeds the input limit.".into_text(),
            ));
        }
    }
    Ok(result)
}

pub(crate) fn decode_base64(input: &str, limit: usize) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut accumulator = 0_u8;
    let mut bits = 0;
    let mut started = false;
    for byte in input.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' if started => break,
            _ => continue,
        };
        started = true;
        if bits >= 2 {
            if output.len() == limit {
                return Err(Error::App(
                    "Decoded Base64 exceeds the byte limit.".into_text(),
                ));
            }
            output.push((accumulator << (8 - bits)) | (value >> (bits - 2)));
            bits -= 2;
        } else {
            bits += 6;
        }
        accumulator = value;
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_padding_and_noise() -> Result<()> {
        for input in ["eA", "e!A==", "=eA", "eA==QQ==", "e A\n"] {
            assert_eq!(decode_base64(input, 1)?, b"x");
            assert!(decode_base64(input, 0).is_err());
        }
        assert_eq!(decode_base64("!!!", 0)?, b"");
        assert_eq!(decode_base64("Zm9vYmFy", 6)?, b"foobar");
        assert!(decode_base64("Zm9vYmFy", 5).is_err());
        Ok(())
    }

    #[test]
    fn virtual_file_budget_is_shared_across_members() -> Result<()> {
        let mut budget = 1;
        let mut params = Params::new("hi");
        params.files.push(("x", "eA=="));
        let deadline = Deadline::new(std::time::Duration::from_secs(5));
        convert(params, &mut budget, 500, 500, deadline, None)?;
        assert_eq!(budget, 0);
        let mut params = Params::new("bye");
        params.files.push(("y", "eA=="));
        assert!(convert(params, &mut budget, 500, 500, deadline, None).is_err());
        Ok(())
    }

    fn text(conversion: Conversion) -> String {
        conversion.encoded().0
    }

    /// Review Neon 1.3.5: the partials of a custom template use the shared
    /// file budget of a batch.
    #[test]
    fn template_partials_use_the_shared_file_budget() -> Result<()> {
        let deadline = Deadline::new(std::time::Duration::from_secs(5));
        let member = || {
            let mut params = Params::new("hi");
            params.reader.standalone = true;
            params.template = Some("[${p()}]");
            params.files.push(("p.html", "eA=="));
            params
        };
        let mut budget = 2;
        assert_eq!(
            text(convert(member(), &mut budget, 500, 500, deadline, None)?),
            "[x]"
        );
        assert_eq!(budget, 0);
        assert!(convert(member(), &mut budget, 500, 500, deadline, None).is_err());
        Ok(())
    }

    /// Review Neon 1.3.5: a resource path joins a virtual name with `/` on
    /// each system, as the keys of the request files are.
    #[test]
    fn a_resource_path_joins_virtual_names_with_a_slash() {
        let mut host = PureHost::default();
        host.files.insert("dir/a.txt".into(), b"a".to_vec());
        host.files.insert("/b.txt".into(), b"b".to_vec());
        let mut context = Context::new(Box::new(host));
        for dir in ["dir", "dir/"] {
            context.state.resource_path = vec!["other".into(), dir.into()];
            assert_eq!(
                find_resource(&mut context, "a.txt").as_deref(),
                Some("dir/a.txt")
            );
        }
        context.state.resource_path = vec!["/".into()];
        assert_eq!(
            find_resource(&mut context, "b.txt").as_deref(),
            Some("/b.txt")
        );
        assert_eq!(
            find_resource(&mut context, "/b.txt").as_deref(),
            Some("/b.txt")
        );
        assert_eq!(find_resource(&mut context, "c.txt"), None);
    }

    fn fragment(from: &str, to: &str, source: &str) -> Result<String> {
        let mut params = Params::new(source);
        params.from = from;
        params.to = to;
        let deadline = Deadline::new(std::time::Duration::from_secs(5));
        Ok(text(convert(
            params,
            &mut file_budget(),
            1 << 20,
            1 << 20,
            deadline,
            None,
        )?))
    }

    /// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> `pandoc-server` ends a Markdown fragment with a line end
    /// after an empty note.
    #[test]
    fn an_empty_note_ends_with_a_line_end() -> Result<()> {
        let source = r#"[Para [Str "a", Note []]]"#;
        for (to, expected) in [
            ("markdown", "a[^1]\n\n[^1]:\n"),
            ("markdown-footnotes", "a[1]\n\n[1]\n"),
            ("markdown_strict", "a[1]\n\n[1]\n"),
            ("markdown_phpextra", "a[^1]\n\n[^1]:\n"),
            ("markdown_mmd", "a[^1]\n\n[^1]:\n"),
            ("markdown_github", "a[^1]\n\n[^1]:\n"),
            ("markua", "a[^1]\n\n[^1]:\n"),
            ("plain", "a[1]\n\n[1]\n"),
            ("gfm", "a[^1]\n\n[^1]:\n"),
            ("commonmark", "a[1]\n\n[1]\n"),
            ("commonmark_x", "a[^1]\n\n[^1]:\n"),
        ] {
            assert_eq!(fragment("native", to, source)?, expected, "{to}");
        }
        assert_eq!(fragment("native", "markdown", "[Para []]")?, "");
        Ok(())
    }

    /// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> `pandoc-server` returns the raw CommonMark writer output,
    /// which has no final line end when a reference list ends the document.
    #[test]
    fn a_commonmark_fragment_keeps_the_writer_end() -> Result<()> {
        let source = r#"[Para [Link ("",[],[]) [Str "two"] ("http://e.x/2","")]]"#;
        let deadline = Deadline::new(std::time::Duration::from_secs(5));
        for to in ["gfm", "commonmark", "commonmark_x"] {
            let mut params = Params::new(source);
            params.from = "native";
            params.to = to;
            params.writer.reference_links = true;
            let output = text(convert(
                params,
                &mut file_budget(),
                1 << 20,
                1 << 20,
                deadline,
                None,
            )?);
            assert_eq!(output, "[two]\n\n  [two]: http://e.x/2", "{to}");
        }
        Ok(())
    }

    /// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> `pandoc-server` gives no line end after the `@end float`
    /// of a captioned table, also in a figure, and one line end after a
    /// table with no caption.
    #[test]
    fn a_captioned_texinfo_table_ends_at_the_float() -> Result<()> {
        let table = "<table><tr><td>x</td></tr></table>";
        assert_eq!(
            fragment(
                "html",
                "texinfo",
                "<table><caption>c</caption><tr><td>x</td></tr></table>"
            )?,
            "@node Top\n@top Top\n\n@float Table\n@multitable {x} \n@item \nx\n@end multitable\n@caption{c}\n@end float"
        );
        assert_eq!(
            fragment("html", "texinfo", table)?,
            "@node Top\n@top Top\n\n@multitable {x} \n@item \nx\n@end multitable\n"
        );
        let figure = format!("<figure>{table}<figcaption>fc</figcaption></figure>");
        assert_eq!(
            fragment("html", "texinfo", &figure)?,
            "@node Top\n@top Top\n\n@float Table\n@multitable {x} \n@item \nx\n@end multitable\n@caption{fc}\n@end float"
        );
        Ok(())
    }

    /// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> `pandoc-server` reads Markdown with the same result with
    /// and without `preserve-tabs`. The flag changes only the other readers.
    #[test]
    fn preserve_tabs_does_not_change_markdown() -> Result<()> {
        let deadline = Deadline::new(std::time::Duration::from_secs(5));
        let native = |source: &'static str, preserve_tabs: bool| -> Result<String> {
            let mut params = Params::new(source);
            params.to = "native";
            params.preserve_tabs = preserve_tabs;
            Ok(text(convert(
                params,
                &mut file_budget(),
                1 << 20,
                1 << 20,
                deadline,
                None,
            )?))
        };
        for (source, expected) in [
            (
                "a\n\n \tcode\n",
                "[ Para [ Str \"a\" ] , Para [ Str \"code\" ] ]",
            ),
            ("\tx\ty\n", "[ CodeBlock ( \"\" , [] , [] ) \"x\\ty\" ]"),
        ] {
            assert_eq!(native(source, false)?, expected);
            assert_eq!(native(source, true)?, expected);
        }
        Ok(())
    }
}
