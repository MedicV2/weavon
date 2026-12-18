//! Streaming syntax-highlighted LaTeX code emission.

use weavon_ast::slicing::SliceExt as _;
use weavon_highlight::{Registry, SliceSession, Syntax, TokenType, tokenize_slices};

/// Lookup table for bytes needing LaTeX escaping in `Highlighting` / `\VERB`.
/// Bit 0 = always escaped; Bit 1 = escaped only in inline `\VERB|...|` (`|`).
const ESCAPE_FLAG: [u8; 256] = {
    let mut t = [0u8; 256];
    let always = *b"\\{}_&%#`'-~^><";
    let mut i = 0;
    while i < always.len() {
        t[always[i] as usize] = 1;
        i += 1;
    }
    t[b'|' as usize] = 2;
    t
};

/// Streams highlighted LaTeX tokens into `output`.
///
/// # Errors
///
/// Returns any highlighter error encountered while tokenizing `code`.
pub fn stream_latex_highlight<'s>(
    output: &mut String,
    inline: bool,
    code: &str,
    max_depth: usize,
    registry: &'s Registry,
    syntax: Option<&'s Syntax>,
    session: Option<&mut SliceSession<'s>>,
) -> Result<(), String> {
    stream_latex_highlight_ascii(output, inline, code, max_depth, registry, syntax, session)
        .map(|_| ())
}

/// Streams highlighted LaTeX tokens into `output`, returning `true` when every
/// emitted byte is printable ASCII (`0x20..=0x7e`) or `'\n'`.
///
/// # Errors
///
/// Returns any highlighter error encountered while tokenizing `code`.
pub fn stream_latex_highlight_ascii<'s>(
    output: &mut String,
    inline: bool,
    code: &str,
    max_depth: usize,
    registry: &'s Registry,
    syntax: Option<&'s Syntax>,
    session: Option<&mut SliceSession<'s>>,
) -> Result<bool, String> {
    let mut renderer = CodeLatex {
        output,
        inline,
        line: 0,
        token: None,
        all_ascii: true,
    };
    let lines = code.split_terminator('\n');
    if let Some(syntax) = syntax {
        if let Some(session) = session {
            session.tokenize_slices(syntax, code, max_depth, |line, kind, text| {
                renderer.token(line, kind, text);
            })?;
        } else {
            tokenize_slices(registry, syntax, code, max_depth, |line, kind, text| {
                renderer.token(line, kind, text);
            })?;
        }
        renderer.advance_to(lines.count().saturating_sub(1));
    } else {
        for (line, text) in lines.enumerate() {
            renderer.token(line, TokenType::Normal, text);
        }
    }
    renderer.close_token();
    Ok(renderer.all_ascii)
}

struct CodeLatex<'a> {
    output: &'a mut String,
    inline: bool,
    line: usize,
    token: Option<(TokenType, Option<usize>)>,
    all_ascii: bool,
}

impl CodeLatex<'_> {
    #[inline]
    fn advance_to(&mut self, line: usize) {
        if line > self.line {
            self.close_token();
            for _ in self.line..line {
                self.output.push('\n');
            }
            self.line = line;
        }
    }

    #[inline]
    fn token(&mut self, line: usize, kind: TokenType, text: &str) {
        self.advance_to(line);
        if self.token.is_none_or(|(current, _)| current != kind) {
            self.close_token();
            // An empty token can end the previous macro.
            if text.is_empty() {
                return;
            }
            if kind == TokenType::Normal {
                self.token = Some((kind, Some(self.output.len())));
            } else {
                self.output.push('\\');
                self.output.push_str(kind.name());
                self.output.push_str("Tok{");
                self.token = Some((kind, None));
            }
        }
        // The oracle leaves a Normal token with only white space outside a macro.
        if let Some((_, Some(start))) = self.token {
            let has_non_ws = if text.is_ascii() {
                text.bytes()
                    .any(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c))
            } else {
                text.chars()
                    .any(|c| !c.is_whitespace() || matches!(c, '\u{85}' | '\u{2028}' | '\u{2029}'))
            };
            if has_non_ws {
                if start == self.output.len() {
                    self.output.push_str("\\NormalTok{");
                } else {
                    self.output.insert_str(start, "\\NormalTok{");
                }
                self.token = Some((kind, None));
            }
        }
        if !escape_into(self.output, text, self.inline) {
            self.all_ascii = false;
        }
    }

    #[inline]
    fn close_token(&mut self) {
        if matches!(self.token.take(), Some((_, None))) {
            self.output.push('}');
        }
    }
}

/// Escapes code for the `Highlighting` environment.
pub fn highlight_escape(code: &str) -> String {
    let mut output = String::with_capacity(code.len());
    let _ = escape_into(&mut output, code, false);
    output
}

#[inline]
fn escape_into(output: &mut String, code: &str, inline: bool) -> bool {
    let mask = if inline { 3u8 } else { 1u8 };
    let bytes = code.as_bytes();
    let mut start = 0;
    let mut index = 0;
    let mut all_ascii = true;
    while index < bytes.len() {
        let byte = bytes[index];
        if (ESCAPE_FLAG[usize::from(byte)] & mask) == 0 {
            if !(0x20..=0x7e).contains(&byte) {
                all_ascii = false;
            }
            index += 1;
            continue;
        }
        let escaped = match byte {
            b'\\' => "\\textbackslash{}",
            b'{' => "\\{",
            b'}' => "\\}",
            b'|' => "\\VerbBar{}",
            b'_' => "\\_",
            b'&' => "\\&",
            b'%' => "\\%",
            b'#' => "\\#",
            b'`' => "\\textasciigrave{}",
            b'\'' => "\\textquotesingle{}",
            b'-' => "{-}",
            b'~' => "\\textasciitilde{}",
            b'^' => "\\^{}",
            b'>' => "\\textgreater{}",
            b'<' => "\\textless{}",
            _ => unreachable!(),
        };
        if start < index {
            output.push_str(code.at(start..index));
        }
        output.push_str(escaped);
        start = index + 1;
        index += 1;
    }
    if start < bytes.len() {
        output.push_str(code.at(start..));
    }
    all_ascii
}
