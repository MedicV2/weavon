use super::{Extension, Inline, Parser, Result};
use super::{url_end, wiki_url_start};
use crate::Wiki;
use crate::scan::{Scan, char_len};

#[derive(Default)]
pub(crate) struct Delimiters {
    pairs: Vec<(usize, (&'static str, usize))>,
}

impl Delimiters {
    pub(super) fn get_pair(&self, at: usize) -> Option<(&'static str, usize)> {
        let idx = self.pairs.binary_search_by_key(&at, |&(k, _)| k).ok()?;
        Some(self.pairs[idx].1)
    }

    fn insert_pair(&mut self, at: usize, value: (&'static str, usize)) {
        match self.pairs.binary_search_by_key(&at, |&(k, _)| k) {
            Ok(idx) => self.pairs[idx].1 = value,
            Err(idx) => self.pairs.insert(idx, (at, value)),
        }
    }

    /// With `quote`, the marks belong to a DokuWiki quote, and `quote` is
    /// the end for the regions that the search skips.
    pub(super) fn new(
        scan: &Scan<'_>,
        start: usize,
        end: usize,
        wiki: Wiki,
        smart: bool,
        math: bool,
        quote: Option<usize>,
    ) -> Self {
        let mut result = Self::default();
        // Each open mark records whether a quote line holds it.
        let mut open: Vec<(&'static str, usize, bool)> = Vec::new();
        if wiki == Wiki::Media {
            result.media_apostrophes(scan, start, end);
        }
        let mut in_quote = quote.is_some();
        let mut at = start;
        while at < end {
            if let Some(region) = scan.region(at, quote.unwrap_or(end)) {
                at = region.end;
                continue;
            }
            let tail = weavon_core::shared::str_range(scan.text, at, end);
            if wiki == Wiki::Creole && tail.starts_with('~') && tail.len() > 1 {
                at += 1 + char_len(weavon_core::shared::str_from(tail, 1));
                continue;
            }
            if wiki == Wiki::Jira && tail.starts_with('\\') && tail.len() > 1 {
                at += 1 + char_len(weavon_core::shared::str_from(tail, 1));
                continue;
            }
            if wiki_url_start(wiki, tail)
                && (at == start
                    || scan
                        .text
                        .get(..at)
                        .is_none_or(|prefix| !prefix.ends_with(char::is_alphanumeric)))
            {
                at += url_end(tail);
                continue;
            }
            if wiki == Wiki::Doku
                && tail.starts_with('\n')
                && let Some(pos) = open.iter().position(|&(k, ..)| k == "%%")
            {
                open.swap_remove(pos);
            }
            if quote.is_some() && tail.starts_with('\n') {
                let line = weavon_core::shared::str_from(tail, 1);
                in_quote &= crate::reader::quote_marker(line).is_some();
                if !in_quote && !open.iter().any(|&(.., held)| held) {
                    break;
                }
            }
            let marks: &[&str] = match wiki {
                Wiki::Media => &[],
                Wiki::Doku => &["**", "//", "__", "''", "%%"],
                Wiki::Creole => &["**", "//"],
                Wiki::Jira => &[
                    "{*}", "{_}", "{-}", "{+}", "{^}", "{~}", "??", "*", "_", "-", "+", "^", "~",
                ],
            };
            let mark = marks
                .iter()
                .copied()
                .find(|mark| tail.starts_with(mark))
                .or_else(|| (smart && tail.starts_with('"')).then_some("\""))
                .or_else(|| {
                    if math && tail.starts_with('$') {
                        Some(if tail.starts_with("$$") { "$$" } else { "$" })
                    } else {
                        None
                    }
                });
            if let Some(mark) = mark {
                let after = weavon_core::shared::str_from(tail, mark.len());
                let before = weavon_core::shared::str_range(scan.text, start, at);
                let word_bounds = wiki == Wiki::Jira && (mark.len() == 1 || mark == "??")
                    || wiki == Wiki::Doku && mark == "%%";
                // A DokuWiki mark after a space or a tab cannot close, and it
                // cancels the open mark of its kind.
                let space_bounds =
                    wiki == Wiki::Doku && weavon_ast::is_name!(mark, "**" | "//" | "__");
                let (can_open, can_close) = if word_bounds {
                    (
                        (wiki == Wiki::Doku || !before.ends_with(char::is_alphanumeric))
                            && !after.starts_with(char::is_whitespace),
                        (wiki == Wiki::Doku || !after.starts_with(char::is_alphanumeric))
                            && !before.ends_with(char::is_whitespace),
                    )
                } else {
                    (
                        !(space_bounds && after.starts_with([' ', '\t'])),
                        !(space_bounds && before.ends_with([' ', '\t'])),
                    )
                };
                let pos = open.iter().position(|&(k, ..)| k == mark);
                if can_close && let Some(pos) = pos {
                    let (_, first, held) = open.swap_remove(pos);
                    if first + mark.len() < at {
                        result.insert_pair(first, (mark, at));
                    }
                    in_quote |= held;
                } else {
                    if space_bounds && let Some(pos) = pos {
                        open.swap_remove(pos);
                    }
                    if can_open {
                        if let Some(slot) = open.iter_mut().find(|(k, ..)| *k == mark) {
                            *slot = (mark, at, in_quote);
                        } else {
                            open.push((mark, at, in_quote));
                        }
                    }
                }
                at += mark.len();
            } else {
                at += char_len(tail);
            }
        }
        if wiki == Wiki::Creole {
            for (mark, first, _) in open {
                result.insert_pair(first, (mark, end));
            }
        }
        result
    }
    pub(super) fn media_apostrophes(&mut self, scan: &Scan<'_>, start: usize, end: usize) {
        const EMPH: &str = "''";
        const STRONG: &str = "'''";
        let mut runs = Vec::new();
        let mut at = start;
        while at < end
            && let Some(tail) = scan.text.get(at..end)
        {
            if let Some(region) = scan.region(at, end) {
                at = region.end;
            } else if tail.starts_with('\'') {
                let run = tail.bytes().take_while(|&b| b == b'\'').count();
                if run >= 2 {
                    let width = if run == 4 { 3 } else { run.min(5) };
                    runs.push((at + run - width, width));
                }
                at += run;
            } else {
                at += char_len(tail);
            }
        }
        let mut open_emph = None;
        let mut open_strong = None;
        for (index, &(at, width)) in runs.iter().enumerate() {
            if width == 5 {
                let next = runs.get(index + 1).map(|&(_, width)| width);
                let after = runs.get(index + 2).map(|&(_, width)| width);
                let emph_first = if open_emph.is_some() || open_strong.is_some() {
                    open_emph > open_strong
                } else {
                    next == Some(3) || next == Some(5) && after == Some(3)
                };
                if emph_first {
                    self.apostrophe(&mut open_emph, EMPH, at);
                    self.apostrophe(&mut open_strong, STRONG, at + 2);
                } else {
                    self.apostrophe(&mut open_strong, STRONG, at);
                    self.apostrophe(&mut open_emph, EMPH, at + 3);
                }
            } else if width == 2 {
                self.apostrophe(&mut open_emph, EMPH, at);
            } else {
                self.apostrophe(&mut open_strong, STRONG, at);
            }
        }
    }

    fn apostrophe(&mut self, open: &mut Option<usize>, mark: &'static str, at: usize) {
        if let Some(first) = open.take() {
            if first + mark.len() < at {
                self.insert_pair(first, (mark, at));
            }
        } else {
            *open = Some(at);
        }
    }
}

impl Parser<'_> {
    /// Finds the pairs of inline marks between `start` and `end`.
    pub(crate) fn delimiters(&self, scan: &Scan<'_>, start: usize, end: usize) -> Delimiters {
        Delimiters::new(
            scan,
            start,
            end,
            self.wiki,
            self.enabled(Extension::Smart),
            self.enabled(Extension::TexMathDollars),
            None,
        )
    }

    /// Finds the pairs of inline marks of the DokuWiki quote at `start`. The
    /// search stops at the first line after the quote, unless a mark from a
    /// quote line is still open there. A mark does not pair past `blank`.
    pub(crate) fn quote_delimiters(
        &self,
        scan: &Scan<'_>,
        start: usize,
        blank: usize,
        end: usize,
    ) -> Delimiters {
        Delimiters::new(
            scan,
            start,
            blank,
            self.wiki,
            self.enabled(Extension::Smart),
            self.enabled(Extension::TexMathDollars),
            Some(end),
        )
    }

    /// Reads the text of a DokuWiki quote line. The text stops at the first
    /// line end or code block tag outside a construct, and the result gives
    /// that position. Marks and notes pair only before `blank`, but a link,
    /// a raw tag or a `nowiki` tag can close after it.
    pub(crate) fn quote_inlines(
        &mut self,
        scan: &Scan<'_>,
        start: usize,
        blank: usize,
        end: usize,
        depth: usize,
        delimiters: &Delimiters,
    ) -> Result<(Vec<Inline>, usize)> {
        self.inline_run(scan, start, end, depth, delimiters, Some(blank))
    }
}
