//! Hot LaTeX writer inner loops: plain inline fast path, LaTeX text escaping,
//! and streaming syntax-highlighted code emission.

#![cfg_attr(not(test), deny(clippy::disallowed_methods))]
#![forbid(unsafe_code)]

pub mod escape;
pub mod highlight;
pub mod sink;

use std::ops::ControlFlow;
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::{Block, Inline, MathType, Row, Text};
use weavon_layout_core::{FastLine, Sink};

/// Lookup table of ASCII bytes that [`escape::StringContext::Text`] and
/// [`escape::escape_code_cow`] keep unchanged in every position.
const PLAIN_LATEX: [bool; 256] = {
    let mut table = [false; 256];
    let mut b = b'0';
    while b <= b'9' {
        table[b as usize] = true;
        b += 1;
    }
    let mut b = b'A';
    while b <= b'Z' {
        table[b as usize] = true;
        b += 1;
    }
    let mut b = b'a';
    while b <= b'z' {
        table[b as usize] = true;
        b += 1;
    }
    let extra = *b" .,;:()*+=/@";
    let mut i = 0;
    while i < extra.len() {
        table[extra[i] as usize] = true;
        i += 1;
    }
    table
};

/// Lookup table of ASCII bytes that [`is_plain_url`] accepts directly without
/// URL escaping or percent encoding.
const PLAIN_URL: [bool; 256] = {
    let mut table = [false; 256];
    let mut b = b'!' as usize;
    while b < 0x7f {
        table[b] = true;
        b += 1;
    }
    let bad = *b"<>|\"{}[]^`%#\\";
    let mut i = 0;
    while i < bad.len() {
        table[bad[i] as usize] = false;
        i += 1;
    }
    table
};

/// Returns `true` when `text` contains only ASCII characters that LaTeX text
/// escaping keeps unchanged in every position (including single non-consecutive
/// hyphens).
#[inline]
pub fn is_plain_text(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !PLAIN_LATEX[usize::from(bytes[i])] {
            if bytes[i] == b'-' && bytes.get(i + 1) != Some(&b'-') {
                i += 1;
                continue;
            }
            return false;
        }
        i += 1;
    }
    true
}

/// Returns `true` when `text` contains only ASCII characters that LaTeX code
/// escaping keeps unchanged in every position (same as [`is_plain_text`]
/// without spaces, which code escaping turns into `\ `).
#[inline]
pub fn is_plain_code(text: &str) -> bool {
    text.bytes()
        .all(|byte| byte != b' ' && PLAIN_LATEX[usize::from(byte)])
}

#[inline]
fn is_plain_url(url: &str) -> bool {
    !url.is_empty()
        && !url.starts_with('#')
        && !url.starts_with("mailto:")
        && url.bytes().all(|b| PLAIN_URL[usize::from(b)])
}

#[inline]
fn is_plain_inline_math(math: &str) -> bool {
    !math.is_empty()
        && math
            .bytes()
            .all(|b| (0x20..=0x7e).contains(&b) && b != b'%' && b != b'\\')
}

#[inline]
fn is_plain_latex_slice(inlines: &[Inline], wraps: bool) -> bool {
    for inline in inlines {
        match inline {
            Inline::Str(text) => {
                if !is_plain_text(text) {
                    return false;
                }
            }
            Inline::Space => {}
            Inline::SoftBreak if wraps => {}
            _ => return false,
        }
    }
    true
}

#[inline]
fn write_plain_slice_on(
    fast: &mut FastLine<'_>,
    inlines: &[Inline],
    wraps: bool,
    soft_break_as_space: bool,
) -> bool {
    let len = inlines.len();
    let mut j = 0;
    while j < len {
        match &inlines[j] {
            Inline::Str(text) => {
                if !text.is_empty() {
                    if wraps {
                        let followed = matches!(inlines.get(j + 1), Some(Inline::Space))
                            || (soft_break_as_space
                                && matches!(inlines.get(j + 1), Some(Inline::SoftBreak)));
                        if followed {
                            if !fast.write_word_space(text) {
                                return false;
                            }
                            j += 2;
                            continue;
                        }
                        if !fast.write_word_no_space(text) {
                            return false;
                        }
                    } else if !fast.write_word_no_space(text) {
                        return false;
                    }
                }
                j += 1;
            }
            Inline::Space => {
                fast.push_space();
                j += 1;
            }
            Inline::SoftBreak if soft_break_as_space => {
                fast.push_space();
                j += 1;
            }
            _ => return false,
        }
    }
    true
}

