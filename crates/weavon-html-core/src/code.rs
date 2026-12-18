use super::*;

/// Writes a simple unhighlighted `<pre[ class="..."]><code>...</code></pre>` block in `"s"`,
/// reusing `code_buf` to avoid intermediate escaping allocations.
pub fn write_plain_code_block_fast(
    out: &mut Sink,
    code_buf: &mut String,
    class: Option<&str>,
    code: &str,
    wraps: bool,
    _limit: usize,
) {
    let buffered_open = !wraps && class.is_none_or(is_plain_attr_val);
    if !code.is_empty() {
        code_buf.clear();
        code_buf.reserve(code.len() + 48);
        if buffered_open {
            match class {
                Some(c) => {
                    code_buf.push_str("<pre class=\"");
                    code_buf.push_str(c);
                    code_buf.push_str("\"><code>");
                }
                None => code_buf.push_str("<pre><code>"),
            }
        }
        let mut all_ascii = true;
        let mut has_nl = false;
        let mut last_nl = 0usize;
        let bytes = code.as_bytes();
        let mut start = 0usize;
        for (idx, &b) in bytes.iter().enumerate() {
            let f = TEXT_FLAGS[usize::from(b)];
            if (f & CODE_ESCAPE_MASK) == 0 {
                continue;
            }
            match b {
                b'\n' => {
                    code_buf.push_str(code.at(start..=idx));
                    has_nl = true;
                    last_nl = code_buf.len();
                    start = idx + 1;
                }
                b'&' | b'<' | b'>' | b'"' | b'\'' => {
                    let esc = match b {
                        b'&' => "&amp;",
                        b'<' => "&lt;",
                        b'>' => "&gt;",
                        b'"' => "&quot;",
                        _ => "&#39;",
                    };
                    code_buf.push_str(code.at(start..idx));
                    code_buf.push_str(esc);
                    start = idx + 1;
                }
                _ => {
                    all_ascii = false;
                }
            }
        }
        code_buf.push_str(code.at(start..));
        code_buf.push_str("</code></pre>");
        if buffered_open {
            if all_ascii {
                if has_nl {
                    out.text_ascii_multiline(code_buf, code_buf.len() - last_nl);
                } else {
                    out.text_sized(code_buf, code_buf.len());
                }
                return;
            }
        } else {
            if let Some(c) = class {
                write_tag_attrs_str(out, "pre", &[("class", c)], "\">");
            } else {
                out.text_sized("<pre>", 5);
            }
            out.text_sized("<code>", 6);
            out.open_flush();
            if all_ascii {
                if has_nl {
                    out.text_ascii_multiline(code_buf, code_buf.len() - last_nl);
                } else {
                    out.text_sized(code_buf, code_buf.len());
                }
            } else {
                out.text(code_buf);
            }
            out.close();
            return;
        }
    }
    match class {
        Some(class) => write_tag_attrs_str(out, "pre", &[("class", class)], "\">"),
        None => out.text_sized("<pre>", 5),
    }
    out.text_sized("<code>", 6);
    out.open_flush();
    out.text_parts(&[&escape_attribute_borrowed(code), "</code></pre>"]);
    out.close();
}

