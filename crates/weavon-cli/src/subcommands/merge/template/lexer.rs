//! The tokenizer of merge templates, with the rules for standalone tag lines.

use crate::CliResult;
use weavon::ast::slicing::EditExt as _;
use weavon::ast::slicing::SliceExt as _;

#[derive(Debug)]
pub(super) struct Token {
    pub(super) kind: TokenKind,
    pub(super) line: usize,
    pub(super) raw: String,
}

#[derive(Debug)]
pub(super) enum TokenKind {
    Text(String),
    /// An interpolation; `true` for `{{{raw}}}`.
    Var(String, bool),
    OpenIf(String),
    OpenUnless(String),
    OpenEach(String),
    Else,
    Close(String),
    Comment,
}

impl TokenKind {
    fn is_block_or_comment(&self) -> bool {
        matches!(
            self,
            Self::OpenIf(_)
                | Self::OpenUnless(_)
                | Self::OpenEach(_)
                | Self::Else
                | Self::Close(_)
                | Self::Comment
        )
    }
}

/// Tokenizes `source` into text and mustache tags, applying Mustache
/// standalone block-tag line stripping.
pub(super) fn tokenize(source: &str, name: &str) -> CliResult<Vec<Token>> {
    let mut tokens: Vec<Token> = Vec::new();
    let bytes = source.as_bytes();
    let mut pos = 0usize;
    let mut line = 1usize;

    while pos < bytes.len() {
        // Escaped opening braces `\{{` render as literal `{{`.
        if bytes[pos] == b'\\' && bytes.get(pos + 1..pos + 3) == Some(b"{{") {
            push_text(&mut tokens, "{{", line);
            pos += 3;
            continue;
        }
        if bytes.get(pos..pos + 2) != Some(b"{{") {
            let start = pos;
            while pos < bytes.len() {
                if bytes[pos] == b'\\' && bytes.get(pos + 1..pos + 3) == Some(b"{{") {
                    break;
                }
                if bytes.get(pos..pos + 2) == Some(b"{{") {
                    break;
                }
                if bytes[pos] == b'\n' {
                    line += 1;
                }
                pos += 1;
            }
            push_text(&mut tokens, source.at(start..pos), line);
            continue;
        }

        let tag_line = line;
        let triple = bytes.get(pos..pos + 3) == Some(b"{{{");
        let open_len = if triple { 3 } else { 2 };
        let close_pat = if triple { "}}}" } else { "}}" };
        let search_start = pos + open_len;
        let Some(rel_end) = source.at(search_start..).find(close_pat) else {
            return Err(crate::parse_err_fmt(format_args!(
                "weavon merge: template '{name}' line {tag_line}: unclosed '{{{{' tag."
            ))
            .into());
        };
        let inner_raw = source.at(search_start..search_start + rel_end);
        let after_tag = search_start + rel_end + close_pat.len();
        line += inner_raw.bytes().filter(|&b| b == b'\n').count();

        let trim_left = inner_raw.starts_with('~');
        let trim_right = inner_raw.ends_with('~');
        let inner = inner_raw
            .strip_prefix('~')
            .unwrap_or(inner_raw)
            .strip_suffix('~')
            .unwrap_or_else(|| inner_raw.strip_prefix('~').unwrap_or(inner_raw))
            .trim();

        let kind = match classify_tag(inner, tag_line, name)? {
            TokenKind::Var(expr, _) => TokenKind::Var(expr, triple),
            kind => kind,
        };
        let raw_display = format!("{{{{{inner}}}}}");

        if trim_left {
            trim_trailing_whitespace(&mut tokens);
        }

        // Check Mustache standalone line rules for block tags and comments.
        let standalone = !trim_left
            && !trim_right
            && kind.is_block_or_comment()
            && is_line_start_spaces(&tokens)
            && standalone_line_tail(source.at(after_tag..)).is_some();

        if standalone {
            strip_trailing_line_spaces(&mut tokens);
            if let Some(consume) = standalone_line_tail(source.at(after_tag..)) {
                line += source[after_tag..after_tag + consume]
                    .bytes()
                    .filter(|&b| b == b'\n')
                    .count();
                pos = after_tag + consume;
            } else {
                pos = after_tag;
            }
        } else {
            pos = after_tag;
            if trim_right {
                while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
                    if bytes[pos] == b'\n' {
                        line += 1;
                    }
                    pos += 1;
                }
            }
        }

        if !matches!(kind, TokenKind::Comment) {
            tokens.push(Token {
                kind,
                line: tag_line,
                raw: raw_display,
            });
        }
    }

    Ok(tokens)
}