#[inline]
fn write_plain_slice_sink(sink: &mut Sink, inlines: &[Inline], soft_break_as_space: bool) {
    let len = inlines.len();
    let mut j = 0;
    while j < len {
        match &inlines[j] {
            Inline::Str(text) => {
                if !text.is_empty() {
                    if let Some(next @ (Inline::Space | Inline::SoftBreak)) = inlines.get(j + 1)
                        && (matches!(next, Inline::Space) || soft_break_as_space)
                    {
                        sink.text_sized_space(text, text.len());
                        j += 2;
                        continue;
                    }
                    sink.text_sized(text, text.len());
                }
                j += 1;
            }
            Inline::Space => {
                sink.space();
                j += 1;
            }
            Inline::SoftBreak if soft_break_as_space => {
                sink.space();
                j += 1;
            }
            _ => break,
        }
    }
}

/// Configuration flags for [`fast_plain_latex_run`].
#[derive(Clone, Copy)]
pub struct FastLatexConfig {
    /// Whether `--wrap=auto` is active.
    pub wraps: bool,
    /// Whether smart typography ligatures are active.
    pub smart: bool,
    /// Whether nesting depth allows inline children without bookmark skipping.
    pub can_nest: bool,
    /// Whether plain `\texttt{...}` code emission is valid in this context.
    pub plain_code_ok: bool,
    /// Whether plain `\(...\)` inline math emission is valid in this context.
    pub plain_math_ok: bool,
    /// Whether plain `\url{...}` / `\href{...}{...}` link emission is valid.
    pub plain_link_ok: bool,
}

/// Side-effect summary reported by [`fast_plain_latex_run`].
#[derive(Clone, Copy, Default)]
pub struct FastLatexResult {
    /// Whether any non-line-start-preserving inline (`Str` or `Math`) was emitted.
    pub saw_non_empty: bool,
    /// Whether any `Inline::Code` was emitted.
    pub saw_code: bool,
    /// Whether any `\url{...}` was emitted (requires `\usepackage{url}`).
    pub saw_url: bool,
}

/// Writes a pre-validated plain heading command (`\section*{...}\label{...}`)
/// in a single layout pass without rescanning each word with [`is_plain_text`].
/// Callers must exclude `WrapPreserve`, as `Inline::SoftBreak` is emitted as a
/// space for both `WrapAuto` (`wraps = true`) and `WrapNone` (`wraps = false`).
pub fn write_plain_heading_fast(
    sink: &mut Sink,
    section: &str,
    star: &str,
    inlines: &[Inline],
    ascii_label: Option<&str>,
    wraps: bool,
) {
    let open_len = 2 + section.len() + star.len();
    sink.text_parts_sized(&["\\", section, star, "{"], open_len, open_len);
    if !inlines.is_empty() {
        if let Some(mut fast) = sink.try_fast_line() {
            let cp = fast.checkpoint();
            if write_plain_slice_on(&mut fast, inlines, wraps, true)
                && fast.write_word_no_space("}")
                && match ascii_label {
                    Some(lbl) => fast.write_parts_no_space(&["\\label{", lbl, "}"], 8 + lbl.len()),
                    None => true,
                }
            {
                return;
            }
            fast.rollback(cp);
        }
        write_plain_slice_sink(sink, inlines, true);
    }
    sink.text_sized("}", 1);
    if let Some(lbl) = ascii_label {
        sink.text_parts_sized(&["\\label{", lbl, "}"], 8 + lbl.len(), 8 + lbl.len());
    }
}

