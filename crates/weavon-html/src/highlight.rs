//! Syntax highlighting of `CodeBlock` and `Code` elements with
//! `weavon-highlight`, as <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> does with skylighting.

use crate::Version;
use crate::html::{Attrs, Html};
use weavon_ast::slicing::CellExt as _;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::{Attr, Text};
use weavon_core::{Context, Error, LogMessage, Result};
use weavon_highlight::{
    FormatOptions, HighlightError, HtmlVersion, MAX_THEME_BYTES, Registry, SliceSession,
    SourceLine, Style, Syntax, html_block, html_inline,
};
use weavon_html_core::stream_html_fast;

/// Reads the highlight style of the options: a built-in style name or a
/// KDE theme file, reusing pre-loaded bytes when provided or reading through
/// the context.
pub(crate) fn load_style(
    name: &str,
    preloaded: Option<&weavon_core::LoadedFile>,
    context: &mut Context,
) -> Result<Style> {
    if let Some(style) = Style::builtin(name) {
        return Ok(style);
    }
    let owned;
    let bytes: &[u8] = if let Some(file) = preloaded
        && file.path == name
    {
        &file.bytes
    } else {
        owned = context.read_file_limited(name, MAX_THEME_BYTES)?;
        &owned
    };
    std::str::from_utf8(bytes)
        .ok()
        .and_then(|text| Style::from_json(text).ok())
        .ok_or_else(|| {
            Error::Option(weavon_ast::join_text!("Could not read highlighting theme ", name).into())
        })
}