fn classify_tag(inner: &str, line: usize, name: &str) -> CliResult<TokenKind> {
    if inner.is_empty() {
        return Err(crate::parse_err_fmt(format_args!(
            "weavon merge: template '{name}' line {line}: empty '{{{{}}}}' tag."
        ))
        .into());
    }
    if inner.starts_with('!') {
        return Ok(TokenKind::Comment);
    }
    if inner == "else" {
        return Ok(TokenKind::Else);
    }
    if let Some(rest) = inner.strip_prefix('#') {
        let rest = rest.trim();
        let (kw, arg) = split_keyword(rest);
        let arg = arg.trim();
        return match kw {
            "if" => {
                if arg.is_empty() {
                    return Err(crate::parse_err_fmt(format_args!(
                        "weavon merge: template '{name}' line {line}: '#if' requires an expression."
                    )).into());
                }
                Ok(TokenKind::OpenIf(arg.to_owned()))
            }
            "unless" => {
                if arg.is_empty() {
                    return Err(crate::parse_err_fmt(format_args!(
                        "weavon merge: template '{name}' line {line}: '#unless' requires an expression."
                    )).into());
                }
                Ok(TokenKind::OpenUnless(arg.to_owned()))
            }
            "each" => {
                if arg.is_empty() {
                    return Err(crate::parse_err_fmt(format_args!(
                        "weavon merge: template '{name}' line {line}: '#each' requires a collection expression."
                    )).into());
                }
                Ok(TokenKind::OpenEach(arg.to_owned()))
            }
            other => Err(crate::parse_err_fmt(format_args!(
                "weavon merge: template '{name}' line {line}: unknown block helper '#{other}'. Supported: #if, #unless, #each."
            )).into()),
        };
    }
    if let Some(rest) = inner.strip_prefix('/') {
        let kw = rest.trim();
        if !weavon::ast::is_name!(kw, "if" | "unless" | "each") {
            return Err(crate::parse_err_fmt(format_args!(
                "weavon merge: template '{name}' line {line}: unknown closing tag '/{kw}'."
            ))
            .into());
        }
        return Ok(TokenKind::Close(kw.to_owned()));
    }
    Ok(TokenKind::Var(inner.to_owned(), false))
}

fn split_keyword(input: &str) -> (&str, &str) {
    match input.find(char::is_whitespace) {
        Some(idx) => (input.at(..idx), input.at(idx..)),
        None => (input, ""),
    }
}

fn push_text(tokens: &mut Vec<Token>, text: &str, line: usize) {
    if text.is_empty() {
        return;
    }
    if let Some(Token {
        kind: TokenKind::Text(existing),
        ..
    }) = tokens.last_mut()
    {
        existing.push_str(text);
    } else {
        tokens.push(Token {
            kind: TokenKind::Text(text.to_owned()),
            line,
            raw: String::new(),
        });
    }
}

fn trim_trailing_whitespace(tokens: &mut [Token]) {
    if let Some(Token {
        kind: TokenKind::Text(text),
        ..
    }) = tokens.last_mut()
    {
        let trimmed_len = text.trim_end().len();
        text.truncate_at(trimmed_len);
    }
}

/// Returns `true` if there is nothing other than horizontal spaces/tabs since
/// the start of the current line (or start of template).
fn is_line_start_spaces(tokens: &[Token]) -> bool {
    for token in tokens.iter().rev() {
        match &token.kind {
            TokenKind::Text(text) => {
                if let Some(nl) = text.rfind('\n') {
                    return text.at(nl + 1..).bytes().all(|b| b == b' ' || b == b'\t');
                }
                if !text.bytes().all(|b| b == b' ' || b == b'\t') {
                    return false;
                }
            }
            // A previous standalone block tag already consumed its own newline,
            // so we are at the start of a fresh line.
            TokenKind::OpenIf(_)
            | TokenKind::OpenUnless(_)
            | TokenKind::OpenEach(_)
            | TokenKind::Else
            | TokenKind::Close(_)
            | TokenKind::Comment => return true,
            TokenKind::Var(..) => return false,
        }
    }
    true
}

/// Strips trailing horizontal spaces/tabs after the last `\n` in the previous
/// text token.
fn strip_trailing_line_spaces(tokens: &mut [Token]) {
    if let Some(Token {
        kind: TokenKind::Text(text),
        ..
    }) = tokens.last_mut()
    {
        let keep = match text.rfind('\n') {
            Some(nl) => nl + 1,
            None => 0,
        };
        if text.at(keep..).bytes().all(|b| b == b' ' || b == b'\t') {
            text.truncate_at(keep);
        }
    }
}

/// If `rest` consists solely of optional spaces/tabs followed by `\r\n`, `\n`,
/// or end-of-input, returns how many bytes to consume.
fn standalone_line_tail(rest: &str) -> Option<usize> {
    let bytes = rest.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }
    if i == bytes.len() {
        Some(i)
    } else if bytes[i] == b'\n' {
        Some(i + 1)
    } else if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
        Some(i + 2)
    } else {
        None
    }
}