/// Hot inline loop for contiguous plain/escaped `Str`, `Space`, `SoftBreak`,
/// and simple `Emph`/`Strong`/`Code`/`Math(InlineMath)` elements in a LaTeX
/// inline slice, avoiding repeated cross-crate calls per line wrap or span.
pub fn fast_plain_latex_run<'a>(
    sink: &mut Sink,
    escape_buf: &mut String,
    inlines: &'a [Inline],
    i: &mut usize,
    cfg: FastLatexConfig,
    previous: &mut Option<&'a Inline>,
    after_break: &mut bool,
) -> FastLatexResult {
    let len = inlines.len();
    let mut cur = RunCursor {
        idx: *i,
        prev: *previous,
        after_brk: *after_break,
        res: FastLatexResult::default(),
    };
    while cur.idx < len {
        if let Some(mut fast) = sink.try_fast_line() {
            fast_line_run(&mut fast, escape_buf, inlines, cfg, &mut cur);
        }
        if cur.idx >= len {
            break;
        }
        if slow_inline_step(sink, escape_buf, inlines, cfg, &mut cur).is_break() {
            break;
        }
    }
    *i = cur.idx;
    *previous = cur.prev;
    *after_break = cur.after_brk;
    cur.res
}

struct RunCursor<'a> {
    idx: usize,
    prev: Option<&'a Inline>,
    after_brk: bool,
    res: FastLatexResult,
}

impl<'a> RunCursor<'a> {
    #[inline(always)]
    fn step(&mut self, inlines: &'a [Inline]) {
        self.prev = Some(&inlines[self.idx]);
        self.after_brk = false;
        self.idx += 1;
    }

    #[inline(always)]
    fn step_with_space(&mut self, next: Option<&'a Inline>) {
        self.prev = next;
        self.after_brk = false;
        self.idx += 2;
    }
}

#[inline(always)]
fn fast_line_run<'a>(
    fast: &mut FastLine<'_>,
    escape_buf: &mut String,
    inlines: &'a [Inline],
    cfg: FastLatexConfig,
    cur: &mut RunCursor<'a>,
) {
    let len = inlines.len();
    let wraps = cfg.wraps;
    while cur.idx < len {
        match &inlines[cur.idx] {
            Inline::Str(text) => {
                if fast_line_str(fast, escape_buf, inlines, text, cfg, cur).is_break() {
                    break;
                }
            }
            Inline::Space => {
                fast.push_space();
                cur.step(inlines);
            }
            Inline::SoftBreak if wraps => {
                fast.push_space();
                cur.step(inlines);
            }
            Inline::Emph(inner) | Inline::Strong(inner)
                if cfg.can_nest && is_plain_latex_slice(inner, wraps) =>
            {
                let open = if matches!(&inlines[cur.idx], Inline::Emph(_)) {
                    "\\emph{"
                } else {
                    "\\textbf{"
                };
                let cp = fast.checkpoint();
                if !fast.write_word_no_space(open)
                    || !write_plain_slice_on(fast, inner, wraps, wraps)
                    || !fast.write_word_no_space("}")
                {
                    fast.rollback(cp);
                    break;
                }
                if inner.iter().any(|x| matches!(x, Inline::Str(_))) {
                    cur.res.saw_non_empty = true;
                }
                cur.step(inlines);
            }
            Inline::Code(b)
                if cfg.plain_code_ok
                    && b.0.is_empty()
                    && !b.1.is_empty()
                    && is_plain_code(&b.1) =>
            {
                let code = b.1.as_str();
                if !fast.write_parts_no_space(&["\\texttt{", code, "}"], 9 + code.len()) {
                    break;
                }
                cur.res.saw_code = true;
                cur.step(inlines);
            }
            Inline::Math(MathType::InlineMath, math)
                if cfg.plain_math_ok && is_plain_inline_math(math) =>
            {
                let m = math.as_str();
                if !fast.write_parts_no_space(&["\\(", m, "\\)"], 4 + m.len()) {
                    break;
                }
                cur.res.saw_non_empty = true;
                cur.step(inlines);
            }
            Inline::Link(b)
                if cfg.plain_link_ok
                    && b.0.id.is_empty()
                    && is_plain_url(&b.2.url)
                    && (matches!(b.1.as_slice(), [Inline::Str(t)] if t.as_str() == b.2.url.as_str())
                        || is_plain_latex_slice(&b.1, wraps)) =>
            {
                let url = b.2.url.as_str();
                if matches!(b.1.as_slice(), [Inline::Str(t)] if t.as_str() == url) {
                    if !fast.write_parts_no_space(&["\\url{", url, "}"], 6 + url.len()) {
                        break;
                    }
                    cur.res.saw_url = true;
                } else {
                    let cp = fast.checkpoint();
                    if !fast.write_parts_no_space(&["\\href{", url, "}{"], 8 + url.len())
                        || !write_plain_slice_on(fast, &b.1, wraps, wraps)
                        || !fast.write_word_no_space("}")
                    {
                        fast.rollback(cp);
                        break;
                    }
                    if b.1.iter().any(|x| matches!(x, Inline::Str(_))) {
                        cur.res.saw_non_empty = true;
                    }
                }
                cur.step(inlines);
            }
            _ => break,
        }
    }
}