impl Html<'_> {
    /// Highlights code with the classes of `attr`. A highlighter error
    /// gives a warning and `None`, as Pandoc gives plain code then.
    ///
    /// # Errors
    ///
    /// Returns the deadline error of the context when the conversion
    /// deadline passes during highlighting.
    fn highlight<T>(
        &mut self,
        attr: &Attr,
        code: &str,
        id: &str,
        streamed: impl for<'s> FnOnce(
            &FormatOptions,
            &'s Registry,
            Option<&'s Syntax>,
            Option<&mut SliceSession<'s>>,
        ) -> std::result::Result<T, String>,
        owned: impl FnOnce(&FormatOptions, &[SourceLine]) -> T,
    ) -> Result<Option<T>> {
        if self.options.highlight_style.is_none() {
            return Ok(None);
        }
        let use_embedded = self.registry.is_none();
        // The slice tokenizer has no deadline parameter.
        let result = if self.deadline.is_some() {
            let registry = self
                .registry
                .as_ref()
                .unwrap_or_else(|| Registry::embedded());
            registry
                .highlight_classes_with_deadline(&attr.classes, code, self.max_depth, self.deadline)
                .map(|result| {
                    result.map(|highlighted| {
                        let opts = self.format_options(attr, id, &highlighted.language);
                        owned(&opts, &highlighted.lines)
                    })
                })
        } else if use_embedded {
            let registry = Registry::embedded();
            let syntax = registry.lookup_classes(&attr.classes);
            if syntax.is_none()
                && !attr
                    .classes
                    .iter()
                    .any(|c| c == "numberLines" || c == "number-lines")
            {
                return Ok(None);
            }
            let language =
                syntax.map_or_else(String::new, |syntax| syntax.short_name().to_lowercase());
            let opts = self.format_options(attr, id, &language);
            let session = self
                .highlight_session
                .get_or_insert_with(|| SliceSession::new(registry));
            Some(streamed(&opts, registry, syntax, Some(session)).map_err(HighlightError::Failed))
        } else {
            let registry = self
                .registry
                .as_ref()
                .unwrap_or_else(|| Registry::embedded());
            let syntax = registry.lookup_classes(&attr.classes);
            if syntax.is_none()
                && !attr
                    .classes
                    .iter()
                    .any(|c| c == "numberLines" || c == "number-lines")
            {
                return Ok(None);
            }
            let language =
                syntax.map_or_else(String::new, |syntax| syntax.short_name().to_lowercase());
            let opts = self.format_options(attr, id, &language);
            Some(streamed(&opts, registry, syntax, None).map_err(HighlightError::Failed))
        };
        match result {
            None => Ok(None),
            Some(Ok(highlighted)) => {
                self.wrote_highlighting = true;
                Ok(Some(highlighted))
            }
            // The highlighter stops only after the deadline, so the check
            // gives the deadline error of the context.
            Some(Err(HighlightError::DeadlinePassed)) => {
                Context::check_deadline_at(self.deadline).map(|()| None)
            }
            Some(Err(HighlightError::Failed(error))) => {
                self.warnings
                    .write_ref()
                    .push(LogMessage::CouldNotHighlight(Text::from(error)));
                Ok(None)
            }
        }
    }

    fn format_options(&self, attr: &Attr, id: &str, language: &str) -> FormatOptions {
        let start_from = attr
            .attributes
            .iter()
            .find(|(key, _)| key == "startFrom")
            .map(|(_, value)| [("startFrom".to_owned(), value.to_string())]);
        let key_values = start_from.as_ref().map_or(&[][..], |pair| pair.as_slice());
        let mut opts = FormatOptions::from_attr(id, &[], key_values, language);
        if !attr.classes.is_empty() {
            opts.number_lines = attr
                .classes
                .iter()
                .any(|c| c == "numberLines" || c == "number-lines");
            opts.container_classes = attr.classes.iter().map(|c| c.to_string()).collect();
        }
        opts
    }

    /// Writes a highlighted code block. Returns `false` for plain code,
    /// which the caller writes. `id` is the identifier of the block without
    /// the prefix: its own or `cbN`. `extra` are attributes of the caller
    /// after those of the block.
    pub(crate) fn highlighted_block(
        &mut self,
        attr: &Attr,
        code: &str,
        id: &str,
        extra: &Attrs,
    ) -> Result<bool> {
        if self.options.highlight_style.is_none() {
            return Ok(false);
        }
        // Fast path for the common case: embedded registry, no deadline,
        // HTML5, no id-prefix, single non-special language class, no extra
        // attributes. Reuses `self.code_buf` and avoids allocating
        // `FormatOptions`, `HtmlBlock`, and wrapper attribute vectors.
        if self.deadline.is_none()
            && self.registry.is_none()
            && self.html5()
            && !self.epub()
            && self.options.identifier_prefix.is_empty()
            && attr.attributes.is_empty()
            && extra.is_empty()
            && let [class] = attr.classes.as_slice()
            && class != "sourceCode"
            && class != "numberLines"
            && class != "number-lines"
        {
            let registry = Registry::embedded();
            let syntax = if let Some((cached_class, cached_syntax)) = &self.last_highlight_syntax
                && cached_class.as_str() == class.as_str()
            {
                *cached_syntax
            } else {
                let found = registry.lookup_classes(&attr.classes);
                self.last_highlight_syntax = Some((class.clone(), found));
                found
            };
            let Some(syntax) = syntax else {
                return Ok(false);
            };
            if !syntax.short_name().is_empty()
                && syntax
                    .short_name()
                    .bytes()
                    .all(|b| (0x20..=0x7e).contains(&b))
            {
                let mut code_buf = std::mem::take(&mut self.code_buf);
                let depth = self.max_depth;
                let session = self
                    .highlight_session
                    .get_or_insert_with(|| SliceSession::new(registry));
                let res = weavon_html_core::write_highlighted_block_html5_fast(
                    &mut self.out,
                    &mut code_buf,
                    id,
                    class.as_str(),
                    registry,
                    syntax,
                    session,
                    code,
                    depth,
                );
                self.code_buf = code_buf;
                if let Err(error) = res {
                    self.warnings
                        .write_ref()
                        .push(LogMessage::CouldNotHighlight(Text::from(error)));
                    return Ok(false);
                }
                self.wrote_highlighting = true;
                return Ok(true);
            }
        }
        let id = self.prefixed(id);
        let version = match self.version {
            Version::Html4 | Version::Epub2 => HtmlVersion::Html4,
            Version::Html5 | Version::Epub3 => HtmlVersion::Html5,
        };
        let depth = self.max_depth;
        let Some(block) = self.highlight(
            attr,
            code,
            &id,
            |opts, registry, syntax, session| {
                let mut block = html_block(opts, &[], version);
                block.code.truncate_at(block.code.len() - "</code>".len());
                block.code.reserve(code.len().saturating_mul(3) + 64);
                stream_html(
                    &mut block.code,
                    Some(version),
                    opts,
                    registry,
                    syntax,
                    session,
                    code,
                    depth,
                )?;
                block.code.push_str("</code>");
                Ok(block)
            },
            |opts, lines| html_block(opts, lines, version),
        )?
        else {
            return Ok(false);
        };
        let mut div = block.div;
        div.push(("id".to_owned(), id));
        if !attr.attributes.is_empty() {
            div.extend(self.key_values(&attr.attributes));
        }
        if !extra.is_empty() {
            div.extend(extra.iter().cloned());
        }
        self.open("div", &div);
        self.open("pre", &block.pre);
        // Wrapping counts the closing tags and any closing container tag that
        // follows on the same line (such as `</td>`). The highlighted code
        // does not contribute to the width of the opening tag.
        const CLOSE: &str = "</pre></div>";
        if !block.code.is_empty() {
            self.out.text_sized(&block.code, 0);
        }
        self.out.text_sized(CLOSE, CLOSE.len());
        Ok(true)
    }

    /// Writes highlighted inline code. Returns `false` for plain code,
    /// which the caller writes.
    pub(crate) fn highlighted_code(
        &mut self,
        attr: &Attr,
        code: &str,
        variable: bool,
    ) -> Result<bool> {
        let depth = self.max_depth;
        let Some(inline) = self.highlight(
            attr,
            code,
            "",
            |opts, registry, syntax, session| {
                let mut inline = html_inline(opts, &[]);
                stream_html(
                    &mut inline.content,
                    None,
                    opts,
                    registry,
                    syntax,
                    session,
                    code,
                    depth,
                )?;
                Ok(inline)
            },
            html_inline,
        )?
        else {
            return Ok(false);
        };
        let mut attrs = Attrs::new();
        if !attr.id.is_empty() {
            attrs.push(("id".to_owned(), self.prefixed(&attr.id)));
        }
        attrs.extend(self.key_values(&attr.attributes));
        if variable {
            self.open("var", &attrs);
            self.text_element("code", &inline.attributes, &inline.content);
            self.close("var");
        } else {
            let mut code_attrs = inline.attributes;
            code_attrs.extend(attrs);
            self.text_element("code", &code_attrs, &inline.content);
        }
        Ok(true)
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "the output, the highlighter registry and the session are separate inputs"
)]
fn stream_html<'s>(
    out: &mut String,
    version: Option<HtmlVersion>,
    opts: &FormatOptions,
    registry: &'s Registry,
    syntax: Option<&'s Syntax>,
    session: Option<&mut SliceSession<'s>>,
    code: &str,
    depth: usize,
) -> std::result::Result<(), String> {
    stream_html_fast(
        out,
        version,
        &opts.line_id_prefix,
        opts.start_number,
        opts.number_lines,
        registry,
        syntax,
        session,
        code,
        depth,
    )
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use weavon_ast::{Block, Inline, Pandoc};
    use weavon_core::{Context, LoadedFile, PureHost, WrapOption, WriterOptions};
    use weavon_templates::Template;

    use crate::Version;
    use crate::html::{Html, write};

    fn loaded(path: &str, bytes: &[u8]) -> LoadedFile {
        LoadedFile {
            path: path.into(),
            bytes: bytes.into(),
        }
    }

    const TINY: &str = r#"<language name="Tiny" extensions="*.tiny"><highlighting>
<list name="kw"><item>let</item></list>
<contexts><context name="Normal" attribute="Normal Text"><keyword attribute="Keyword" String="kw"/></context></contexts>
<itemDatas><itemData name="Normal Text" defStyleNum="dsNormal"/><itemData name="Keyword" defStyleNum="dsKeyword"/></itemDatas>
</highlighting></language>"#;

    fn code_block(id: &str, classes: &[&str], code: &str) -> Block {
        let classes = classes.iter().map(|c| weavon_ast::Text::new(c)).collect();
        Block::code_block(weavon_ast::Attr::new(id, classes, Vec::new()), code.into())
    }

    fn doc(blocks: Vec<Block>) -> Pandoc {
        Pandoc {
            meta: Default::default(),
            blocks,
        }
    }

    fn css_template() -> Template {
        let mut load = |_: &str| -> Result<String, &str> { Err("no partial") };
        let source = "$if(highlighting-css)$$highlighting-css$$else$none$endif$";
        Template::compile("t", source, 64, &mut load).unwrap()
    }

    #[test]
    fn code_blocks_without_an_identifier_count_for_the_line_identifiers() {
        // `pandoc -t html` gives `cb2` to the second block, also when the
        // first block is not highlighted, and keeps the own identifier.
        let blocks = vec![
            code_block("", &[], "a"),
            code_block("", &["rust"], "x"),
            code_block("k", &["rust"], "y"),
            code_block("", &["rust"], "z"),
        ];
        let html = write(
            &doc(blocks),
            &WriterOptions::default(),
            &mut Context::pure(),
            Version::Html5,
        )
        .unwrap();
        assert!(
            html.starts_with("<pre><code>a</code></pre>\n<div class=\"sourceCode\" id=\"cb2\">")
        );
        assert!(html.contains("<span id=\"k-1\">"));
        assert!(html.contains("<span id=\"cb3-1\">"));
    }

    #[test]
    fn highlighting_off_gives_plain_code() {
        let mut options = WriterOptions::default();
        options.highlight_style = None;
        let blocks = vec![code_block("", &["rust"], "fn x")];
        let html = write(&doc(blocks), &options, &mut Context::pure(), Version::Html5).unwrap();
        assert_eq!(html, "<pre class=\"rust\"><code>fn x</code></pre>");
    }

    #[test]
    fn inline_variable_wraps_highlighted_code() {
        let attr =
            weavon_ast::Attr::new("number", vec!["variable".into(), "python".into()], vec![]);
        let document = doc(vec![Block::Para(vec![Inline::code(attr, "24".into())])]);
        let mut options = WriterOptions::default();
        options.wrap_text = WrapOption::WrapNone;
        let html = write(&document, &options, &mut Context::pure(), Version::Html5).unwrap();
        assert_eq!(
            html,
            r#"<p><var id="number"><code class="sourceCode python variable"><span class="dv">24</span></code></var></p>"#,
        );
        options.highlight_style = None;
        let html = write(&document, &options, &mut Context::pure(), Version::Html5).unwrap();
        assert_eq!(html, r#"<p><var id="number" class="python">24</var></p>"#);
    }

    #[test]
    fn highlighted_pre_wraps_at_the_oracle_column() {
        let code = "define(`greeting', `Hello, $1!')dnl\ngreeting(`world')";
        for (columns, id_length, wraps) in [
            (48, 3, true),
            (72, 3, false),
            (72, 4, true),
            (100, 31, false),
            (100, 32, true),
        ] {
            let document = doc(vec![code_block(&"a".repeat(id_length), &["m4"], code)]);
            for mode in [
                WrapOption::WrapAuto,
                WrapOption::WrapNone,
                WrapOption::WrapPreserve,
            ] {
                let mut options = WriterOptions::default();
                options.columns = columns;
                options.wrap_text = mode;
                let html =
                    write(&document, &options, &mut Context::pure(), Version::Html5).unwrap();
                let gap = if wraps && mode == WrapOption::WrapAuto {
                    "\n"
                } else {
                    " "
                };
                assert!(html.contains(&format!("<pre{gap}class=\"sourceCode m4\"><code")));
            }
        }
    }

    /// Review Neon 1.3.3: the tokenizer stops at the conversion deadline.
    /// The test calls the highlighter directly, because `write` also checks
    /// the deadline after the render.
    #[test]
    fn an_expired_deadline_stops_highlighting() {
        let options = WriterOptions::default();
        let attr = weavon_ast::Attr::new("", vec!["rust".into()], vec![]);
        let mut context = Context::pure();
        let mut html = Html::new(&options, Version::Html5, &context, 1);
        assert!(html.highlighted_code(&attr, "fn x() {}", false).unwrap());
        context.set_deadline(Some(std::time::Instant::now()));
        let mut html = Html::new(&options, Version::Html5, &context, 1);
        let error = html
            .highlighted_code(&attr, "fn x() {}", false)
            .unwrap_err();
        assert_eq!(error.to_string(), "The conversion deadline passed.");
        assert!(!html.wrote_highlighting);
    }

    #[test]
    fn streaming_matches_the_deadline_path() {
        let options = WriterOptions::default();
        for version in [Version::Html4, Version::Html5] {
            for classes in [&["rust"][..], &["rust", "number-lines"], &["numberLines"]] {
                for start in ["-2", "9223372036854775807"] {
                    let attr = weavon_ast::Attr::new(
                        "quote'\"&",
                        classes.iter().map(|class| (*class).into()).collect(),
                        vec![("startFrom".into(), start.into())],
                    );
                    for code in ["", "\n\n", "\nlet x = \"<&é'\";\r\n\n// End\n\n"] {
                        let input = doc(vec![
                            Block::code_block(attr.clone(), code.into()),
                            Block::Para(vec![Inline::code(attr.clone(), code.into())]),
                        ]);
                        let mut context = Context::pure();
                        let streamed = write(&input, &options, &mut context, version).unwrap();
                        context.set_deadline(Some(
                            std::time::Instant::now() + std::time::Duration::from_secs(30),
                        ));
                        let owned = write(&input, &options, &mut context, version).unwrap();
                        assert_eq!(streamed, owned, "{classes:?} {start} {code:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_css_variable_needs_highlighted_code() {
        let mut options = WriterOptions::default();
        options.template = Some(css_template());
        let plain = vec![code_block("", &["nosuch"], "x")];
        let html = write(&doc(plain), &options, &mut Context::pure(), Version::Html5).unwrap();
        assert_eq!(html, "none");
        let inline = vec![Block::Para(vec![Inline::code(
            weavon_ast::Attr::new("", vec!["rust".into()], Vec::new()),
            "x".into(),
        )])];
        let html = write(&doc(inline), &options, &mut Context::pure(), Version::Html5).unwrap();
        assert!(html.starts_with("html { -webkit-text-size-adjust: 100%; }"));
    }

    #[test]
    fn loaded_syntax_definitions_need_no_file_and_themes_are_read_through_the_context() {
        let mut host = PureHost::default();
        host.files.insert(
            "a.theme".into(),
            br##"{"text-styles": {"Keyword": {"text-color": "#112233"}}}"##.to_vec(),
        );
        let mut options = WriterOptions::default();
        options.syntax_definitions = vec![loaded("/dev/stdin", TINY.as_bytes())];
        options.highlight_style = Some("a.theme".into());
        options.template = Some(css_template());
        let mut context = Context::new(Box::new(host));
        let blocks = vec![code_block("", &["tiny"], "let x")];
        let css = write(&doc(blocks.clone()), &options, &mut context, Version::Html5).unwrap();
        assert!(css.contains("code span.kw { color: #112233; } /* Keyword */"));
        options.template = None;
        let html = write(&doc(blocks), &options, &mut Context::pure(), Version::Html5).unwrap();
        assert!(html.contains("<span class=\"kw\">let</span> x"));

        options.template = Some(css_template());
        options.highlight_style = Some("missing.theme".into());
        let blocks = vec![code_block("", &["tiny"], "let x")];
        let error =
            write(&doc(blocks), &options, &mut Context::pure(), Version::Html5).unwrap_err();
        assert_eq!(error.exit_code(), 1);
    }

    #[test]
    fn a_bad_syntax_definition_is_a_syntax_map_error() {
        let mut options = WriterOptions::default();
        options.syntax_definitions = vec![loaded("foo.xml", b"<foo/>")];
        let error = write(
            &doc(Vec::new()),
            &options,
            &mut Context::pure(),
            Version::Html5,
        )
        .unwrap_err();
        assert_eq!(error.exit_code(), 67);
    }

    #[test]
    fn multiline_highlighted_code_in_table_cell_keeps_closing_td_in_wrap_lookahead() {
        use weavon_ast::{
            Alignment, Attr, Cell, ColSpec, ColWidth, Row, Table, TableBody, TableHead,
        };

        let cell_code = Block::code_block(
            Attr::new(
                "",
                vec!["python".into()],
                vec![("title".into(), "a \"q\" \\b".into())],
            ),
            "line1\nline2".into(),
        );
        let table = Block::Table(Box::new(Table {
            col_specs: vec![ColSpec {
                align: Alignment::AlignDefault,
                width: ColWidth::ColWidthDefault,
            }],
            head: TableHead::default(),
            bodies: vec![TableBody {
                body: vec![Row {
                    attr: Attr::default(),
                    cells: vec![Cell {
                        attr: Attr::default(),
                        align: Alignment::AlignCenter,
                        row_span: 1,
                        col_span: 1,
                        content: vec![cell_code],
                    }],
                }],
                ..TableBody::default()
            }],
            ..Table::default()
        }));
        let mut options = WriterOptions::default();
        options.columns = 72;
        options.wrap_text = WrapOption::WrapAuto;
        options.highlight_style = Some("pygments".into());
        let html = write(
            &doc(vec![table]),
            &options,
            &mut Context::pure(),
            Version::Html5,
        )
        .expect("render table");
        assert!(
            html.contains("title=\"a &quot;q&quot; \\b\"><pre\nclass=\"sourceCode python\">"),
            "expected <pre> to wrap before class attribute when </td> pushes line past 72 columns: {html}"
        );
    }
}