/// Fast path for rendering a standard HTML5 syntax-highlighted code block
/// (`<div class="sourceCode" id="..."><pre class="sourceCode LANG"><code ...>...</code></pre></div>`)
/// directly in `weavon-html-core` (`"s"`).
///
/// # Errors
///
/// Returns any highlighter error string from [`stream_html_fast`].
#[allow(
    clippy::too_many_arguments,
    reason = "the sink, the buffers, the highlighter session and the block text are separate inputs"
)]
pub fn write_highlighted_block_html5_fast<'s>(
    out: &mut Sink,
    code_buf: &mut String,
    id: &str,
    class: &str,
    registry: &'s Registry,
    syntax: &'s Syntax,
    session: &mut SliceSession<'s>,
    code: &str,
    depth: usize,
) -> Result<(), String> {
    let mut line_prefix_buf = [0u8; 64];
    let line_prefix: Cow<'_, str> = if id.is_empty() {
        Cow::Borrowed("")
    } else if id.len() < line_prefix_buf.len() {
        line_prefix_buf[..id.len()].copy_from_slice(id.as_bytes());
        line_prefix_buf[id.len()] = b'-';
        Cow::Borrowed(std::str::from_utf8(&line_prefix_buf[..id.len() + 1]).unwrap_or_default())
    } else {
        Cow::Owned(weavon_ast::join_text!(id, "-"))
    };
    code_buf.clear();
    code_buf.reserve(code.len().saturating_mul(4) + 128);
    code_buf.push_str("<code class=\"sourceCode ");
    for b in syntax.short_name().bytes() {
        let lc = b.to_ascii_lowercase();
        match lc {
            b'&' => code_buf.push_str("&amp;"),
            b'<' => code_buf.push_str("&lt;"),
            b'>' => code_buf.push_str("&gt;"),
            b'"' => code_buf.push_str("&quot;"),
            b'\'' => code_buf.push_str("&#39;"),
            _ => code_buf.push(char::from(lc)),
        }
    }
    code_buf.push_str("\">");
    let _ = stream_html_fast(
        code_buf,
        Some(HtmlVersion::Html5),
        &line_prefix,
        1,
        false,
        registry,
        Some(syntax),
        Some(session),
        code,
        depth,
    )?;
    code_buf.push_str("</code>");
    write_tag_attrs_str(out, "div", &[("class", "sourceCode"), ("id", id)], "\">");
    let mut pre_buf = [0u8; 64];
    const SRC_PREFIX: &[u8] = b"sourceCode ";
    let pre_class: Cow<'_, str> = if SRC_PREFIX.len() + class.len() <= pre_buf.len() {
        pre_buf[..SRC_PREFIX.len()].copy_from_slice(SRC_PREFIX);
        pre_buf
            .at_mut(SRC_PREFIX.len()..SRC_PREFIX.len() + class.len())
            .copy_from_slice(class.as_bytes());
        Cow::Borrowed(
            std::str::from_utf8(&pre_buf[..SRC_PREFIX.len() + class.len()]).unwrap_or_default(),
        )
    } else {
        Cow::Owned(weavon_ast::join_text!("sourceCode ", class))
    };
    write_tag_attrs_str(out, "pre", &[("class", pre_class.as_ref())], "\">");
    const CLOSE: &str = "</pre></div>";
    code_buf.push_str(CLOSE);
    out.text_sized(code_buf, CLOSE.len());
    Ok(())
}

pub(super) struct CodeHtml<'a> {
    pub(super) out: &'a mut String,
    pub(super) escaped_prefix: &'a str,
    pub(super) start_number: i64,
    pub(super) number_lines: bool,
    pub(super) version: Option<HtmlVersion>,
    pub(super) line: Option<usize>,
    pub(super) token: Option<TokenType>,
    pub(super) all_printable_ascii: bool,
    pub(super) last_nl_pos: usize,
}