#[inline(always)]
fn fast_line_str<'a>(
    fast: &mut FastLine<'_>,
    escape_buf: &mut String,
    inlines: &'a [Inline],
    text: &Text,
    cfg: FastLatexConfig,
    cur: &mut RunCursor<'a>,
) -> ControlFlow<()> {
    if text.is_empty() {
        cur.res.saw_non_empty = true;
        cur.step(inlines);
        return ControlFlow::Continue(());
    }
    let word: &str = if is_plain_text(text) {
        text.as_str()
    } else {
        if cur.after_brk && text.starts_with('\u{a0}') {
            return ControlFlow::Break(());
        }
        escape_buf.clear();
        escape::escape_into(
            escape::StringContext::Text,
            text,
            cfg.smart,
            false,
            escape_buf,
        );
        if escape_buf.is_empty() {
            cur.res.saw_non_empty = true;
            cur.step(inlines);
            return ControlFlow::Continue(());
        }
        if !escape_buf.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
            return ControlFlow::Break(());
        }
        escape_buf.as_str()
    };
    if cfg.wraps {
        let followed_by_space = matches!(
            inlines.get(cur.idx + 1),
            Some(Inline::Space | Inline::SoftBreak)
        );
        if followed_by_space {
            if fast.write_word_space(word) {
                cur.res.saw_non_empty = true;
                cur.step_with_space(inlines.get(cur.idx + 1));
                return ControlFlow::Continue(());
            }
            return ControlFlow::Break(());
        }
        if fast.write_word_no_space(word) {
            cur.res.saw_non_empty = true;
            cur.step(inlines);
            return ControlFlow::Continue(());
        }
        return ControlFlow::Break(());
    }
    if fast.write_word_no_space(word) {
        cur.res.saw_non_empty = true;
        cur.step(inlines);
        return ControlFlow::Continue(());
    }
    ControlFlow::Break(())
}

#[inline(always)]
fn slow_inline_step<'a>(
    sink: &mut Sink,
    escape_buf: &mut String,
    inlines: &'a [Inline],
    cfg: FastLatexConfig,
    cur: &mut RunCursor<'a>,
) -> ControlFlow<()> {
    let wraps = cfg.wraps;
    match &inlines[cur.idx] {
        Inline::Str(text) => {
            if cur.after_brk && text.starts_with('\u{a0}') {
                return ControlFlow::Break(());
            }
            cur.res.saw_non_empty = true;
            if is_plain_text(text) {
                if let Some(next @ (Inline::Space | Inline::SoftBreak)) = inlines.get(cur.idx + 1)
                    && (matches!(next, Inline::Space) || wraps)
                {
                    sink.text_sized_space(text, text.len());
                    cur.step_with_space(Some(next));
                    return ControlFlow::Continue(());
                }
                sink.text_sized(text, text.len());
            } else {
                escape_buf.clear();
                escape::escape_into(
                    escape::StringContext::Text,
                    text,
                    cfg.smart,
                    false,
                    escape_buf,
                );
                if !escape_buf.is_empty() {
                    if escape_buf.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
                        if let Some(next @ (Inline::Space | Inline::SoftBreak)) =
                            inlines.get(cur.idx + 1)
                            && (matches!(next, Inline::Space) || wraps)
                        {
                            sink.text_sized_space(escape_buf, escape_buf.len());
                            cur.step_with_space(Some(next));
                            return ControlFlow::Continue(());
                        }
                        sink.text_sized(escape_buf, escape_buf.len());
                    } else {
                        sink.text(escape_buf);
                    }
                }
            }
            cur.step(inlines);
        }
        Inline::Space => {
            sink.space();
            cur.step(inlines);
        }
        Inline::SoftBreak if wraps => {
            sink.space();
            cur.step(inlines);
        }
        Inline::Emph(inner) | Inline::Strong(inner)
            if cfg.can_nest && is_plain_latex_slice(inner, wraps) =>
        {
            let open = if matches!(&inlines[cur.idx], Inline::Emph(_)) {
                "\\emph{"
            } else {
                "\\textbf{"
            };
            sink.text_sized(open, open.len());
            write_plain_slice_sink(sink, inner, wraps);
            sink.text_sized("}", 1);
            if inner.iter().any(|x| matches!(x, Inline::Str(_))) {
                cur.res.saw_non_empty = true;
            }
            cur.step(inlines);
        }
        Inline::Code(b)
            if cfg.plain_code_ok && b.0.is_empty() && !b.1.is_empty() && is_plain_code(&b.1) =>
        {
            let code = b.1.as_str();
            sink.text_parts_sized(&["\\texttt{", code, "}"], 9 + code.len(), 9 + code.len());
            cur.res.saw_code = true;
            cur.step(inlines);
        }
        Inline::Math(MathType::InlineMath, math)
            if cfg.plain_math_ok && is_plain_inline_math(math) =>
        {
            let m = math.as_str();
            sink.text_parts_sized(&["\\(", m, "\\)"], 4 + m.len(), 4 + m.len());
            cur.res.saw_non_empty = true;
            cur.step(inlines);
        }
        Inline::Link(b)
            if cfg.plain_link_ok
                && b.0.id.is_empty()
                && is_plain_url(&b.2.url)
                && (matches!(b.1.as_slice(), [Inline::Str(t)] if t.as_str() == b.2.url.as_str())
                    || is_plain_latex_slice(&b.1, wraps)) =>
        {
            let url = b.2.url.as_str();
            if matches!(b.1.as_slice(), [Inline::Str(t)] if t.as_str() == url) {
                sink.text_parts_sized(&["\\url{", url, "}"], 6 + url.len(), 6 + url.len());
                cur.res.saw_url = true;
            } else {
                sink.text_parts_sized(&["\\href{", url, "}{"], 8 + url.len(), 8 + url.len());
                write_plain_slice_sink(sink, &b.1, wraps);
                sink.text_sized("}", 1);
                if b.1.iter().any(|x| matches!(x, Inline::Str(_))) {
                    cur.res.saw_non_empty = true;
                }
            }
            cur.step(inlines);
        }
        _ => return ControlFlow::Break(()),
    }
    ControlFlow::Continue(())
}

/// Checks whether `inlines` can be fully rendered by [`fast_plain_latex_run`]
/// without falling back to `weavon-latex` (and with no `LineBreak` or leading
/// NBSP).
fn is_fully_fast_latex_inlines(inlines: &[Inline], cfg: FastLatexConfig) -> bool {
    for inline in inlines {
        match inline {
            Inline::Str(text) if !text.is_empty() => {}
            Inline::Space => {}
            Inline::SoftBreak if cfg.wraps => {}
            Inline::Emph(inner) | Inline::Strong(inner)
                if cfg.can_nest && is_plain_latex_slice(inner, cfg.wraps) => {}
            Inline::Code(b)
                if cfg.plain_code_ok
                    && b.0.is_empty()
                    && !b.1.is_empty()
                    && is_plain_code(&b.1) => {}
            Inline::Math(MathType::InlineMath, math)
                if cfg.plain_math_ok && is_plain_inline_math(math) => {}
            Inline::Link(b)
                if cfg.plain_link_ok
                    && b.0.id.is_empty()
                    && is_plain_url(&b.2.url)
                    && (matches!(b.1.as_slice(), [Inline::Str(t)] if t.as_str() == b.2.url.as_str())
                        || is_plain_latex_slice(&b.1, cfg.wraps)) => {}
            _ => return false,
        }
    }
    true
}