impl CodeHtml<'_> {
    pub(super) fn advance_to(&mut self, target: usize) -> bool {
        // The oracle stops at the last number representable by its integer type.
        let last = self
            .version
            .map_or(u64::MAX, |_| i64::MAX.abs_diff(self.start_number));
        let next = self.line.map_or(0, |line| line + 1);
        for line in next..=target.min(usize::try_from(last).unwrap_or(usize::MAX)) {
            if self.line.is_some() {
                self.close_line();
                self.out.push('\n');
                self.last_nl_pos = self.out.len();
            }
            self.line = Some(line);
            if let Some(version) = self.version {
                let number = self.start_number.wrapping_add(line as i64);
                let mut num_buf = [0u8; 21];
                let num_str =
                    std::str::from_utf8(fmt_i64(&mut num_buf, number)).unwrap_or_default();
                self.out
                    .reserve(self.escaped_prefix.len() * 2 + num_str.len() * 2 + 64);
                self.out.push_str("<span id=\"");
                self.out.push_str(self.escaped_prefix);
                self.out.push_str(num_str);
                self.out.push_str("\"><a href=\"#");
                self.out.push_str(self.escaped_prefix);
                self.out.push_str(num_str);
                if version == HtmlVersion::Html5 && !self.number_lines {
                    self.out
                        .push_str("\" aria-hidden=\"true\" tabindex=\"-1\"></a>");
                } else {
                    self.out.push('"');
                    if version == HtmlVersion::Html5 && self.number_lines {
                        self.out.push_str(" aria-label=\"");
                        self.out.push_str(num_str);
                        self.out.push('"');
                    }
                    if !self.number_lines {
                        self.out.push_str(" tabindex=\"-1\"");
                    }
                    self.out.push_str("></a>");
                }
            }
        }
        self.line == Some(target)
    }

    pub(super) fn token(&mut self, line: usize, kind: TokenType, text: &str) {
        if self.line != Some(line) && !self.advance_to(line) {
            return;
        }
        if self.token != Some(kind) {
            self.close_token();
            // An empty token can end the previous span.
            if text.is_empty() {
                return;
            }
            let open = token_span_open(kind);
            if !open.is_empty() {
                self.out.push_str(open);
            }
            self.token = Some(kind);
        }
        escape_html(self.out, text, &mut self.all_printable_ascii);
    }

    fn close_token(&mut self) {
        if self
            .token
            .take()
            .is_some_and(|kind| kind != TokenType::Normal)
        {
            self.out.push_str("</span>");
        }
    }

    pub(super) fn close_line(&mut self) {
        self.close_token();
        if self.version.is_some() {
            self.out.push_str("</span>");
        }
    }
}

fn token_span_open(kind: TokenType) -> &'static str {
    match kind {
        TokenType::Keyword => "<span class=\"kw\">",
        TokenType::DataType => "<span class=\"dt\">",
        TokenType::DecVal => "<span class=\"dv\">",
        TokenType::BaseN => "<span class=\"bn\">",
        TokenType::Float => "<span class=\"fl\">",
        TokenType::Char => "<span class=\"ch\">",
        TokenType::String => "<span class=\"st\">",
        TokenType::Comment => "<span class=\"co\">",
        TokenType::Other => "<span class=\"ot\">",
        TokenType::Alert => "<span class=\"al\">",
        TokenType::Function => "<span class=\"fu\">",
        TokenType::RegionMarker => "<span class=\"re\">",
        TokenType::Error => "<span class=\"er\">",
        TokenType::Constant => "<span class=\"cn\">",
        TokenType::SpecialChar => "<span class=\"sc\">",
        TokenType::VerbatimString => "<span class=\"vs\">",
        TokenType::SpecialString => "<span class=\"ss\">",
        TokenType::Import => "<span class=\"im\">",
        TokenType::Documentation => "<span class=\"do\">",
        TokenType::Annotation => "<span class=\"an\">",
        TokenType::CommentVar => "<span class=\"cv\">",
        TokenType::Variable => "<span class=\"va\">",
        TokenType::ControlFlow => "<span class=\"cf\">",
        TokenType::Operator => "<span class=\"op\">",
        TokenType::BuiltIn => "<span class=\"bu\">",
        TokenType::Extension => "<span class=\"ex\">",
        TokenType::Preprocessor => "<span class=\"pp\">",
        TokenType::Attribute => "<span class=\"at\">",
        TokenType::Information => "<span class=\"in\">",
        TokenType::Warning => "<span class=\"wa\">",
        TokenType::Normal => "",
    }
}

#[inline]
pub(super) fn escape_html(out: &mut String, text: &str, all_printable_ascii: &mut bool) {
    if (text_flags(text) & CODE_ESCAPE_MASK) == 0 {
        out.push_str(text);
        return;
    }
    let bytes = text.as_bytes();
    let mut start = 0;
    for (index, &byte) in bytes.iter().enumerate() {
        if (TEXT_FLAGS[usize::from(byte)] & CODE_ESCAPE_MASK) == 0 {
            continue;
        }
        let escaped = match byte {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            b'\'' => "&#39;",
            _ => {
                *all_printable_ascii = false;
                continue;
            }
        };
        out.push_str(text.get(start..index).unwrap_or_default());
        out.push_str(escaped);
        start = index + 1;
    }
    out.push_str(text.get(start..).unwrap_or_default());
}