/// Attempts to write all `inlines` onto an active [`FastLine`]. Returns `true`
/// if the entire slice was written, or `false` (leaving `fast` rolled back to
/// `cp` by the caller) if a non-ASCII escape or limit was hit.
#[inline]
fn write_cell_inlines_on(
    fast: &mut FastLine<'_>,
    escape_buf: &mut String,
    inlines: &[Inline],
    cfg: FastLatexConfig,
    res: &mut FastLatexResult,
) -> bool {
    let len = inlines.len();
    let wraps = cfg.wraps;
    let smart = cfg.smart;
    let mut idx = 0;
    while idx < len {
        match &inlines[idx] {
            Inline::Str(text) => {
                if text.is_empty() {
                    res.saw_non_empty = true;
                    idx += 1;
                    continue;
                }
                let word: &str = if is_plain_text(text) {
                    text.as_str()
                } else {
                    escape_buf.clear();
                    escape::escape_into(
                        escape::StringContext::Text,
                        text,
                        smart,
                        false,
                        escape_buf,
                    );
                    if escape_buf.is_empty() {
                        res.saw_non_empty = true;
                        idx += 1;
                        continue;
                    }
                    if !escape_buf.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
                        return false;
                    }
                    escape_buf.as_str()
                };
                if wraps {
                    let followed = matches!(
                        inlines.get(idx + 1),
                        Some(Inline::Space | Inline::SoftBreak)
                    );
                    if followed {
                        if !fast.write_word_space(word) {
                            return false;
                        }
                        res.saw_non_empty = true;
                        idx += 2;
                        continue;
                    }
                }
                if !fast.write_word_no_space(word) {
                    return false;
                }
                res.saw_non_empty = true;
                idx += 1;
            }
            Inline::Space => {
                fast.push_space();
                idx += 1;
            }
            Inline::SoftBreak if wraps => {
                fast.push_space();
                idx += 1;
            }
            Inline::Emph(inner) | Inline::Strong(inner) => {
                let open = if matches!(&inlines[idx], Inline::Emph(_)) {
                    "\\emph{"
                } else {
                    "\\textbf{"
                };
                if !fast.write_word_no_space(open)
                    || !write_plain_slice_on(fast, inner, wraps, wraps)
                    || !fast.write_word_no_space("}")
                {
                    return false;
                }
                if inner.iter().any(|x| matches!(x, Inline::Str(_))) {
                    res.saw_non_empty = true;
                }
                idx += 1;
            }
            Inline::Code(b) => {
                let code = b.1.as_str();
                if !fast.write_parts_no_space(&["\\texttt{", code, "}"], 9 + code.len()) {
                    return false;
                }
                res.saw_code = true;
                idx += 1;
            }
            Inline::Math(MathType::InlineMath, math) => {
                let m = math.as_str();
                if !fast.write_parts_no_space(&["\\(", m, "\\)"], 4 + m.len()) {
                    return false;
                }
                res.saw_non_empty = true;
                idx += 1;
            }
            Inline::Link(b) => {
                let url = b.2.url.as_str();
                if matches!(b.1.as_slice(), [Inline::Str(t)] if t.as_str() == url) {
                    if !fast.write_parts_no_space(&["\\url{", url, "}"], 6 + url.len()) {
                        return false;
                    }
                    res.saw_url = true;
                } else {
                    if !fast.write_parts_no_space(&["\\href{", url, "}{"], 8 + url.len())
                        || !write_plain_slice_on(fast, &b.1, wraps, wraps)
                        || !fast.write_word_no_space("}")
                    {
                        return false;
                    }
                    if b.1.iter().any(|x| matches!(x, Inline::Str(_))) {
                        res.saw_non_empty = true;
                    }
                }
                idx += 1;
            }
            _ => return false,
        }
    }
    true
}

/// Attempts to render all `rows` of a simple-grid, unsized LaTeX table section
/// directly in `weavon-latex-core` (`"s"`). Returns `Some(res)` if all rows
/// were rendered, or `None` (emitting nothing) if any cell needs the cold path.
pub fn try_write_simple_table_rows_fast(
    out: &mut sink::LatexSink,
    escape_buf: &mut String,
    rows: &[Row],
    col_count: usize,
    cfg: FastLatexConfig,
) -> Option<FastLatexResult> {
    for row in rows {
        for cell in &row.cells {
            if cell.row_span > 1 || cell.col_span > 1 {
                return None;
            }
        }
        for cell in row.cells.iter().take(col_count) {
            match cell.content.as_slice() {
                [] => {}
                [Block::Plain(inlines)] | [Block::Para(inlines)]
                    if is_fully_fast_latex_inlines(inlines, cfg) => {}
                _ => return None,
            }
        }
    }
    let mut total = FastLatexResult::default();
    let sink = out.flush_and_sink_mut();
    let mut row_index = 0;
    while row_index < rows.len() {
        let mut row_done = false;
        let mut wrote_part = false;
        // If `FastLine` is not yet open (e.g. a pending `cr` before row 0),
        // emit the first cell through `fast_plain_latex_run` to flush the run
        // and open `FastLine` for the rest of the table.
        if let Some(mut fast) = sink.try_fast_line() {
            let mut fast_ok = true;
            while row_index < rows.len() {
                let row = &rows[row_index];
                let row_cp = fast.checkpoint();
                let mut row_res = FastLatexResult::default();
                if row_index > 0 && !fast.cr() {
                    fast.rollback(row_cp);
                    fast_ok = false;
                    break;
                }
                let mut wp = false;
                let mut ok = true;
                for index in 0..col_count {
                    if index > 0 {
                        if wp {
                            fast.push_space();
                        }
                        if !fast.write_word_no_space("&") {
                            ok = false;
                            break;
                        }
                        wp = true;
                    }
                    if let Some(cell) = row.cells.get(index)
                        && let [Block::Plain(inlines)] | [Block::Para(inlines)] =
                            cell.content.as_slice()
                        && !inlines.is_empty()
                    {
                        if wp {
                            fast.push_space();
                        }
                        if !write_cell_inlines_on(&mut fast, escape_buf, inlines, cfg, &mut row_res)
                        {
                            ok = false;
                            break;
                        }
                        wp = true;
                    }
                }
                if ok && fast.write_word_no_space(" \\\\") {
                    total.saw_non_empty |= row_res.saw_non_empty;
                    total.saw_code |= row_res.saw_code;
                    total.saw_url |= row_res.saw_url;
                    row_index += 1;
                } else {
                    fast.rollback(row_cp);
                    fast_ok = false;
                    break;
                }
            }
            if fast_ok {
                return Some(total);
            }
        }
        // Slow fallback for the current row (or cell 0 of row 0 when `cr` is pending).
        let row = rows.at(row_index);
        if row_index > 0 {
            sink.cr();
        }
        for index in 0..col_count {
            if index > 0 {
                if wrote_part {
                    sink.space();
                }
                sink.text_sized("&", 1);
                wrote_part = true;
            }
            if let Some(cell) = row.cells.get(index)
                && let [Block::Plain(inlines)] | [Block::Para(inlines)] = cell.content.as_slice()
                && !inlines.is_empty()
            {
                if wrote_part {
                    sink.space();
                }
                let mut i = 0;
                let mut prev = None;
                let mut after_break = false;
                let r = fast_plain_latex_run(
                    sink,
                    escape_buf,
                    inlines,
                    &mut i,
                    cfg,
                    &mut prev,
                    &mut after_break,
                );
                total.saw_non_empty |= r.saw_non_empty;
                total.saw_code |= r.saw_code;
                total.saw_url |= r.saw_url;
                wrote_part = true;
                // After cell 0 flushes any pending `cr`, try remaining cells & rows on `FastLine`!
                if index == 0
                    && col_count > 1
                    && let Some(mut fast) = sink.try_fast_line()
                {
                    let tail_cp = fast.checkpoint();
                    let mut tail_res = FastLatexResult::default();
                    let mut wp = wrote_part;
                    let mut ok = true;
                    for rem in 1..col_count {
                        if wp {
                            fast.push_space();
                        }
                        if !fast.write_word_no_space("&") {
                            ok = false;
                            break;
                        }
                        wp = true;
                        if let Some(cell) = row.cells.get(rem)
                            && let [Block::Plain(inlines)] | [Block::Para(inlines)] =
                                cell.content.as_slice()
                            && !inlines.is_empty()
                        {
                            fast.push_space();
                            if !write_cell_inlines_on(
                                &mut fast,
                                escape_buf,
                                inlines,
                                cfg,
                                &mut tail_res,
                            ) {
                                ok = false;
                                break;
                            }
                        }
                    }
                    if ok && fast.write_word_no_space(" \\\\") {
                        total.saw_non_empty |= tail_res.saw_non_empty;
                        total.saw_code |= tail_res.saw_code;
                        total.saw_url |= tail_res.saw_url;
                        row_done = true;
                        break;
                    }
                    fast.rollback(tail_cp);
                }
            }
        }
        if !row_done {
            sink.text_sized(" \\\\", 3);
        }
        row_index += 1;
    }
    Some(total)
}
